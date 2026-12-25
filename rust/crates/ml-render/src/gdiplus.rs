//! GDI+ 文字绘制
//!
//! C# 版用 GDI+ 的 DrawString 画字，字形光栅化、字距调整与首尾留白都由 GDI+ 决定。
//! Rust 版通过 FFI 调用同一套接口，保证与 C# 版逐像素一致；
//! 排版位置、颜色与画面合成仍由 Rust 计算。
//!
//! 绘制参数与 C# 版一致：AntiAliasGridFit、SmoothingMode.None、
//! PixelOffsetMode.Half、InterpolationMode.NearestNeighbor。
//!
//! 界面自带的 Rajdhani 没有装到系统，按 C# 版 PrivateFontCollection 的做法
//! 登记成 GDI+ 私有字体集合，再从集合里取字体族。
//!
//! GNU 工具链没有 gdiplus 的导入库，这里运行时加载 DLL 再取函数地址。

use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use windows_sys::Win32::Graphics::Gdi::HDC;
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

/// GDI+ 的对象类型
pub type GpGraphics = c_void;
pub type GpFont = c_void;
pub type GpFontFamily = c_void;
pub type GpFontCollection = c_void;
pub type GpBrush = c_void;
pub type GpSolidFill = c_void;
pub type GpStringFormat = c_void;

/// GDI+ 的状态码，0 表示成功
pub type GpStatus = i32;

/// TextRenderingHint.AntiAliasGridFit
const HINT_ANTI_ALIAS_GRID_FIT: i32 = 3;
/// SmoothingMode.None
const SMOOTHING_NONE: i32 = 0;
/// PixelOffsetMode.Half
const PIXEL_OFFSET_HALF: i32 = 4;
/// InterpolationMode.NearestNeighbor
const INTERPOLATION_NEAREST: i32 = 5;
/// UnitPixel
const UNIT_PIXEL: i32 = 2;
/// StringAlignment.Center
const ALIGN_CENTER: i32 = 1;
/// FontStyle.Regular / Bold
const STYLE_REGULAR: i32 = 0;
const STYLE_BOLD: i32 = 1;

