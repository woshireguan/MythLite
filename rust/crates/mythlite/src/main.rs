//! MythLite 主程序：采集、渲染、推屏
mod instance;
mod service;
mod transport_usb;

use ml_core::config::Config;
use ml_core::{log, Snapshot};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// 多久打一条传感器指标行。周期日志是磁盘写入的主要来源，按一小时一条控制写入量。
const METRIC_LOG_INTERVAL_SECONDS: u64 = 3600;
/// 主循环或推帧多久没有进展就判卡死。
const WATCHDOG_TIMEOUT_SECONDS: u64 = 15;

fn root_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// 诊断变化的跟踪：失败原因变了才打一条日志
struct DiagTracker {
    /// 上一次的诊断摘要
    last: Option<String>,
}

impl DiagTracker {
    fn new() -> DiagTracker {
        DiagTracker { last: None }
    }

    /// 摘要变了返回要打的一行，没变返回 None
    fn update(&mut self, summary: &str) -> Option<String> {
        if self.last.as_deref() == Some(summary) {
            return None;
        }
        self.last = Some(summary.to_string());
        Some(summary.to_string())
    }
}

/// 采集一轮，把各路读数合成一个 Snapshot
struct Collector {
    cpu: ml_sensor_cpu::CpuSensors,
    gpu: ml_sensor_gpu::GpuSensors,
    cfg: Config,
    /// 诊断跟踪器，用来判断失败原因有没有变化
    diag: DiagTracker,
    /// 诊断列表与摘要的复用容器，避免每帧重新分配
    diag_items: Vec<ml_sensor_gpu::GpuDiagnostic>,
    diag_summary: String,
}

impl Collector {
    fn new(root: &Path, cfg: Config) -> Result<Collector, String> {
        let modules = root.join("modules");
        let cpu = ml_sensor_cpu::CpuSensors::new(&modules)?;
        let gpu = ml_sensor_gpu::GpuSensors::new()?;
        Ok(Collector {
            cpu,
            gpu,
            cfg,
            diag: DiagTracker::new(),
            diag_items: Vec::new(),
            diag_summary: String::new(),
        })
    }

    /// 失败原因有变化时打一条日志
    fn log_diagnostics(&mut self) {
        ml_sensor_gpu::collect_diagnostics_into(&self.gpu, &mut self.diag_items);
        ml_sensor_gpu::summarize_into(&self.diag_items, &mut self.diag_summary);
        if let Some(summary) = self.diag.update(&self.diag_summary) {
            log::log(&format!("gpu diag {summary}"));
        }
    }

    fn read(&mut self) -> Snapshot {
        let c = self.cpu.read();
        let g = self.gpu.read();
        let m = ml_sensor_gpu::read_memory();
        let mut s = Snapshot {
            cpu_name: c.name,
            gpu_name: g.name,
            cpu_temp: c.temp,
            cpu_load: c.load,
            cpu_clock: c.clock,
            cpu_power: c.power,
            gpu_temp: g.temp,
            gpu_hot: g.hot,
            gpu_load: g.load,
            gpu_clock: g.clock,
            gpu_mem_clock: g.mem_clock,
            gpu_fan_rpm: g.fan_rpm,
            gpu_fan_pct: g.fan_pct,
            gpu_power: g.power,
            ram_used_gb: m.used_gb,
            ram_total_gb: m.total_gb,
            ram_load: m.load,
            vram_used_mb: if self.cfg.show_vram { g.vram_used_mb } else { None },
            vram_total_mb: if self.cfg.show_vram { g.vram_total_mb } else { None },
            system_power: None,
            fans: if self.cfg.show_fans { c.fans } else { Vec::new() },
        };
        if s.cpu_power.is_some() || s.gpu_power.is_some() {
            s.system_power = Some(
                s.cpu_power.unwrap_or(0.0) + s.gpu_power.unwrap_or(0.0) + self.cfg.overhead_w as f32,
            );
        }
        s
    }
}

fn fmt_opt(v: Option<f32>) -> String {
    match v {
        Some(x) => format!("{x:.1}"),
        None => "null".to_string(),
    }
}

fn log_snapshot(s: &Snapshot) {
    let fans: Vec<String> = s.fans.iter().map(|f| format!("{f:.0}")).collect();
    log::log(&format!(
        "metric cpuTemp={} cpuLoad={} cpuClock={} cpuPower={} gpuTemp={} gpuHot={} gpuLoad={} gpuClock={} gpuMemClock={} gpuFanRpm={} gpuFanPct={} gpuPower={} ramUsed={} ramTotal={} ramLoad={} moboFans={} moboFanRpm={}",
        fmt_opt(s.cpu_temp),
        fmt_opt(s.cpu_load),
        fmt_opt(s.cpu_clock),
        fmt_opt(s.cpu_power),
        fmt_opt(s.gpu_temp),
        fmt_opt(s.gpu_hot),
        fmt_opt(s.gpu_load),
        fmt_opt(s.gpu_clock),
        fmt_opt(s.gpu_mem_clock),
        fmt_opt(s.gpu_fan_rpm),
        fmt_opt(s.gpu_fan_pct),
        fmt_opt(s.gpu_power),
        fmt_opt(s.ram_used_gb),
        fmt_opt(s.ram_total_gb),
        fmt_opt(s.ram_load),
        s.fans.len(),
        fans.join("/")
    ));
}

