//! BGRA 画布与基本图元
//!
//! 坐标与 GDI+ 一致：原点左上角，y 向下。
//! SmoothingMode.None 下 GDI+ 把浮点矩形取整后再填充，这里照搬同样的取整规则。
//!
//! 画布底层是一块 32 位 DIB 位图，文字由 GDI+ 直接画进这块内存，
//! 其余图元由 Rust 直接写像素。

use crate::gdi::Surface;
use crate::gdiplus::Graphics;

/// 颜色按 BGRA 存放，顺序与送进厂商模块的原始像素一致
#[derive(Clone, Copy, Debug)]
pub struct Rgba(pub u8, pub u8, pub u8, pub u8);

impl Rgba {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Rgba {
        Rgba(b, g, r, 255)
    }
    pub const fn argb(a: u8, r: u8, g: u8, b: u8) -> Rgba {
        Rgba(b, g, r, a)
    }
    /// GDI+ 的颜色值是 0xAARRGGBB
    pub fn to_argb(&self) -> u32 {
        ((self.3 as u32) << 24) | ((self.2 as u32) << 16) | ((self.1 as u32) << 8) | self.0 as u32
    }
}

/// GDI+ 在 PixelOffsetMode.Half 下把图形整体左移半个像素，
/// 填充时按像素的左上角是否落在形状内取样，所以边界一律向上取整
fn ceil_px(v: f32) -> i32 {
    (v - 0.5).ceil() as i32
}

pub struct Canvas {
    surface: Surface,
    graphics: Graphics,
}

impl Canvas {
    pub fn new(w: usize, h: usize, bg: Rgba) -> Canvas {
        Canvas::from_surface(Surface::new(w, h), bg)
    }

    /// 建一块像素来自页文件映射段的画布
    pub fn new_shared(w: usize, h: usize, bg: Rgba) -> Result<Canvas, String> {
        let surface = Surface::new_shared(w, h)?;
        Ok(Canvas::from_surface(surface, bg))
    }

    fn from_surface(surface: Surface, bg: Rgba) -> Canvas {
        let graphics = Graphics::new(surface.dc);
        let canvas = Canvas { surface, graphics };
        // CreateDIBSection 给的像素缓冲按 4 字节对齐，整块按 32 位填比逐字节写快一个数量级
        assert_eq!(
            canvas.surface.bits as usize % 4,
            0,
            "DIB 像素缓冲不是 4 字节对齐"
        );
        canvas.clear(bg);
        canvas
    }

    /// 重新填满底色，像素缓冲整块按 32 位写。
    pub fn clear(&self, bg: Rgba) {
        let packed = u32::from_ne_bytes([bg.0, bg.1, bg.2, bg.3]);
        unsafe {
            std::slice::from_raw_parts_mut(
                self.surface.bits as *mut u32,
                self.surface.w * self.surface.h,
            )
            .fill(packed);
        }
    }

    /// DIB 像素原始字节，按 BGRA 排列。
    pub fn pixels(&self) -> &[u8] {
        let len = self.surface.w * self.surface.h * 4;
        unsafe { std::slice::from_raw_parts(self.surface.bits, len) }
    }

    /// GDI+ 绘图上下文，文字绘制用
    pub fn graphics(&self) -> &Graphics {
        &self.graphics
    }

    /// 填充矩形
    pub fn fill_rect(&self, x: f32, y: f32, w: f32, h: f32, c: Rgba) {
        let x0 = ceil_px(x);
        let y0 = ceil_px(y);
        let x1 = ceil_px(x + w);
        let y1 = ceil_px(y + h);
        for py in y0.max(0)..y1.min(self.surface.h as i32) {
            for px in x0.max(0)..x1.min(self.surface.w as i32) {
                self.blend(px, py, c, 1.0);
            }
        }
    }

    /// 描边矩形，笔画以路径为中心
    pub fn stroke_rect(&self, x: f32, y: f32, w: f32, h: f32, c: Rgba, t: f32) {
        let left = ceil_px(x) as f32;
        let top = ceil_px(y) as f32;
        let right = ceil_px(x + w) as f32;
        let bottom = ceil_px(y + h) as f32;
        let half = t / 2.0;
        // 四条边的覆盖区间
        let bands: [(f32, f32, f32, f32); 4] = [
            (left - half, right + half, top - half, top + half),
            (left - half, right + half, bottom - half, bottom + half),
            (left - half, left + half, top - half, bottom + half),
            (right - half, right + half, top - half, bottom + half),
        ];
        for (bx0, bx1, by0, by1) in bands {
            let x0 = ceil_px(bx0);
            let y0 = ceil_px(by0);
            let x1 = ceil_px(bx1);
            let y1 = ceil_px(by1);
            for py in y0.max(0)..y1.min(self.surface.h as i32) {
                for px in x0.max(0)..x1.min(self.surface.w as i32) {
                    self.blend(px, py, c, 1.0);
                }
            }
        }
    }

