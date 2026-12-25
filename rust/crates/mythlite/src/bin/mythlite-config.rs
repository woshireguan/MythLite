#![cfg_attr(not(test), windows_subsystem = "windows")]
// 水冷屏幕显示配置器：编辑 config.json，生成预览，重启 MythLite Rust 计划任务。

use ml_core::config::Config;
use std::cell::RefCell;
use std::ffi::{c_void, OsStr};
use std::mem::{size_of, zeroed};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{CloseHandle, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreateSolidBrush, EndPaint, FillRect, FrameRect, InvalidateRect,
    SelectObject, SetBkColor, SetBkMode, SetTextColor, StretchDIBits, TextOutW, UpdateWindow,
    BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, HBRUSH, HDC, HFONT, PAINTSTRUCT, SRCCOPY,
    TRANSPARENT,
};
use windows_sys::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GetMessageW, GetSystemMetrics, GetWindowTextW, LoadCursorW, MessageBoxW, PostQuitMessage,
    RegisterClassExW, SendMessageW, SetWindowTextW, ShowWindow, TranslateMessage,
    BM_GETCHECK, BM_SETCHECK, BN_CLICKED, BS_AUTOCHECKBOX, CB_ADDSTRING, CB_GETCURSEL, CB_SETCURSEL,
    CBS_DROPDOWNLIST, ES_AUTOHSCROLL, ES_NUMBER, ES_RIGHT, IDC_ARROW, MB_ICONERROR, MB_OK, MSG,
    SM_CXSCREEN, SM_CYSCREEN, SW_SHOWNORMAL, WM_COMMAND, WM_CTLCOLORBTN, WM_CTLCOLOREDIT,
    WM_CTLCOLORLISTBOX, WM_CTLCOLORSTATIC, WM_DESTROY, WM_PAINT, WM_SETFONT, WNDCLASSEXW,
    WS_CAPTION, WS_CHILD, WS_CLIPCHILDREN, WS_EX_CLIENTEDGE, WS_MINIMIZEBOX, WS_OVERLAPPED,
    WS_SYSMENU, WS_VISIBLE, WS_VSCROLL,
};

const PREVIEW_BYTES: usize = 480 * 480 * 4;
const TASK_NAME: &str = "MythLite Rust";

const ID_CPU_POWER: usize = 1001;
const ID_GPU_POWER: usize = 1002;
const ID_GPU_HOT: usize = 1003;
const ID_VRAM: usize = 1004;
const ID_FANS: usize = 1005;
const ID_OVERHEAD: usize = 1006;
const ID_REFRESH: usize = 1007;
const ID_SAVE: usize = 2001;
const ID_PREVIEW: usize = 2002;
const ID_DEFAULT: usize = 2003;
const ID_CLOSE: usize = 2004;

const fn rgb(r: u8, g: u8, b: u8) -> u32 {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}
const C_BG: u32 = rgb(0x17, 0x19, 0x1E);
const C_PANEL: u32 = rgb(0x20, 0x25, 0x2D);
const C_PURPLE: u32 = rgb(0x7F, 0x71, 0xD4);
const C_WHITE: u32 = rgb(0xFF, 0xFF, 0xFF);
const C_MUTED: u32 = rgb(0x9E, 0xAA, 0xC7);
const C_PREVIEW_BG: u32 = rgb(0x10, 0x12, 0x16);
const C_BORDER: u32 = rgb(0x3A, 0x40, 0x4C);

#[derive(Clone, Copy)]
struct Brushes {
    bg: HBRUSH,
    panel: HBRUSH,
    preview_bg: HBRUSH,
    border: HBRUSH,
}

#[derive(Clone, Copy)]
struct Fonts {
    title: HFONT,
    subtitle: HFONT,
    body: HFONT,
    bold: HFONT,
    group: HFONT,
}

#[derive(Clone, Copy)]
struct Controls {
    cpu_power: HWND,
    gpu_power: HWND,
    gpu_hot: HWND,
    vram: HWND,
    fans: HWND,
    overhead: HWND,
    refresh: HWND,
}

impl Controls {
    fn empty() -> Controls {
        Controls {
            cpu_power: null_mut(),
            gpu_power: null_mut(),
            gpu_hot: null_mut(),
            vram: null_mut(),
            fans: null_mut(),
            overhead: null_mut(),
            refresh: null_mut(),
        }
    }
}

