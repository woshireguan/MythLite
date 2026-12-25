//! PawnIO 用户态客户端：打开设备、装载签名模块、按函数名执行。
//!
//! 协议来自 LibreHardwareMonitor 的 `PawnIo` C# 客户端：
//! 设备路径固定为 `\\?\GLOBALROOT\Device\PawnIO`，`CreateFileW` 用读写权限打开；
//! `LoadBinary` 控制码装载签名模块，`Execute` 控制码按函数名调用模块里的 ioctl 函数。
//! `Execute` 的输入缓冲前 32 字节是 ASCII 函数名（最多 31 字节，其余补零），
//! 紧接着是 `i64` 数组；输出缓冲长度是 `out_len * 8` 字节，按实际读回字节数切分。

use std::ffi::c_void;

use windows_sys::Win32::Foundation::{
    CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows_sys::Win32::System::IO::DeviceIoControl;

/// PawnIO 设备路径。
pub const DEVICE_PATH: &str = r"\\?\GLOBALROOT\Device\PawnIO";

/// 设备类型位，与 PawnIO 驱动一致。
const DEVICE_TYPE: u32 = 41394u32 << 16;
const IOCTL_PIO_LOAD_BINARY: u32 = 0x821 << 2;
const IOCTL_PIO_EXECUTE_FN: u32 = 0x841 << 2;

const CONTROL_CODE_LOAD_BINARY: u32 = DEVICE_TYPE | IOCTL_PIO_LOAD_BINARY;
const CONTROL_CODE_EXECUTE: u32 = DEVICE_TYPE | IOCTL_PIO_EXECUTE_FN;

/// 函数名在输入缓冲里占用的字节数。
const FN_NAME_LENGTH: usize = 32;

/// 已打开的 PawnIO 设备句柄。一个句柄对应一份已装载的模块上下文，
/// 装载多个模块需要分别打开多个句柄。
pub struct PawnIo {
    handle: HANDLE,
}

impl PawnIo {
    /// 打开 PawnIO 设备。设备只允许 SYSTEM 与管理员访问，未提权会拿到 `0x80070005`。
    pub fn open() -> Result<PawnIo, String> {
        let path: Vec<u16> = DEVICE_PATH.encode_utf16().chain(std::iter::once(0)).collect();
        let handle = unsafe {
            CreateFileW(
                path.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                std::ptr::null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(format!(
                "打开 PawnIO 设备 {} 失败: {}",
                DEVICE_PATH,
                last_error_text()
            ));
        }
        Ok(PawnIo { handle })
    }

    /// 设备句柄是否仍然有效。
    pub fn is_open(&self) -> bool {
        self.handle != INVALID_HANDLE_VALUE && !self.handle.is_null()
    }

    /// 装载签名模块。模块内容必须原样传入，驱动会自己校验签名。
    pub fn load_module(&self, bin: &[u8]) -> Result<(), String> {
        if bin.is_empty() {
            return Err("装载模块失败: 模块内容为空".to_string());
        }
        let mut returned: u32 = 0;
        let ok = unsafe {
            DeviceIoControl(
                self.handle,
                CONTROL_CODE_LOAD_BINARY,
                bin.as_ptr() as *const c_void,
                bin.len() as u32,
                std::ptr::null_mut(),
                0,
                &mut returned,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(format!("装载 PawnIO 模块失败: {}", last_error_text()));
        }
        Ok(())
    }

    /// 调用模块里的 ioctl 函数。
    ///
    /// `input` 是函数参数数组，`out_len` 是输出参数的个数。
    /// 返回值长度由驱动实际写回的字节数决定，可能短于 `out_len`。
    pub fn execute(&self, name: &str, input: &[i64], out_len: usize) -> Result<Vec<i64>, String> {
        if name.is_empty() {
            return Err("执行 PawnIO 函数失败: 函数名为空".to_string());
        }
        if name.len() >= FN_NAME_LENGTH {
            return Err(format!(
                "执行 PawnIO 函数失败: 函数名 {} 超过 {} 字节",
                name,
                FN_NAME_LENGTH - 1
            ));
        }

        let mut request = vec![0u8; FN_NAME_LENGTH + input.len() * 8];
        request[..name.len()].copy_from_slice(name.as_bytes());
        for (index, value) in input.iter().enumerate() {
            let start = FN_NAME_LENGTH + index * 8;
            request[start..start + 8].copy_from_slice(&value.to_le_bytes());
        }

        let mut response = vec![0u8; out_len * 8];
        let mut empty = [0u8; 8];
        let (out_ptr, out_size) = if response.is_empty() {
            (empty.as_mut_ptr() as *mut c_void, 0u32)
        } else {
            (response.as_mut_ptr() as *mut c_void, response.len() as u32)
        };

        let mut returned: u32 = 0;
        let ok = unsafe {
            DeviceIoControl(
                self.handle,
                CONTROL_CODE_EXECUTE,
                request.as_ptr() as *const c_void,
                request.len() as u32,
                out_ptr,
                out_size,
                &mut returned,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(format!("执行 PawnIO 函数 {} 失败: {}", name, last_error_text()));
        }

        let count = (returned as usize) / 8;
        let mut values = Vec::with_capacity(count);
        for index in 0..count {
            let start = index * 8;
            let mut buffer = [0u8; 8];
            buffer.copy_from_slice(&response[start..start + 8]);
            values.push(i64::from_le_bytes(buffer));
        }
        Ok(values)
    }
}

impl Drop for PawnIo {
    fn drop(&mut self) {
        if self.is_open() {
            unsafe {
                CloseHandle(self.handle);
            }
        }
    }
}

fn last_error_text() -> String {
    std::io::Error::last_os_error().to_string()
}
