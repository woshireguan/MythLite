//! AMD Display Library（ADL）动态加载层：按需解析导出函数，dll 缺失或函数缺失时明确报错
//!
//! 对照实现：LibreHardwareMonitor 0.9.6 的 Hardware/Gpu/AmdGpu.cs、AmdGpuGroup.cs
//! 与 Interop/AtiAdlxx.cs，结构体布局与函数原型均以该源码为准。
use std::ffi::c_void;
use std::mem;

use windows_sys::Win32::Foundation::{FreeLibrary, GetLastError, HMODULE};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;

/// ADL 调用成功
pub const ADL_OK: i32 = 0;
/// ATI/AMD 的 PCI 厂商 ID
pub const ATI_VENDOR_ID: i32 = 0x1002;
/// ADL 结构体里定长字符串的长度
pub const ADL_MAX_PATH: usize = 256;
/// ADL 电源管理日志支持的传感器上限
pub const ADL_PMLOG_MAX_SENSORS: usize = 256;

/// ADL 分配内部结构用的回调原型
pub type AdlMainMemoryAlloc = unsafe extern "system" fn(i32) -> *mut c_void;

type FnMainControlCreate = unsafe extern "system" fn(AdlMainMemoryAlloc, i32, *mut isize) -> i32;
type FnMainControlDestroy = unsafe extern "system" fn(isize) -> i32;
type FnNumberOfAdaptersGet = unsafe extern "system" fn(isize, *mut i32) -> i32;
type FnAdapterInfoGet = unsafe extern "system" fn(isize, *mut c_void, i32) -> i32;
type FnGcnAsicInfoGet = unsafe extern "system" fn(isize, i32, *mut AdlGcnInfo) -> i32;
type FnOverdriveCaps = unsafe extern "system" fn(isize, i32, *mut i32, *mut i32, *mut i32) -> i32;
type FnOverdrive6CapabilitiesGet =
    unsafe extern "system" fn(isize, i32, *mut AdlOd6Capabilities) -> i32;
type FnOverdrive5OdParametersGet =
    unsafe extern "system" fn(isize, i32, *mut AdlOdParameters) -> i32;
type FnOverdrive5CurrentActivityGet =
    unsafe extern "system" fn(isize, i32, *mut AdlPmActivity) -> i32;
type FnOverdrive5TemperatureGet =
    unsafe extern "system" fn(isize, i32, i32, *mut AdlTemperature) -> i32;
type FnOverdriveNTemperatureGet = unsafe extern "system" fn(isize, i32, i32, *mut i32) -> i32;
type FnOverdrive5FanSpeedGet =
    unsafe extern "system" fn(isize, i32, i32, *mut AdlFanSpeedValue) -> i32;
type FnOverdrive6CurrentPowerGet = unsafe extern "system" fn(isize, i32, i32, *mut i32) -> i32;
type FnAdapterMemoryInfoX4Get =
    unsafe extern "system" fn(isize, i32, *mut AdlMemoryInfoX4) -> i32;
type FnAdapterDedicatedVramUsageGet = unsafe extern "system" fn(isize, i32, *mut i32) -> i32;
type FnPmLogSupportGet = unsafe extern "system" fn(isize, i32, *mut AdlPmLogSupportInfo) -> i32;
type FnPmLogStart =
    unsafe extern "system" fn(isize, i32, *mut AdlPmLogStartInput, *mut AdlPmLogStartOutput, u32) -> i32;
type FnPmLogStop = unsafe extern "system" fn(isize, i32, u32) -> i32;
type FnPmLogDeviceCreate = unsafe extern "system" fn(isize, i32, *mut u32) -> i32;
type FnPmLogDeviceDestroy = unsafe extern "system" fn(isize, u32) -> i32;
type FnNewQueryPmLogDataGet =
    unsafe extern "system" fn(isize, i32, *mut AdlPmLogDataOutput) -> i32;