    /// 水平线，1 像素宽的笔以 y 为中心，笔迹落在 y-1 行
    pub fn hline(&self, x1: f32, x2: f32, y: f32, c: Rgba) {
        let xa = ceil_px(x1.min(x2));
        let xb = ceil_px(x1.max(x2));
        let py = ceil_px(y - 0.5);
        for px in xa.max(0)..xb.min(self.surface.w as i32) {
            self.blend(px, py, c, 1.0);
        }
    }

    /// 把颜色按覆盖率混到像素上
    pub fn blend(&self, x: i32, y: i32, c: Rgba, coverage: f32) {
        let w = self.surface.w as i32;
        let h = self.surface.h as i32;
        if x < 0 || y < 0 || x >= w || y >= h {
            return;
        }
        let cov = coverage.clamp(0.0, 1.0);
        if cov <= 0.0 {
            return;
        }
        let a = cov * (c.3 as f32 / 255.0);
        if a <= 0.0 {
            return;
        }
        let i = (y as usize * w as usize + x as usize) * 4;
        let p = unsafe { self.surface.bits.add(i) };
        if a >= 1.0 {
            // 完全不透明：逐通道算出来就是源色本身，直接写，不必走浮点
            unsafe {
                p.write(c.0);
                p.add(1).write(c.1);
                p.add(2).write(c.2);
                p.add(3).write(255);
            }
            return;
        }
        let src = [c.0, c.1, c.2];
        unsafe {
            for k in 0..3 {
                let s = src[k] as f32;
                let d = p.add(k).read() as f32;
                let v = (s * a + d * (1.0 - a) + 0.5).floor();
                p.add(k).write(v.clamp(0.0, 255.0) as u8);
            }
            p.add(3).write(255);
        }
    }

    /// 取出帧缓冲，alpha 统一置 255，与 C# 版一致
    #[cfg(test)]
    pub fn into_buf(self) -> Vec<u8> {
        let len = self.surface.w * self.surface.h * 4;
        let mut buf = unsafe { std::slice::from_raw_parts(self.surface.bits, len) }.to_vec();
        for px in buf.chunks_exact_mut(4) {
            px[3] = 255;
        }
        buf
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 背景色按 BGRA 落进缓冲，alpha 取出时统一是 255
    #[test]
    fn 背景填充与不透明像素正确() {
        let c = Canvas::new(16, 16, Rgba::rgb(0x80, 0x72, 0xD4));
        let buf = c.into_buf();
        assert_eq!(buf.len(), 16 * 16 * 4);
        for px in buf.chunks_exact(4) {
            assert_eq!(px, &[0xD4, 0x72, 0x80, 255]);
        }
    }

    /// 混色之后像素仍然不透明，取出时 alpha 不会被混色结果改掉
    #[test]
    fn 混色后像素保持不透明() {
        let c = Canvas::new(8, 8, Rgba::rgb(0, 0, 0));
        c.blend(3, 3, Rgba::argb(128, 0xFF, 0xFF, 0xFF), 1.0);
        let buf = c.into_buf();
        let px = &buf[(3 * 8 + 3) * 4..(3 * 8 + 3) * 4 + 4];
        assert_eq!(px[3], 255);
        assert!(px[0] > 0 && px[1] > 0 && px[2] > 0, "半透明白色应该把黑色提亮");
    }

    /// 完全不透明时直接写源色，结果与逐通道浮点混色一致
    #[test]
    fn 不透明混色等于源色() {
        let color = Rgba::rgb(0x12, 0x34, 0x56);
        let c = Canvas::new(4, 4, Rgba::rgb(0x80, 0x72, 0xD4));
        c.blend(1, 1, color, 1.0);
        let buf = c.into_buf();
        assert_eq!(&buf[(1 * 4 + 1) * 4..(1 * 4 + 1) * 4 + 4], &[color.0, color.1, color.2, 255]);
    }

    /// 半透明混色按覆盖率落在源色与底色之间
    #[test]
    fn 半透明混色落在两色之间() {
        let c = Canvas::new(4, 4, Rgba::rgb(0, 0, 0));
        c.blend(2, 2, Rgba::rgb(200, 200, 200), 0.5);
        let buf = c.into_buf();
        let px = &buf[(2 * 4 + 2) * 4..(2 * 4 + 2) * 4 + 4];
        assert_eq!(px[3], 255);
        assert_eq!(px[0], 100);
        assert_eq!(px[1], 100);
        assert_eq!(px[2], 100);
    }
}
