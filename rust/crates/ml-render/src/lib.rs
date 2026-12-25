//! 480×480 画面渲染，输出 BGRA 原始像素
//!
//! 画面布局照搬 C# 版 MythLite.cs 的 Render()，颜色、字号、坐标一一对应。
//! 文字由 GDI+ 绘制，图形元素由 Rust 直接写像素。

use ml_core::config::Config;
use ml_core::Snapshot;
use std::fmt::Write as _;

mod canvas;
mod font;
mod gdi;
mod gdiplus;
mod text;

use canvas::{Canvas, Rgba};
use text::Slot;

pub const WIDTH: usize = 480;
pub const HEIGHT: usize = 480;

/// 画布底色
const BG: Rgba = Rgba::rgb(0x80, 0x72, 0xD4);
const WHITE: Rgba = Rgba::rgb(0xFF, 0xFF, 0xFF);
const GRAY: Rgba = Rgba::rgb(0x90, 0x93, 0x99);
const LAV: Rgba = Rgba::rgb(0xE8, 0xE6, 0xF7);
const GREEN: Rgba = Rgba::rgb(0x48, 0xC8, 0x37);
const AMBER: Rgba = Rgba::rgb(0xF6, 0xAF, 0x45);
const HAIR: Rgba = Rgba::argb(70, 0xFF, 0xFF, 0xFF);
const BLACK: Rgba = Rgba::rgb(0, 0, 0);

/// 常驻画布：每轮只重新填底色再绘制，DIB 与 GDI+ 上下文一直沿用。
pub struct Renderer {
    canvas: Canvas,
}

impl Renderer {
    /// 建好画布并准备好字体，界面自带的 Rajdhani 要先登记成私有字体。
    pub fn new() -> Renderer {
        text::fonts();
        Renderer {
            canvas: Canvas::new(WIDTH, HEIGHT, BG),
        }
    }

    /// 建好画布，像素缓冲放进页文件映射段里，进程私有内存不承担 480×480×4 字节。
    pub fn new_shared() -> Result<Renderer, String> {
        text::fonts();
        Ok(Renderer {
            canvas: Canvas::new_shared(WIDTH, HEIGHT, BG)?,
        })
    }

    /// 渲染一帧，返回 宽*高*4 字节的 BGRA 缓冲，未旋转。
    pub fn render(&mut self, snap: &Snapshot, cfg: &Config) -> &[u8] {
        self.canvas.clear(BG);
        draw_scene(&self.canvas, snap, cfg);
        self.canvas.pixels()
    }
}

/// 逆时针旋转 90 度，输出同样是 BGRA。
///
/// 按目标行遍历：目标第 ny 行取自源的第 HEIGHT-1-ny 列。
/// 目标行连续写入、源列跨步读取，比按源像素遍历快四成，结果逐字节相同。
pub fn rotate_ccw(src: &[u8]) -> Vec<u8> {
    let mut dst = vec![0u8; WIDTH * HEIGHT * 4];
    for ny in 0..HEIGHT {
        let x = HEIGHT - 1 - ny;
        let row = &mut dst[ny * WIDTH * 4..(ny + 1) * WIDTH * 4];
        for y in 0..WIDTH {
            let si = (y * WIDTH + x) * 4;
            row[y * 4..y * 4 + 4].copy_from_slice(&src[si..si + 4]);
            row[y * 4 + 3] = 255;
        }
    }
    dst
}

