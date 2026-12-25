//! 显卡读数：ADL Overdrive 与电源管理日志两条路径，与 LibreHardwareMonitor 0.9.6 的取数顺序一致
//!
//! 取数顺序照 Hardware/Gpu/AmdGpu.cs 的 Update()：
//! Overdrive5 取核心温度、风扇转速与百分比、当前活动（核心频率、显存频率、占用）；
//! Overdrive 6 取整机功耗；Overdrive 7 取核心与热点温度；
//! Overdrive 8 或不支持 Overdrive 时改用电源管理日志。
use std::ptr;

use windows_sys::Win32::Foundation::FILETIME;
use windows_sys::Win32::System::SystemInformation::GetSystemTimeAsFileTime;

use crate::adl::*;
use crate::diag::{GpuDiagStatus, GpuDiagnostic};
use crate::vram::{CounterError, VramCounter};
use crate::vram_kmt::VramKmt;
use crate::GpuReadings;

/// 风扇转速单位：转每分
const ADL_DL_FANCTRL_SPEED_TYPE_RPM: i32 = 2;
/// 风扇百分比
const ADL_DL_FANCTRL_SPEED_TYPE_PERCENT: i32 = 1;

/// OverdriveN 温度类型
const ADL_ODN_TEMPERATURE_EDGE: i32 = 1;
const ADL_ODN_TEMPERATURE_HOTSPOT: i32 = 7;

/// OverdriveN 功耗类型
const ADL_ODN_GPU_TOTAL_POWER: i32 = 0;

/// 电源管理日志传感器编号
const ADL_PMLOG_CLK_GFXCLK: i32 = 1;
const ADL_PMLOG_CLK_MEMCLK: i32 = 2;
const ADL_PMLOG_TEMPERATURE_EDGE: i32 = 8;
const ADL_PMLOG_TEMPERATURE_HOTSPOT: i32 = 27;
const ADL_PMLOG_FAN_RPM: i32 = 14;
const ADL_PMLOG_FAN_PERCENTAGE: i32 = 15;
const ADL_PMLOG_INFO_ACTIVITY_GFX: i32 = 19;
const ADL_PMLOG_ASIC_POWER: i32 = 23;
const ADL_PMLOG_BOARD_POWER: i32 = 73;

/// ADL 判定为真的值
const ADL_TRUE: i32 = 1;
/// ADL 判定为假的值
const ADL_FALSE: i32 = 0;

/// 采集项名称，与面板上的项一一对应
const ITEM_TEMP: &str = "核心温度";
const ITEM_HOT: &str = "热点温度";
const ITEM_LOAD: &str = "核心占用";
const ITEM_CLOCK: &str = "核心频率";
const ITEM_MEM_CLOCK: &str = "显存频率";
const ITEM_FAN_RPM: &str = "风扇转速";
const ITEM_FAN_PCT: &str = "风扇占空比";
const ITEM_POWER: &str = "显卡功耗";
const ITEM_VRAM_USED: &str = "显存已用";
const ITEM_VRAM_TOTAL: &str = "显存总量";

/// 电源管理日志采样间隔，毫秒
const PM_LOG_SAMPLE_RATE_MS: u32 = 1000;
/// 电源管理日志时间戳允许的偏移，小时
const PM_LOG_MAX_SKEW_HOURS: u64 = 48;
/// 文件时间以 100 纳秒为单位，一小时的间隔数
const FILETIME_PER_HOUR: u64 = 3600 * 10_000_000;

/// ASIC 家族号 141（Vega）起支持电源管理日志
const FAMILY_AI: i32 = 141;
/// ASIC 家族号 145（RDNA3）
const FAMILY_NV3: i32 = 145;

/// OverdriveN 温度的上限，摄氏度
const TEMP_MAX_CELSIUS: f64 = 256.0;
/// OverdriveN 温度的下限，摄氏度
const TEMP_MIN_CELSIUS: f64 = -256.0;

/// 显卡传感器句柄，内部持有 ADL 上下文
pub struct GpuSensors {
    adl: Adl,
    context: isize,
    adapter_index: i32,
    name: String,
    udid: String,
    /// 显卡的 PNP 字符串
    pnp: String,
    /// Overdrive 是否受支持
    overdrive_supported: bool,
    /// Overdrive 接口级别，-1 表示不支持
    overdrive_level: i32,
    /// ASIC 家族号
    family_id: i32,
    /// 电源管理日志设备句柄，0 表示没有创建
    pm_log_device: u32,
    /// 电源管理日志是否已启动
    pm_log_started: bool,
    /// 电源管理日志数据所在地址
    pm_log_address: *mut core::ffi::c_void,
    /// 电源管理日志支持的传感器列表
    pm_log_support: [u16; ADL_PMLOG_MAX_SENSORS],
    /// Overdrive 8 日志是否存在
    overdrive8_log_exists: bool,
    /// 显存总量，MB
    vram_total_mb: Option<f32>,
    /// 显存占用的性能计数器，只在 ADL 取不到显存占用时才打开
    vram_counter: Option<VramCounter>,
    /// 性能计数器打开失败时的原因
    vram_counter_error: Option<GpuDiagnostic>,
    /// 性能计数器是否已经尝试打开过
    vram_counter_attempted: bool,
    /// D3DKMT 的显存占用查询，按显卡名匹配到同一块显卡后启用
    vram_kmt: Option<VramKmt>,
    /// D3DKMT 显存占用查询没有启用时的原因
    vram_kmt_error: Option<String>,
    /// 电源管理日志没有启动时的原因
    pm_log_error: Option<String>,
    /// ASIC 家族号读取失败时的原因
    asic_info_error: Option<String>,
    /// Overdrive 能力查询失败时的原因
    overdrive_caps_error: Option<String>,
    /// Overdrive 8 日志不可用时的原因
    overdrive8_error: Option<String>,
    /// 显存总量读取失败时的原因
    vram_total_error: Option<GpuDiagnostic>,
    /// 上一次采集每一项的诊断信息
    diagnostics: Vec<GpuDiagnostic>,
}

extern "C" {
    /// C 运行库的分配函数，ADL 内部释放上下文时用的是同一套分配器
    fn malloc(size: usize) -> *mut core::ffi::c_void;
}