/// GDI+ 里的矩形
#[repr(C)]
#[derive(Clone, Copy)]
pub struct RectF {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// gdiplus.dll 里要用到的入口
struct Api {
    create_from_hdc: unsafe extern "system" fn(HDC, *mut *mut GpGraphics) -> GpStatus,
    delete_graphics: unsafe extern "system" fn(*mut GpGraphics) -> GpStatus,
    set_text_rendering_hint: unsafe extern "system" fn(*mut GpGraphics, i32) -> GpStatus,
    set_smoothing_mode: unsafe extern "system" fn(*mut GpGraphics, i32) -> GpStatus,
    set_pixel_offset_mode: unsafe extern "system" fn(*mut GpGraphics, i32) -> GpStatus,
    set_interpolation_mode: unsafe extern "system" fn(*mut GpGraphics, i32) -> GpStatus,
    create_font_family_from_name:
        unsafe extern "system" fn(*mut u16, *mut c_void, *mut *mut GpFontFamily) -> GpStatus,
    delete_font_family: unsafe extern "system" fn(*mut GpFontFamily) -> GpStatus,
    create_font: unsafe extern "system" fn(
        *mut GpFontFamily,
        f32,
        i32,
        i32,
        *mut *mut GpFont,
    ) -> GpStatus,
    delete_font: unsafe extern "system" fn(*mut GpFont) -> GpStatus,
    create_solid_fill: unsafe extern "system" fn(u32, *mut *mut GpSolidFill) -> GpStatus,
    draw_string: unsafe extern "system" fn(
        *mut GpGraphics,
        *const u16,
        i32,
        *mut GpFont,
        *const RectF,
        *const GpStringFormat,
        *mut GpBrush,
    ) -> GpStatus,
    measure_string: unsafe extern "system" fn(
        *mut GpGraphics,
        *const u16,
        i32,
        *mut GpFont,
        *const RectF,
        *const GpStringFormat,
        *mut RectF,
        *mut i32,
        *mut i32,
    ) -> GpStatus,
    create_string_format:
        unsafe extern "system" fn(i32, u32, *mut *mut GpStringFormat) -> GpStatus,
    set_string_format_align: unsafe extern "system" fn(*mut GpStringFormat, i32) -> GpStatus,
    set_string_format_line_align: unsafe extern "system" fn(*mut GpStringFormat, i32) -> GpStatus,
    startup: unsafe extern "system" fn(
        *mut usize,
        *const StartupInput,
        *mut StartupOutput,
    ) -> GpStatus,
    new_private_font_collection: unsafe extern "system" fn(*mut *mut GpFontCollection) -> GpStatus,
    delete_private_font_collection:
        unsafe extern "system" fn(*mut *mut GpFontCollection) -> GpStatus,
    private_add_font_file: unsafe extern "system" fn(*mut GpFontCollection, *const u16) -> GpStatus,
    get_family_name: unsafe extern "system" fn(*const GpFontFamily, *mut u16, u32) -> GpStatus,
}

/// GdiplusStartup 的输入结构
#[repr(C)]
struct StartupInput {
    gdiplus_version: u32,
    debug_event_callback: *mut c_void,
    suppress_background_thread: i32,
    suppress_external_codecs: i32,
}

/// GdiplusStartup 的输出结构
#[repr(C)]
struct StartupOutput {
    gdiplus_version: u32,
    token: usize,
    gdiplus_thread_count: usize,
}

/// 取 gdiplus.dll 里的入口地址
fn load_api() -> Api {
    unsafe {
        let mut dll: Vec<u16> = "gdiplus.dll".encode_utf16().collect();
        dll.push(0);
        let module = LoadLibraryW(dll.as_ptr());
        assert!(!module.is_null(), "加载 gdiplus.dll 失败");
        let f = |name: &str| -> *const c_void {
            let mut s: Vec<u8> = name.as_bytes().to_vec();
            s.push(0);
            match GetProcAddress(module, s.as_ptr()) {
                Some(p) => std::mem::transmute(p),
                None => panic!("gdiplus.dll 里找不到 {}", name),
            }
        };
        Api {
            create_from_hdc: std::mem::transmute(f("GdipCreateFromHDC")),
            delete_graphics: std::mem::transmute(f("GdipDeleteGraphics")),
            set_text_rendering_hint: std::mem::transmute(f("GdipSetTextRenderingHint")),
            set_smoothing_mode: std::mem::transmute(f("GdipSetSmoothingMode")),
            set_pixel_offset_mode: std::mem::transmute(f("GdipSetPixelOffsetMode")),
            set_interpolation_mode: std::mem::transmute(f("GdipSetInterpolationMode")),
            create_font_family_from_name: std::mem::transmute(f("GdipCreateFontFamilyFromName")),
            delete_font_family: std::mem::transmute(f("GdipDeleteFontFamily")),
            create_font: std::mem::transmute(f("GdipCreateFont")),
            delete_font: std::mem::transmute(f("GdipDeleteFont")),
            create_solid_fill: std::mem::transmute(f("GdipCreateSolidFill")),
            draw_string: std::mem::transmute(f("GdipDrawString")),
            measure_string: std::mem::transmute(f("GdipMeasureString")),
            create_string_format: std::mem::transmute(f("GdipCreateStringFormat")),
            set_string_format_align: std::mem::transmute(f("GdipSetStringFormatAlign")),
            set_string_format_line_align: std::mem::transmute(f("GdipSetStringFormatLineAlign")),
            startup: std::mem::transmute(f("GdiplusStartup")),
            new_private_font_collection: std::mem::transmute(f("GdipNewPrivateFontCollection")),
            delete_private_font_collection:
                std::mem::transmute(f("GdipDeletePrivateFontCollection")),
            private_add_font_file: std::mem::transmute(f("GdipPrivateAddFontFile")),
            get_family_name: std::mem::transmute(f("GdipGetFamilyName")),
        }
    }
}

static API: OnceLock<Api> = OnceLock::new();

fn api() -> &'static Api {
    API.get_or_init(|| {
        let api = load_api();
        // GDI+ 的接口必须先初始化才能用；外部编解码器用不到，关掉减少相关模块占用。
        // 后台线程保留：实测关闭它时长跑后内部缓存块更大，两种配置存在差异，因果没有单独隔离验证。
        let input = StartupInput {
            gdiplus_version: 1,
            debug_event_callback: std::ptr::null_mut(),
            suppress_background_thread: 0,
            suppress_external_codecs: 1,
        };
        let mut output: StartupOutput = unsafe { std::mem::zeroed() };
        let mut token = 0usize;
        unsafe {
            check((api.startup)(&mut token, &input, &mut output), "初始化 GDI+");
        }
        api
    })
}

