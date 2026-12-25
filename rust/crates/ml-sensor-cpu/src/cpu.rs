//! CPU 身份、温度、封装功耗与有效频率。

use std::time::Instant;

use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadAffinityMask};

use crate::pawn::AmdFamily17;

/// MSRC001_0299，能量计数单位。
pub const MSR_PWR_UNIT: u32 = 0xC001_0299;
/// MSRC001_029B，封装总能量计数。
pub const MSR_PKG_ENERGY_STAT: u32 = 0xC001_029B;
/// MSRC000_00E7，P0 状态计数器（MPERF）。
pub const MSR_MPERF_RO: u32 = 0xC000_00E7;
/// MSRC000_00E8，C0 状态计数器（APERF）。
pub const MSR_APERF_RO: u32 = 0xC000_00E8;
/// THM_TCON_CUR_TMP，CPU 当前温度。
pub const SMN_THM_TCON_CUR_TMP: u32 = 0x0005_9800;
/// 温度偏置标志位，置位表示要再减去 49 度。
pub const TEMP_OFFSET_FLAG: u32 = 0x0008_0000;

/// 计数器单次跳变的合理上限，超过说明计数器溢出，本次采样作废。
const COUNTER_LIMIT: u64 = 20_000_000_000;

/// 调用 CPUID。
pub fn cpuid(leaf: u32, sub_leaf: u32) -> [u32; 4] {
    let result = std::arch::x86_64::__cpuid_count(leaf, sub_leaf);
    [result.eax, result.ebx, result.ecx, result.edx]
}

