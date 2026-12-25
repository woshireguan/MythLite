//! 字体加载与字形轮廓处理
//!
//! 字体文件用 memmap2 映射进地址空间，不整份读进堆内存；
//! 中文系统字体（msyh.ttc / msyhbd.ttc）单个十几兆，映射后只有用到的页才驻留。

use ab_glyph::{OutlineCurve, Point, Rect};
use std::path::{Path, PathBuf};

/// 页面用到的字体文件
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FontId {
    /// Microsoft Sans Serif，系统里没有粗体字面，GDI+ 会合成粗体
    MsSans,
    /// 微软雅黑常规
    YaHei,
    /// 微软雅黑粗体
    YaHeiBold,
    /// Rajdhani 粗体，界面自带的字体文件
    Rajdhani,
}

impl FontId {
    pub fn file_name(self) -> &'static str {
        match self {
            FontId::MsSans => "micross.ttf",
            FontId::YaHei => "msyh.ttc",
            FontId::YaHeiBold => "msyhbd.ttc",
            FontId::Rajdhani => "Rajdhani-Bold.ttf",
        }
    }
}

/// 一个字形的轮廓，原曲线与拍平折线各留一份
pub struct GlyphShape {
    /// 原始曲线，直接交给光栅器
    pub curves: Vec<OutlineCurve>,
    /// 拍平后的闭合折线，用来做法线外扩
    pub contours: Vec<Vec<Point>>,
}

/// 已加载的字体字面，数据来自内存映射
pub struct LoadedFont {
    face: ttf_parser::Face<'static>,
}

impl LoadedFont {
    pub fn units_per_em(&self) -> f32 {
        self.face.units_per_em() as f32
    }

    /// 字体度量：上升部、下降部（负值）、行间距，单位是字体单位
    pub fn metrics(&self) -> (f32, f32, f32) {
        (
            self.face.ascender() as f32,
            self.face.descender() as f32,
            self.face.line_gap() as f32,
        )
    }

    /// 字符对应的字形编号，缺字返回 0（.notdef）
    pub fn glyph_index(&self, ch: char) -> u16 {
        self.face.glyph_index(ch).map(|g| g.0).unwrap_or(0)
    }

    /// 字形的前进宽度，单位是字体单位
    pub fn advance(&self, gid: u16) -> f32 {
        self.face
            .glyph_hor_advance(ttf_parser::GlyphId(gid))
            .unwrap_or(0) as f32
    }

    /// 取字形轮廓并缩放到像素单位
    pub fn outline(&self, gid: u16, size: f32) -> GlyphShape {
        let scale = size / self.units_per_em();
        let mut builder = ShapeBuilder {
            curves: Vec::new(),
            contours: Vec::new(),
            cur: Vec::new(),
            last: Point { x: 0.0, y: 0.0 },
            last_move: None,
            scale,
        };
        self.face
            .outline_glyph(ttf_parser::GlyphId(gid), &mut builder);
        GlyphShape {
            curves: builder.curves,
            contours: builder.contours,
        }
    }
}

/// 收集轮廓曲线，坐标已换算成像素，同时保留拍平折线
struct ShapeBuilder {
    curves: Vec<OutlineCurve>,
    contours: Vec<Vec<Point>>,
    cur: Vec<Point>,
    last: Point,
    last_move: Option<Point>,
    scale: f32,
}

impl ShapeBuilder {
    fn pt(&self, x: f32, y: f32) -> Point {
        // 光栅器按 y 向上的坐标系处理，基线在 y=0
        Point {
            x: x * self.scale,
            y: y * self.scale,
        }
    }

    fn flush(&mut self) {
        if self.cur.len() > 1 {
            self.contours.push(std::mem::take(&mut self.cur));
        } else {
            self.cur.clear();
        }
    }
}

impl ttf_parser::OutlineBuilder for ShapeBuilder {
    fn move_to(&mut self, x: f32, y: f32) {
        self.flush();
        self.last = self.pt(x, y);
        self.last_move = Some(self.last);
        self.cur = vec![self.last];
    }

    fn line_to(&mut self, x: f32, y: f32) {
        let p = self.pt(x, y);
        self.curves.push(OutlineCurve::Line(self.last, p));
        self.last = p;
        self.cur.push(p);
    }

    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let c1 = self.pt(x1, y1);
        let p = self.pt(x, y);
        let start = self.last;
        self.curves.push(OutlineCurve::Quad(start, c1, p));
        self.last = p;
        let steps = 8;
        for i in 1..=steps {
            let t = i as f32 / steps as f32;
            let mt = 1.0 - t;
            self.cur.push(Point {
                x: mt * mt * start.x + 2.0 * mt * t * c1.x + t * t * p.x,
                y: mt * mt * start.y + 2.0 * mt * t * c1.y + t * t * p.y,
            });
        }
    }

    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let c1 = self.pt(x1, y1);
        let c2 = self.pt(x2, y2);
        let p = self.pt(x, y);
        let start = self.last;
        self.curves.push(OutlineCurve::Cubic(start, c1, c2, p));
        self.last = p;
        let steps = 12;
        for i in 1..=steps {
            let t = i as f32 / steps as f32;
            let mt = 1.0 - t;
            self.cur.push(Point {
                x: mt * mt * mt * start.x
                    + 3.0 * mt * mt * t * c1.x
                    + 3.0 * mt * t * t * c2.x
                    + t * t * t * p.x,
                y: mt * mt * mt * start.y
                    + 3.0 * mt * mt * t * c1.y
                    + 3.0 * mt * t * t * c2.y
                    + t * t * t * p.y,
            });
        }
    }

    fn close(&mut self) {
        if let Some(m) = self.last_move.take() {
            self.curves.push(OutlineCurve::Line(self.last, m));
            self.cur.push(m);
        }
        self.flush();
    }
}