fn draw_scene(c: &Canvas, snap: &Snapshot, cfg: &Config) {
    const L: f32 = 24.0;
    const R: f32 = 456.0;

    let num_huge = text::slot_of(Slot::NumHuge);
    let num_big = text::slot_of(Slot::NumBig);
    let num_mid = text::slot_of(Slot::NumMid);
    let num_small = text::slot_of(Slot::NumSmall);
    let en_label = text::slot_of(Slot::EnLabel);
    let en_tiny = text::slot_of(Slot::EnTiny);
    let cn_mid = text::slot_of(Slot::CnMid);
    let cn_small = text::slot_of(Slot::CnSmall);
    let cn_ram = text::slot_of(Slot::CnRam);
    let en_ram = text::slot_of(Slot::EnRam);
    let en_ram_stroke = text::slot_of(Slot::EnRamStroke);

    let mut buf = TextBuf::new();

    // 顶部
    text::draw_text(c, "MYTHLITE", &num_small, L, 14.0, AMBER);
    text::draw_text(c, "硬件监控", &cn_mid, L + 96.0, 18.0, WHITE);
    buf.clear();
    match snap.system_power {
        Some(v) => {
            write!(&mut buf, "\u{2248}").expect("文字缓冲溢出");
            write_reading(&mut buf, Some(v), "W");
        }
        None => write!(&mut buf, "--").expect("文字缓冲溢出"),
    }
    let pw_w = text::measure_width(c, buf.as_str(), &num_small);
    text_right(c, buf.as_str(), &num_small, AMBER, R, 14.0);
    text_right(c, "整机功耗", &cn_small, LAV, R - pw_w - 8.0, 18.0);
    c.hline(L, R, 44.0, HAIR);

    // CPU
    let mut y = 52.0;
    label(c, L, y, "处理器", "CPU", &snap.cpu_name, &cn_mid, &en_label);
    temp_box(c, L, y + 20.0, 120.0, 92.0, snap.cpu_temp, "温度", &cn_small, &num_huge);
    text::draw_text(c, "占用", &cn_small, 156.0, y + 22.0, WHITE);
    buf.clear();
    write_reading(&mut buf, snap.cpu_load, "%");
    text::draw_text(c, buf.as_str(), &num_big, 156.0, y + 36.0, GREEN);
    seg_bar(c, 262.0, y + 36.0, 194.0, 30.0, 18, snap.cpu_load.unwrap_or(0.0));
    if cfg.show_cpu_power {
        text::draw_text(c, "频率", &cn_small, 156.0, y + 78.0, WHITE);
        buf.clear();
        write_reading(&mut buf, snap.cpu_clock, "MHz");
        text::draw_text(c, buf.as_str(), &num_small, 190.0, y + 74.0, WHITE);
        text::draw_text(c, "功耗", &cn_small, 316.0, y + 78.0, WHITE);
        buf.clear();
        write_reading(&mut buf, snap.cpu_power, "W");
        text::draw_text(c, buf.as_str(), &num_small, 350.0, y + 74.0, AMBER);
    }
    c.hline(L, R, 170.0, HAIR);

    // GPU
    y = 182.0;
    if cfg.show_vram {
        buf.clear();
        write!(&mut buf, "{}  ", snap.gpu_name).expect("文字缓冲溢出");
        write_vram(&mut buf, snap.vram_used_mb, snap.vram_total_mb);
        label(c, L, y, "显卡", "GPU", buf.as_str(), &cn_mid, &en_label);
    } else {
        label(c, L, y, "显卡", "GPU", &snap.gpu_name, &cn_mid, &en_label);
    }
    if cfg.show_gpu_hotspot {
        buf.clear();
        write!(&mut buf, "热点 ").expect("文字缓冲溢出");
        write_reading(&mut buf, snap.gpu_hot, "\u{00b0}");
        temp_box(
            c,
            L,
            y + 20.0,
            120.0,
            92.0,
            snap.gpu_temp,
            buf.as_str(),
            &cn_small,
            &num_huge,
        );
    } else {
        temp_box(
            c,
            L,
            y + 20.0,
            120.0,
            92.0,
            snap.gpu_temp,
            "温度",
            &cn_small,
            &num_huge,
        );
    }
    text::draw_text(c, "占用", &cn_small, 156.0, y + 22.0, WHITE);
    buf.clear();
    write_reading(&mut buf, snap.gpu_load, "%");
    text::draw_text(c, buf.as_str(), &num_big, 156.0, y + 36.0, GREEN);
    seg_bar(c, 262.0, y + 36.0, 194.0, 30.0, 18, snap.gpu_load.unwrap_or(0.0));
    text::draw_text(c, "频率", &cn_small, 156.0, y + 78.0, WHITE);
    buf.clear();
    write_reading(&mut buf, snap.gpu_clock, "MHz");
    text::draw_text(c, buf.as_str(), &num_small, 190.0, y + 74.0, WHITE);
    text::draw_text(c, "显存", &cn_small, 300.0, y + 78.0, WHITE);
    buf.clear();
    write_reading(&mut buf, snap.gpu_mem_clock, "MHz");
    text::draw_text(c, buf.as_str(), &num_small, 334.0, y + 74.0, WHITE);
    if cfg.show_gpu_power {
        text::draw_text(c, "功耗", &cn_small, 156.0, y + 98.0, WHITE);
        buf.clear();
        write_reading(&mut buf, snap.gpu_power, "W");
        text::draw_text(c, buf.as_str(), &num_small, 190.0, y + 94.0, AMBER);
        text::draw_text(c, "风扇", &cn_small, 300.0, y + 98.0, WHITE);
        buf.clear();
        write_reading(&mut buf, snap.gpu_fan_rpm, "RPM");
        text::draw_text(c, buf.as_str(), &num_small, 334.0, y + 94.0, WHITE);
    }
    c.hline(L, R, 306.0, HAIR);

    // 内存
    y = 318.0;
    label(c, L, y, "", "RAM", "DDR4", &cn_mid, &en_label);
    c.fill_rect(L, y + 22.0, 432.0, 28.0, WHITE);
    text::draw_text(c, "内存", &cn_ram, L + 10.0, y + 22.0, BLACK);
    buf.clear();
    write_one(&mut buf, snap.ram_used_gb);
    text::draw_text_stroked(
        c,
        buf.as_str(),
        &en_ram_stroke,
        L + 80.0,
        y + 19.0,
        BLACK,
        1.0,
    );
    buf.clear();
    match snap.ram_total_gb {
        Some(v) => {
            write_one(&mut buf, Some(v));
            write!(&mut buf, "GB").expect("文字缓冲溢出");
        }
        None => write!(&mut buf, "--").expect("文字缓冲溢出"),
    }
    text::draw_text(c, buf.as_str(), &en_ram, L + 166.0, y + 25.0, BLACK);
    text::draw_text(c, "占用", &cn_small, L, y + 58.0, WHITE);
    buf.clear();
    write_reading(&mut buf, snap.ram_load, "%");
    text::draw_text(c, buf.as_str(), &num_small, L + 34.0, y + 55.0, GREEN);
    seg_bar(c, 132.0, y + 58.0, 324.0, 22.0, 24, snap.ram_load.unwrap_or(0.0));

    // 风扇
    if cfg.show_fans {
        c.hline(L, R, 408.0, HAIR);
        text::draw_text(c, "水泵", &cn_small, L, 418.0, WHITE);
        buf.clear();
        match snap.fans.first() {
            Some(v) => write_reading(&mut buf, Some(*v), "RPM"),
            None => write!(&mut buf, "--").expect("文字缓冲溢出"),
        }
        text::draw_text(c, buf.as_str(), &num_mid, L + 40.0, 406.0, AMBER);
        text::draw_text(c, "机箱风扇", &cn_small, 210.0, 418.0, WHITE);
        buf.clear();
        let mut rest_count = 0usize;
        for v in snap.fans.iter().skip(1).take(3) {
            if rest_count > 0 {
                write!(&mut buf, " \u{00b7} ").expect("文字缓冲溢出");
            }
            write_reading(&mut buf, Some(*v), "RPM");
            rest_count += 1;
        }
        let rest_text = if rest_count == 0 {
            "--"
        } else {
            buf.as_str()
        };
        text::draw_text(c, rest_text, &en_tiny, 274.0, 420.0, WHITE);
    }

}

