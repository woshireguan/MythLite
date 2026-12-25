//! 显卡、显存与内存读数：ADL 动态加载，性能计数器取显存占用
//!
//! 显卡读数走 AMD Display Library（atiadlxx.dll），运行期动态加载，
//! 没有这个 dll 的机器上 `GpuSensors::new` 返回错误而不是崩溃。
mod adl;
mod diag;
mod gpu;
mod memory;
mod vram;
mod vram_kmt;

pub use diag::{summarize, summarize_into, GpuDiagStatus, GpuDiagnostic};
pub use gpu::GpuSensors;
pub use memory::{diagnostics as memory_diagnostics, read_memory};

#[derive(Debug, Clone, Default)]
pub struct GpuReadings {
    pub name: String,
    pub temp: Option<f32>,
    pub hot: Option<f32>,
    pub load: Option<f32>,
    pub clock: Option<f32>,
    pub mem_clock: Option<f32>,
    pub fan_rpm: Option<f32>,
    pub fan_pct: Option<f32>,
    pub power: Option<f32>,
    pub vram_used_mb: Option<f32>,
    pub vram_total_mb: Option<f32>,
}

#[derive(Debug, Clone, Default)]
pub struct MemReadings {
    pub used_gb: Option<f32>,
    pub total_gb: Option<f32>,
    pub load: Option<f32>,
}

/// 汇总一轮采集的诊断信息：显卡各项、显存与物理内存
///
/// 口径与 `ml-sensor-cpu` 的 `last_errors()` 对齐：取不到值的项都带上原因，
/// 能区分「硬件与驱动不提供这一项」与「接口调用失败」。
pub fn collect_diagnostics(gpu: &GpuSensors) -> Vec<GpuDiagnostic> {
    let mut all = Vec::new();
    collect_diagnostics_into(gpu, &mut all);
    all
}

/// 把一轮诊断信息写进已有列表，列表容量可以跨轮复用
pub fn collect_diagnostics_into(gpu: &GpuSensors, out: &mut Vec<GpuDiagnostic>) {
    out.clear();
    out.extend_from_slice(gpu.diagnostics());
    memory::diagnostics_into(out);
}