/// 把轮廓沿法线方向外扩，模拟笔触覆盖轮廓的效果
///
/// delta 为外扩量（像素）。拐角处取相邻两条边法线的角平分线，
/// 实测与 C# 版 GraphicsPath 描边的落点最接近。
pub fn expand_outline(contours: &mut [Vec<Point>], delta: f32) {
    for pts in contours.iter_mut() {
        let n = pts.len();
        if n < 3 {
            continue;
        }
        let mut area = 0.0f32;
        for i in 0..n {
            let a = pts[i];
            let b = pts[(i + 1) % n];
            area += a.x * b.y - b.x * a.y;
        }
        // 屏幕坐标 y 向下：面积为正表示顺时针，外法线取 (dy, -dx)
        let sign = if area > 0.0 { 1.0 } else { -1.0 };
        let mut shifted = Vec::with_capacity(n);
        for i in 0..n {
            let prev = pts[(i + n - 1) % n];
            let cur = pts[i];
            let next = pts[(i + 1) % n];
            let nin = normal((cur.x - prev.x, cur.y - prev.y), sign);
            let nout = normal((next.x - cur.x, next.y - cur.y), sign);
            let mut bx = nin.0 + nout.0;
            let mut by = nin.1 + nout.1;
            let len = (bx * bx + by * by).sqrt();
            if len < 1e-6 {
                bx = 0.0;
                by = 0.0;
            } else {
                bx /= len;
                by /= len;
            }
            shifted.push(Point {
                x: cur.x + bx * delta,
                y: cur.y + by * delta,
            });
        }
        *pts = shifted;
    }
}

/// 边的外法线
fn normal(d: (f32, f32), sign: f32) -> (f32, f32) {
    let len = (d.0 * d.0 + d.1 * d.1).sqrt();
    if len < 1e-9 {
        return (0.0, 0.0);
    }
    let (dx, dy) = (d.0 / len, d.1 / len);
    (sign * dy, -sign * dx)
}

/// 闭合折线转回轮廓曲线，末点回到起点
pub fn polyline_to_curves(contours: &[Vec<Point>]) -> Vec<OutlineCurve> {
    let mut curves = Vec::new();
    for pts in contours {
        if pts.len() < 2 {
            continue;
        }
        for i in 1..pts.len() {
            curves.push(OutlineCurve::Line(pts[i - 1], pts[i]));
        }
        let first = pts[0];
        let last = pts[pts.len() - 1];
        if (first.x - last.x).abs() > 1e-6 || (first.y - last.y).abs() > 1e-6 {
            curves.push(OutlineCurve::Line(last, first));
        }
    }
    curves
}

/// 计算轮廓的像素包围盒
///
/// 光栅器按 y 向上的坐标系画，包围盒的 min.y 取轮廓里最大的 y（字形顶部），
/// max.y 取最小的 y（基线），这样换算到屏幕坐标后上下才是对的。
pub fn bounds_of(curves: &[OutlineCurve]) -> Rect {
    let mut min_x = f32::MAX;
    let mut min_y = f32::MAX;
    let mut max_x = f32::MIN;
    let mut max_y = f32::MIN;
    for c in curves {
        let pts: &[Point] = match *c {
            OutlineCurve::Line(a, b) => &[a, b],
            OutlineCurve::Quad(a, b, c) => &[a, b, c],
            OutlineCurve::Cubic(a, b, c, d) => &[a, b, c, d],
        };
        for p in pts {
            if p.x < min_x {
                min_x = p.x;
            }
            if p.y < min_y {
                min_y = p.y;
            }
            if p.x > max_x {
                max_x = p.x;
            }
            if p.y > max_y {
                max_y = p.y;
            }
        }
    }
    if min_x > max_x {
        return Rect {
            min: Point { x: 0.0, y: 0.0 },
            max: Point { x: 0.0, y: 0.0 },
        };
    }
    Rect {
        min: Point { x: min_x, y: max_y },
        max: Point { x: max_x, y: min_y },
    }
}


/// 字体查找目录：环境变量、程序旁边的 fonts、系统字体目录
pub fn font_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Ok(d) = std::env::var("ML_FONTS_DIR") {
        if !d.is_empty() {
            dirs.push(PathBuf::from(d));
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(p) = exe.parent() {
            dirs.push(p.join("fonts"));
        }
    }
    dirs.push(PathBuf::from(r"C:\Windows\Fonts"));
    dirs
}

/// 在候选目录里找字体文件
pub fn find_font_file(id: FontId) -> Option<PathBuf> {
    find_font_named(id.file_name())
}

/// 在候选目录里按文件名找字体文件
pub fn find_font_named(name: &str) -> Option<PathBuf> {
    for dir in font_dirs() {
        let p = dir.join(name);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

/// 映射字体文件并解析字面
pub fn load(id: FontId) -> Option<LoadedFont> {
    let path = find_font_file(id)?;
    load_path(&path)
}

/// 映射字体文件并解析字面，数据常驻映射页
pub fn load_path(path: &Path) -> Option<LoadedFont> {
    let file = std::fs::File::open(path).ok()?;
    // 只读映射，Windows 上不会写脏文件
    let mmap = unsafe { memmap2::MmapOptions::new().map(&file).ok()? };
    let leaked: &'static mut memmap2::Mmap = Box::leak(Box::new(mmap));
    let data: &'static [u8] = AsRef::<[u8]>::as_ref(&*leaked);
    // ttc 集合里第 0 号就是常规字面
    let face = ttf_parser::Face::parse(data, 0).ok()?;
    Some(LoadedFont { face })
}