/// ADL 分配内部结构用的回调。
///
/// ADL 用这个回调分配上下文，释放方也是 ADL 自己，所以必须用 C 运行库的分配器，
/// 与 ADL SDK 官方示例里的 malloc 一致。
unsafe extern "system" fn adl_main_memory_alloc(size: i32) -> *mut core::ffi::c_void {
    malloc(size.max(0) as usize)
}

/// 当前时间的 FILETIME 值
fn now_file_time() -> u64 {
    let mut ft: FILETIME = unsafe { std::mem::zeroed() };
    unsafe { GetSystemTimeAsFileTime(&mut ft) };
    ((ft.dwHighDateTime as u64) << 32) | ft.dwLowDateTime as u64
}

/// 一个 ADL 传感器的取数结果
enum SensorReading {
    /// 取到了值
    Value(f32),
    /// 硬件与驱动都不提供这一项
    Unsupported(String),
    /// ADL 里没有对应的导出函数
    Missing(&'static str),
    /// 接口调用失败，携带状态码
    Failed {
        /// 出错的导出函数名
        function: &'static str,
        /// 接口返回的状态码
        code: i32,
    },
    /// 支持但这一次没有取到数据
    NoData(String),
}

impl SensorReading {
    /// 失败时的状态与原因
    fn into_reason(self) -> (GpuDiagStatus, String) {
        match self {
            SensorReading::Value(_) => (GpuDiagStatus::Ok, String::new()),
            SensorReading::Unsupported(reason) => (GpuDiagStatus::Unsupported, reason),
            SensorReading::Missing(function) => (
                GpuDiagStatus::Missing,
                format!("atiadlxx.dll 缺少 {function}"),
            ),
            SensorReading::Failed { function, code } => {
                (GpuDiagStatus::Failed(code), format!("{function} 调用失败"))
            }
            SensorReading::NoData(reason) => (GpuDiagStatus::NoData, reason),
        }
    }
}

/// 一次采集过程中的失败记录
#[derive(Default)]
struct DiagNotes {
    entries: Vec<GpuDiagnostic>,
}

impl DiagNotes {
    /// 记一条失败原因
    fn note(&mut self, item: &'static str, status: GpuDiagStatus, reason: impl Into<String>) {
        self.entries.push(GpuDiagnostic {
            item,
            status,
            reason: reason.into(),
        });
    }

    /// 记一条已有的诊断信息
    fn push_diag(&mut self, diagnostic: GpuDiagnostic) {
        self.entries.push(diagnostic);
    }

