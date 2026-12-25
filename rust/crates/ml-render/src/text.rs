//! 文字排版与绘制
//!
//! 文字用 GDI+ 的 DrawString 画，与 C# 版同一套引擎：
//! 字形光栅化、字距调整、首尾留白都由 GDI+ 决定，
//! 这里只负责每个槽位用哪个字体、字号，以及文字放在画面的哪个位置。
//!
//! 内存主数字走的是 GraphicsPath 描边加填充，不经过 GDI+ 的文字引擎，
//! 这一段用字体轮廓自己画，画法与 C# 版一致。

use crate::canvas::{Canvas, Rgba};
use crate::font::{self, FontId, LoadedFont};
use crate::gdiplus;
use ab_glyph::{Glyph, GlyphId, OutlinedGlyph, Outline, PxScale, PxScaleFactor, Point};
use std::sync::OnceLock;

/// 页面里用到的字体槽位
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Slot {
    NumHuge,
    NumBig,
    NumMid,
    NumSmall,
    EnLabel,
    EnTiny,
    CnMid,
    CnSmall,
    CnRam,
    EnRam,
    /// 内存主数字，走路径描边绘制
    EnRamStroke,
}

/// 系统字体的登记顺序，槽位按下标取用
/// Rajdhani 不在系统字体集合里，单独从私有字体集合取，下标为 RAJDHANI_INDEX
const GDI_FONTS: &[(&str, f32, bool)] = &[
    ("Microsoft Sans Serif", 46.0, true),
    ("Microsoft Sans Serif", 32.0, true),
    ("Microsoft Sans Serif", 24.0, true),
    ("Microsoft Sans Serif", 17.0, true),
    ("Microsoft Sans Serif", 12.0, true),
    ("Microsoft Sans Serif", 11.0, false),
    ("Microsoft YaHei", 14.0, true),
    ("Microsoft YaHei", 12.0, false),
    ("Microsoft YaHei", 20.0, true),
];
/// Rajdhani 在字体表里的下标
const RAJDHANI_INDEX: usize = 9;

/// 一个字体槽位的全部参数
pub struct SlotSpec {
    /// 路径描边绘制用的字面
    pub font: FontId,
    /// 路径描边绘制用的字号，像素
    pub size: f32,
    /// 路径描边绘制时，绘制原点到字形原点的横向偏移
    pub path_dx: f32,
    /// 路径描边绘制时，绘制原点到基线的距离
    pub path_dy: f32,
    /// 上升部
    pub ascent: f32,
    /// GDI+ 字体的下标
    gdi_index: usize,
}

fn spec(gdi_index: usize, font: FontId, size: f32) -> SlotSpec {
    let f = fonts().get(font);
    let upem = f.units_per_em();
    let (ascender, _, _) = f.metrics();
    SlotSpec {
        font,
        size,
        path_dx: 0.0,
        path_dy: 0.0,
        ascent: ascender / upem * size,
        gdi_index,
    }
}

/// 各槽位参数，与 C# 版的字体设置一一对应
pub fn slot_of(s: Slot) -> SlotSpec {
    match s {
        Slot::NumHuge => spec(0, FontId::MsSans, 46.0),
        Slot::NumBig => spec(1, FontId::MsSans, 32.0),
        Slot::NumMid => spec(2, FontId::MsSans, 24.0),
        Slot::NumSmall => spec(3, FontId::MsSans, 17.0),
        Slot::EnLabel => spec(4, FontId::MsSans, 12.0),
        Slot::EnTiny => spec(5, FontId::MsSans, 11.0),
        Slot::CnMid => spec(6, FontId::YaHeiBold, 14.0),
        Slot::CnSmall => spec(7, FontId::YaHei, 12.0),
        Slot::CnRam => spec(8, FontId::YaHeiBold, 20.0),
        Slot::EnRam => spec(RAJDHANI_INDEX, FontId::Rajdhani, 20.0),
        Slot::EnRamStroke => spec(RAJDHANI_INDEX, FontId::Rajdhani, 26.0),
    }
}

/// 全部字体，进程内只加载一次
pub struct Fonts {
    /// GDI+ 字体集合
    gdi: gdiplus::FontRegistry,
    ms_sans: LoadedFont,
    yahei: LoadedFont,
    yahei_bold: LoadedFont,
    rajdhani: LoadedFont,
}

impl Fonts {
    pub fn get(&self, id: FontId) -> &LoadedFont {
        match id {
            FontId::MsSans => &self.ms_sans,
            FontId::YaHei => &self.yahei,
            FontId::YaHeiBold => &self.yahei_bold,
            FontId::Rajdhani => &self.rajdhani,
        }
    }

    /// 取 GDI+ 字体
    pub fn gdi(&self, index: usize) -> &gdiplus::Font {
        self.gdi.font(index)
    }
}

static FONTS: OnceLock<Fonts> = OnceLock::new();