struct Ui {
    root: PathBuf,
    brushes: Brushes,
    fonts: Fonts,
    controls: Controls,
    preview: Option<Vec<u8>>,
    status: String,
}

thread_local! {
    static UI: RefCell<Option<Ui>> = RefCell::new(None);
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn wide_os(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

unsafe fn is_elevated() -> bool {
    let mut token = null_mut();
    if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
        return false;
    }
    let mut elevation: TOKEN_ELEVATION = zeroed();
    let mut len = 0u32;
    let ok = GetTokenInformation(
        token,
        TokenElevation,
        &mut elevation as *mut _ as *mut c_void,
        size_of::<TOKEN_ELEVATION>() as u32,
        &mut len,
    );
    CloseHandle(token);
    ok != 0 && elevation.TokenIsElevated != 0
}

/// 未提权时以 runas 重新拉起自己；返回 false 表示父进程应直接退出。
fn ensure_elevated() -> bool {
    unsafe {
        if is_elevated() {
            return true;
        }
        let exe = match std::env::current_exe() {
            Ok(p) => p,
            Err(e) => {
                let text = wide(&format!("无法获取程序路径：{e}"));
                let cap = wide("MythLite 显示配置");
                MessageBoxW(null_mut(), text.as_ptr(), cap.as_ptr(), MB_OK | MB_ICONERROR);
                return false;
            }
        };
        let exe_w = wide_os(exe.as_os_str());
        let op = wide("runas");
        let r = ShellExecuteW(
            null_mut(),
            op.as_ptr(),
            exe_w.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        );
        if (r as isize) > 32 {
            return false;
        }
        let text = wide("需要管理员权限才能保存配置并重启显示服务。");
        let cap = wide("MythLite 显示配置");
        MessageBoxW(null_mut(), text.as_ptr(), cap.as_ptr(), MB_OK | MB_ICONERROR);
        false
    }
}

unsafe fn make_font(height: i32, weight: i32) -> HFONT {
    let face = wide("Microsoft YaHei");
    CreateFontW(height, 0, 0, 0, weight, 0, 0, 0, 1, 0, 0, 5, 0, face.as_ptr())
}

unsafe fn make_control(
    parent: HWND,
    class: &str,
    text: &str,
    style: u32,
    ex_style: u32,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    id: usize,
    hinst: *mut c_void,
) -> HWND {
    let cls = wide(class);
    let txt = wide(text);
    CreateWindowExW(
        ex_style,
        cls.as_ptr(),
        txt.as_ptr(),
        style,
        x,
        y,
        w,
        h,
        parent,
        id as usize as *mut c_void,
        hinst,
        null(),
    )
}

unsafe fn set_font(hwnd: HWND, font: HFONT) {
    SendMessageW(hwnd, WM_SETFONT, font as usize, 1);
}

unsafe fn set_checked(hwnd: HWND, checked: bool) {
    SendMessageW(hwnd, BM_SETCHECK, if checked { 1 } else { 0 }, 0);
}

unsafe fn get_checked(hwnd: HWND) -> bool {
    SendMessageW(hwnd, BM_GETCHECK, 0, 0) == 1
}

unsafe fn get_text(hwnd: HWND) -> String {
    let mut buf = [0u16; 32];
    let n = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
    if n <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..n as usize])
}

fn refresh_to_index(ms: u32) -> usize {
    if ms >= 5000 {
        2
    } else if ms >= 2000 {
        1
    } else {
        0
    }
}

fn index_to_refresh(index: usize) -> u32 {
    match index {
        2 => 5000,
        1 => 2000,
        _ => 1000,
    }
}

fn config_json(refresh_ms: u32, cpu: bool, gpu: bool, hot: bool, fans: bool, vram: bool, overhead: i32) -> String {
    format!(
        "{{\n  \"refreshMs\": {},\n  \"showCpuPower\": {},\n  \"showGpuPower\": {},\n  \"showGpuHotspot\": {},\n  \"showFans\": {},\n  \"showTime\": false,\n  \"showVram\": {},\n  \"overheadW\": {}\n}}\n",
        refresh_ms,
        if cpu { "true" } else { "false" },
        if gpu { "true" } else { "false" },
        if hot { "true" } else { "false" },
        if fans { "true" } else { "false" },
        if vram { "true" } else { "false" },
        overhead
    )
}

struct FormData {
    refresh_ms: u32,
    cpu: bool,
    gpu: bool,
    hot: bool,
    vram: bool,
    fans: bool,
    overhead: i32,
}

