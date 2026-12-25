//! CPU 与主板风扇读数：通过 PawnIO 读 MSR、SMN 与 Super-I/O。
//!
//! 数据来源与 LibreHardwareMonitor 一致：
//! - 温度来自 AMDFamily17 模块读 SMN 的 THM_TCON_CUR_TMP；
//! - 封装功耗来自 MSRC001_0299 的能量单位与 MSRC001_029B 的能量计数做差；
//! - 有效频率来自 MSRC000_00E7 与 MSRC000_00E8 的计数器按实际频率累加；
//! - CPU 占用来自每个逻辑处理器的空闲时间；
//! - 主板风扇来自 LpcIO 模块访问 NCT6798D 或 NCT6797D 的风扇计数寄存器。

mod cpu;
mod load;
mod mutex;
mod nuvoton;
mod pawn;

use std::path::Path;

use windows_sys::Win32::System::Threading::GetActiveProcessorCount;

use crate::cpu::{ClockTracker, PowerTracker};
use crate::load::ProcessorTimes;
use crate::mutex::{NamedMutex, ISA_BUS_MUTEX, PCI_BUS_MUTEX};
use crate::nuvoton::NuvotonFanReader;
use crate::pawn::{AmdFamily17, LpcIo, RyzenSmu};

pub use crate::nuvoton::LockState;

/// 等待总线互斥量的超时，单位毫秒。
const BUS_TIMEOUT_MS: u32 = 100;
/// 风扇转速下限，低于这个值视为没有接风扇。
const FAN_MIN_RPM: f32 = 50.0;

/// 一次读取得到的 CPU 与主板风扇数据。读不到的项是 `None`，调用方按缺失显示。
#[derive(Debug, Clone, Default)]
pub struct CpuReadings {
    pub name: String,
    pub temp: Option<f32>,
    pub load: Option<f32>,
    pub clock: Option<f32>,
    pub power: Option<f32>,
    /// 主板风扇转速，只保留大于 50 的，从高到低排序
    pub fans: Vec<f32>,
}

/// CPU 与主板传感器。
pub struct CpuSensors {
    amd: AmdFamily17,
    /// SMU 模块句柄。模块必须保持打开，句柄关闭驱动会卸载模块。
    smu: RyzenSmu,
    fans: NuvotonFanReader,
    name: String,
    family_model: (u8, u8),
    processor_count: usize,
    clock: ClockTracker,
    power: PowerTracker,
    load_previous: ProcessorTimes,
    load_current: ProcessorTimes,
    load_have_previous: bool,
    load_buffer: Vec<u8>,
    isa_bus: Option<NamedMutex>,
    pci_bus: Option<NamedMutex>,
    /// 上一次采样时硬件监控 I/O 锁定位的复核结果。
    fan_lock_state: Option<LockState>,
    errors: Vec<String>,
    last_errors: Vec<String>,
}

impl CpuSensors {
    /// 打开 PawnIO 设备并装载模块，同时探测 Super-I/O 芯片。
    pub fn new(module_dir: &Path) -> Result<CpuSensors, String> {
        let amd = AmdFamily17::load(module_dir)?;
        let smu = RyzenSmu::load(module_dir)?;
        let lpc = LpcIo::load(module_dir)?;
        let fans = NuvotonFanReader::detect(lpc)?;
        let name = cpu::processor_brand().unwrap_or_else(|| "未知 CPU".to_string());
        let processor_count = active_processor_count();
        Ok(CpuSensors {
            amd,
            smu,
            fans,
            name,
            family_model: cpu::family_model(),
            processor_count,
            clock: ClockTracker::new(processor_count),
            power: PowerTracker::new(),
            load_previous: ProcessorTimes::default(),
            load_current: ProcessorTimes::default(),
            load_have_previous: false,
            load_buffer: Vec::new(),
            isa_bus: NamedMutex::open(ISA_BUS_MUTEX),
            pci_bus: NamedMutex::open(PCI_BUS_MUTEX),
            fan_lock_state: None,
            errors: Vec::new(),
            last_errors: Vec::new(),
        })
    }

    /// CPU 名称。
    pub fn name(&self) -> &str {
        &self.name
    }

    /// CPU 的 family 与 model，来自 CPUID。
    pub fn family_model(&self) -> (u8, u8) {
        self.family_model
    }

    /// SMU 版本号。用来确认 SMU 通信正常。
    pub fn smu_version(&self) -> Option<u32> {
        self.smu.smu_version().ok()
    }

    /// 逻辑处理器数量。
    pub fn processor_count(&self) -> usize {
        self.processor_count
    }