/// CPU 品牌字符串。
pub fn processor_brand() -> Option<String> {
    let max_leaf = cpuid(0x8000_0000, 0)[0];
    if max_leaf < 0x8000_0004 {
        return None;
    }
    let mut bytes = [0u8; 48];
    for index in 0..3u32 {
        let registers = cpuid(0x8000_0002 + index, 0);
        for part in 0..4usize {
            let start = index as usize * 16 + part * 4;
            bytes[start..start + 4].copy_from_slice(&registers[part].to_le_bytes());
        }
    }
    let text = String::from_utf8_lossy(&bytes);
    let trimmed = text.trim_matches(|c: char| c.is_control() || c.is_whitespace());
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// CPUID 报告的 family 与 model。
pub fn family_model() -> (u8, u8) {
    let eax = cpuid(0x8000_0001, 0)[0];
    let base_family = ((eax >> 8) & 0xF) as u8;
    let base_model = ((eax >> 4) & 0xF) as u8;
    let family = if base_family == 0xF {
        base_family.wrapping_add(((eax >> 20) & 0xFF) as u8)
    } else {
        base_family
    };
    let model = if base_family == 0x6 || base_family == 0xF {
        base_model.wrapping_add((((eax >> 16) & 0xF) as u8) << 4)
    } else {
        base_model
    };
    (family, model)
}

/// 读 CPU 温度（Tctl）。Zen 2 之后 Tctl 与 Tdie 相同。
pub fn read_temperature(amd: &AmdFamily17) -> Result<f32, String> {
    let raw = amd.read_smn(SMN_THM_TCON_CUR_TMP)?;
    temperature_from_smn(raw).ok_or_else(|| format!("CPU 温度读数越界: 原始值 0x{:X}", raw))
}

/// 把 THM_TCON_CUR_TMP 的原始值换算成摄氏度。读数越界返回 `None`。
pub fn temperature_from_smn(raw: u32) -> Option<f32> {
    let offset_flag = raw & TEMP_OFFSET_FLAG != 0;
    let milli_degree = (raw >> 21) * 125;
    let mut degree = milli_degree as f32 * 0.001;
    if offset_flag {
        degree -= 49.0;
    }
    if !(degree > 0.0 && degree < 125.0) {
        return None;
    }
    Some(degree)
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smn_temperature_conversion() {
        // 45 摄氏度：原始值高位是 45 / 0.125 = 360。
        let raw = 360u32 << 21;
        assert!((temperature_from_smn(raw).unwrap() - 45.0).abs() < 0.01);
        // 偏置标志置位时再减去 49 度：800 * 0.125 - 49 = 51。
        let raw = 800u32 << 21 | TEMP_OFFSET_FLAG;
        assert!((temperature_from_smn(raw).unwrap() - 51.0).abs() < 0.01);
        // 读数越界返回 None。
        assert!(temperature_from_smn(0).is_none());
    }
}
/// 封装功耗采样。首次调用没有差分基准，返回 `None`。
pub struct PowerTracker {
    energy_base_unit: Option<f64>,
    previous: Option<(u32, Instant)>,
}

impl PowerTracker {
    pub fn new() -> PowerTracker {
        PowerTracker {
            energy_base_unit: None,
            previous: None,
        }
    }

    /// 读封装功耗，单位瓦。能量单位寄存器恒定，首次读到后缓存，之后每轮只读能量计数。
    pub fn read(&mut self, amd: &AmdFamily17) -> Result<Option<f32>, String> {
        let energy_base_unit = match self.energy_base_unit {
            Some(base) => base,
            None => {
                let unit = amd.read_msr(MSR_PWR_UNIT)?;
                let eax = (unit & 0xFFFF_FFFF) as u32;
                // ESU [12:8]，每次跳变的能量单位是 0.5^ESU 微焦耳。
                let esu = ((eax >> 8) & 0x1F) as i32;
                let base = 0.5f64.powi(esu);
                self.energy_base_unit = Some(base);
                base
            }
        };

        let sampled_at = Instant::now();
        let stat = amd.read_msr(MSR_PKG_ENERGY_STAT)?;
        let total_energy = (stat & 0xFFFF_FFFF) as u32;

        let previous = self.previous.replace((total_energy, sampled_at));
        let previous = match previous {
            Some(previous) => previous,
            None => return Ok(None),
        };

        let delta = total_energy.wrapping_sub(previous.0) as f64;
        let seconds = sampled_at.duration_since(previous.1).as_secs_f64();
        if seconds <= 0.0 {
            return Ok(None);
        }
        let watt = energy_base_unit * delta / seconds;
        if !watt.is_finite() || watt < 0.0 {
            return Ok(None);
        }
        Ok(Some(watt as f32))
    }
}

/// 有效频率采样。每个逻辑处理器各自保留一组计数器。
pub struct ClockTracker {
    previous: Vec<Option<(u64, u64, Instant)>>,
}

impl ClockTracker {
    pub fn new(processor_count: usize) -> ClockTracker {
        ClockTracker {
            previous: vec![None; processor_count],
        }
    }

    /// 读各逻辑处理器的有效频率并求平均，单位 MHz。
    pub fn read(&mut self, amd: &AmdFamily17) -> Result<Option<f32>, String> {
        let mut clock_sum = 0.0f64;
        let mut clock_count = 0usize;
        // 链式绑核：切到下一个核只写一次亲和性掩码，循环结束恢复原掩码。
        let mut restore: Option<usize> = None;
        let mut read_error: Option<String> = None;
        for processor in 0..self.previous.len() {
            if processor >= usize::BITS as usize {
                continue;
            }
            let previous_mask =
                unsafe { SetThreadAffinityMask(GetCurrentThread(), 1usize << processor) };
            if previous_mask == 0 {
                continue;
            }
            if restore.is_none() {
                restore = Some(previous_mask);
            }
            let sampled_at = Instant::now();
            let mperf = amd.read_msr(MSR_MPERF_RO);
            let aperf = amd.read_msr(MSR_APERF_RO);
            let mperf = match mperf {
                Ok(value) => value,
                Err(message) => {
                    read_error = Some(message);
                    break;
                }
            };
            let aperf = match aperf {
                Ok(value) => value,
                Err(message) => {
                    read_error = Some(message);
                    break;
                }
            };
            let previous = self.previous[processor].replace((mperf, aperf, sampled_at));
            let previous = match previous {
                Some(previous) => previous,
                None => continue,
            };
            let seconds = sampled_at.duration_since(previous.2).as_secs_f64();
            if seconds <= 0.0 {
                continue;
            }
            let aperf_delta = aperf.wrapping_sub(previous.1);
            let mperf_delta = mperf.wrapping_sub(previous.0);
            if aperf_delta > COUNTER_LIMIT || mperf_delta > COUNTER_LIMIT {
                continue;
            }
            if aperf_delta == 0 || mperf_delta == 0 {
                continue;
            }
            // APERF 按实际频率累加，除以时间得到 MHz。
            let megahertz = aperf_delta as f64 / (seconds * 1_000_000.0);
            if !megahertz.is_finite() || megahertz <= 0.0 {
                continue;
            }
            clock_sum += (megahertz as f32) as f64;
            clock_count += 1;
        }
        if let Some(mask) = restore {
            unsafe {
                SetThreadAffinityMask(GetCurrentThread(), mask);
            }
        }
        if let Some(message) = read_error {
            return Err(message);
        }
        if clock_count == 0 {
            return Ok(None);
        }
        let average = clock_sum / clock_count as f64;
        Ok(Some(average as f32))
    }
}