/// ADL 适配器信息，字段顺序与 AtiAdlxx.ADLAdapterInfo 一致
#[repr(C)]
#[derive(Clone, Copy)]
pub struct AdlAdapterInfo {
    pub size: i32,
    pub adapter_index: i32,
    pub udid: [u8; ADL_MAX_PATH],
    pub bus_number: i32,
    pub device_number: i32,
    pub function_number: i32,
    pub vendor_id: i32,
    pub adapter_name: [u8; ADL_MAX_PATH],
    pub display_name: [u8; ADL_MAX_PATH],
    pub present: i32,
    pub exist: i32,
    pub driver_path: [u8; ADL_MAX_PATH],
    pub driver_path_ext: [u8; ADL_MAX_PATH],
    pub pnp_string: [u8; ADL_MAX_PATH],
    pub os_display_index: i32,
}

/// ASIC 家族信息
#[repr(C)]
pub struct AdlGcnInfo {
    pub cu_count: i32,
    pub tex_count: i32,
    pub rop_count: i32,
    pub asic_family_id: i32,
    pub asic_revision_id: i32,
}

/// Overdrive 参数区间
#[repr(C)]
pub struct AdlOdParameterRange {
    pub min: i32,
    pub max: i32,
    pub step: i32,
}

/// Overdrive 参数
#[repr(C)]
pub struct AdlOdParameters {
    pub size: i32,
    pub number_of_performance_levels: i32,
    pub activity_reporting_supported: i32,
    pub discrete_performance_levels: i32,
    pub reserved: i32,
    pub engine_clock: AdlOdParameterRange,
    pub memory_clock: AdlOdParameterRange,
    pub vddc: AdlOdParameterRange,
}

/// Overdrive 6 能力
#[repr(C)]
pub struct AdlOd6Capabilities {
    pub capabilities: i32,
    pub supported_states: i32,
    pub number_of_performance_levels: i32,
    pub engine_clock_range: AdlOdParameterRange,
    pub memory_clock_range: AdlOdParameterRange,
    pub ext_value: i32,
    pub ext_mask: i32,
}

/// 当前活动状态，核心频率与显存频率都从这里读
#[repr(C)]
pub struct AdlPmActivity {
    pub size: i32,
    pub engine_clock: i32,
    pub memory_clock: i32,
    pub vddc: i32,
    pub activity_percent: i32,
    pub current_performance_level: i32,
    pub current_bus_speed: i32,
    pub current_bus_lanes: i32,
    pub maximum_bus_lanes: i32,
    pub reserved: i32,
}

/// 温度，单位是毫摄氏度
#[repr(C)]
pub struct AdlTemperature {
    pub size: i32,
    pub temperature: i32,
}

/// 风扇转速与百分比
#[repr(C)]
pub struct AdlFanSpeedValue {
    pub size: i32,
    pub speed_type: i32,
    pub fan_speed: i32,
    pub flags: i32,
}

/// 显存信息
#[repr(C)]
pub struct AdlMemoryInfoX4 {
    pub memory_size: i64,
    pub memory_type: [u8; ADL_MAX_PATH],
    pub memory_bandwidth: i64,
    pub hyper_memory_size: i64,
    pub invisible_memory_size: i64,
    pub visible_memory_size: i64,
    pub vram_vendor_rev_id: i64,
    pub memory_bandwidth_x2: i64,
    pub memory_bit_rate_x2: i64,
}

/// 电源管理日志支持的传感器列表
#[repr(C)]
pub struct AdlPmLogSupportInfo {
    pub us_sensors: [u16; ADL_PMLOG_MAX_SENSORS],
    pub i_reserved: [i32; 16],
}

/// 电源管理日志启动参数
#[repr(C)]
pub struct AdlPmLogStartInput {
    pub us_sensors: [u16; ADL_PMLOG_MAX_SENSORS],
    pub ul_sample_rate: u32,
    pub i_reserved: [i32; 15],
}

/// 电源管理日志输出，指向日志数据所在地址
#[repr(C)]
pub struct AdlPmLogStartOutput {
    pub p_logging_address: *mut c_void,
}

/// 电源管理日志数据，逐项是（传感器编号，数值）
#[repr(C)]
pub struct AdlPmLogData {
    pub ul_version: u32,
    pub ul_active_sample_rate: u32,
    pub ul_last_updated: u64,
    pub ul_values: [u32; ADL_PMLOG_MAX_SENSORS * 2],
    pub ul_reserved: [u32; 256],
}

/// 单个传感器的采集结果
#[repr(C)]
#[derive(Clone, Copy)]
pub struct AdlSingleSensorData {
    pub supported: i32,
    pub value: i32,
}