    /// 记一个传感器的取数结果，只有失败才记
    fn push_reading(&mut self, item: &'static str, reading: SensorReading) {
        if let SensorReading::Value(_) = reading {
            return;
        }
        let (status, reason) = reading.into_reason();
        self.note(item, status, reason);
    }
}

/// 把一个传感器的取数结果写进读数，失败时记下原因
fn apply_reading(
    target: &mut Option<f32>,
    reading: SensorReading,
    item: &'static str,
    notes: &mut DiagNotes,
) {
    match reading {
        SensorReading::Value(value) => *target = Some(value),
        failure => notes.push_reading(item, failure),
    }
}

/// 电源管理日志是否给出了全部八项读数
fn pm_fields_complete(out: &GpuReadings) -> bool {
    out.temp.is_some()
        && out.hot.is_some()
        && out.load.is_some()
        && out.clock.is_some()
        && out.mem_clock.is_some()
        && out.fan_rpm.is_some()
        && out.fan_pct.is_some()
        && out.power.is_some()
}

/// 性能计数器的失败转成诊断状态
fn counter_status(code: Option<i32>) -> GpuDiagStatus {
    match code {
        Some(code) => GpuDiagStatus::Failed(code),
        None => GpuDiagStatus::NoData,
    }
}

/// 定一个采集项的诊断结果：有值就是正常，没值就看失败记录
fn resolve_diag(
    item: &'static str,
    value: Option<f32>,
    notes: &DiagNotes,
    fallback: impl FnOnce() -> GpuDiagnostic,
) -> GpuDiagnostic {
    if value.is_some() {
        return GpuDiagnostic::ok(item);
    }
    let relevant: Vec<&GpuDiagnostic> = notes
        .entries
        .iter()
        .filter(|entry| entry.item == item)
        .collect();
    if relevant.is_empty() {
        return fallback();
    }
    // 状态取最严重的一条，原因全部列出
    let status = relevant
        .iter()
        .map(|entry| entry.status.clone())
        .max_by_key(|status| status.severity())
        .unwrap_or(GpuDiagStatus::Unsupported);
    let reason = relevant
        .iter()
        .map(|entry| entry.reason.clone())
        .collect::<Vec<String>>()
        .join("；");
    GpuDiagnostic { item, status, reason }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 兜底诊断，取不到值时的默认说明
    fn fallback(item: &'static str) -> GpuDiagnostic {
        GpuDiagnostic {
            item,
            status: GpuDiagStatus::Unsupported,
            reason: "硬件与驱动都不提供这一项".to_string(),
        }
    }

    #[test]
    fn value_present_means_normal() {
        let mut notes = DiagNotes::default();
        notes.note(ITEM_TEMP, GpuDiagStatus::Failed(-3), "调用失败");
        let diag = resolve_diag(ITEM_TEMP, Some(43.5), &notes, || fallback(ITEM_TEMP));
        assert_eq!(diag.status, GpuDiagStatus::Ok);
        assert!(!diag.is_failure());
    }

    #[test]
    fn worst_status_wins_and_reasons_are_joined() {
        let mut notes = DiagNotes::default();
        notes.note(ITEM_TEMP, GpuDiagStatus::Unsupported, "Overdrive 接口级别低于 7");
        notes.note(
            ITEM_TEMP,
            GpuDiagStatus::Failed(-3),
            "ADL2_Overdrive5_Temperature_Get 调用失败",
        );
        let diag = resolve_diag(ITEM_TEMP, None, &notes, || fallback(ITEM_TEMP));
        assert_eq!(diag.status, GpuDiagStatus::Failed(-3));
        assert!(diag.reason.contains("Overdrive 接口级别低于 7"));
        assert!(diag.reason.contains("ADL2_Overdrive5_Temperature_Get 调用失败"));
    }

    #[test]
    fn no_record_falls_back() {
        let notes = DiagNotes::default();
        let diag = resolve_diag(ITEM_HOT, None, &notes, || fallback(ITEM_HOT));
        assert_eq!(diag.status, GpuDiagStatus::Unsupported);
        assert_eq!(diag.reason, "硬件与驱动都不提供这一项");
    }
}

impl GpuSensors {
    /// 打开 ADL，找到第一块 AMD 适配器并准备好 Overdrive 与电源管理日志
    pub fn new() -> Result<GpuSensors, String> {
        let adl = Adl::open()?;
        let mut context: isize = 0;
        let status = unsafe { (adl.f_main_control_create)(adl_main_memory_alloc, 1, &mut context) };
        if status != ADL_OK || context == 0 {
            return Err(format!("ADL2_Main_Control_Create 失败，状态码 {status}"));
        }

        let mut count: i32 = 0;
        let status = unsafe { (adl.f_number_of_adapters_get)(context, &mut count) };
        if status != ADL_OK || count <= 0 {
            unsafe { (adl.f_main_control_destroy)(context) };
            return Err(format!("ADL2_Adapter_NumberOfAdapters_Get 失败，状态码 {status}"));
        }

        let mut infos: Vec<AdlAdapterInfo> =
            vec![unsafe { std::mem::zeroed::<AdlAdapterInfo>() }; count as usize];
        let bytes = std::mem::size_of::<AdlAdapterInfo>() * count as usize;
        let status = unsafe {
            (adl.f_adapter_info_get)(context, infos.as_mut_ptr() as *mut core::ffi::c_void, bytes as i32)
        };
        if status != ADL_OK {
            unsafe { (adl.f_main_control_destroy)(context) };
            return Err(format!("ADL2_Adapter_AdapterInfo_Get 失败，状态码 {status}"));
        }

        // 找 AMD 适配器，厂商 ID 从 UDID 重新解析，ADL 自己填的不可靠
        let mut chosen: Option<&AdlAdapterInfo> = None;
        for info in infos.iter() {
            if info.udid().is_empty() || info.vendor_id_fixed() != ATI_VENDOR_ID {
                continue;
            }
            chosen = Some(info);
            break;
        }
        let Some(info) = chosen else {
            unsafe { (adl.f_main_control_destroy)(context) };
            return Err("没有找到 AMD 显卡".to_string());
        };

        let adapter_index = info.adapter_index;
        let name = info.name();
        let udid = info.udid();
        let pnp = info.pnp_string();

        // ASIC 家族号，决定是否走电源管理日志
        let mut family_id = 0;
        let mut asic_info_error = None;
        if let Some(f) = adl.f_gcn_asic_info_get {
            let mut gcn = AdlGcnInfo {
                cu_count: 0,
                tex_count: 0,
                rop_count: 0,
                asic_family_id: 0,
                asic_revision_id: 0,
            };
            let status = unsafe { f(context, adapter_index, &mut gcn) };
            family_id = gcn.asic_family_id;
            if status != ADL_OK {
                asic_info_error =
                    Some(format!("ADL2_GcnAsicInfo_Get 调用失败，状态码 {status}"));
            }
        }

        // 显存总量来自 ADL2_Adapter_MemoryInfoX4_Get
        let mut vram_total_mb = None;
        let mut vram_total_error = None;
        if let Some(f) = adl.f_adapter_memory_info_x4_get {
            let mut info_x4 = unsafe { std::mem::zeroed::<AdlMemoryInfoX4>() };
            let status = unsafe { f(context, adapter_index, &mut info_x4) };
            if status == ADL_OK && info_x4.memory_size > 0 {
                vram_total_mb = Some((info_x4.memory_size as f64 / 1024.0 / 1024.0) as f32);
            } else if status != ADL_OK {
                vram_total_error = Some(GpuDiagnostic {
                    item: ITEM_VRAM_TOTAL,
                    status: GpuDiagStatus::Failed(status),
                    reason: "ADL2_Adapter_MemoryInfoX4_Get 调用失败".to_string(),
                });
            } else {
                vram_total_error = Some(GpuDiagnostic {
                    item: ITEM_VRAM_TOTAL,
                    status: GpuDiagStatus::NoData,
                    reason: "ADL2_Adapter_MemoryInfoX4_Get 返回的显存总量为 0".to_string(),
                });
            }
        } else {
            vram_total_error = Some(GpuDiagnostic {
                item: ITEM_VRAM_TOTAL,
                status: GpuDiagStatus::Missing,
                reason: "atiadlxx.dll 缺少 ADL2_Adapter_MemoryInfoX4_Get".to_string(),
            });
        }

        // Overdrive 能力
        let mut overdrive_supported = false;
        let mut overdrive_level: i32 = -1;
        let mut overdrive_caps_error = None;
        if let Some(f) = adl.f_overdrive_caps {
            let (mut supported, mut enabled, mut version) = (0, 0, 0);
            let status =
                unsafe { f(context, adapter_index, &mut supported, &mut enabled, &mut version) };
            if status == ADL_OK {
                overdrive_supported = supported == ADL_TRUE;
                overdrive_level = version;
            } else {
                overdrive_caps_error =
                    Some(format!("ADL2_Overdrive_Caps 调用失败，状态码 {status}"));
            }
        }

        if !overdrive_supported {
            // Overdrive 主接口不可用时，退到 Overdrive6 与 Overdrive5 能力查询
            if let Some(f) = adl.f_overdrive6_capabilities_get {
                let mut caps = unsafe { std::mem::zeroed::<AdlOd6Capabilities>() };
                let status = unsafe { f(context, adapter_index, &mut caps) };
                if status == ADL_OK && caps.capabilities > 0 {
                    overdrive_supported = true;
                    overdrive_level = 6;
                } else if status != ADL_OK {
                    overdrive_caps_error = Some(format!(
                        "ADL2_Overdrive6_Capabilities_Get 调用失败，状态码 {status}"
                    ));
                }
            }
            if !overdrive_supported {
                if let Some(f) = adl.f_overdrive5_od_parameters_get {
                    let mut params = unsafe { std::mem::zeroed::<AdlOdParameters>() };
                    let status = unsafe { f(context, adapter_index, &mut params) };
                    if status == ADL_OK && params.activity_reporting_supported > 0 {
                        overdrive_supported = true;
                        overdrive_level = 5;
                    } else if status != ADL_OK {
                        overdrive_caps_error = Some(format!(
                            "ADL2_Overdrive5_ODParameters_Get 调用失败，状态码 {status}"
                        ));
                    }
                }
            }
        }

        // 电源管理日志：家族号 141 及以上（Vega 起）才支持
        let mut pm_log_device: u32 = 0;
        let mut pm_log_started = false;
        let mut pm_log_address = ptr::null_mut();
        let mut pm_log_support = [0u16; ADL_PMLOG_MAX_SENSORS];
        let mut pm_log_error: Option<String> = None;
        if family_id >= FAMILY_AI {
            if let (Some(create), Some(support), Some(start)) = (
                adl.f_pm_log_device_create,
                adl.f_pm_log_support_get,
                adl.f_pm_log_start,
            ) {
                let mut device: u32 = 0;
                let create_status = unsafe { create(context, adapter_index, &mut device) };
                if create_status != ADL_OK {
                    pm_log_error = Some(format!(
                        "ADL2_Device_PMLog_Device_Create 调用失败，状态码 {create_status}"
                    ));
                } else if device == 0 {
                    pm_log_error =
                        Some("ADL2_Device_PMLog_Device_Create 返回的设备句柄为 0".to_string());
                } else {
                    let mut support_info = unsafe { std::mem::zeroed::<AdlPmLogSupportInfo>() };
                    let support_status =
                        unsafe { support(context, adapter_index, &mut support_info) };
                    if support_status != ADL_OK {
                        pm_log_error = Some(format!(
                            "ADL2_Adapter_PMLog_Support_Get 调用失败，状态码 {support_status}"
                        ));
                    } else {
                        pm_log_support = support_info.us_sensors;
                        let mut start_input = AdlPmLogStartInput {
                            us_sensors: [0u16; ADL_PMLOG_MAX_SENSORS],
                            ul_sample_rate: PM_LOG_SAMPLE_RATE_MS,
                            i_reserved: [0i32; 15],
                        };
                        let mut count = 0usize;
                        while count < ADL_PMLOG_MAX_SENSORS && support_info.us_sensors[count] != 0 {
                            start_input.us_sensors[count] = support_info.us_sensors[count];
                            count += 1;
                        }
                        start_input.us_sensors[count] = 0;
                        let mut start_output = AdlPmLogStartOutput {
                            p_logging_address: ptr::null_mut(),
                        };
                        let start_status = unsafe {
                            start(
                                context,
                                adapter_index,
                                &mut start_input,
                                &mut start_output,
                                device,
                            )
                        };
                        if start_status == ADL_OK {
                            pm_log_device = device;
                            pm_log_started = true;
                            pm_log_address = start_output.p_logging_address;
                        } else {
                            pm_log_error = Some(format!(
                                "ADL2_Adapter_PMLog_Start 调用失败，状态码 {start_status}"
                            ));
                        }
                    }
                    if !pm_log_started {
                        unsafe {
                            if let Some(destroy) = adl.f_pm_log_device_destroy {
                                destroy(context, device);
                            }
                        }
                    }
                }
            } else {
                pm_log_error = Some("atiadlxx.dll 缺少电源管理日志的导出函数".to_string());
            }
        }

        // 显存占用走 D3DKMT 查询：不加载额外模块，也不产生常驻分配。
        // ADL 的 DedicatedVRAMUsage 第一次调用会常驻约 5 MB，所以不再调用它。
        let (vram_kmt, vram_kmt_error) = match VramKmt::open_for(&name) {
            Ok(kmt) => (Some(kmt), None),
            Err(reason) => (None, Some(reason)),
        };

        let mut sensors = GpuSensors {
            adl,
            context,
            adapter_index,
            name,
            udid,
            pnp,
            overdrive_supported,
            overdrive_level,
            family_id,
            pm_log_device,
            pm_log_started,
            pm_log_address,
            pm_log_support,
            overdrive8_log_exists: false,
            vram_total_mb,
            vram_counter: None,
            vram_counter_error: None,
            vram_counter_attempted: false,
            vram_kmt,
            vram_kmt_error,
            pm_log_error,
            asic_info_error,
            overdrive_caps_error,
            overdrive8_error: None,
            vram_total_error,
            diagnostics: Vec::new(),
        };
        // 预热一次，Overdrive 8 日志要第二次查询才有值
        let mut warmup = GpuReadings::default();
        let mut warmup_notes = DiagNotes::default();
        sensors.read_overdrive(&mut warmup, &mut warmup_notes);
        match sensors.query_overdrive8_log() {
            Ok(exists) => sensors.overdrive8_log_exists = exists,
            Err(reason) => sensors.overdrive8_error = Some(reason),
        }
        Ok(sensors)
    }

