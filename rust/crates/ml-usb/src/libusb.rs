//! libusb-0.1 的最小 FFI 绑定。
//!
//! 设备 VID_345F&PID_9132 是复合设备，其中显示功能（MI_0003）由 oem39.inf 安装的
//! libusb0.sys 驱动，Windows 的 HID 类驱动（hidusb.sys）并没有接管这个接口，
//! 所以 Win32 HID API 与 WinUSB 都无法下发这里的命令通道。
//! libusb-0.1 通过 libusb0.sys 与设备通信，是这台机器上唯一被证实可用的通道。
//!
//! 结构体布局取自 libusb-0.1 的 usb.h：usb_bus / usb_device / usb_device_descriptor。

use std::ffi::c_void;
use std::os::raw::{c_char, c_int};
use std::ptr;

use windows_sys::Win32::Foundation::{GetLastError, HMODULE};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW};

/// libusb-0.1 里 usb.h 定义的 PATH_MAX 取值，usb_bus::dirname 与 usb_device::filename 都是这个长度。
pub const PATH_MAX: usize = 512;

pub type UsbDevHandle = *mut c_void;
pub type UsbDevicePtr = *mut c_void;
pub type UsbBusPtr = *mut c_void;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct UsbDeviceDescriptor {
    pub b_length: u8,
    pub b_descriptor_type: u8,
    pub bcd_usb: u16,
    pub b_device_class: u8,
    pub b_device_sub_class: u8,
    pub b_device_protocol: u8,
    pub b_max_packet_size0: u8,
    pub id_vendor: u16,
    pub id_product: u16,
    pub bcd_device: u16,
    pub i_manufacturer: u8,
    pub i_product: u8,
    pub i_serial_number: u8,
    pub b_num_configurations: u8,
}

#[repr(C)]
pub struct UsbConfigDescriptor {
    pub b_length: u8,
    pub b_descriptor_type: u8,
    pub b_total_length: u16,
    pub b_num_interfaces: u8,
    pub b_configuration_value: u8,
    pub i_configuration: u8,
    pub bm_attributes: u8,
    pub max_power: u8,
    pub interface: *mut UsbInterface,
    pub extra: *const u8,
    pub extralen: i32,
}

#[repr(C)]
pub struct UsbInterface {
    pub next: *mut UsbInterface,
    pub prev: *mut UsbInterface,
    pub num_altsetting: i32,
    pub altsetting: *mut UsbInterfaceAltsetting,
}

#[repr(C)]
pub struct UsbInterfaceAltsetting {
    pub b_interface_number: u8,
    pub b_alternate_setting: u8,
    pub b_num_endpoints: u8,
    pub b_interface_class: u8,
    pub b_interface_sub_class: u8,
    pub b_interface_protocol: u8,
    pub i_interface: u8,
    pub endpoint: *mut UsbEndpoint,
    pub extra: *const u8,
    pub extralen: i32,
}

#[repr(C)]
pub struct UsbEndpoint {
    pub b_endpoint_address: u8,
    pub bm_attributes: u8,
    pub w_max_packet_size: u16,
    pub b_interval: u8,
    pub b_refresh: u8,
    pub b_synch_address: u8,
    pub extra: *const u8,
    pub extralen: i32,
}

#[repr(C)]
pub struct UsbDevice {
    pub next: *mut UsbDevice,
    pub prev: *mut UsbDevice,
    pub filename: [u8; PATH_MAX],
    pub bus: *mut UsbBus,
    pub descriptor: UsbDeviceDescriptor,
    pub config: *mut c_void,
    pub dev: *mut c_void,
    pub devnum: u8,
    pub num_children: u8,
    pub children: *mut *mut UsbDevice,
}

#[repr(C)]
pub struct UsbBus {
    pub next: *mut UsbBus,
    pub prev: *mut UsbBus,
    pub dirname: [u8; PATH_MAX],
    pub devices: *mut UsbDevice,
    pub location: u32,
    pub root_dev: *mut UsbDevice,
}

/// libusb-0.1 的函数表。运行时从 libusb0.dll 解析，不做静态链接，
/// 这样机器上没装 libusb0 驱动时只是明确报错，而不是加载失败。
pub struct Api {
    pub usb_init: unsafe extern "system" fn(),
    pub usb_find_busses: unsafe extern "system" fn() -> c_int,
    pub usb_find_devices: unsafe extern "system" fn() -> c_int,
    pub usb_get_busses: unsafe extern "system" fn() -> UsbBusPtr,
    pub usb_open: unsafe extern "system" fn(UsbDevicePtr) -> UsbDevHandle,
    pub usb_close: unsafe extern "system" fn(UsbDevHandle) -> c_int,
    pub usb_set_configuration: unsafe extern "system" fn(UsbDevHandle, c_int) -> c_int,
    pub usb_claim_interface: unsafe extern "system" fn(UsbDevHandle, c_int) -> c_int,
    pub usb_release_interface: unsafe extern "system" fn(UsbDevHandle, c_int) -> c_int,
    pub usb_bulk_write: unsafe extern "system" fn(UsbDevHandle, c_int, *mut c_char, c_int, c_int) -> c_int,
    pub usb_interrupt_read: unsafe extern "system" fn(UsbDevHandle, c_int, *mut c_char, c_int, c_int) -> c_int,
    pub usb_control_msg: unsafe extern "system" fn(
        UsbDevHandle,
        c_int,
        c_int,
        c_int,
        c_int,
        *mut c_char,
        c_int,
        c_int,
    ) -> c_int,
    pub usb_strerror: unsafe extern "system" fn() -> *const c_char,
    /// 可选符号：取配置描述符。libusb-win32 里不一定带这个导出。
    pub usb_get_config_descriptor: Option<
        unsafe extern "system" fn(UsbDevicePtr, u8) -> *mut UsbConfigDescriptor,
    >,
}

