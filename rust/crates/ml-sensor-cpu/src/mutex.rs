//! 与 LibreHardwareMonitor 共用的命名互斥量，避免两个程序同时抢占 ISA / PCI 总线。

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0};
use windows_sys::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};

/// LHM 使用的 ISA 总线互斥量名。
pub const ISA_BUS_MUTEX: &str = "Global\\Access_ISABUS.HTP.Method";
/// LHM 使用的 PCI 总线互斥量名。
pub const PCI_BUS_MUTEX: &str = "Global\\Access_PCI";

/// 命名互斥量。创建失败时退化成无锁访问，不会让程序起不来。
pub struct NamedMutex {
    handle: HANDLE,
}

impl NamedMutex {
    /// 打开或创建命名互斥量。返回 `None` 表示系统拒绝了访问。
    pub fn open(name: &str) -> Option<NamedMutex> {
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        let handle = unsafe { CreateMutexW(std::ptr::null(), 0, wide.as_ptr()) };
        if handle.is_null() {
            None
        } else {
            Some(NamedMutex { handle })
        }
    }

    /// 等待互斥量。返回 `false` 表示超时或等待失败。
    pub fn lock(&self, timeout_ms: u32) -> bool {
        let result = unsafe { WaitForSingleObject(self.handle, timeout_ms) };
        result == WAIT_OBJECT_0 || result == WAIT_ABANDONED
    }

    /// 释放互斥量。
    pub fn unlock(&self) {
        unsafe {
            ReleaseMutex(self.handle);
        }
    }
}

impl Drop for NamedMutex {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.handle);
        }
    }
}