    /// 显卡名称
    pub fn name(&self) -> &str {
        &self.name
    }

    /// 显卡的 UDID
    pub fn udid(&self) -> &str {
        &self.udid
    }

    /// Overdrive 接口级别，-1 表示不支持
    pub fn overdrive_level(&self) -> i32 {
        self.overdrive_level
    }

    /// 电源管理日志是否已启动
    pub fn pm_log_started(&self) -> bool {
        self.pm_log_started
    }

    /// 显存总量，MB
    pub fn vram_total_mb(&self) -> Option<f32> {
        self.vram_total_mb
    }

    /// 显存占用性能计数器打开失败时的原因
    pub fn vram_counter_error(&self) -> Option<&GpuDiagnostic> {
        self.vram_counter_error.as_ref()
    }

    /// 上一次采集每一项的诊断信息
    ///
    /// 口径与 ml-sensor-cpu 的 last_errors() 对齐：取不到值的项都带上原因，
    /// 能区分「硬件与驱动不提供这一项」与「接口调用失败」。
    pub fn diagnostics(&self) -> &[GpuDiagnostic] {
        &self.diagnostics
    }

    /// 某些项取不到值时的环境说明
    fn unsupported_reason(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if !self.overdrive_supported {
            parts.push("Overdrive 不受支持".to_string());
        }
        if let Some(error) = &self.overdrive_caps_error {
            parts.push(error.clone());
        }
        if let Some(error) = &self.asic_info_error {
            parts.push(error.clone());
        }
        if !self.pm_log_started {
            parts.push("电源管理日志没有启动".to_string());
            if let Some(error) = &self.pm_log_error {
                parts.push(error.clone());
            }
        }
        if !self.overdrive8_log_exists {
            parts.push("Overdrive 8 日志不可用".to_string());
            if let Some(error) = &self.overdrive8_error {
                parts.push(error.clone());
            }
        }
        if parts.is_empty() {
            return "硬件与驱动都不提供这一项".to_string();
        }
        format!("硬件与驱动都不提供这一项（{}）", parts.join("，"))
    }

