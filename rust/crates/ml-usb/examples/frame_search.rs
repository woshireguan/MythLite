// 线上帧公式搜索：在整数系数网格里找出与厂商线上帧逐字节完全一致的亮度与色度换算。

use std::process::ExitCode;

const WIDTH: usize = 480;
const HEIGHT: usize = 480;
const PIXELS: usize = WIDTH * HEIGHT;
const HEADER: usize = 8;

fn clamp_byte(value: i32, low: i32, high: i32) -> u8 {
    if value < low {
        low as u8
    } else if value > high {
        high as u8
    } else {
        value as u8
    }
}

/// 亮度候选：((a·R + b·G + c·B + k) >> 8) + 基数，再夹到 16..235。
fn search_luma(red: &[i32], green: &[i32], blue: &[i32], observed: &[u8]) -> Vec<(usize, i32, i32, i32, i32, i32)> {
    let mut results = Vec::new();
    for a in 65..=69 {
        for b in 127..=132 {
            for c in 24..=28 {
                for k in [0, 128] {
                    for base in [15, 16] {
                        let mut hits = 0usize;
                        for index in 0..PIXELS {
                            let value = ((a * red[index] + b * green[index] + c * blue[index] + k) >> 8) + base;
                            if clamp_byte(value, 16, 235) == observed[index] {
                                hits += 1;
                            }
                        }
                        results.push((hits, a, b, c, k, base));
                    }
                }
            }
        }
    }
    results.sort_by(|left, right| right.0.cmp(&left.0));
    results
}

/// 色度候选：取样方式决定输入，公式与亮度同形，夹到 16..240。
#[allow(clippy::too_many_arguments)]
fn search_chroma(
    red: &[i32],
    green: &[i32],
    blue: &[i32],
    observed: &[u8],
    a_range: std::ops::RangeInclusive<i32>,
    b_range: std::ops::RangeInclusive<i32>,
    c_range: std::ops::RangeInclusive<i32>,
    averaging: u8,
) -> Vec<(usize, i32, i32, i32, i32, i32, u8)> {
    let mut results = Vec::new();
    for a in a_range {
        for b in b_range.clone() {
            for c in c_range.clone() {
                for k in [0, 128] {
                    for base in [127, 128] {
                        let mut hits = 0usize;
                        for pair in 0..PIXELS / 2 {
                            let left = pair * 2;
                            let right = left + 1;
                            let (r, g, bl) = match averaging {
                                0 => (red[left], green[left], blue[left]),
                                1 => (red[right], green[right], blue[right]),
                                _ => {
                                    let sum_r = red[left] + red[right];
                                    let sum_g = green[left] + green[right];
                                    let sum_b = blue[left] + blue[right];
                                    (
                                        (sum_r + 1) / 2,
                                        (sum_g + 1) / 2,
                                        (sum_b + 1) / 2,
                                    )
                                }
                            };
                            let value = ((a * r + b * g + c * bl + k) >> 8) + base;
                            if clamp_byte(value, 16, 240) == observed[pair] {
                                hits += 1;
                            }
                        }
                        results.push((hits, a, b, c, k, base, averaging));
                    }
                }
            }
        }
    }
    results.sort_by(|left, right| right.0.cmp(&left.0));
    results
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 2 {
        eprintln!("用法：frame_search <源帧文件> <线上帧文件>");
        return ExitCode::FAILURE;
    }
    let source = match std::fs::read(&args[0]) {
        Ok(bytes) => bytes,
        Err(error) => {
            eprintln!("读源帧失败：{}", error);
            return ExitCode::FAILURE;
        }
    };
    let frame = match std::fs::read(&args[1]) {
        Ok(bytes) => bytes,
        Err(error) => {
            eprintln!("读线上帧失败：{}", error);
            return ExitCode::FAILURE;
        }
    };
    if source.len() != PIXELS * 4 || frame.len() != HEADER + PIXELS * 2 + 8 {
        eprintln!("长度不对：源帧 {} 字节，线上帧 {} 字节", source.len(), frame.len());
        return ExitCode::FAILURE;
    }

    let mut red = Vec::with_capacity(PIXELS);
    let mut green = Vec::with_capacity(PIXELS);
    let mut blue = Vec::with_capacity(PIXELS);
    let mut luma = Vec::with_capacity(PIXELS);
    let mut chroma_u = Vec::with_capacity(PIXELS / 2);
    let mut chroma_v = Vec::with_capacity(PIXELS / 2);
    for index in 0..PIXELS {
        blue.push(source[index * 4] as i32);
        green.push(source[index * 4 + 1] as i32);
        red.push(source[index * 4 + 2] as i32);
        luma.push(frame[HEADER + index * 2 + 1]);
    }
    for pair in 0..PIXELS / 2 {
        chroma_u.push(frame[HEADER + pair * 4]);
        chroma_v.push(frame[HEADER + pair * 4 + 2]);
    }

    let luma_results = search_luma(&red, &green, &blue, &luma);
    println!("亮度候选前五（命中数 / 系数R / 系数G / 系数B / 偏移 / 基数），样本 {}", PIXELS);
    for item in luma_results.iter().take(5) {
        println!("  {} {} {} {} {} {}", item.0, item.1, item.2, item.3, item.4, item.5);
    }

    for (name, observed, a_range, b_range, c_range) in [
        ("色度 U", &chroma_u, -40..=-34, -77..=-71, 108..=114),
        ("色度 V", &chroma_v, 109..=115, -97..=-91, -21..=-15),
    ] {
        let mut all = Vec::new();
        for averaging in 0..3u8 {
            let mut part = search_chroma(&red, &green, &blue, observed, a_range.clone(), b_range.clone(), c_range.clone(), averaging);
            all.append(&mut part);
        }
        all.sort_by(|left, right| right.0.cmp(&left.0));
        println!("{name} 候选前五（命中数 / 系数R / 系数G / 系数B / 偏移 / 基数 / 取样方式），样本 {}", PIXELS / 2);
        for item in all.iter().take(5) {
            println!("  {} {} {} {} {} {} {}", item.0, item.1, item.2, item.3, item.4, item.5, item.6);
        }
    }
    ExitCode::SUCCESS
}
