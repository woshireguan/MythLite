// 帧构造核对：把一张源帧转成线上帧，打印长度、头部、尾部与 FNV-1a 校验和；
// 给了线上帧文件时再逐字节比对，用来确认自建通道的帧与厂商插件发出的帧完全一致。

use std::process::ExitCode;

/// FNV-1a 64 位校验和：与抓取日志里的算法一致。
fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(path) = args.first() else {
        eprintln!("用法：frame_check <源帧文件> [旋转名称] [线上帧文件]");
        return ExitCode::FAILURE;
    };
    let rotation = match args.get(1).map(|s| s.as_str()) {
        None | Some("不旋转") | Some("none") => ml_usb::Rotation::None,
        Some("顺时针90") | Some("cw90") => ml_usb::Rotation::Clockwise90,
        Some("逆时针90") | Some("ccw90") => ml_usb::Rotation::CounterClockwise90,
        Some("旋转180") | Some("rot180") => ml_usb::Rotation::Rotate180,
        other => {
            eprintln!("旋转方式不对：{:?}", other);
            return ExitCode::FAILURE;
        }
    };
    let source = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) => {
            eprintln!("读源帧失败：{}", error);
            return ExitCode::FAILURE;
        }
    };
    let mut frame = Vec::new();
    if let Err(message) = ml_usb::frame::build_frame(&source, rotation, &mut frame) {
        eprintln!("构造线上帧失败：{}", message);
        return ExitCode::FAILURE;
    }
    let head: String = frame.iter().take(64).map(|b| format!("{:02x}", b)).collect();
    let tail: String = frame
        .iter()
        .rev()
        .take(16)
        .collect::<Vec<_>>()
        .iter()
        .rev()
        .map(|b| format!("{:02x}", b))
        .collect();
    println!(
        "长度={} 头部={} 尾部={} 校验和=0x{:016X}",
        frame.len(),
        head,
        tail,
        fnv1a64(&frame)
    );

    if let Some(expected_path) = args.get(2) {
        let expected = match std::fs::read(expected_path) {
            Ok(bytes) => bytes,
            Err(error) => {
                eprintln!("读线上帧失败：{}", error);
                return ExitCode::FAILURE;
            }
        };
        if expected.len() != frame.len() {
            println!(
                "长度不同：自建 {} 字节，线上 {} 字节",
                frame.len(),
                expected.len()
            );
            return ExitCode::FAILURE;
        }
        let mut different = 0usize;
        let mut first = None;
        for index in 0..frame.len() {
            if frame[index] != expected[index] {
                different += 1;
                if first.is_none() {
                    first = Some(index);
                }
            }
        }
        match first {
            None => println!("逐字节相同：{} 字节全部一致", frame.len()),
            Some(offset) => println!(
                "不同的字节数 {}，第一处在偏移 {}：自建 0x{:02X}，线上 0x{:02X}",
                different, offset, frame[offset], expected[offset]
            ),
        }
        if different > 0 {
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}