    /// 取不到值时的兜底诊断，真正需要时才构造，正常的项不在这里分配原因字符串
    fn fallback_diag(&self, item: &'static str) -> GpuDiagnostic {
        GpuDiagnostic {
            item,
            status: GpuDiagStatus::Unsupported,
            reason: self.unsupported_reason(),
        }
    }

    /// 每一项的诊断信息，顺序与面板上的项一致，写进已有列表
    fn build_diagnostics_into(
        &self,
        out: &GpuReadings,
        notes: &DiagNotes,
        dest: &mut Vec<GpuDiagnostic>,
    ) {
        dest.clear();
        dest.push(resolve_diag(ITEM_TEMP, out.temp, notes, || self.fallback_diag(ITEM_TEMP)));
        dest.push(resolve_diag(ITEM_HOT, out.hot, notes, || self.fallback_diag(ITEM_HOT)));
        dest.push(resolve_diag(ITEM_LOAD, out.load, notes, || self.fallback_diag(ITEM_LOAD)));
        dest.push(resolve_diag(ITEM_CLOCK, out.clock, notes, || self.fallback_diag(ITEM_CLOCK)));
        dest.push(resolve_diag(ITEM_MEM_CLOCK, out.mem_clock, notes, || {
            self.fallback_diag(ITEM_MEM_CLOCK)
        }));
        dest.push(resolve_diag(ITEM_FAN_RPM, out.fan_rpm, notes, || {
            self.fallback_diag(ITEM_FAN_RPM)
        }));
        dest.push(resolve_diag(ITEM_FAN_PCT, out.fan_pct, notes, || {
            self.fallback_diag(ITEM_FAN_PCT)
        }));
        dest.push(resolve_diag(ITEM_POWER, out.power, notes, || {
            self.fallback_diag(ITEM_POWER)
        }));
        dest.push(resolve_diag(ITEM_VRAM_USED, out.vram_used_mb, notes, || {
            self.fallback_diag(ITEM_VRAM_USED)
        }));
        dest.push(resolve_diag(ITEM_VRAM_TOTAL, out.vram_total_mb, notes, || {
            self.fallback_diag(ITEM_VRAM_TOTAL)
        }));
    }

    /// 采集全部显卡读数
    pub fn read(&mut self) -> GpuReadings {
        let mut out = GpuReadings {
            name: self.name.clone(),
            ..Default::default()
        };
        let mut notes = DiagNotes::default();
        if let Some(error) = &self.vram_total_error {
            notes.push_diag(error.clone());
        }
        let mut pm_complete = false;
        if self.pm_log_started {
            let mut pm_out = GpuReadings::default();
            let mut pm_notes = DiagNotes::default();
            self.read_pm_log(&mut pm_out, &mut pm_notes);
            if pm_fields_complete(&pm_out) {
                out.temp = pm_out.temp;
                out.hot = pm_out.hot;
                out.load = pm_out.load;
                out.clock = pm_out.clock;
                out.mem_clock = pm_out.mem_clock;
                out.fan_rpm = pm_out.fan_rpm;
                out.fan_pct = pm_out.fan_pct;
                out.power = pm_out.power;
                pm_complete = true;
            }
        }
        if !pm_complete {
            self.read_overdrive(&mut out, &mut notes);
            self.read_power(&mut out, &mut notes);
            self.read_overdrive_n_temperature(&mut out, &mut notes);
            if self.overdrive_level >= 8 || !self.overdrive_supported {
                self.read_pm_log(&mut out, &mut notes);
            }
        }
        out.vram_total_mb = self.vram_total_mb;
        // 显存占用优先走 D3DKMT，口径与 ADL DedicatedVRAMUsage、性能计数器 Dedicated Usage 一致；
        // D3DKMT 拿不到时退回 ADL，再不行退回性能计数器
        if let Some(kmt) = &self.vram_kmt {
            match kmt.dedicated_usage_mb() {
                Ok(value) => out.vram_used_mb = Some(value),
                Err(code) => notes.note(
                    ITEM_VRAM_USED,
                    GpuDiagStatus::Failed(code),
                    "D3DKMTQueryStatistics 调用失败",
                ),
            }
        }
        if out.vram_used_mb.is_none() {
            match self.vram_used_adl() {
                SensorReading::Value(value) => out.vram_used_mb = Some(value),
                failure => notes.push_reading(ITEM_VRAM_USED, failure),
            }
        }
        if out.vram_used_mb.is_none() {
            self.ensure_vram_counter();
            match &self.vram_counter_error {
                Some(error) => notes.push_diag(error.clone()),
                None => match self.vram_used_pdh() {
                    Ok(Some(value)) => out.vram_used_mb = Some(value),
                    Ok(None) => notes.note(
                        ITEM_VRAM_USED,
                        GpuDiagStatus::NoData,
                        "性能计数器里没有大于零的显存占用值",
                    ),
                    Err(error) => {
                        notes.note(ITEM_VRAM_USED, counter_status(error.code), error.reason)
                    }
                },
            }
        }
        let mut diagnostics = std::mem::take(&mut self.diagnostics);
        self.build_diagnostics_into(&out, &notes, &mut diagnostics);
        self.diagnostics = diagnostics;
        out
    }

