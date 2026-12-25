//! 物理内存读数：用 GlobalMemoryStatusEx 取总量、可用量与占用率
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use windows_sys::Win32::Foundation::GetLastError;
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

use crate::diag::{GpuDiagStatus, GpuDiagnostic};
use crate::MemReadings;

/// 一 GB 按 1024 的三次方算
const BYTES_PER_GB: f64 = 1024.0 * 1024.0 * 1024.0;

/// 上一次读取物理内存是否失败
static LAST_FAILED: AtomicBool = AtomicBool::new(false);
/// 上一次读取物理内存的 GetLastError 值
static LAST_ERROR_CODE: AtomicU32 = AtomicU32::new(0);

/// 采集项名称，与面板上的项对应
const ITEM_USED: &str = "内存已用";
const ITEM_TOTAL: &str = "内存总量";
const ITEM_LOAD: &str = "内存占用率";

/// 读物理内存：已用 = 总量 − 可用，占用率取系统给的 dwMemoryLoad
pub fn read_memory() -> MemReadings {
    let mut status = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..unsafe { std::mem::zeroed() }
    };
    if unsafe { GlobalMemoryStatusEx(&mut status) } == 0 {
        // 记下失败原因，诊断里能看出是接口调用失败，不是硬件不报这个值
        LAST_FAILED.store(true, Ordering::Relaxed);
        LAST_ERROR_CODE.store(unsafe { GetLastError() }, Ordering::Relaxed);
        return MemReadings::default();
    }
    LAST_FAILED.store(false, Ordering::Relaxed);

    let total_gb = status.ullTotalPhys as f64 / BYTES_PER_GB;
    let avail_gb = status.ullAvailPhys as f64 / BYTES_PER_GB;
    let used_gb = (total_gb - avail_gb).max(0.0);

    MemReadings {
        used_gb: Some(used_gb as f32),
        total_gb: Some(total_gb as f32),
        load: Some(status.dwMemoryLoad as f32),
    }
}

/// 上一次读取物理内存的失败原因，没有失败时返回 None
pub fn last_error() -> Option<String> {
    if !LAST_FAILED.load(Ordering::Relaxed) {
        return None;
    }
    let code = LAST_ERROR_CODE.load(Ordering::Relaxed);
    Some(format!("GlobalMemoryStatusEx 调用失败，状态码 {code}"))
}

/// 物理内存三项的诊断信息，追加进已有列表
pub fn diagnostics_into(out: &mut Vec<GpuDiagnostic>) {
    let items = [ITEM_USED, ITEM_TOTAL, ITEM_LOAD];
    match last_error() {
        None => out.extend(items.iter().copied().map(GpuDiagnostic::ok)),
        Some(reason) => {
            let code = LAST_ERROR_CODE.load(Ordering::Relaxed) as i32;
            out.extend(items.iter().copied().map(|item| GpuDiagnostic {
                item,
                status: GpuDiagStatus::Failed(code),
                reason: reason.clone(),
            }));
        }
    }
}

/// 物理内存三项的诊断信息
pub fn diagnostics() -> Vec<GpuDiagnostic> {
    let mut out = Vec::new();
    diagnostics_into(&mut out);
    out
}