/// 看门狗：主循环心跳与写帧计数任一个超过时限没有变化就退出进程，由计划任务拉起
fn spawn_watchdog(heartbeat: Arc<AtomicU64>, frames: Arc<AtomicU64>) {
    std::thread::spawn(move || {
        let (mut last_hb, mut last_frames) = (u64::MAX, u64::MAX);
        let (mut hb_idle, mut frame_idle) = (0u64, 0u64);
        loop {
            std::thread::sleep(Duration::from_secs(1));
            let hb = heartbeat.load(Ordering::Relaxed);
            if hb == last_hb {
                hb_idle += 1;
            } else {
                last_hb = hb;
                hb_idle = 0;
            }
            let sent = frames.load(Ordering::Relaxed);
            if sent == last_frames {
                frame_idle += 1;
            } else {
                last_frames = sent;
                frame_idle = 0;
            }
            if hb_idle >= WATCHDOG_TIMEOUT_SECONDS || frame_idle >= WATCHDOG_TIMEOUT_SECONDS {
                log::log(&format!(
                    "watchdog: 主循环或推帧超过 {} 秒没有进展，退出进程等计划任务重新拉起",
                    WATCHDOG_TIMEOUT_SECONDS
                ));
                std::process::exit(1);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracker_reports_the_first_summary_then_only_changes() {
        let mut tracker = DiagTracker::new();
        let normal = "共 13 项，全部正常";
        assert_eq!(tracker.update(normal), Some(normal.to_string()));
        assert_eq!(tracker.update(normal), None);
        let failed = "共 13 项，失败 1 项：核心温度 ADL2_Overdrive5_Temperature_Get 调用失败（状态码 -1）";
        assert_eq!(tracker.update(failed), Some(failed.to_string()));
        assert_eq!(tracker.update(failed), None);
        assert_eq!(tracker.update(normal), Some(normal.to_string()));
    }

    #[test]
    fn 指标行节奏锚定在一小时() {
        assert_eq!(METRIC_LOG_INTERVAL_SECONDS, 3600);
    }

    #[test]
    fn 看门狗时限锚定在十五秒() {
        assert_eq!(WATCHDOG_TIMEOUT_SECONDS, 15);
    }
}

fn main() {
    let root = root_dir();
    log::init(&root);
    let args: Vec<String> = std::env::args().collect();
    let preview = args.iter().any(|a| a.eq_ignore_ascii_case("--preview"));

    log::log(&format!("MythLite starting, args={}", args.join(" ")));
    let cfg = Config::load(&root.join("config.json"));

    if !preview && !instance::acquire() {
        log::log("already running, exit");
        return;
    }

    service::ensure_pawnio_running();

    let mut collector = match Collector::new(&root, cfg.clone()) {
        Ok(c) => c,
        Err(e) => {
            log::log(&format!("FATAL: 采集初始化失败 {e}"));
            std::process::exit(1);
        }
    };

    if preview {
        // 预览模式不碰 USB、不占单实例锁：取一次底数，等一秒再采样，
        // 写出未旋转与逆时针旋转后的 BGRA 帧。
        let _ = collector.read();
        std::thread::sleep(Duration::from_millis(1100));
        let snap = collector.read();
        collector.log_diagnostics();
        log_snapshot(&snap);
        let mut renderer = ml_render::Renderer::new();
        let frame = renderer.render(&snap, &cfg);
        let rotated = ml_render::rotate_ccw(frame);
        if let Err(e) = std::fs::write(root.join("preview.bgra"), frame) {
            log::log(&format!("写预览帧失败 {e}"));
        }
        if let Err(e) = std::fs::write(root.join("preview_rotated.bgra"), &rotated) {
            log::log(&format!("写旋转帧失败 {e}"));
        }
        log::log("preview written");
        return;
    }

    // 处理器负载、频率、功耗是两次取样相减算出来的，启动后第一次取样没有前值。
    // 先在这里取一次底数再去开设备：开设备的初始化时间与 1100 毫秒的取样间隔重叠，
    // 主循环第一次取样时前值已经就绪，开机后第一帧就能出数。
    let warmup = Instant::now();
    let _ = collector.read();
    let mut transport = match transport_usb::UsbTransport::new() {
        Ok(t) => t,
        Err(e) => {
            log::log(&format!("FATAL: 自建 USB 通道初始化失败 {e}"));
            std::process::exit(1);
        }
    };
    let wait = Duration::from_millis(1100).saturating_sub(warmup.elapsed());
    if !wait.is_zero() {
        std::thread::sleep(wait);
    }

    let heartbeat = Arc::new(AtomicU64::new(0));
    spawn_watchdog(heartbeat.clone(), transport.watch_tick());
    let mut renderer = match ml_render::Renderer::new_shared() {
        Ok(r) => r,
        Err(e) => {
            log::log(&format!("FATAL: 渲染画布初始化失败 {e}"));
            std::process::exit(1);
        }
    };
    let mut tick: u64 = 0;
    let mut last_log = Instant::now();
    loop {
        heartbeat.fetch_add(1, Ordering::Relaxed);
        let snap = collector.read();
        collector.log_diagnostics();
        if tick == 0 || last_log.elapsed() >= Duration::from_secs(METRIC_LOG_INTERVAL_SECONDS) {
            log_snapshot(&snap);
            last_log = Instant::now();
        }
        let frame = renderer.render(&snap, &cfg);
        if let Err(e) = transport.publish(frame) {
            log::log(&format!("publish error: {e}"));
        }
        if let Err(e) = transport.pump() {
            log::log(&format!("transport error: {e}，退出进程等计划任务重新拉起"));
            std::process::exit(1);
        }
        tick += 1;
        std::thread::sleep(Duration::from_millis(cfg.refresh_ms.max(200) as u64));
    }
}