    /// 是否拿到了 ISA / PCI 总线互斥量。拿不到时直接访问硬件。
    pub fn uses_bus_mutex(&self) -> bool {
        self.isa_bus.is_some() && self.pci_bus.is_some()
    }

    /// 上一次读取过程中出现的错误。读不到的项会在这里给出原因。
    pub fn last_errors(&self) -> &[String] {
        &self.errors
    }

    /// 上一次采样时硬件监控 I/O 锁定位的复核结果。还没采样过时是 `None`。
    pub fn fan_lock_state(&self) -> Option<LockState> {
        self.fan_lock_state
    }

    /// 读一次全部数据。
    pub fn read(&mut self) -> CpuReadings {
        let mut errors: Vec<String> = Vec::new();
        let temp = self.read_temperature(&mut errors);
        let load = self.read_load(&mut errors);
        let clock = self.read_clock(&mut errors);
        let power = self.read_power(&mut errors);
        let fans = self.read_fans(&mut errors);
        // 错误只在出现、变化或恢复时记一条，防止持续失败时每轮刷日志。
        if errors != self.last_errors {
            if errors.is_empty() {
                ml_core::log::log("CPU 传感器读取恢复正常");
            } else {
                for message in &errors {
                    ml_core::log::log(&format!("CPU 传感器读取失败: {}", message));
                }
            }
            self.last_errors = errors.clone();
        }
        self.errors = errors;
        CpuReadings {
            name: self.name.clone(),
            temp,
            load,
            clock,
            power,
            fans,
        }
    }

    fn read_temperature(&mut self, errors: &mut Vec<String>) -> Option<f32> {
        let result = with_bus(&self.pci_bus, BUS_TIMEOUT_MS, || cpu::read_temperature(&self.amd));
        match result {
            Ok(value) => Some(value),
            Err(message) => {
                errors.push(message);
                None
            }
        }
    }

    fn read_power(&mut self, errors: &mut Vec<String>) -> Option<f32> {
        match self.power.read(&self.amd) {
            Ok(value) => value,
            Err(message) => {
                errors.push(message);
                None
            }
        }
    }

    fn read_clock(&mut self, errors: &mut Vec<String>) -> Option<f32> {
        match self.clock.read(&self.amd) {
            Ok(value) => value,
            Err(message) => {
                errors.push(message);
                None
            }
        }
    }

    fn read_load(&mut self, errors: &mut Vec<String>) -> Option<f32> {
        match load::query_processor_times_into(&mut self.load_buffer, &mut self.load_current) {
            Ok(()) => {
                let value = if self.load_have_previous {
                    load::compute_load(&self.load_previous, &self.load_current)
                } else {
                    None
                };
                std::mem::swap(&mut self.load_previous, &mut self.load_current);
                self.load_have_previous = true;
                value
            }
            Err(message) => {
                errors.push(message);
                None
            }
        }
    }

    fn read_fans(&mut self, errors: &mut Vec<String>) -> Vec<f32> {
        let result = with_bus(&self.isa_bus, BUS_TIMEOUT_MS, || self.fans.read_fans());
        match result {
            Ok(sample) => {
                self.fan_lock_state = Some(sample.lock_state);
                if sample.lock_state == LockState::Recovered {
                    ml_core::log::log(
                        "主板风扇: 复核发现硬件监控 I/O 锁定位被重新置位, 已重新解除",
                    );
                }
                // 自检发现的问题与其它读取失败走同一套错误通道。
                errors.extend(sample.issues);
                let mut speeds: Vec<f32> = sample
                    .speeds
                    .into_iter()
                    .flatten()
                    .filter(|rpm| *rpm > FAN_MIN_RPM)
                    .collect();
                speeds.sort_by(|left, right| {
                    right.partial_cmp(left).unwrap_or(std::cmp::Ordering::Equal)
                });
                speeds
            }
            Err(message) => {
                errors.push(message);
                Vec::new()
            }
        }
    }
}

/// 在总线互斥量保护下执行一次访问。互斥量没建成时直接访问。
fn with_bus<T>(
    mutex: &Option<NamedMutex>,
    timeout_ms: u32,
    action: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    match mutex {
        Some(mutex) => {
            if !mutex.lock(timeout_ms) {
                return Err("等待总线互斥量超时".to_string());
            }
            let result = action();
            mutex.unlock();
            result
        }
        None => action(),
    }
}

/// 0 号处理器组里的逻辑处理器数量。
/// 绑核用的位掩码只对当前线程所在的处理器组有效，所以只统计 0 号组。
fn active_processor_count() -> usize {
    let count = unsafe { GetActiveProcessorCount(0) };
    if count == 0 {
        1
    } else {
        count as usize
    }
}