unsafe impl Send for Api {}
unsafe impl Sync for Api {}

impl Api {
    /// 载入 libusb0.dll 并解析函数表。
    pub fn load() -> Result<Api, String> {
        // 先试系统目录下的完整路径，再试默认搜索路径里的同名文件。
        const LIB_PATHS: &[&str] = &["C:\\Windows\\System32\\libusb0.dll", "libusb0.dll"];
        let name = std::ptr::null_mut();
        let mut module: HMODULE = std::ptr::null_mut();
        let mut last_error = 0u32;
        for path in LIB_PATHS {
            let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
            unsafe {
                module = LoadLibraryExW(wide.as_ptr(), name, 0);
            }
            if !module.is_null() {
                break;
            }
            last_error = unsafe { GetLastError() };
        }
        unsafe {
            if module.is_null() {
                return Err(format!(
                    "载入 libusb0.dll 失败，错误码 {}。设备显示接口绑的是 libusb0.sys，没有这个 DLL 就无法与面板通信。",
                    last_error
                ));
            }
            let load = |symbol: &str| -> Result<*mut c_void, String> {
                let bytes = std::ffi::CString::new(symbol).unwrap();
                match GetProcAddress(module, bytes.as_ptr() as *const u8) {
                    Some(function) => Ok(function as *const () as *mut c_void),
                    None => Err(format!("libusb0.dll 里找不到符号 {}", symbol)),
                }
            };
            let api = Api {
                usb_init: std::mem::transmute(load("usb_init")?),
                usb_find_busses: std::mem::transmute(load("usb_find_busses")?),
                usb_find_devices: std::mem::transmute(load("usb_find_devices")?),
                usb_get_busses: std::mem::transmute(load("usb_get_busses")?),
                usb_open: std::mem::transmute(load("usb_open")?),
                usb_close: std::mem::transmute(load("usb_close")?),
                usb_set_configuration: std::mem::transmute(load("usb_set_configuration")?),
                usb_claim_interface: std::mem::transmute(load("usb_claim_interface")?),
                usb_release_interface: std::mem::transmute(load("usb_release_interface")?),
                usb_bulk_write: std::mem::transmute(load("usb_bulk_write")?),
                usb_interrupt_read: std::mem::transmute(load("usb_interrupt_read")?),
                usb_control_msg: std::mem::transmute(load("usb_control_msg")?),
                usb_strerror: std::mem::transmute(load("usb_strerror")?),
                usb_get_config_descriptor: match load("usb_get_config_descriptor") {
                    Ok(address) => Some(std::mem::transmute(address)),
                    Err(_) => None,
                },
            };
            (api.usb_init)();
            Ok(api)
        }
    }

    /// libusb-0.1 错误文本的原始字节。这台机器上它是本地化编码，直接转字符串会变成乱码。
    pub fn strerror_raw(&self) -> Vec<u8> {
        unsafe {
            let p = (self.usb_strerror)();
            if p.is_null() {
                return Vec::new();
            }
            let mut out = Vec::new();
            let mut cursor = p;
            while *cursor != 0 {
                out.push(*cursor as u8);
                cursor = cursor.add(1);
            }
            out
        }
    }

    /// libusb-0.1 的错误文本。
    pub fn strerror(&self) -> String {
        unsafe {
            let p = (self.usb_strerror)();
            if p.is_null() {
                String::new()
            } else {
                std::ffi::CStr::from_ptr(p).to_string_lossy().into_owned()
            }
        }
    }

    /// 枚举总线上的全部设备，返回 (设备指针, 实例路径) 列表。
    pub fn enumerate(&self) -> Result<Vec<(UsbDevicePtr, String)>, String> {
        unsafe {
            (self.usb_find_busses)();
            (self.usb_find_devices)();
            let mut out = Vec::new();
            let mut bus = (self.usb_get_busses)() as *mut UsbBus;
            while !bus.is_null() {
                let mut dev = (*bus).devices;
                while !dev.is_null() {
                    let filename = bytes_to_string(&(*dev).filename);
                    out.push((dev as UsbDevicePtr, filename));
                    dev = (*dev).next;
                }
                bus = (*bus).next;
            }
            Ok(out)
        }
    }

    /// 读取完整的设备描述符。这份描述符是 libusb 枚举时缓存下来的，读它不产生任何 USB 事务。
    pub fn device_descriptor(&self, dev: UsbDevicePtr) -> UsbDeviceDescriptor {
        unsafe { (*(dev as *const UsbDevice)).descriptor }
    }