    /// Overdrive5：核心温度、风扇转速与百分比、当前活动
    fn read_overdrive(&mut self, out: &mut GpuReadings, notes: &mut DiagNotes) {
        if !self.overdrive_supported {
            return;
        }

        match self.adl.f_overdrive5_temperature_get {
            Some(f) => {
                let mut temp = AdlTemperature {
                    size: 0,
                    temperature: 0,
                };
                let status = unsafe { f(self.context, self.adapter_index, 0, &mut temp) };
                if status == ADL_OK {
                    out.temp = Some(0.001 * temp.temperature as f32);
                } else {
                    notes.note(
                        ITEM_TEMP,
                        GpuDiagStatus::Failed(status),
                        "ADL2_Overdrive5_Temperature_Get 调用失败",
                    );
                }
            }
            None => notes.note(
                ITEM_TEMP,
                GpuDiagStatus::Missing,
                "atiadlxx.dll 缺少 ADL2_Overdrive5_Temperature_Get",
            ),
        }

        match self.adl.f_overdrive5_fan_speed_get {
            Some(f) => {
                let mut rpm = AdlFanSpeedValue {
                    size: 0,
                    speed_type: ADL_DL_FANCTRL_SPEED_TYPE_RPM,
                    fan_speed: 0,
                    flags: 0,
                };
                let status = unsafe { f(self.context, self.adapter_index, 0, &mut rpm) };
                if status == ADL_OK {
                    out.fan_rpm = Some(rpm.fan_speed as f32);
                } else {
                    notes.note(
                        ITEM_FAN_RPM,
                        GpuDiagStatus::Failed(status),
                        "ADL2_Overdrive5_FanSpeed_Get 调用失败",
                    );
                }
                let mut percent = AdlFanSpeedValue {
                    size: 0,
                    speed_type: ADL_DL_FANCTRL_SPEED_TYPE_PERCENT,
                    fan_speed: 0,
                    flags: 0,
                };
                let status = unsafe { f(self.context, self.adapter_index, 0, &mut percent) };
                if status == ADL_OK {
                    out.fan_pct = Some(percent.fan_speed as f32);
                } else {
                    notes.note(
                        ITEM_FAN_PCT,
                        GpuDiagStatus::Failed(status),
                        "ADL2_Overdrive5_FanSpeed_Get 调用失败",
                    );
                }
            }
            None => {
                notes.note(
                    ITEM_FAN_RPM,
                    GpuDiagStatus::Missing,
                    "atiadlxx.dll 缺少 ADL2_Overdrive5_FanSpeed_Get",
                );
                notes.note(
                    ITEM_FAN_PCT,
                    GpuDiagStatus::Missing,
                    "atiadlxx.dll 缺少 ADL2_Overdrive5_FanSpeed_Get",
                );
            }
        }

        match self.adl.f_overdrive5_current_activity_get {
            Some(f) => {
                let mut activity = AdlPmActivity {
                    size: 0,
                    engine_clock: 0,
                    memory_clock: 0,
                    vddc: 0,
                    activity_percent: 0,
                    current_performance_level: 0,
                    current_bus_speed: 0,
                    current_bus_lanes: 0,
                    maximum_bus_lanes: 0,
                    reserved: 0,
                };
                let status = unsafe { f(self.context, self.adapter_index, &mut activity) };
                if status == ADL_OK {
                    out.clock = if activity.engine_clock > 0 {
                        Some(0.01 * activity.engine_clock as f32)
                    } else {
                        None
                    };
                    out.mem_clock = if activity.memory_clock > 0 {
                        Some(0.01 * activity.memory_clock as f32)
                    } else {
                        None
                    };
                    out.load = Some(activity.activity_percent.min(100) as f32);
                    if activity.engine_clock <= 0 {
                        notes.note(
                            ITEM_CLOCK,
                            GpuDiagStatus::NoData,
                            "ADL2_Overdrive5_CurrentActivity_Get 返回的核心频率为 0",
                        );
                    }
                    if activity.memory_clock <= 0 {
                        notes.note(
                            ITEM_MEM_CLOCK,
                            GpuDiagStatus::NoData,
                            "ADL2_Overdrive5_CurrentActivity_Get 返回的显存频率为 0",
                        );
                    }
                } else {
                    for item in [ITEM_LOAD, ITEM_CLOCK, ITEM_MEM_CLOCK] {
                        notes.note(
                            item,
                            GpuDiagStatus::Failed(status),
                            "ADL2_Overdrive5_CurrentActivity_Get 调用失败",
                        );
                    }
                }
            }
            None => {
                for item in [ITEM_LOAD, ITEM_CLOCK, ITEM_MEM_CLOCK] {
                    notes.note(
                        item,
                        GpuDiagStatus::Missing,
                        "atiadlxx.dll 缺少 ADL2_Overdrive5_CurrentActivity_Get",
                    );
                }
            }
        }
    }

    /// Overdrive6：整机功耗
    fn read_power(&mut self, out: &mut GpuReadings, notes: &mut DiagNotes) {
        if self.overdrive_level < 6 {
            notes.note(
                ITEM_POWER,
                GpuDiagStatus::Unsupported,
                "Overdrive 接口级别低于 6，Overdrive 路径不提供功耗",
            );
            return;
        }
        let Some(f) = self.adl.f_overdrive6_current_power_get else {
            notes.note(
                ITEM_POWER,
                GpuDiagStatus::Missing,
                "atiadlxx.dll 缺少 ADL2_Overdrive6_CurrentPower_Get",
            );
            return;
        };
        let mut raw: i32 = 0;
        let status =
            unsafe { f(self.context, self.adapter_index, ADL_ODN_GPU_TOTAL_POWER, &mut raw) };
        if status == ADL_OK {
            // ADL 给的是 1/256 瓦
            out.power = Some((raw >> 8) as f32);
        } else {
            notes.note(
                ITEM_POWER,
                GpuDiagStatus::Failed(status),
                "ADL2_Overdrive6_CurrentPower_Get 调用失败",
            );
        }
    }

