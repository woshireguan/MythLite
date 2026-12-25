//! 画布底板：32 位 DIB 位图
//!
//! 文字由 GDI+ 直接画进这块内存，其余图元由 Rust 直接写像素。
//! 像素缓冲可以来自进程私有堆，也可以来自页文件映射段：
//! 后者把 480×480×4 字节像素放进页面文件支持的段里，进程私有内存不再为像素缓冲付费，
//! 也不会像磁盘文件映射那样持续把改动的页写回磁盘。

use std::ffi::c_void;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HDC, HBITMAP, HGDIOBJ,
};
use windows_sys::Win32::System::Memory::{CreateFileMappingW, PAGE_READWRITE};

/// 画布底板：一块自上而下的 32 位位图并挂到内存 DC 上
pub struct Surface {
    pub dc: HDC,
    dib: HBITMAP,
    old: HGDIOBJ,
    /// 页文件映射画布用的段句柄，私有堆画布为 null
    mapping: HANDLE,
    pub bits: *mut u8,
    pub w: usize,
    pub h: usize,
}

fn bitmap_info(w: usize, h: usize) -> BITMAPINFO {
    let mut bmi: BITMAPINFO = unsafe { std::mem::zeroed() };
    bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    bmi.bmiHeader.biWidth = w as i32;
    // 高度取负值表示像素自上而下排列，和帧缓冲的行序一致
    bmi.bmiHeader.biHeight = -(h as i32);
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB;
    bmi
}

/// 把一块 DIB 位图挂到新建的内存 DC 上
fn attach(w: usize, h: usize, section: HANDLE) -> Result<Surface, String> {
    let bmi = bitmap_info(w, h);
    let dc = unsafe { CreateCompatibleDC(std::ptr::null_mut()) };
    if dc.is_null() {
        return Err("创建内存 DC 失败".to_string());
    }
    let mut bits: *mut c_void = std::ptr::null_mut();
    let dib = unsafe { CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, section, 0) };
    if dib.is_null() {
        let error = std::io::Error::last_os_error();
        unsafe { DeleteDC(dc) };
        return Err(format!("创建 DIB 位图失败: {error}"));
    }
    let old = unsafe { SelectObject(dc, dib as HGDIOBJ) };
    Ok(Surface {
        dc,
        dib,
        old,
        mapping: std::ptr::null_mut(),
        bits: bits as *mut u8,
        w,
        h,
    })
}

impl Surface {
    /// 建一块 32 位位图并挂到内存 DC 上，像素缓冲在进程私有堆里
    pub fn new(w: usize, h: usize) -> Surface {
        match attach(w, h, std::ptr::null_mut()) {
            Ok(surface) => surface,
            Err(message) => panic!("{message}"),
        }
    }

    /// 建一块 32 位位图，像素缓冲来自页文件映射段
    pub fn new_shared(w: usize, h: usize) -> Result<Surface, String> {
        let bytes = (w * h * 4) as u64;
        let mapping = unsafe {
            CreateFileMappingW(
                (-1isize) as HANDLE,
                std::ptr::null(),
                PAGE_READWRITE,
                (bytes >> 32) as u32,
                (bytes & 0xFFFF_FFFF) as u32,
                std::ptr::null(),
            )
        };
        if mapping.is_null() {
            let error = std::io::Error::last_os_error();
            return Err(format!("创建画布页文件映射段失败: {error}"));
        }
        match attach(w, h, mapping) {
            Ok(mut surface) => {
                surface.mapping = mapping;
                Ok(surface)
            }
            Err(message) => {
                unsafe { CloseHandle(mapping) };
                Err(message)
            }
        }
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            DeleteObject(self.dib as HGDIOBJ);
            DeleteDC(self.dc);
            if !self.mapping.is_null() {
                CloseHandle(self.mapping);
            }
        }
    }
}
