//! CPU 占用：读系统每个逻辑处理器的空闲时间与总时间，做差得到瞬时占用率。

use windows_sys::Wdk::System::SystemInformation::{
    NtQuerySystemInformation, SystemProcessorPerformanceInformation,
};
use windows_sys::Win32::System::WindowsProgramming::SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION;

/// STATUS_INFO_LENGTH_MISMATCH，缓冲区不够时驱动会返回这个状态。
const STATUS_INFO_LENGTH_MISMATCH: i32 = -1073743804;

/// 单个处理器的空闲时间与总时间，单位 100 纳秒。
#[derive(Default)]
pub struct ProcessorTimes {
    pub idle: Vec<i64>,
    pub total: Vec<i64>,
}

/// 查询每个逻辑处理器的空闲时间与总时间，查询缓冲与目标向量都可以跨轮复用。
pub fn query_processor_times_into(
    buffer: &mut Vec<u8>,
    out: &mut ProcessorTimes,
) -> Result<(), String> {
    let stride = stride_of();
    let mut capacity: u32 = (buffer.len() / stride).max(64) as u32;
    loop {
        buffer.resize(capacity as usize * stride, 0);
        let mut returned: u32 = 0;
        let status = unsafe {
            NtQuerySystemInformation(
                SystemProcessorPerformanceInformation,
                buffer.as_mut_ptr() as *mut std::ffi::c_void,
                buffer.len() as u32,
                &mut returned,
            )
        };
        if status == 0 {
            let count = (returned as usize) / stride;
            out.idle.clear();
            out.total.clear();
            out.idle.resize(count, 0);
            out.total.resize(count, 0);
            for index in 0..count {
                let entry = unsafe {
                    &*(buffer.as_ptr() as *const SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION).add(index)
                };
                out.idle[index] = entry.IdleTime;
                out.total[index] = entry.KernelTime + entry.UserTime;
            }
            return Ok(());
        }
        if status == STATUS_INFO_LENGTH_MISMATCH && returned > 0 {
            capacity = (returned as usize / stride + 8) as u32;
            continue;
        }
        return Err(format!("NtQuerySystemInformation 返回 0x{:08X}", status as u32));
    }
}

fn stride_of() -> usize {
    std::mem::size_of::<SYSTEM_PROCESSOR_PERFORMANCE_INFORMATION>()
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_from_processor_times() {
        // 采样间隔 100 毫秒，空闲时间占一半，占用率 50%。
        let previous = ProcessorTimes {
            idle: vec![0],
            total: vec![0],
        };
        let current = ProcessorTimes {
            idle: vec![500_000],
            total: vec![1_000_000],
        };
        let load = compute_load(&previous, &current).unwrap();
        assert!((load - 50.0).abs() < 0.01);
    }

    #[test]
    fn load_ignores_short_samples() {
        let previous = ProcessorTimes {
            idle: vec![0],
            total: vec![0],
        };
        let current = ProcessorTimes {
            idle: vec![1],
            total: vec![1],
        };
        assert!(compute_load(&previous, &current).is_none());
    }
}
/// 用前后两次采样算出平均占用率（百分比）。采样间隔过短时返回 `None`。
pub fn compute_load(
    previous: &ProcessorTimes,
    current: &ProcessorTimes,
) -> Option<f32> {
    let count = previous.idle.len().min(current.idle.len());
    if count == 0 {
        return None;
    }
    let mut idle_sum = 0.0f64;
    let mut used = 0usize;
    for index in 0..count {
        let total_delta = current.total[index] - previous.total[index];
        let idle_delta = current.idle[index] - previous.idle[index];
        if total_delta < 100_000 {
            // 采样间隔不足 10 毫秒，数据不可信。
            return None;
        }
        let mut fraction = idle_delta as f64 / total_delta as f64;
        if fraction < 0.0 {
            fraction = 0.0;
        }
        if fraction > 1.0 {
            fraction = 1.0;
        }
        idle_sum += fraction;
        used += 1;
    }
    if used == 0 {
        return None;
    }
    let load = (1.0 - idle_sum / used as f64) * 100.0;
    Some(load.clamp(0.0, 100.0) as f32)
}