/// 行首标签：左侧色块 + 中文标题 + 英文名 + 右侧文字
fn label(
    c: &Canvas,
    x: f32,
    y: f32,
    cn: &str,
    en: &str,
    right: &str,
    cn_spec: &text::SlotSpec,
    en_spec: &text::SlotSpec,
) {
    c.fill_rect(x, y, 4.0, 14.0, AMBER);
    if !cn.is_empty() {
        text::draw_text(&c, cn, cn_spec, x + 10.0, y - 4.0, WHITE);
    }
    let en_x = if cn.is_empty() { x + 10.0 } else { x + 62.0 };
    text::draw_text(&c, en, en_spec, en_x, y - 1.0, LAV);
    if !right.is_empty() {
        text_right(&c, right, en_spec, LAV, 456.0, y - 1.0);
    }
}

/// 右对齐写字
fn text_right(
    c: &Canvas,
    s: &str,
    spec: &text::SlotSpec,
    color: Rgba,
    right: f32,
    y: f32,
) {
    let w = text::measure_width(c, s, spec);
    text::draw_text(c, s, spec, right - w, y, color);
}

/// 温度框：白框 + 底部标签 + 居中的大号温度
fn temp_box(
    c: &Canvas,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    v: Option<f32>,
    caption: &str,
    cn_spec: &text::SlotSpec,
    num_spec: &text::SlotSpec,
) {
    c.stroke_rect(x, y, w, h, WHITE, 2.0);
    text::draw_text(c, caption, cn_spec, x + 6.0, y + h - 17.0, LAV);
    let mut buf = TextBuf::new();
    write_reading(&mut buf, v, "\u{00b0}");
    text::draw_text_center(
        c,
        buf.as_str(),
        num_spec,
        (x + 2.0, y + 2.0, w - 4.0, h - 4.0),
        WHITE,
    );
}

/// 分段进度条
fn seg_bar(c: &Canvas, x: f32, y: f32, w: f32, h: f32, segs: i32, pct: f32) {
    let gap = 3.0f32;
    let sw = (w - gap * (segs - 1) as f32) / segs as f32;
    let clamped = pct.max(0.0).min(100.0);
    let lit = (clamped / 100.0 * segs as f32).round_ties_even() as i32;
    for i in 0..segs {
        let color = if i < lit { GREEN } else { GRAY };
        c.fill_rect(x + i as f32 * (sw + gap), y, sw, h, color);
    }
}

// ===== 读数格式化，与 C# 版逐字对应 =====