/// 电源管理日志的整块输出
#[repr(C)]
pub struct AdlPmLogDataOutput {
    pub size: i32,
    pub sensors: [AdlSingleSensorData; ADL_PMLOG_MAX_SENSORS],
}

/// ADL 句柄与已解析的导出函数
pub struct Adl {
    module: HMODULE,
    pub f_main_control_create: FnMainControlCreate,
    pub f_main_control_destroy: FnMainControlDestroy,
    pub f_number_of_adapters_get: FnNumberOfAdaptersGet,
    pub f_adapter_info_get: FnAdapterInfoGet,
    pub f_gcn_asic_info_get: Option<FnGcnAsicInfoGet>,
    pub f_overdrive_caps: Option<FnOverdriveCaps>,
    pub f_overdrive6_capabilities_get: Option<FnOverdrive6CapabilitiesGet>,
    pub f_overdrive5_od_parameters_get: Option<FnOverdrive5OdParametersGet>,
    pub f_overdrive5_current_activity_get: Option<FnOverdrive5CurrentActivityGet>,
    pub f_overdrive5_temperature_get: Option<FnOverdrive5TemperatureGet>,
    pub f_overdrive_n_temperature_get: Option<FnOverdriveNTemperatureGet>,
    pub f_overdrive5_fan_speed_get: Option<FnOverdrive5FanSpeedGet>,
    pub f_overdrive6_current_power_get: Option<FnOverdrive6CurrentPowerGet>,
    pub f_adapter_memory_info_x4_get: Option<FnAdapterMemoryInfoX4Get>,
    pub f_adapter_dedicated_vram_usage_get: Option<FnAdapterDedicatedVramUsageGet>,
    pub f_pm_log_support_get: Option<FnPmLogSupportGet>,
    pub f_pm_log_start: Option<FnPmLogStart>,
    pub f_pm_log_stop: Option<FnPmLogStop>,
    pub f_pm_log_device_create: Option<FnPmLogDeviceCreate>,
    pub f_pm_log_device_destroy: Option<FnPmLogDeviceDestroy>,
    pub f_new_query_pm_log_data_get: Option<FnNewQueryPmLogDataGet>,
}

impl Drop for Adl {
    fn drop(&mut self) {
        unsafe {
            FreeLibrary(self.module);
        }
    }
}

/// 取出定长字符串里第一个 NUL 之前的部分
fn cstr_field(raw: &[u8; ADL_MAX_PATH]) -> String {
    let end = raw.iter().position(|b| *b == 0).unwrap_or(raw.len());
    String::from_utf8_lossy(&raw[..end]).trim().to_string()
}

/// 取系统目录下某个 dll 的完整路径，避免从当前工作目录加载同名文件
fn system_dll_path(name: &str) -> Option<Vec<u16>> {
    let mut buf = [0u16; 260];
    let len = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) };
    if len == 0 || len as usize >= buf.len() {
        return None;
    }
    let mut path: Vec<u16> = buf[..len as usize].to_vec();
    path.push('\\' as u16);
    path.extend(name.encode_utf16());
    path.push(0);
    Some(path)
}

/// 从已加载的模块里取导出函数，取不到返回 None
unsafe fn symbol<T: Copy>(module: HMODULE, name: &[u8]) -> Option<T> {
    let addr = GetProcAddress(module, name.as_ptr())?;
    // 导出地址与目标函数原型都是指针大小，按位复制即可
    Some(mem::transmute_copy(&addr))
}

