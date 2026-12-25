//! 显存占用：PDH 性能计数器 "GPU Adapter Memory" 的 Dedicated Usage
//!
//! 与 MythLite.cs 末尾的 GpuMemory 类一致：遍历 "GPU Adapter Memory" 分类下的全部实例，
//! 把 Dedicated Usage 大于零的实例相加，单位是字节。
use std::ptr;

use windows_sys::Win32::System::Performance::{
    PdhAddCounterW, PdhCloseQuery, PdhCollectQueryData, PdhExpandWildCardPathW,
    PdhGetFormattedCounterValue, PdhOpenQueryW, PdhRemoveCounter, PDH_FMT_COUNTERVALUE,
    PDH_FMT_LARGE, PDH_MORE_DATA,
};

/// 性能计数器通配路径，展开后是每个实例的完整路径
const COUNTER_WILDCARD: &str = r"\GPU Adapter Memory(*)\Dedicated Usage";

/// 一个已加入查询的性能计数器
struct Counter {
    handle: isize,
}

/// 性能计数器打开或采集失败的原因
#[derive(Debug, Clone)]
pub struct CounterError {
    /// PDH 状态码，没有状态码时为 None
    pub code: Option<i32>,
    /// 原因说明
    pub reason: String,
}

impl CounterError {
    /// 带状态码的原因
    pub fn with_code(code: i32, reason: impl Into<String>) -> CounterError {
        CounterError {
            code: Some(code),
            reason: reason.into(),
        }
    }

    /// 不带状态码的原因
    pub fn plain(reason: impl Into<String>) -> CounterError {
        CounterError {
            code: None,
            reason: reason.into(),
        }
    }
}

/// 性能计数器查询句柄
pub struct VramCounter {
    query: isize,
    counters: Vec<Counter>,
}

impl VramCounter {
    /// 打开查询并加入全部实例的计数器
    pub fn new() -> Result<VramCounter, CounterError> {
        let mut query: isize = 0;
        let status = unsafe { PdhOpenQueryW(ptr::null(), 0, &mut query) };
        if status != 0 {
            return Err(CounterError::with_code(
                status as i32,
                format!("PdhOpenQueryW 失败，状态码 {status}"),
            ));
        }

        let paths = match expand_wildcard() {
            Some(p) => p,
            None => {
                unsafe { PdhCloseQuery(query) };
                return Err(CounterError::plain("展开 GPU Adapter Memory 计数器路径失败"));
            }
        };

        let mut counters = Vec::new();
        for path in paths {
            let mut handle: isize = 0;
            let status = unsafe { PdhAddCounterW(query, path.as_ptr(), 0, &mut handle) };
            if status == 0 {
                counters.push(Counter { handle });
            }
        }
        if counters.is_empty() {
            unsafe { PdhCloseQuery(query) };
            return Err(CounterError::plain("GPU Adapter Memory 分类下没有可用实例"));
        }

        Ok(VramCounter { query, counters })
    }

    /// 采集一次并返回显存占用字节数
    ///
    /// 性能计数器要两次采集才有值：第一次建立基线，第二次才是当前值，
    /// 所以这里采集两轮再读。
    ///
    /// 返回 Err 表示采集过程失败，Err 里带 PDH 状态码；
    /// 返回 Ok(None) 表示计数器都在，但这一轮没有大于零的值。
    pub fn dedicated_usage_bytes(&mut self) -> Result<Option<u64>, CounterError> {
        for _ in 0..2 {
            let status = unsafe { PdhCollectQueryData(self.query) };
            if status != 0 {
                return Err(CounterError::with_code(
                    status as i32,
                    format!("PdhCollectQueryData 失败，状态码 {status}"),
                ));
            }
        }
        let mut total: u64 = 0;
        let mut got = false;
        let mut first_error: Option<CounterError> = None;
        for counter in self.counters.iter() {
            let mut value = PDH_FMT_COUNTERVALUE {
                CStatus: 0,
                Anonymous: unsafe { std::mem::zeroed() },
            };
            let mut counter_type: u32 = 0;
            let status = unsafe {
                PdhGetFormattedCounterValue(counter.handle, PDH_FMT_LARGE, &mut counter_type, &mut value)
            };
            if status != 0 {
                if first_error.is_none() {
                    first_error = Some(CounterError::with_code(
                        status as i32,
                        format!("PdhGetFormattedCounterValue 失败，状态码 {status}"),
                    ));
                }
                continue;
            }
            let raw = unsafe { value.Anonymous.largeValue };
            if raw > 0 {
                total += raw as u64;
                got = true;
            }
        }
        if got {
            Ok(Some(total))
        } else if let Some(error) = first_error {
            Err(error)
        } else {
            Ok(None)
        }
    }
}

impl Drop for VramCounter {
    fn drop(&mut self) {
        unsafe {
            for counter in self.counters.iter() {
                PdhRemoveCounter(counter.handle);
            }
            PdhCloseQuery(self.query);
        }
    }
}

/// 展开性能计数器的通配路径，返回每个实例的完整路径
fn expand_wildcard() -> Option<Vec<Vec<u16>>> {
    let wildcard: Vec<u16> = COUNTER_WILDCARD.encode_utf16().chain(std::iter::once(0)).collect();

    let mut needed: u32 = 0;
    let status =
        unsafe { PdhExpandWildCardPathW(ptr::null(), wildcard.as_ptr(), ptr::null_mut(), &mut needed, 0) };
    if status != PDH_MORE_DATA || needed == 0 {
        return None;
    }

    let mut buffer = vec![0u16; needed as usize];
    let mut length = needed;
    let status = unsafe {
        PdhExpandWildCardPathW(
            ptr::null(),
            wildcard.as_ptr(),
            buffer.as_mut_ptr(),
            &mut length,
            0,
        )
    };
    if status != 0 {
        return None;
    }

    // 返回的是以 NUL 分隔的多字符串
    let mut paths = Vec::new();
    let mut start = 0usize;
    for i in 0..length as usize {
        if buffer[i] == 0 {
            if i == start {
                break;
            }
            paths.push(buffer[start..=i].to_vec());
            start = i + 1;
        }
    }
    if paths.is_empty() {
        None
    } else {
        Some(paths)
    }
}