/// 取字体集合，缺文件直接崩，不做静默降级
pub fn fonts() -> &'static Fonts {
    FONTS.get_or_init(|| {
        let need = |id: FontId| -> LoadedFont {
            match font::load(id) {
                Some(f) => f,
                None => panic!(
                    "缺少字体文件 {}，在字体目录里找不到",
                    font::find_font_file(id)
                        .map(|p| p.display().to_string())
                        .unwrap_or_else(|| id.file_name().to_string())
                ),
            }
        };
        // 界面自带的 Rajdhani 没装到系统，收进私有字体集合，跟 C# 版 PrivateFontCollection 一致
        let mut gdi = gdiplus::FontRegistry::new(GDI_FONTS);
        for name in ["Rajdhani-Bold.ttf", "Rajdhani-SemiBold.ttf", "Rajdhani-Medium.ttf"] {
            let path =
                font::find_font_named(name).unwrap_or_else(|| panic!("缺少字体文件 {}", name));
            gdi.add_private_file(&path);
        }
        // Rajdhani 只能按字体族对象取，按族名新建会回落成 Microsoft Sans Serif
        let family_name = gdi.add_private_family("Rajdhani", 20.0, true);
        assert_eq!(family_name, "Rajdhani", "私有字体集合里的字体族名不对");

        Fonts {
            gdi,
            ms_sans: need(FontId::MsSans),
            yahei: need(FontId::YaHei),
            yahei_bold: need(FontId::YaHeiBold),
            rajdhani: need(FontId::Rajdhani),
        }
    })
}

/// MeasureString 的宽度
pub fn measure_width(canvas: &Canvas, text: &str, spec: &SlotSpec) -> f32 {
    let font = fonts().gdi(spec.gdi_index);
    canvas.graphics().measure_width(font, text)
}

/// 在指定位置画一行字
pub fn draw_text(canvas: &Canvas, text: &str, spec: &SlotSpec, x: f32, y: f32, color: Rgba) {
    let font = fonts().gdi(spec.gdi_index);
    canvas
        .graphics()
        .draw_text(font, text, x, y, color.to_argb());
}

/// 居中画一行字，参照 GDI+ 用 StringFormat 居中的画法
pub fn draw_text_center(
    canvas: &Canvas,
    text: &str,
    spec: &SlotSpec,
    rect: (f32, f32, f32, f32),
    color: Rgba,
) {
    let (x, y, w, h) = rect;
    let font = fonts().gdi(spec.gdi_index);
    canvas.graphics().draw_text_center(
        font,
        text,
        gdiplus::RectF {
            x,
            y,
            width: w,
            height: h,
        },
        color.to_argb(),
    );
}

/// 按路径方式画字：轮廓加粗后填充，与 C# 版 GraphicsPath 的画法一致
pub fn draw_text_stroked(
    canvas: &Canvas,
    text: &str,
    spec: &SlotSpec,
    x: f32,
    y: f32,
    color: Rgba,
    stroke: f32,
) {
    let font = fonts().get(spec.font);
    let scale = spec.size / font.units_per_em();
    let mut pen = x + spec.path_dx;
    let baseline = y + spec.ascent + spec.path_dy;
    for ch in text.chars() {
        let gid = font.glyph_index(ch);
        let adv = font.advance(gid) * scale;
        draw_glyph(canvas, font, gid, spec, pen, baseline, color, stroke);
        pen += adv;
    }
}

/// 画一个字形
fn draw_glyph(
    canvas: &Canvas,
    font: &LoadedFont,
    gid: u16,
    spec: &SlotSpec,
    pen_x: f32,
    baseline_y: f32,
    color: Rgba,
    stroke: f32,
) {
    let shape = font.outline(gid, spec.size);
    if shape.curves.is_empty() {
        return;
    }
    let out = if stroke > 0.0 {
        // 描边宽度的一半向外扩，填充后只剩外侧半像素
        let mut contours = shape.contours;
        font::expand_outline(&mut contours, stroke / 2.0);
        font::polyline_to_curves(&contours)
    } else {
        shape.curves
    };
    let bounds = font::bounds_of(&out);
    let outline = Outline { bounds, curves: out };
    let glyph = Glyph {
        id: GlyphId(gid),
        position: Point {
            x: pen_x,
            y: baseline_y,
        },
        scale: PxScale::from(1.0f32),
    };
    // 轮廓坐标已经是像素，缩放系数取 1
    let outlined = OutlinedGlyph::new(
        glyph,
        outline,
        PxScaleFactor {
            horizontal: 1.0,
            vertical: 1.0,
        },
    );
    // 光栅回调给的是字形包围盒内的相对坐标，要加回包围盒原点
    let px_bounds = outlined.px_bounds();
    let ox = px_bounds.min.x as i32;
    let oy = px_bounds.min.y as i32;
    outlined.draw(|x, y, cov| {
        // SmoothingMode.None 下 GDI+ 不做抗锯齿，覆盖率过半才算落笔
        if cov >= 0.5 {
            canvas.blend(ox + x as i32, oy + y as i32, color, 1.0);
        }
    });
}