impl Adl {
    /// 加载 atiadlxx.dll 并解析导出函数
    pub fn open() -> Result<Adl, String> {
        let path = system_dll_path("atiadlxx.dll")
            .ok_or_else(|| "取系统目录失败，无法定位 atiadlxx.dll".to_string())?;
        let module = unsafe { LoadLibraryW(path.as_ptr()) };
        if module.is_null() {
            return Err(format!(
                "加载 atiadlxx.dll 失败，GetLastError={}",
                unsafe { GetLastError() }
            ));
        }

        unsafe {
            let main_control_create: FnMainControlCreate = symbol(module, b"ADL2_Main_Control_Create\0")
                .ok_or("atiadlxx.dll 缺少 ADL2_Main_Control_Create")?;
            let main_control_destroy: FnMainControlDestroy =
                symbol(module, b"ADL2_Main_Control_Destroy\0")
                    .ok_or("atiadlxx.dll 缺少 ADL2_Main_Control_Destroy")?;
            let number_of_adapters_get: FnNumberOfAdaptersGet =
                symbol(module, b"ADL2_Adapter_NumberOfAdapters_Get\0")
                    .ok_or("atiadlxx.dll 缺少 ADL2_Adapter_NumberOfAdapters_Get")?;
            let adapter_info_get: FnAdapterInfoGet =
                symbol(module, b"ADL2_Adapter_AdapterInfo_Get\0")
                    .ok_or("atiadlxx.dll 缺少 ADL2_Adapter_AdapterInfo_Get")?;

            Ok(Adl {
                module,
                f_main_control_create: main_control_create,
                f_main_control_destroy: main_control_destroy,
                f_number_of_adapters_get: number_of_adapters_get,
                f_adapter_info_get: adapter_info_get,
                f_gcn_asic_info_get: symbol(module, b"ADL2_GcnAsicInfo_Get\0"),
                f_overdrive_caps: symbol(module, b"ADL2_Overdrive_Caps\0"),
                f_overdrive6_capabilities_get: symbol(
                    module,
                    b"ADL2_Overdrive6_Capabilities_Get\0",
                ),
                f_overdrive5_od_parameters_get: symbol(
                    module,
                    b"ADL2_Overdrive5_ODParameters_Get\0",
                ),
                f_overdrive5_current_activity_get: symbol(
                    module,
                    b"ADL2_Overdrive5_CurrentActivity_Get\0",
                ),
                f_overdrive5_temperature_get: symbol(
                    module,
                    b"ADL2_Overdrive5_Temperature_Get\0",
                ),
                f_overdrive_n_temperature_get: symbol(
                    module,
                    b"ADL2_OverdriveN_Temperature_Get\0",
                ),
                f_overdrive5_fan_speed_get: symbol(
                    module,
                    b"ADL2_Overdrive5_FanSpeed_Get\0",
                ),
                f_overdrive6_current_power_get: symbol(
                    module,
                    b"ADL2_Overdrive6_CurrentPower_Get\0",
                ),
                f_adapter_memory_info_x4_get: symbol(
                    module,
                    b"ADL2_Adapter_MemoryInfoX4_Get\0",
                ),
                f_adapter_dedicated_vram_usage_get: symbol(
                    module,
                    b"ADL2_Adapter_DedicatedVRAMUsage_Get\0",
                ),
                f_pm_log_support_get: symbol(module, b"ADL2_Adapter_PMLog_Support_Get\0"),
                f_pm_log_start: symbol(module, b"ADL2_Adapter_PMLog_Start\0"),
                f_pm_log_stop: symbol(module, b"ADL2_Adapter_PMLog_Stop\0"),
                f_pm_log_device_create: symbol(module, b"ADL2_Device_PMLog_Device_Create\0"),
                f_pm_log_device_destroy: symbol(module, b"ADL2_Device_PMLog_Device_Destroy\0"),
                f_new_query_pm_log_data_get: symbol(
                    module,
                    b"ADL2_New_QueryPMLogData_Get\0",
                ),
            })
        }
    }
}

impl AdlAdapterInfo {
    /// 适配器名称
    pub fn name(&self) -> String {
        cstr_field(&self.adapter_name)
    }

    /// 唯一标识，AMDKernel 驱动下形如 PCI_VEN_1002&DEV_73BF
    pub fn udid(&self) -> String {
        cstr_field(&self.udid)
    }

    /// PNP 字符串
    pub fn pnp_string(&self) -> String {
        cstr_field(&self.pnp_string)
    }

    /// ADL 在 Windows 上给的厂商 ID 不可靠，从 UDID 里重新解析
    pub fn vendor_id_fixed(&self) -> i32 {
        let udid = self.udid();
        if let Some(pos) = udid.to_uppercase().find("PCI_VEN_") {
            let rest = &udid[pos + 8..];
            let hex: String = rest
                .chars()
                .take_while(|c| c.is_ascii_hexdigit())
                .collect();
            if !hex.is_empty() {
                if let Ok(v) = i32::from_str_radix(&hex, 16) {
                    return v;
                }
            }
        }
        self.vendor_id
    }
}