fn check(status: GpStatus, what: &str) {
    assert_eq!(status, 0, "{} 失败，GDI+ 状态码 {}", what, status);
}

/// 把文字写进固定数组的 UTF-16 缓冲，长度超过上限直接崩，避免每帧在堆上分配
fn with_utf16<R>(text: &str, action: impl FnOnce(&[u16]) -> R) -> R {
    const CAPACITY: usize = 1024;
    let mut buf = [0u16; CAPACITY];
    let mut len = 0usize;
    for unit in text.encode_utf16() {
        assert!(
            len + 1 < CAPACITY,
            "文字长度超过 UTF-16 缓冲上限 {CAPACITY}"
        );
        buf[len] = unit;
        len += 1;
    }
    buf[len] = 0;
    action(&buf[..=len])
}

/// 按颜色复用的纯色画刷，避免每画一行字都新建与释放一次 GDI+ 对象
struct BrushCache(Vec<(u32, *mut GpSolidFill)>);

// 画刷建好后只读，访问都在互斥锁内完成，跨线程共用没有问题
unsafe impl Send for BrushCache {}

/// 取指定颜色的画刷，没有就建一次并一直留着
fn brush_for(color: u32) -> *mut GpBrush {
    static CACHE: OnceLock<Mutex<BrushCache>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(BrushCache(Vec::new())));
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, brush)) = guard.0.iter().find(|(cached, _)| *cached == color) {
        return *brush as *mut GpBrush;
    }
    let api = api();
    let mut raw: *mut GpSolidFill = std::ptr::null_mut();
    unsafe {
        check((api.create_solid_fill)(color, &mut raw), "创建画刷");
    }
    guard.0.push((color, raw));
    raw as *mut GpBrush
}

/// 居中对齐的字符串格式，建一次后一直复用
struct CenterFormat(*mut GpStringFormat);

// 字符串格式建好后只读，跨线程共用没有问题
unsafe impl Send for CenterFormat {}
unsafe impl Sync for CenterFormat {}

fn center_format() -> *const GpStringFormat {
    static FORMAT: OnceLock<CenterFormat> = OnceLock::new();
    FORMAT
        .get_or_init(|| {
            let api = api();
            let mut format: *mut GpStringFormat = std::ptr::null_mut();
            unsafe {
                check(
                    (api.create_string_format)(0, 0, &mut format),
                    "创建字符串格式",
                );
                check(
                    (api.set_string_format_align)(format, ALIGN_CENTER),
                    "设置水平对齐",
                );
                check(
                    (api.set_string_format_line_align)(format, ALIGN_CENTER),
                    "设置垂直对齐",
                );
            }
            CenterFormat(format)
        })
        .0 as *const GpStringFormat
}

/// GDI+ 绘图上下文
pub struct Graphics(*mut GpGraphics);

// GDI+ 对象在创建后只读，多线程共用没有问题
unsafe impl Send for Graphics {}
unsafe impl Sync for Graphics {}

impl Graphics {
    /// 在给定的设备上下文上建 GDI+ 绘图上下文，绘制参数与 C# 版一致
    pub fn new(hdc: HDC) -> Graphics {
        let api = api();
        let mut raw: *mut GpGraphics = std::ptr::null_mut();
        unsafe {
            check(
                (api.create_from_hdc)(hdc, &mut raw),
                "创建 GDI+ 绘图上下文",
            );
            check(
                (api.set_text_rendering_hint)(raw, HINT_ANTI_ALIAS_GRID_FIT),
                "设置文字渲染方式",
            );
            check((api.set_smoothing_mode)(raw, SMOOTHING_NONE), "设置平滑模式");
            check(
                (api.set_pixel_offset_mode)(raw, PIXEL_OFFSET_HALF),
                "设置像素偏移模式",
            );
            check(
                (api.set_interpolation_mode)(raw, INTERPOLATION_NEAREST),
                "设置插值模式",
            );
        }
        Graphics(raw)
    }