    /// Overdrive7：核心与热点温度
    fn read_overdrive_n_temperature(&mut self, out: &mut GpuReadings, notes: &mut DiagNotes) {
        if self.overdrive_level < 7 {
            notes.note(
                ITEM_TEMP,
                GpuDiagStatus::Unsupported,
                "Overdrive 接口级别低于 7，Overdrive7 路径不提供温度",
            );
            notes.note(
                ITEM_HOT,
                GpuDiagStatus::Unsupported,
                "Overdrive 接口级别低于 7，Overdrive7 路径不提供热点温度",
            );
            return;
        }
        let Some(f) = self.adl.f_overdrive_n_temperature_get else {
            notes.note(
                ITEM_TEMP,
                GpuDiagStatus::Missing,
                "atiadlxx.dll 缺少 ADL2_OverdriveN_Temperature_Get",
            );
            notes.note(
                ITEM_HOT,
                GpuDiagStatus::Missing,
                "atiadlxx.dll 缺少 ADL2_OverdriveN_Temperature_Get",
            );
            return;
        };

        // 核心温度是毫摄氏度，热点温度是摄氏度，与 LHM 的处理一致
        let mut edge: i32 = 0;
        let status =
            unsafe { f(self.context, self.adapter_index, ADL_ODN_TEMPERATURE_EDGE, &mut edge) };
        if status == ADL_OK {
            let min = (TEMP_MIN_CELSIUS / 0.001) as i32;
            let max = (TEMP_MAX_CELSIUS / 0.001) as i32;
            if edge >= min && edge <= max {
                out.temp = Some(0.001 * edge as f32);
            } else {
                notes.note(
                    ITEM_TEMP,
                    GpuDiagStatus::NoData,
                    "ADL2_OverdriveN_Temperature_Get 返回的核心温度超出合理范围",
                );
            }
        } else {
            notes.note(
                ITEM_TEMP,
                GpuDiagStatus::Failed(status),
                "ADL2_OverdriveN_Temperature_Get 调用失败",
            );
        }

        let mut hotspot: i32 = 0;
        let status =
            unsafe { f(self.context, self.adapter_index, ADL_ODN_TEMPERATURE_HOTSPOT, &mut hotspot) };
        if status == ADL_OK {
            if (TEMP_MIN_CELSIUS as i32..=TEMP_MAX_CELSIUS as i32).contains(&hotspot) {
                out.hot = Some(hotspot as f32);
            } else {
                notes.note(
                    ITEM_HOT,
                    GpuDiagStatus::NoData,
                    "ADL2_OverdriveN_Temperature_Get 返回的热点温度超出合理范围",
                );
            }
        } else {
            notes.note(
                ITEM_HOT,
                GpuDiagStatus::Failed(status),
                "ADL2_OverdriveN_Temperature_Get 调用失败",
            );
        }
    }

    /// Overdrive 8 日志是否存在，失败时给出原因
    fn query_overdrive8_log(&mut self) -> Result<bool, String> {
        let Some(f) = self.adl.f_new_query_pm_log_data_get else {
            return Err("atiadlxx.dll 缺少 ADL2_New_QueryPMLogData_Get".to_string());
        };
        let mut output = unsafe { std::mem::zeroed::<AdlPmLogDataOutput>() };
        let status = unsafe { f(self.context, self.adapter_index, &mut output) };
        if status != ADL_OK {
            return Err(format!(
                "ADL2_New_QueryPMLogData_Get 调用失败，状态码 {status}"
            ));
        }
        Ok(true)
    }

    /// 电源管理日志取数
    fn read_pm_log(&mut self, out: &mut GpuReadings, notes: &mut DiagNotes) {
        let pm_log_data = self.read_pm_log_data();

        let core_clock = self.pm_log_sensor(ADL_PMLOG_CLK_GFXCLK, 1.0, pm_log_data.as_ref());
        let mem_clock = self.pm_log_sensor(ADL_PMLOG_CLK_MEMCLK, 1.0, pm_log_data.as_ref());
        let core_temp = self.pm_log_sensor(ADL_PMLOG_TEMPERATURE_EDGE, 1.0, pm_log_data.as_ref());
        let hotspot_temp =
            self.pm_log_sensor(ADL_PMLOG_TEMPERATURE_HOTSPOT, 1.0, pm_log_data.as_ref());
        let fan_rpm = self.pm_log_sensor(ADL_PMLOG_FAN_RPM, 1.0, pm_log_data.as_ref());
        let fan_pct = self.pm_log_sensor(ADL_PMLOG_FAN_PERCENTAGE, 1.0, pm_log_data.as_ref());
        let load = self.pm_log_sensor(ADL_PMLOG_INFO_ACTIVITY_GFX, 1.0, pm_log_data.as_ref());
        // 功耗取 ASIC 功耗，家族号 145（RDNA3）起或取不到时改取板卡功耗
        let mut power = None;
        if self.family_id < FAMILY_NV3 {
            match self.pm_log_sensor(ADL_PMLOG_ASIC_POWER, 1.0, pm_log_data.as_ref()) {
                SensorReading::Value(value) => power = Some(value),
                failure => notes.push_reading(ITEM_POWER, failure),
            }
        }
        if power.is_none() {
            match self.pm_log_sensor(ADL_PMLOG_BOARD_POWER, 1.0, pm_log_data.as_ref()) {
                SensorReading::Value(value) => power = Some(value),
                failure => notes.push_reading(ITEM_POWER, failure),
            }
        }

        // 电源管理日志的值覆盖 Overdrive 的值
        apply_reading(&mut out.clock, core_clock, ITEM_CLOCK, notes);
        apply_reading(&mut out.mem_clock, mem_clock, ITEM_MEM_CLOCK, notes);
        apply_reading(&mut out.temp, core_temp, ITEM_TEMP, notes);
        apply_reading(&mut out.hot, hotspot_temp, ITEM_HOT, notes);
        apply_reading(&mut out.fan_rpm, fan_rpm, ITEM_FAN_RPM, notes);
        apply_reading(&mut out.fan_pct, fan_pct, ITEM_FAN_PCT, notes);
        apply_reading(&mut out.load, load, ITEM_LOAD, notes);
        if let Some(v) = power {
            out.power = Some(v);
        }
    }

    /// 读电源管理日志的共享数据块
    fn read_pm_log_data(&self) -> Option<AdlPmLogData> {
        if !self.pm_log_started || self.pm_log_address.is_null() {
            return None;
        }
        let data = unsafe { ptr::read_unaligned(self.pm_log_address as *const AdlPmLogData) };
        // 时间戳与采样率不合理时视为日志没有更新
        if data.ul_last_updated == 0
            || data.ul_active_sample_rate == 0
            || data.ul_active_sample_rate > 86_400_000
        {
            return None;
        }
        let now = now_file_time();
        let skew = PM_LOG_MAX_SKEW_HOURS * FILETIME_PER_HOUR;
        if data.ul_last_updated > now + skew || data.ul_last_updated < now - skew {
            return None;
        }
        Some(data)
    }