unsafe fn read_form(controls: Controls) -> Result<FormData, String> {
    let overhead_text = get_text(controls.overhead);
    let overhead: i32 = overhead_text
        .trim()
        .parse()
        .map_err(|_| "平台估算功耗需为 0 到 300 的整数".to_string())?;
    if !(0..=300).contains(&overhead) {
        return Err("平台估算功耗需为 0 到 300 的整数".to_string());
    }
    let idx = SendMessageW(controls.refresh, CB_GETCURSEL, 0, 0);
    let refresh_ms = index_to_refresh(if idx < 0 { 0 } else { idx as usize });
    Ok(FormData {
        refresh_ms,
        cpu: get_checked(controls.cpu_power),
        gpu: get_checked(controls.gpu_power),
        hot: get_checked(controls.gpu_hot),
        vram: get_checked(controls.vram),
        fans: get_checked(controls.fans),
        overhead,
    })
}

fn write_form(controls: Controls, root: &Path) -> Result<(), String> {
    let form = unsafe { read_form(controls)? };
    let text = config_json(
        form.refresh_ms,
        form.cpu,
        form.gpu,
        form.hot,
        form.fans,
        form.vram,
        form.overhead,
    );
    std::fs::write(root.join("config.json"), text).map_err(|e| format!("写入配置失败：{e}"))
}

unsafe fn repaint_now(hwnd: HWND) {
    let _ = InvalidateRect(hwnd, null(), 0);
    let _ = UpdateWindow(hwnd);
}

unsafe fn repaint_later(hwnd: HWND) {
    let _ = InvalidateRect(hwnd, null(), 0);
}

fn run_preview(root: &Path) -> Result<Vec<u8>, String> {
    let exe = root.join("mythlite.exe");
    if !exe.exists() {
        return Err("找不到 mythlite.exe".to_string());
    }
    let mut child = Command::new(&exe)
        .arg("--preview")
        .current_dir(root)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("启动预览失败：{e}"))?;
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return Err(format!("预览程序退出码 {}", status.code().unwrap_or(-1)));
                }
                break;
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("预览超时".to_string());
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => return Err(format!("等待预览失败：{e}")),
        }
    }
    let buf = std::fs::read(root.join("preview.bgra"))
        .map_err(|e| format!("读取预览失败：{e}"))?;
    if buf.len() != PREVIEW_BYTES {
        return Err(format!("预览尺寸不对（{} 字节）", buf.len()));
    }
    Ok(buf)
}

fn current_ui() -> Option<(Controls, PathBuf)> {
    UI.with(|cell| cell.borrow().as_ref().map(|ui| (ui.controls, ui.root.clone())))
}

fn set_status(hwnd: HWND, text: &str) {
    UI.with(|cell| {
        let mut guard = cell.borrow_mut();
        if let Some(ui) = guard.as_mut() {
            ui.status = text.to_string();
        }
    });
    unsafe { repaint_now(hwnd) };
}

fn save_and_apply(hwnd: HWND) {
    let Some((controls, root)) = current_ui() else { return };
    if let Err(e) = write_form(controls, &root) {
        set_status(hwnd, &format!("应用失败：{e}"));
        return;
    }
    set_status(hwnd, "配置已保存，正在重启显示服务...");
    let _ = Command::new("schtasks.exe")
        .args(["/end", "/tn", TASK_NAME])
        .status();
    std::thread::sleep(Duration::from_millis(1200));
    let run_result = Command::new("schtasks.exe")
        .args(["/run", "/tn", TASK_NAME])
        .status();
    let message = match run_result {
        Ok(s) if s.success() => "已应用，屏幕将在几秒内刷新。".to_string(),
        Ok(s) => format!("配置已保存，但重启显示服务失败（退出码 {}）", s.code().unwrap_or(-1)),
        Err(e) => format!("配置已保存，但重启显示服务失败：{e}"),
    };
    set_status(hwnd, &message);
}

fn generate_preview(hwnd: HWND) {
    let Some((controls, root)) = current_ui() else { return };
    if let Err(e) = write_form(controls, &root) {
        set_status(hwnd, &format!("预览失败：{e}"));
        return;
    }
    set_status(hwnd, "正在生成预览...");
    let result = run_preview(&root);
    UI.with(|cell| {
        let mut guard = cell.borrow_mut();
        let Some(ui) = guard.as_mut() else { return };
        match result {
            Ok(buf) => {
                ui.preview = Some(buf);
                ui.status = "预览已更新。".to_string();
            }
            Err(e) => {
                ui.status = format!("预览失败：{e}");
            }
        }
    });
    unsafe { repaint_now(hwnd) };
}