    /// 按 C# 版 Graphics.DrawString 的画法写一行字
    pub fn draw_text(&self, font: &Font, text: &str, x: f32, y: f32, color: u32) {
        let api = api();
        let brush = brush_for(color);
        let rect = RectF {
            x,
            y,
            width: 0.0,
            height: 0.0,
        };
        with_utf16(text, |utf16| unsafe {
            check(
                (api.draw_string)(
                    self.0,
                    utf16.as_ptr(),
                    -1,
                    font.0,
                    &rect,
                    std::ptr::null(),
                    brush,
                ),
                "GDI+ 画字",
            );
        });
    }

    /// 在指定矩形里居中写字，与 C# 版 StringFormat 居中的画法一致
    pub fn draw_text_center(&self, font: &Font, text: &str, rect: RectF, color: u32) {
        let api = api();
        let brush = brush_for(color);
        let format = center_format();
        with_utf16(text, |utf16| unsafe {
            check(
                (api.draw_string)(
                    self.0,
                    utf16.as_ptr(),
                    -1,
                    font.0,
                    &rect,
                    format,
                    brush,
                ),
                "GDI+ 居中画字",
            );
        });
    }

    /// 量文字宽度，与 C# 版 Graphics.MeasureString 的量法一致
    pub fn measure_width(&self, font: &Font, text: &str) -> f32 {
        let api = api();
        let rect = RectF {
            x: 0.0,
            y: 0.0,
            width: f32::MAX,
            height: f32::MAX,
        };
        let mut bounds = RectF {
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 0.0,
        };
        with_utf16(text, |utf16| unsafe {
            check(
                (api.measure_string)(
                    self.0,
                    utf16.as_ptr(),
                    -1,
                    font.0,
                    &rect,
                    std::ptr::null(),
                    &mut bounds,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                ),
                "GDI+ 量文字",
            );
        });
        bounds.width
    }
}

impl Drop for Graphics {
    fn drop(&mut self) {
        unsafe {
            (api().delete_graphics)(self.0);
        }
    }
}

/// GDI+ 字体
pub struct Font(*mut GpFont);

unsafe impl Send for Font {}
unsafe impl Sync for Font {}

impl Font {
    /// 按字体族、像素字号与样式建字体
    pub fn from_family(family: &FontFamily, size_px: f32, bold: bool) -> Font {
        let api = api();
        let mut font: *mut GpFont = std::ptr::null_mut();
        unsafe {
            check(
                (api.create_font)(
                    family.0,
                    size_px,
                    if bold { STYLE_BOLD } else { STYLE_REGULAR },
                    UNIT_PIXEL,
                    &mut font,
                ),
                "创建字体",
            );
        }
        Font(font)
    }
}

/// GDI+ 字体族
pub struct FontFamily(*mut GpFontFamily);

// GDI+ 对象在创建后只读，多线程共用没有问题
unsafe impl Send for FontFamily {}
unsafe impl Sync for FontFamily {}

impl FontFamily {
    /// 从系统字体集合按族名取字体族
    pub fn from_system(name: &str) -> FontFamily {
        let api = api();
        let mut wide = to_utf16(name);
        let mut raw: *mut GpFontFamily = std::ptr::null_mut();
        unsafe {
            check(
                (api.create_font_family_from_name)(
                    wide.as_mut_ptr(),
                    std::ptr::null_mut(),
                    &mut raw,
                ),
                &format!("创建字体族 {}", name),
            );
        }
        FontFamily(raw)
    }

