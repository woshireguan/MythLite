//! 线上帧格式。
//!
//! 厂商模块把源缓冲（每像素 4 字节 BGRA）转成线上每像素 2 字节的 UYVY：
//! 每两个相邻输出像素一组，字节顺序是 U、Y1、V、Y2，色度取两个像素的四舍五入平均。
//! 亮度与色度按 BT.601 有限范围的整数系数换算，结果不夹取：
//! 纯黑得 Y=16，纯白得 Y=237，色度自然落在 16..239。
//!
//! 这套公式是拿厂商通道抓下来的整帧（460816 字节）与同一张源帧逐字节比对确认的：
//! 亮度 230400 个样本、色度 U 与 V 各 115200 个样本全部命中。
//!
//! 帧结构：8 字节头 + 480*480*2 字节像素 + 8 字节尾标。
//! 头是 FF 00 00 00 加 32 位大端的宽高编码（高 12 位是高度、低 12 位是宽度），
//! 480×480 的编码结果是 00 1E 01 E0，尾标是 FF C0 00 00 00 00 00 00。
//!
//! 厂商模块内部不做旋转，送进去什么方向就发什么方向。

/// 面板宽度。
pub const WIDTH: usize = 480;
/// 面板高度。
pub const HEIGHT: usize = 480;
/// 源缓冲长度：每像素 4 字节。
pub const SOURCE_BYTES: usize = WIDTH * HEIGHT * 4;
/// 线上每像素字节数。
pub const PIXEL_BYTES: usize = 2;
/// 帧头长度。
pub const HEADER_BYTES: usize = 8;
/// 帧尾标长度。
pub const TRAILER_BYTES: usize = 8;
/// 一帧的线上总长度。
pub const FRAME_BYTES: usize = HEADER_BYTES + WIDTH * HEIGHT * PIXEL_BYTES + TRAILER_BYTES;

/// 帧头前 4 字节。
pub const HEADER_PREFIX: [u8; 4] = [0xFF, 0x00, 0x00, 0x00];
/// 帧尾标。
pub const TRAILER: [u8; TRAILER_BYTES] = [0xFF, 0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00];

/// 送帧时的旋转方式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rotation {
    /// 不旋转，与厂商模块的行为一致。
    None,
    /// 顺时针 90 度。
    Clockwise90,
    /// 逆时针 90 度。
    CounterClockwise90,
    /// 旋转 180 度。
    Rotate180,
}

impl Rotation {
    pub fn name(&self) -> &'static str {
        match self {
            Rotation::None => "不旋转",
            Rotation::Clockwise90 => "顺时针 90 度",
            Rotation::CounterClockwise90 => "逆时针 90 度",
            Rotation::Rotate180 => "旋转 180 度",
        }
    }
}

/// 亮度：((66R + 130G + 26B) >> 8) + 16，输入 0..255 时结果落在 16..237。
fn luma(r: i32, g: i32, b: i32) -> u8 {
    (((66 * r + 130 * g + 26 * b) >> 8) + 16) as u8
}

/// 色度 U：((-38R - 74G + 112B) >> 8) + 128。
fn chroma_u(r: i32, g: i32, b: i32) -> u8 {
    (((-38 * r - 74 * g + 112 * b) >> 8) + 128) as u8
}

/// 色度 V：((112R - 94G - 18B) >> 8) + 128。
fn chroma_v(r: i32, g: i32, b: i32) -> u8 {
    (((112 * r - 94 * g - 18 * b) >> 8) + 128) as u8
}

/// 帧头 8 字节，与抓包一致
fn header() -> [u8; HEADER_BYTES] {
    // 宽高编码是 32 位大端：高 12 位放高度，低 12 位放宽度。
    let coded = ((HEIGHT as u32) << 12) | (WIDTH as u32);
    [
        HEADER_PREFIX[0],
        HEADER_PREFIX[1],
        HEADER_PREFIX[2],
        HEADER_PREFIX[3],
        ((coded >> 24) & 0xFF) as u8,
        ((coded >> 16) & 0xFF) as u8,
        ((coded >> 8) & 0xFF) as u8,
        (coded & 0xFF) as u8,
    ]
}