fn restore_defaults(hwnd: HWND) {
    let Some((controls, _)) = current_ui() else { return };
    unsafe {
        for c in [
            controls.cpu_power,
            controls.gpu_power,
            controls.gpu_hot,
            controls.vram,
            controls.fans,
        ] {
            set_checked(c, true);
        }
        let text = wide("70");
        SetWindowTextW(controls.overhead, text.as_ptr());
        SendMessageW(controls.refresh, CB_SETCURSEL, 0, 0);
    }
    UI.with(|cell| {
        let mut guard = cell.borrow_mut();
        if let Some(ui) = guard.as_mut() {
            ui.status = "已恢复默认值，记得点“保存并应用”".to_string();
        }
    });
    unsafe { repaint_later(hwnd) };
}

unsafe fn paint_window(hwnd: HWND) {
    let mut ps: PAINTSTRUCT = zeroed();
    let hdc = BeginPaint(hwnd, &mut ps);
    if hdc.is_null() {
        EndPaint(hwnd, &ps);
        return;
    }
    UI.with(|cell| {
        let guard = cell.borrow();
        let Some(ui) = guard.as_ref() else { return };
        let rc = RECT { left: 0, top: 0, right: 780, bottom: 560 };
        FillRect(hdc, &rc, ui.brushes.bg);
        let card = RECT { left: 24, top: 92, right: 354, bottom: 452 };
        FillRect(hdc, &card, ui.brushes.panel);
        let prev = RECT { left: 372, top: 92, right: 756, bottom: 476 };
        FillRect(hdc, &prev, ui.brushes.preview_bg);
        FrameRect(hdc, &prev, ui.brushes.border);
        if let Some(buf) = &ui.preview {
            let mut bmi: BITMAPINFO = zeroed();
            bmi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
            bmi.bmiHeader.biWidth = 480;
            bmi.bmiHeader.biHeight = -480;
            bmi.bmiHeader.biPlanes = 1;
            bmi.bmiHeader.biBitCount = 32;
            bmi.bmiHeader.biCompression = 0;
            StretchDIBits(
                hdc,
                373,
                93,
                382,
                382,
                0,
                0,
                480,
                480,
                buf.as_ptr() as *const c_void,
                &bmi,
                DIB_RGB_COLORS,
                SRCCOPY,
            );
        }
        let _ = SetBkMode(hdc, TRANSPARENT as i32);
        let old = SelectObject(hdc, ui.fonts.title);
        let _ = SetTextColor(hdc, C_PURPLE);
        draw_text(hdc, 24, 16, "MythLite");
        let _ = SelectObject(hdc, ui.fonts.subtitle);
        let _ = SetTextColor(hdc, C_MUTED);
        draw_text(hdc, 26, 58, "水冷屏幕显示配置 · 修改后点“保存并应用”生效");
        let _ = SelectObject(hdc, ui.fonts.body);
        let _ = SetTextColor(hdc, C_MUTED);
        draw_text(hdc, 24, 516, &ui.status);
        let _ = SelectObject(hdc, old);
    });
    EndPaint(hwnd, &ps);
}

unsafe fn draw_text(hdc: HDC, x: i32, y: i32, s: &str) {
    let w = wide(s);
    TextOutW(hdc, x, y, w.as_ptr(), (w.len() - 1) as i32);
}

