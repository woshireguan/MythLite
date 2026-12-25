//! 自建 USB 通道：独立写帧线程连续重发最新帧
//!
//! 设备要的是连续视频流：只在拿到新帧时才写一次，面板会退回待机画面。
//! 主循环只把最新一帧放进共享状态，写帧线程按固定节奏连续重发，
//! 主循环因此不会被批量写阻塞，看门狗也看得到卡住。
//! 两块编码帧缓冲放在页文件映射段里，主循环与写帧线程轮换它们，
//! 稳态下不占私有内存，也不再申请新缓冲，也不会持续写盘。
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use memmap2::{MmapMut, MmapOptions};
use ml_core::log;
use ml_usb::frame::{encode_into, FRAME_BYTES};
use ml_usb::{Options, Rotation, UsbDisplay};

/// 一帧写超过这个时间还没写完就判卡住。
const WRITE_TIMEOUT_SECONDS: u64 = 30;
/// 多久打一条推帧统计。周期日志是磁盘写入的主要来源，按一小时一条控制写入量。
const STATS_INTERVAL_SECONDS: u64 = 3600;

/// 写帧线程与主循环之间的共享状态。
struct WriterState {
    /// 已经编码好、还没被写帧线程取走的最新的帧：主循环只放最新一帧，写帧线程卡住时不会堆积。
    latest: Option<MmapMut>,
    /// 写帧线程换回来的空闲编码帧缓冲，给主循环下一轮编码用。
    spare: Vec<MmapMut>,
    /// 写帧线程正在写的那一帧从什么时候开始。
    writing_since: Option<Instant>,
    /// 写帧失败的原因。
    failed: Option<String>,
    /// 写帧线程要退出了。
    shutdown: bool,
    /// 已经成功写出的帧数。
    frames_sent: u64,
}

type WriterShared = (Mutex<WriterState>, Condvar);

pub struct UsbTransport {
    shared: Arc<WriterShared>,
    /// 上一次打统计的时间与帧数。
    last_stats: Instant,
    last_frames: u64,
    /// 每成功写出一帧加一，看门狗看它有没有进展。
    tick: Arc<AtomicU64>,
    /// 主循环编码帧时用的旋转方式，与写帧线程发送的那一份保持一致。
    rotation: Rotation,
}

/// 建一块 FRAME_BYTES 长度的页文件映射段作为编码帧缓冲
fn map_frame() -> Result<MmapMut, String> {
    MmapOptions::new()
        .len(FRAME_BYTES)
        .map_anon()
        .map_err(|e| format!("建立编码帧页文件映射段失败: {e}"))
}

impl UsbTransport {
    pub fn new() -> Result<UsbTransport, String> {
        let rotation = Rotation::CounterClockwise90;
        let options = Options {
            rotation,
            ..Options::default()
        };
        let display = UsbDisplay::open_with(&options)?;
        let first = map_frame()?;
        let second = map_frame()?;
        let tick = Arc::new(AtomicU64::new(0));
        let shared: Arc<WriterShared> = Arc::new((
            Mutex::new(WriterState {
                latest: None,
                spare: vec![first, second],
                writing_since: None,
                failed: None,
                shutdown: false,
                frames_sent: 0,
            }),
            Condvar::new(),
        ));
        let worker = shared.clone();
        let worker_tick = tick.clone();
        std::thread::spawn(move || {
            let (lock, wake) = &*worker;
            let mut display = display;
            // 当前正在推的那一帧：没有新帧时重发它，设备才不会退回待机画面。
            let mut current: Option<MmapMut> = None;
            loop {
                {
                    let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
                    loop {
                        if state.shutdown {
                            return;
                        }
                        if let Some(frame) = state.latest.take() {
                            if let Some(old) = current.replace(frame) {
                                state.spare.push(old);
                            }
                            break;
                        }
                        if current.is_some() {
                            break;
                        }
                        state = wake.wait(state).unwrap_or_else(|e| e.into_inner());
                    }
                    state.writing_since = Some(Instant::now());
                }
                let result = {
                    let frame = current.as_mut().expect("写帧线程等待后一定持有当前帧");
                    display.send_encoded_frame_paced(frame)
                };
                let first = {
                    let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
                    state.writing_since = None;
                    match &result {
                        Ok(()) => {
                            let first = state.frames_sent == 0;
                            state.frames_sent += 1;
                            worker_tick.fetch_add(1, Ordering::Relaxed);
                            first
                        }
                        Err(message) => {
                            state.failed = Some(message.clone());
                            false
                        }
                    }
                };
                if first {
                    log::log("usb 推帧 1 帧，首帧已写出");
                }
                if let Err(message) = result {
                    log::log(&format!("usb 写帧失败 {message}"));
                    return;
                }
            }
        });
        Ok(UsbTransport {
            shared,
            last_stats: Instant::now(),
            last_frames: 0,
            tick,
            rotation,
        })
    }