    /// 取配置描述符。返回 None 表示这个 libusb 版本不带该导出，或者设备没打开过。
    pub fn config_descriptor(&self, dev: UsbDevicePtr) -> Option<*mut UsbConfigDescriptor> {
        let function = self.usb_get_config_descriptor?;
        let pointer = unsafe { function(dev, 0) };
        if pointer.is_null() {
            None
        } else {
            Some(pointer)
        }
    }

    /// 读取设备描述符里的 VID/PID。
    pub fn device_ids(&self, dev: UsbDevicePtr) -> (u16, u16) {
        unsafe {
            let d = &*(dev as *const UsbDevice);
            (d.descriptor.id_vendor, d.descriptor.id_product)
        }
    }

    /// 打开设备句柄。
    pub fn open(&self, dev: UsbDevicePtr) -> Result<UsbDevHandle, String> {
        unsafe {
            let handle = (self.usb_open)(dev);
            if handle.is_null() {
                Err(format!("usb_open 失败: {}", self.strerror()))
            } else {
                Ok(handle)
            }
        }
    }

    pub fn close(&self, handle: UsbDevHandle) {
        unsafe {
            (self.usb_close)(handle);
        }
    }

    pub fn set_configuration(&self, handle: UsbDevHandle, configuration: c_int) -> Result<(), String> {
        let rc = unsafe { (self.usb_set_configuration)(handle, configuration) };
        if rc < 0 {
            Err(format!("usb_set_configuration({}) 失败 rc={} {}", configuration, rc, self.strerror()))
        } else {
            Ok(())
        }
    }

    pub fn claim_interface(&self, handle: UsbDevHandle, interface: c_int) -> Result<(), String> {
        let rc = unsafe { (self.usb_claim_interface)(handle, interface) };
        if rc < 0 {
            Err(format!("usb_claim_interface({}) 失败 rc={} {}", interface, rc, self.strerror()))
        } else {
            Ok(())
        }
    }

    pub fn release_interface(&self, handle: UsbDevHandle, interface: c_int) {
        unsafe {
            (self.usb_release_interface)(handle, interface);
        }
    }

    /// 控制传输。request_type 决定方向：0x21 是主机到设备的 SET_REPORT，
    /// 0xA1 是设备到主机的 GET_REPORT。
    pub fn control_msg(
        &self,
        handle: UsbDevHandle,
        request_type: u8,
        request: u8,
        value: u16,
        index: u16,
        data: &mut [u8],
        timeout_ms: u32,
    ) -> Result<usize, String> {
        let rc = unsafe {
            (self.usb_control_msg)(
                handle,
                request_type as c_int,
                request as c_int,
                value as c_int,
                index as c_int,
                data.as_mut_ptr() as *mut c_char,
                data.len() as c_int,
                timeout_ms as c_int,
            )
        };
        if rc < 0 {
            Err(format!(
                "控制传输失败 rt=0x{:02X} req=0x{:02X} val=0x{:04X} rc={} {}",
                request_type,
                request,
                value,
                rc,
                self.strerror()
            ))
        } else {
            Ok(rc as usize)
        }
    }

    /// 批量写。endpoint 是带方向位的端点地址，批量输出端点的最高位为 0。
    pub fn bulk_write(
        &self,
        handle: UsbDevHandle,
        endpoint: u8,
        data: &mut [u8],
        timeout_ms: u32,
    ) -> Result<usize, String> {
        let rc = unsafe {
            (self.usb_bulk_write)(
                handle,
                endpoint as c_int,
                data.as_mut_ptr() as *mut c_char,
                data.len() as c_int,
                timeout_ms as c_int,
            )
        };
        if rc < 0 {
            Err(format!("批量写失败 ep=0x{:02X} rc={} {}", endpoint, rc, self.strerror()))
        } else {
            Ok(rc as usize)
        }
    }

    /// 中断读。endpoint 是带方向位的端点地址，中断输入端点的最高位为 1。
    /// 读不到数据时 libusb 返回负数，这里照实报错，不当成零字节成功。
    pub fn interrupt_read(
        &self,
        handle: UsbDevHandle,
        endpoint: u8,
        data: &mut [u8],
        timeout_ms: u32,
    ) -> Result<usize, String> {
        let rc = unsafe {
            (self.usb_interrupt_read)(
                handle,
                endpoint as c_int,
                data.as_mut_ptr() as *mut c_char,
                data.len() as c_int,
                timeout_ms as c_int,
            )
        };
        if rc < 0 {
            Err(format!(
                "中断读失败 ep=0x{:02X} rc={} {}",
                endpoint,
                rc,
                self.strerror()
            ))
        } else {
            Ok(rc as usize)
        }
    }
}

fn bytes_to_string(raw: &[u8; PATH_MAX]) -> String {
    let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
    String::from_utf8_lossy(&raw[..end]).into_owned()
}

/// 句柄用不到时把空指针清掉，避免误用。
pub fn null_handle() -> UsbDevHandle {
    ptr::null_mut()
}