unsafe fn handle_command(hwnd: HWND, id: usize) {
    match id {
        ID_SAVE => save_and_apply(hwnd),
        ID_PREVIEW => generate_preview(hwnd),
        ID_DEFAULT => restore_defaults(hwnd),
        ID_CLOSE => {
            DestroyWindow(hwnd);
        }
        _ => {}
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            paint_window(hwnd);
            0
        }
        WM_COMMAND => {
            let id = (wparam & 0xFFFF) as usize;
            let code = ((wparam >> 16) & 0xFFFF) as u32;
            if code == BN_CLICKED {
                handle_command(hwnd, id);
            }
            0
        }
        WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => {
            let hdc = lparam as HDC;
            UI.with(|cell| {
                let guard = cell.borrow();
                let Some(ui) = guard.as_ref() else { return 0 };
                let _ = SetBkMode(hdc, TRANSPARENT as i32);
                let _ = SetTextColor(hdc, C_WHITE);
                let _ = SetBkColor(hdc, C_PANEL);
                ui.brushes.panel as LRESULT
            })
        }
        WM_CTLCOLORBTN => {
            UI.with(|cell| {
                let guard = cell.borrow();
                let Some(ui) = guard.as_ref() else { return 0 };
                ui.brushes.bg as LRESULT
            })
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe fn run_ui(root: PathBuf) -> Result<(), String> {
    let hinst = GetModuleHandleW(null());
    let brush_bg = CreateSolidBrush(C_BG);
    let brush_panel = CreateSolidBrush(C_PANEL);
    let brush_preview = CreateSolidBrush(C_PREVIEW_BG);
    let brush_border = CreateSolidBrush(C_BORDER);
    let fonts = Fonts {
        title: make_font(-27, 700),
        subtitle: make_font(-12, 400),
        body: make_font(-13, 400),
        bold: make_font(-13, 700),
        group: make_font(-15, 700),
    };
    let class_name = wide("MythLiteConfigWindow");
    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        style: 0,
        lpfnWndProc: Some(wndproc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinst,
        hIcon: null_mut(),
        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        hbrBackground: brush_bg,
        lpszMenuName: null(),
        lpszClassName: class_name.as_ptr(),
        hIconSm: null_mut(),
    };
    if RegisterClassExW(&wc) == 0 {
        return Err("注册窗口类失败".to_string());
    }
    let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;
    let mut rc = RECT { left: 0, top: 0, right: 780, bottom: 560 };
    AdjustWindowRectEx(&mut rc, style, 0, 0);
    let width = rc.right - rc.left;
    let height = rc.bottom - rc.top;
    let x = (GetSystemMetrics(SM_CXSCREEN) - width) / 2;
    let y = (GetSystemMetrics(SM_CYSCREEN) - height) / 2;
    let title = wide("MythLite 显示配置");
    let hwnd = CreateWindowExW(
        0,
        class_name.as_ptr(),
        title.as_ptr(),
        style,
        x,
        y,
        width,
        height,
        null_mut(),
        null_mut(),
        hinst,
        null(),
    );
    if hwnd.is_null() {
        return Err("创建窗口失败".to_string());
    }

    let preview = std::fs::read(root.join("preview.bgra"))
        .ok()
        .filter(|b| b.len() == PREVIEW_BYTES);
    let cfg = Config::load(&root.join("config.json"));
    let ui = Ui {
        root: root.clone(),
        brushes: Brushes {
            bg: brush_bg,
            panel: brush_panel,
            preview_bg: brush_preview,
            border: brush_border,
        },
        fonts,
        controls: Controls::empty(),
        preview,
        status: "就绪".to_string(),
    };
    UI.with(|cell| {
        *cell.borrow_mut() = Some(ui);
    });

    let ch = |class: &str, text: &str, st: u32, ex: u32, x: i32, y: i32, w: i32, h: i32, id: usize| -> HWND {
        make_control(hwnd, class, text, st, ex, x, y, w, h, id, hinst)
    };
    let static_style = WS_CHILD | WS_VISIBLE;
    let mut labels = Vec::new();
    let lbl_group = ch("STATIC", "显示内容", static_style, 0, 40, 104, 200, 22, 0);
    labels.push((lbl_group, fonts.group));
    let lbl_over = ch("STATIC", "平台估算功耗", static_style, 0, 40, 330, 104, 20, 0);
    labels.push((lbl_over, fonts.body));
    let lbl_unit = ch("STATIC", "W（整机≈CPU+GPU+平台）", static_style, 0, 154, 356, 190, 20, 0);
    labels.push((lbl_unit, fonts.body));
    let lbl_refresh = ch("STATIC", "刷新间隔", static_style, 0, 40, 394, 90, 20, 0);
    labels.push((lbl_refresh, fonts.body));

    let check_texts = [
        (ID_CPU_POWER, "显示 CPU 功耗", 140),
        (ID_GPU_POWER, "显示 GPU 功耗", 176),
        (ID_GPU_HOT, "显示 GPU 热点温度", 212),
        (ID_VRAM, "显示显存占用", 248),
        (ID_FANS, "显示风扇 / 水泵转速", 284),
    ];
    let mut checks = Vec::new();
    for (id, text, y) in check_texts {
        let h = ch(
            "BUTTON",
            text,
            (WS_CHILD | WS_VISIBLE | BS_AUTOCHECKBOX as u32) as u32,
            0,
            42,
            y,
            290,
            26,
            id,
        );
        labels.push((h, fonts.body));
        checks.push(h);
    }
    let edit = ch(
        "EDIT",
        "",
        (WS_CHILD | WS_VISIBLE | (ES_NUMBER | ES_RIGHT | ES_AUTOHSCROLL) as u32) as u32,
        WS_EX_CLIENTEDGE,
        154,
        326,
        70,
        26,
        ID_OVERHEAD,
    );
    let combo = ch(
        "COMBOBOX",
        "",
        (WS_CHILD | WS_VISIBLE | CBS_DROPDOWNLIST as u32 | WS_VSCROLL) as u32,
        0,
        134,
        390,
        180,
        200,
        ID_REFRESH,
    );
    labels.push((edit, fonts.body));
    labels.push((combo, fonts.body));

    let btn_specs = [
        (ID_SAVE, "保存并应用", 24, 150, 1u32),
        (ID_PREVIEW, "生成预览", 186, 120, 0u32),
        (ID_DEFAULT, "恢复默认", 318, 110, 0u32),
        (ID_CLOSE, "退出", 440, 90, 0u32),
    ];
    let mut btns = Vec::new();
    for (id, text, x, w, def) in btn_specs {
        let b = ch(
            "BUTTON",
            text,
            (WS_CHILD | WS_VISIBLE | def) as u32,
            0,
            x,
            480,
            w,
            32,
            id,
        );
        labels.push((b, fonts.bold));
        btns.push(b);
    }
    for (h, font) in &labels {
        if !h.is_null() {
            set_font(*h, *font);
        }
    }
    UI.with(|cell| {
        let mut guard = cell.borrow_mut();
        let Some(ui) = guard.as_mut() else { return };
        ui.controls = Controls {
            cpu_power: checks[0],
            gpu_power: checks[1],
            gpu_hot: checks[2],
            vram: checks[3],
            fans: checks[4],
            overhead: edit,
            refresh: combo,
        };
    });

    set_checked(checks[0], cfg.show_cpu_power);
    set_checked(checks[1], cfg.show_gpu_power);
    set_checked(checks[2], cfg.show_gpu_hotspot);
    set_checked(checks[3], cfg.show_vram);
    set_checked(checks[4], cfg.show_fans);
    let overhead_text = wide(&cfg.overhead_w.to_string());
    SetWindowTextW(edit, overhead_text.as_ptr());
    for item in ["1 秒", "2 秒", "5 秒"] {
        let w = wide(item);
        SendMessageW(combo, CB_ADDSTRING, 0, w.as_ptr() as isize);
    }
    SendMessageW(combo, CB_SETCURSEL, refresh_to_index(cfg.refresh_ms) as usize, 0);

    let _ = btns;
    let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
    let _ = UpdateWindow(hwnd);
    let mut msg: MSG = zeroed();
    while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    Ok(())
}

fn main() {
    if !ensure_elevated() {
        return;
    }
    let root = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."));
    if let Err(e) = unsafe { run_ui(root) } {
        let text = wide(&e);
        let cap = wide("MythLite 显示配置");
        unsafe {
            MessageBoxW(null_mut(), text.as_ptr(), cap.as_ptr(), MB_OK | MB_ICONERROR);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 刷新档位往返() {
        assert_eq!(refresh_to_index(1000), 0);
        assert_eq!(refresh_to_index(2000), 1);
        assert_eq!(refresh_to_index(5000), 2);
        assert_eq!(index_to_refresh(0), 1000);
        assert_eq!(index_to_refresh(1), 2000);
        assert_eq!(index_to_refresh(2), 5000);
    }

    #[test]
    fn 写出的配置能被主程序解析() {
        let text = config_json(2000, true, false, true, false, true, 85);
        let cfg = Config::parse(&text);
        assert_eq!(cfg.refresh_ms, 2000);
        assert!(cfg.show_cpu_power);
        assert!(!cfg.show_gpu_power);
        assert!(cfg.show_gpu_hotspot);
        assert!(!cfg.show_fans);
        assert!(!cfg.show_time);
        assert!(cfg.show_vram);
        assert_eq!(cfg.overhead_w, 85);
    }
}