fn round_even(v: f64) -> f64 {
    let f = v.floor();
    let diff = v - f;
    if diff > 0.5 {
        f + 1.0
    } else if diff < 0.5 {
        f
    } else if (f as i64) % 2 == 0 {
        f
    } else {
        f + 1.0
    }
}

/// 固定数组文字缓冲：每帧的读数格式化都在这里拼，不再向堆申请短命字符串
struct TextBuf {
    bytes: [u8; 512],
    len: usize,
}

impl TextBuf {
    fn new() -> TextBuf {
        TextBuf {
            bytes: [0u8; 512],
            len: 0,
        }
    }

    fn clear(&mut self) {
        self.len = 0;
    }

    fn as_str(&self) -> &str {
        std::str::from_utf8(&self.bytes[..self.len]).expect("文字缓冲里不是合法 UTF-8")
    }
}

impl std::fmt::Write for TextBuf {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        let end = self.len + s.len();
        if end > self.bytes.len() {
            return Err(std::fmt::Error);
        }
        self.bytes[self.len..end].copy_from_slice(s.as_bytes());
        self.len = end;
        Ok(())
    }
}

/// 写入带后缀的整数读数，没有读数写两个减号
fn write_reading(buf: &mut TextBuf, v: Option<f32>, suffix: &str) {
    match v {
        Some(x) => {
            write!(buf, "{}{}", round_even(x as f64) as i64, suffix).expect("文字缓冲溢出");
        }
        None => write!(buf, "--").expect("文字缓冲溢出"),
    }
}

/// 写入保留一位小数的读数
fn write_one(buf: &mut TextBuf, v: Option<f32>) {
    match v {
        Some(x) => {
            let scaled = (x as f64 * 10.0).abs();
            let f = scaled.floor();
            let r = if scaled - f >= 0.5 { f + 1.0 } else { f };
            let sign = if x < 0.0 { "-" } else { "" };
            let tenths = r as i64;
            write!(buf, "{}{}.{}", sign, tenths / 10, tenths % 10).expect("文字缓冲溢出");
        }
        None => write!(buf, "--").expect("文字缓冲溢出"),
    }
}

/// 写入显存读数，格式与 C# 版逐字对应
fn write_vram(buf: &mut TextBuf, used: Option<f32>, total: Option<f32>) {
    match used {
        None => write!(buf, "--").expect("文字缓冲溢出"),
        Some(u) => match total {
            None => {
                write!(buf, "{}MB", round_even(u as f64) as i64).expect("文字缓冲溢出");
            }
            Some(t) => {
                write!(
                    buf,
                    "{} / {}MB",
                    round_even(u as f64) as i64,
                    round_even(t as f64) as i64
                )
                .expect("文字缓冲溢出");
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 逐像素参考实现：源 (x, y) 落到目标 (y, HEIGHT-1-x)
    fn 参考旋转(src: &[u8]) -> Vec<u8> {
        let mut dst = vec![0u8; WIDTH * HEIGHT * 4];
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let si = (y * WIDTH + x) * 4;
                let di = ((HEIGHT - 1 - x) * WIDTH + y) * 4;
                dst[di] = src[si];
                dst[di + 1] = src[si + 1];
                dst[di + 2] = src[si + 2];
                dst[di + 3] = 255;
            }
        }
        dst
    }

    #[test]
    fn 旋转与逐像素参考实现一致() {
        let mut src = vec![0u8; WIDTH * HEIGHT * 4];
        for (i, b) in src.iter_mut().enumerate() {
            *b = (i * 7 % 251) as u8;
        }
        let got = rotate_ccw(&src);
        assert_eq!(got.len(), WIDTH * HEIGHT * 4);
        assert_eq!(got, 参考旋转(&src));
        for px in got.chunks_exact(4) {
            assert_eq!(px[3], 255);
        }
    }

    #[test]
    fn 页文件画布与普通画布像素一致() {
        let plain = Canvas::new(32, 32, BG);
        let shared = Canvas::new_shared(32, 32, BG).expect("页文件画布应该能建立");
        let color = Rgba::rgb(0x12, 0x34, 0x56);
        for c in [&plain, &shared] {
            c.fill_rect(2.0, 3.0, 10.0, 7.0, color);
            c.hline(0.0, 32.0, 20.0, WHITE);
            c.blend(5, 5, Rgba::argb(128, 0xFF, 0xFF, 0xFF), 0.5);
        }
        assert_eq!(plain.pixels(), shared.pixels());
    }

    #[test]
    fn 旋转方向是逆时针() {
        let mut src = vec![0u8; WIDTH * HEIGHT * 4];
        src[0] = 1;
        src[1] = 2;
        src[2] = 3;
        src[3] = 255;
        let got = rotate_ccw(&src);
        let di = ((HEIGHT - 1) * WIDTH) * 4;
        assert_eq!(&got[di..di + 4], &[1, 2, 3, 255]);
    }
}