/// 把源缓冲按 UYVY 写进一块固定长度的已有缓冲。
/// out 的长度必须正好是 FRAME_BYTES。
pub fn encode_into(bgra: &[u8], rotation: Rotation, out: &mut [u8]) -> Result<(), String> {
    if bgra.len() != SOURCE_BYTES {
        return Err(format!(
            "源缓冲长度不对：期望 {} 字节（{}x{} 每像素 4 字节），实际 {} 字节",
            SOURCE_BYTES,
            WIDTH,
            HEIGHT,
            bgra.len()
        ));
    }
    if out.len() != FRAME_BYTES {
        return Err(format!(
            "线上帧缓冲长度不对：期望 {FRAME_BYTES} 字节，实际 {} 字节",
            out.len()
        ));
    }
    out[..HEADER_BYTES].copy_from_slice(&header());
    let mut pos = HEADER_BYTES;
    for y in 0..HEIGHT {
        for x in (0..WIDTH).step_by(2) {
            let (sx0, sy0) = source_position(x, y, rotation);
            let (sx1, sy1) = source_position(x + 1, y, rotation);
            let first = (sy0 * WIDTH + sx0) * 4;
            let second = (sy1 * WIDTH + sx1) * 4;
            let r0 = bgra[first + 2] as i32;
            let g0 = bgra[first + 1] as i32;
            let b0 = bgra[first] as i32;
            let r1 = bgra[second + 2] as i32;
            let g1 = bgra[second + 1] as i32;
            let b1 = bgra[second] as i32;
            // 色度取两个像素的四舍五入平均。
            let r = (r0 + r1 + 1) / 2;
            let g = (g0 + g1 + 1) / 2;
            let b = (b0 + b1 + 1) / 2;
            out[pos] = chroma_u(r, g, b);
            out[pos + 1] = luma(r0, g0, b0);
            out[pos + 2] = chroma_v(r, g, b);
            out[pos + 3] = luma(r1, g1, b1);
            pos += 4;
        }
    }
    out[pos..pos + TRAILER_BYTES].copy_from_slice(&TRAILER);
    Ok(())
}

/// 把源缓冲按 UYVY 写进线上帧。
/// out 会被清空并重新填满，长度固定为 FRAME_BYTES。
pub fn build_frame(bgra: &[u8], rotation: Rotation, out: &mut Vec<u8>) -> Result<(), String> {
    if bgra.len() != SOURCE_BYTES {
        return Err(format!(
            "源缓冲长度不对：期望 {} 字节（{}x{} 每像素 4 字节），实际 {} 字节",
            SOURCE_BYTES,
            WIDTH,
            HEIGHT,
            bgra.len()
        ));
    }
    out.clear();
    out.resize(FRAME_BYTES, 0);
    encode_into(bgra, rotation, out)
}

/// 输出像素 (x, y) 对应的源像素位置。
///
/// 逆时针 90 度用的映射与 C# 版 `RotateToBuffer` 完全一致：
/// 源像素 (sx, sy) 落到输出 (sy, 479 - sx)。
fn source_position(x: usize, y: usize, rotation: Rotation) -> (usize, usize) {
    match rotation {
        Rotation::None => (x, y),
        // 顺时针 90 度：源像素 (sx, sy) 落到输出 (479 - sy, sx)。
        Rotation::Clockwise90 => (y, WIDTH - 1 - x),
        // 逆时针 90 度：源像素 (sx, sy) 落到输出 (sy, 479 - sx)。
        Rotation::CounterClockwise90 => (HEIGHT - 1 - y, x),
        Rotation::Rotate180 => (WIDTH - 1 - x, HEIGHT - 1 - y),
    }
}