    /// 写出成功计数的句柄，给看门狗检查推帧有没有进展。
    pub fn watch_tick(&self) -> Arc<AtomicU64> {
        self.tick.clone()
    }

    /// 把一帧 BGRA 画面编码进页文件映射缓冲并交给写帧线程
    pub fn publish(&mut self, bgra: &[u8]) -> Result<(), String> {
        let (lock, wake) = &*self.shared;
        let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
        // 优先用写帧线程换回来的空闲缓冲；它还没取走上一帧时直接覆盖排队中的那一帧，
        // 保证主循环只放最新一帧，也不额外申请私有内存。
        let (mut buf, from_latest) = match state.spare.pop() {
            Some(buf) => (buf, false),
            None => match state.latest.take() {
                Some(buf) => (buf, true),
                None => return Err("没有空闲编码帧缓冲".to_string()),
            },
        };
        if let Err(message) = encode_into(bgra, self.rotation, &mut buf[..]) {
            if from_latest {
                state.latest = Some(buf);
            } else {
                state.spare.push(buf);
            }
            return Err(message);
        }
        state.latest = Some(buf);
        wake.notify_one();
        Ok(())
    }

    pub fn pump(&mut self) -> Result<(), String> {
        let (lock, _) = &*self.shared;
        let (failed, stuck, frames) = {
            let state = lock.lock().unwrap_or_else(|e| e.into_inner());
            (
                state.failed.clone(),
                write_stuck(&state),
                state.frames_sent,
            )
        };
        if let Some(message) = failed {
            return Err(format!("自建 USB 通道写帧失败：{message}"));
        }
        if stuck {
            return Err(format!(
                "自建 USB 通道一帧写了超过 {} 秒还没写完",
                WRITE_TIMEOUT_SECONDS
            ));
        }
        let elapsed = self.last_stats.elapsed();
        if elapsed >= Duration::from_secs(STATS_INTERVAL_SECONDS) {
            let rate = (frames - self.last_frames) as f64 / elapsed.as_secs_f64();
            log::log(&format!(
                "usb 推帧 {} 帧，{:.1} 帧每秒",
                frames, rate
            ));
            self.last_stats = Instant::now();
            self.last_frames = frames;
        }
        Ok(())
    }
}

/// 写帧是不是卡住了：写失败，或者一帧写了超过三十秒还没写完。
fn write_stuck(state: &WriterState) -> bool {
    state.failed.is_some()
        || state
            .writing_since
            .map(|started| started.elapsed() > Duration::from_secs(WRITE_TIMEOUT_SECONDS))
            .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 写帧线程空闲时不判卡住() {
        let state = WriterState {
            latest: None,
            spare: Vec::new(),
            writing_since: None,
            failed: None,
            shutdown: false,
            frames_sent: 0,
        };
        assert!(!write_stuck(&state));
    }

    #[test]
    fn 写帧失败时判卡住() {
        let state = WriterState {
            latest: None,
            spare: Vec::new(),
            writing_since: None,
            failed: Some("批量写失败".to_string()),
            shutdown: false,
            frames_sent: 0,
        };
        assert!(write_stuck(&state));
    }

    #[test]
    fn 一帧写超过三十秒才判卡住() {
        let fresh = WriterState {
            latest: None,
            spare: Vec::new(),
            writing_since: Some(Instant::now()),
            failed: None,
            shutdown: false,
            frames_sent: 0,
        };
        assert!(!write_stuck(&fresh));
        let stale = WriterState {
            latest: None,
            spare: Vec::new(),
            writing_since: Some(Instant::now() - Duration::from_secs(WRITE_TIMEOUT_SECONDS + 1)),
            failed: None,
            shutdown: false,
            frames_sent: 0,
        };
        assert!(write_stuck(&stale));
    }

    #[test]
    fn 推帧统计节奏锚定在一小时() {
        assert_eq!(STATS_INTERVAL_SECONDS, 3600);
    }

    #[test]
    fn 编码帧页文件映射段长度固定() {
        let map = map_frame().expect("应该能建立编码帧映射段");
        assert_eq!(map.len(), FRAME_BYTES);
    }
}