    /// 从电源管理日志或 Overdrive 8 日志里取一个传感器的值
    fn pm_log_sensor(
        &self,
        sensor: i32,
        factor: f32,
        pm_log_data: Option<&AdlPmLogData>,
    ) -> SensorReading {
        let supported_by_pm_log = self.pm_log_started
            && sensor != 0
            && self.pm_log_support.contains(&(sensor as u16));

        if supported_by_pm_log {
            if let Some(data) = pm_log_data {
                let mut k = 0usize;
                while k + 1 < data.ul_values.len() {
                    let id = data.ul_values[k];
                    if id == 0 {
                        break;
                    }
                    if id as i32 == sensor {
                        return SensorReading::Value(data.ul_values[k + 1] as f32 * factor);
                    }
                    k += 2;
                }
                // 日志里有这个传感器，但这一块数据里没有它的值
                return SensorReading::NoData("电源管理日志的数据里没有这一项".to_string());
            }
            // 日志没有更新，退到 Overdrive 8 日志
            return match self.od8_sensor(sensor) {
                SensorReading::Value(value) => SensorReading::Value(value * factor),
                // Overdrive 8 日志里也没有这一项，日志本身没更新才是主要原因
                SensorReading::Unsupported(_) => {
                    SensorReading::NoData("电源管理日志没有更新，Overdrive 8 日志里也没有这一项".to_string())
                }
                other => other,
            };
        }

        // 电源管理日志不提供这一项，看 Overdrive 8 日志
        self.od8_sensor_value(sensor, factor)
    }

    /// Overdrive 8 日志里的传感器值，日志不可用时给出原因
    fn od8_sensor_value(&self, sensor: i32, factor: f32) -> SensorReading {
        match self.od8_sensor(sensor) {
            SensorReading::Value(value) => SensorReading::Value(value * factor),
            other => other,
        }
    }

    /// 读 Overdrive 8 日志里的单个传感器
    fn od8_sensor(&self, sensor: i32) -> SensorReading {
        if !self.overdrive8_log_exists || sensor < 0 {
            return SensorReading::Unsupported(self.unsupported_reason());
        }
        let Some(f) = self.adl.f_new_query_pm_log_data_get else {
            return SensorReading::Missing("ADL2_New_QueryPMLogData_Get");
        };
        let mut output = unsafe { std::mem::zeroed::<AdlPmLogDataOutput>() };
        let status = unsafe { f(self.context, self.adapter_index, &mut output) };
        if status != ADL_OK {
            return SensorReading::Failed {
                function: "ADL2_New_QueryPMLogData_Get",
                code: status,
            };
        }
        let index = sensor as usize;
        if index >= output.sensors.len() || output.sensors[index].supported == ADL_FALSE {
            return SensorReading::Unsupported(self.unsupported_reason());
        }
        SensorReading::Value(output.sensors[index].value as f32)
    }

    /// ADL 的独占显存占用，MB
    fn vram_used_adl(&self) -> SensorReading {
        let Some(f) = self.adl.f_adapter_dedicated_vram_usage_get else {
            return SensorReading::Missing("ADL2_Adapter_DedicatedVRAMUsage_Get");
        };
        let mut used_mb: i32 = 0;
        let status = unsafe { f(self.context, self.adapter_index, &mut used_mb) };
        if status != ADL_OK {
            return SensorReading::Failed {
                function: "ADL2_Adapter_DedicatedVRAMUsage_Get",
                code: status,
            };
        }
        SensorReading::Value(used_mb as f32)
    }

    /// 按需打开性能计数器，结果（含失败原因）只记一次
    fn ensure_vram_counter(&mut self) {
        if self.vram_counter_attempted {
            return;
        }
        self.vram_counter_attempted = true;
        match VramCounter::new() {
            Ok(counter) => self.vram_counter = Some(counter),
            Err(error) => {
                self.vram_counter_error = Some(GpuDiagnostic {
                    item: ITEM_VRAM_USED,
                    status: counter_status(error.code),
                    reason: format!("性能计数器打开失败：{}", error.reason),
                });
            }
        }
    }

    /// 性能计数器的独占显存占用，MB
    fn vram_used_pdh(&mut self) -> Result<Option<f32>, CounterError> {
        let Some(counter) = self.vram_counter.as_mut() else {
            return Err(CounterError::plain("性能计数器没有打开"));
        };
        let bytes = counter.dedicated_usage_bytes()?;
        Ok(bytes.map(|bytes| (bytes as f64 / 1024.0 / 1024.0) as f32))
    }

    /// D3DKMT 的独占显存占用，MB
    pub fn vram_used_mb_kmt(&self) -> Option<f32> {
        self.vram_kmt
            .as_ref()
            .and_then(|kmt| kmt.dedicated_usage_mb().ok())
    }

    /// D3DKMT 显存占用没有启用时的原因
    pub fn vram_kmt_error(&self) -> Option<&str> {
        self.vram_kmt_error.as_deref()
    }

    /// 独占显存占用，MB，来自 ADL 的 DedicatedVRAMUsage
    ///
    /// 与 LibreHardwareMonitor 0.9.6 的 GPU Memory Used 同一口径，单位就是 MB。
    pub fn vram_used_mb_adl(&self) -> Option<f32> {
        match self.vram_used_adl() {
            SensorReading::Value(value) => Some(value),
            _ => None,
        }
    }

    /// 独占显存占用，MB，来自性能计数器 GPU Adapter Memory 的 Dedicated Usage
    pub fn vram_used_mb_pdh(&mut self) -> Option<f32> {
        self.ensure_vram_counter();
        self.vram_used_pdh().ok().flatten()
    }

    /// 显卡的能力信息，用于自测输出
    pub fn capabilities(&self) -> String {
        format!(
            "adapter_index={} name={} udid={} pnp={} overdrive_supported={} overdrive_level={} pm_log_started={} pm_log_device={} od8_log={} vram_total_mb={:?} vram_kmt={} vram_counter={}",
            self.adapter_index,
            self.name,
            self.udid,
            self.pnp,
            self.overdrive_supported,
            self.overdrive_level,
            self.pm_log_started,
            self.pm_log_device,
            self.overdrive8_log_exists,
            self.vram_total_mb,
            match &self.vram_kmt {
                Some(_) => "已启用".to_string(),
                None => match &self.vram_kmt_error {
                    Some(reason) => format!("未启用({reason})"),
                    None => "未启用".to_string(),
                },
            },
            match &self.vram_counter_error {
                Some(e) => format!("失败({})", e.describe()),
                None => "正常".to_string(),
            }
        )
    }
}

impl Drop for GpuSensors {
    fn drop(&mut self) {
        unsafe {
            if self.pm_log_started {
                if let Some(stop) = self.adl.f_pm_log_stop {
                    stop(self.context, self.adapter_index, self.pm_log_device);
                }
            }
            if self.pm_log_device != 0 {
                if let Some(destroy) = self.adl.f_pm_log_device_destroy {
                    destroy(self.context, self.pm_log_device);
                }
            }
            (self.adl.f_main_control_destroy)(self.context);
        }
    }
}