/// 生成一张纯色测试帧，方便确认通道本身通不通。
pub fn solid_frame(r: u8, g: u8, b: u8, out: &mut Vec<u8>) -> Result<(), String> {
    let mut source = vec![0u8; SOURCE_BYTES];
    for i in 0..(WIDTH * HEIGHT) {
        source[i * 4] = b;
        source[i * 4 + 1] = g;
        source[i * 4 + 2] = r;
        source[i * 4 + 3] = 255;
    }
    build_frame(&source, Rotation::None, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 输出像素在线上帧里的亮度字节位置：偶数像素是每组第二个字节，奇数像素是第四个。
    fn luma_offset(x: usize, y: usize) -> usize {
        let index = y * WIDTH + x;
        HEADER_BYTES + (index / 2) * 4 + if index % 2 == 0 { 1 } else { 3 }
    }

    #[test]
    fn 帧长与抓包一致() {
        assert_eq!(FRAME_BYTES, 460816);
    }

    #[test]
    fn 帧头与尾标与抓包一致() {
        let source = vec![0u8; SOURCE_BYTES];
        let mut frame = Vec::new();
        build_frame(&source, Rotation::None, &mut frame).expect("应能生成帧");
        assert_eq!(&frame[..8], &[0xFF, 0x00, 0x00, 0x00, 0x00, 0x1E, 0x01, 0xE0]);
        assert_eq!(&frame[FRAME_BYTES - 8..], &TRAILER);
    }

    #[test]
    fn 主题紫与抓到的厂商帧字节一致() {
        let mut source = vec![0u8; SOURCE_BYTES];
        // 主题紫 #8072D4，按 BGRA 排布；厂商线上帧的首组字节正是 a8 80 7f 80。
        // 一组两个像素都是主题紫，色度平均后与单像素相同。
        for pixel in 0..2 {
            source[pixel * 4] = 212;
            source[pixel * 4 + 1] = 114;
            source[pixel * 4 + 2] = 128;
        }
        let mut frame = Vec::new();
        build_frame(&source, Rotation::None, &mut frame).expect("应能生成帧");
        assert_eq!(&frame[HEADER_BYTES..HEADER_BYTES + 4], &[0xA8, 0x80, 0x7F, 0x80]);
    }

    #[test]
    fn 纯黑与纯白的亮度落在十六与二百三十七() {
        let black = vec![0u8; SOURCE_BYTES];
        let mut frame = Vec::new();
        build_frame(&black, Rotation::None, &mut frame).expect("应能生成帧");
        assert_eq!(&frame[HEADER_BYTES..HEADER_BYTES + 4], &[128, 16, 128, 16]);

        let white = vec![255u8; SOURCE_BYTES];
        build_frame(&white, Rotation::None, &mut frame).expect("应能生成帧");
        assert_eq!(&frame[HEADER_BYTES..HEADER_BYTES + 4], &[128, 237, 128, 237]);
    }

    #[test]
    fn 色度取两像素的四舍五入平均() {
        let mut source = vec![0u8; SOURCE_BYTES];
        // 左像素纯红、右像素纯蓝：平均后 R=128、B=128、G=0。
        source[2] = 255;
        source[4] = 255;
        let mut frame = Vec::new();
        build_frame(&source, Rotation::None, &mut frame).expect("应能生成帧");
        assert_eq!(frame[HEADER_BYTES], chroma_u(128, 0, 128));
        assert_eq!(frame[HEADER_BYTES + 2], chroma_v(128, 0, 128));
        // 亮度各自按自己的像素算：纯红与纯蓝的亮度不同。
        assert_eq!(frame[HEADER_BYTES + 1], luma(255, 0, 0));
        assert_eq!(frame[HEADER_BYTES + 3], luma(0, 0, 255));
    }

    /// C# 版 `RotateToBuffer` 的映射：源像素 (x, y) 落到输出 (y, 479 - x)。
    /// 这里按同样的规则独立构造期望值，不引入跨 crate 依赖。
    fn rotate_ccw_reference(source: &[u8]) -> Vec<u8> {
        let mut rotated = vec![0u8; SOURCE_BYTES];
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let source_index = (y * WIDTH + x) * 4;
                let nx = y;
                let ny = HEIGHT - 1 - x;
                let target_index = (ny * WIDTH + nx) * 4;
                rotated[target_index] = source[source_index];
                rotated[target_index + 1] = source[source_index + 1];
                rotated[target_index + 2] = source[source_index + 2];
                rotated[target_index + 3] = 255;
            }
        }
        rotated
    }

    /// 把已经排好方向的 BGRA 缓冲按线上 UYVY 展开成像素序列。
    fn to_uyvy_pixels(bgra: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(WIDTH * HEIGHT * PIXEL_BYTES);
        for index in (0..WIDTH * HEIGHT).step_by(2) {
            let first = index * 4;
            let second = first + 4;
            let r0 = bgra[first + 2] as i32;
            let g0 = bgra[first + 1] as i32;
            let b0 = bgra[first] as i32;
            let r1 = bgra[second + 2] as i32;
            let g1 = bgra[second + 1] as i32;
            let b1 = bgra[second] as i32;
            let r = (r0 + r1 + 1) / 2;
            let g = (g0 + g1 + 1) / 2;
            let b = (b0 + b1 + 1) / 2;
            out.push(chroma_u(r, g, b));
            out.push(luma(r0, g0, b0));
            out.push(chroma_v(r, g, b));
            out.push(luma(r1, g1, b1));
        }
        out
    }

    #[test]
    fn 逆时针旋转与_csharp_版的_rotate_to_buffer_一致() {
        // 像素颜色由坐标决定，任何错位都会让整帧比对失败。
        let mut source = vec![0u8; SOURCE_BYTES];
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let index = (y * WIDTH + x) * 4;
                source[index] = (x & 0xF8) as u8;
                source[index + 1] = (y & 0xFC) as u8;
                source[index + 2] = 0x40;
                source[index + 3] = 255;
            }
        }
        let mut frame = Vec::new();
        build_frame(&source, Rotation::CounterClockwise90, &mut frame).expect("应能生成帧");
        // 期望值按 C# 版 RotateToBuffer 的映射独立算出，整帧逐字节比对。
        let expected = to_uyvy_pixels(&rotate_ccw_reference(&source));
        let actual = &frame[HEADER_BYTES..HEADER_BYTES + expected.len()];
        assert_eq!(actual, expected.as_slice());
    }

    #[test]
    fn 顺时针与逆时针方向相反() {
        let mut source = vec![0u8; SOURCE_BYTES];
        // 源像素 (0,0) 标成白色。
        source[0] = 255;
        source[1] = 255;
        source[2] = 255;
        let mut clockwise = Vec::new();
        build_frame(&source, Rotation::Clockwise90, &mut clockwise).expect("应能生成帧");
        // 顺时针 90 度：源像素 (0,0) 落到输出 (479, 0)。
        assert_eq!(clockwise[luma_offset(WIDTH - 1, 0)], 237);
        let mut counter = Vec::new();
        build_frame(&source, Rotation::CounterClockwise90, &mut counter).expect("应能生成帧");
        // 逆时针 90 度：同一个源像素落到输出 (0, 479)，两个方向不会重合。
        assert_eq!(counter[luma_offset(0, HEIGHT - 1)], 237);
        // 顺时针那一帧在 (0, 479) 处是黑的，逆时针那一帧在 (479, 0) 处是黑的。
        assert_eq!(clockwise[luma_offset(0, HEIGHT - 1)], 16);
        assert_eq!(counter[luma_offset(WIDTH - 1, 0)], 16);
    }

    #[test]
    fn 源缓冲长度不对要报错() {
        let mut frame = Vec::new();
        assert!(build_frame(&[0u8; 10], Rotation::None, &mut frame).is_err());
    }
}