    /// 族名
    pub fn name(&self) -> String {
        let api = api();
        let mut buf = [0u16; 32];
        unsafe {
            check((api.get_family_name)(self.0, buf.as_mut_ptr(), 0), "读字体族名");
        }
        let end = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..end])
    }
}

impl Drop for FontFamily {
    fn drop(&mut self) {
        unsafe {
            (api().delete_font_family)(self.0);
        }
    }
}

/// GDI+ 私有字体集合
///
/// 界面自带的 Rajdhani 没装到系统，C# 版用 PrivateFontCollection 收进自己的集合，
/// 这里用同一套接口，字体族从集合里按名字取。
pub struct PrivateFontCollection {
    collection: *mut GpFontCollection,
}

// GDI+ 对象在创建后只读，多线程共用没有问题
unsafe impl Send for PrivateFontCollection {}
unsafe impl Sync for PrivateFontCollection {}

impl PrivateFontCollection {
    /// 建一个私有字体集合
    pub fn new() -> PrivateFontCollection {
        let api = api();
        let mut raw: *mut GpFontCollection = std::ptr::null_mut();
        unsafe {
            check(
                (api.new_private_font_collection)(&mut raw),
                "创建 GDI+ 私有字体集合",
            );
        }
        PrivateFontCollection { collection: raw }
    }

    /// 把字体文件加进集合
    pub fn add_font_file(&self, path: &Path) {
        let api = api();
        let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
        wide.push(0);
        unsafe {
            check(
                (api.private_add_font_file)(self.collection, wide.as_ptr()),
                &format!("把字体文件 {} 加进 GDI+ 私有字体集合", path.display()),
            );
        }
    }

    /// 按族名从集合里取字体族
    pub fn family(&self, name: &str) -> FontFamily {
        let api = api();
        let mut wide = to_utf16(name);
        let mut raw: *mut GpFontFamily = std::ptr::null_mut();
        unsafe {
            check(
                (api.create_font_family_from_name)(
                    wide.as_mut_ptr(),
                    self.collection as *mut c_void,
                    &mut raw,
                ),
                &format!("在私有字体集合里找字体族 {}", name),
            );
        }
        FontFamily(raw)
    }
}

impl Drop for PrivateFontCollection {
    fn drop(&mut self) {
        unsafe {
            (api().delete_private_font_collection)(&mut self.collection);
        }
    }
}

/// GDI+ 字体集合
///
/// 系统字体按族名从系统字体集合取，界面自带的字体收进私有集合再按族名取，
/// 字体族与私有集合都留在集合里，字体创建后仍然可用。
pub struct FontRegistry {
    fonts: Vec<Font>,
    families: Vec<FontFamily>,
    private: PrivateFontCollection,
}

impl FontRegistry {
    /// 建字体集合，系统字体按表逐个建好
    pub fn new(system: &[(&str, f32, bool)]) -> FontRegistry {
        let mut families: Vec<FontFamily> = Vec::new();
        let mut fonts: Vec<Font> = Vec::new();
        for (family, size, bold) in system.iter() {
            let f = FontFamily::from_system(family);
            fonts.push(Font::from_family(&f, *size, *bold));
            families.push(f);
        }
        FontRegistry {
            fonts,
            families,
            private: PrivateFontCollection::new(),
        }
    }

    /// 把字体文件加进私有集合
    pub fn add_private_file(&mut self, path: &Path) {
        self.private.add_font_file(path);
    }

    /// 从私有集合里按族名取字体族并建字体，返回取到的族名
    pub fn add_private_family(&mut self, name: &str, size_px: f32, bold: bool) -> String {
        let family = self.private.family(name);
        let family_name = family.name();
        self.fonts.push(Font::from_family(&family, size_px, bold));
        self.families.push(family);
        family_name
    }

    /// 取字体
    pub fn font(&self, index: usize) -> &Font {
        &self.fonts[index]
    }
}

impl Drop for Font {
    fn drop(&mut self) {
        unsafe {
            (api().delete_font)(self.0);
        }
    }
}


/// 字符串转成以零结尾的 UTF-16
fn to_utf16(s: &str) -> Vec<u16> {
    let mut v: Vec<u16> = s.encode_utf16().collect();
    v.push(0);
    v
}
