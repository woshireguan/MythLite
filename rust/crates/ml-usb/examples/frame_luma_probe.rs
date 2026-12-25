// 亮度残差探查：看亮度残差是否与像素位置或相邻像素有关（抖动或误差扩散）。

use std::process::ExitCode;

const WIDTH: usize = 480;
const HEIGHT: usize = 480;
const PIXELS: usize = WIDTH * HEIGHT;
const HEADER: usize = 8;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 2 {
        eprintln!("用法：frame_luma_probe <源帧文件> <线上帧文件>");
        return ExitCode::FAILURE;
    }
    let source = std::fs::read(&args[0]).expect("读源帧失败");
    let frame = std::fs::read(&args[1]).expect("读线上帧失败");

    let mut red = vec![0i32; PIXELS];
    let mut green = vec![0i32; PIXELS];
    let mut blue = vec![0i32; PIXELS];
    let mut observed = vec![0i32; PIXELS];
    for index in 0..PIXELS {
        blue[index] = source[index * 4] as i32;
        green[index] = source[index * 4 + 1] as i32;
        red[index] = source[index * 4 + 2] as i32;
        observed[index] = frame[HEADER + index * 2 + 1] as i32;
    }

    // 当前最好的整数公式：((66R + 130G + 26B) >> 8) + 16
    let predicted: Vec<i32> = (0..PIXELS)
        .map(|i| ((66 * red[i] + 130 * green[i] + 26 * blue[i]) >> 8) + 16)
        .collect();
    let residual: Vec<i32> = (0..PIXELS).map(|i| observed[i] - predicted[i]).collect();

    let mut histogram = [0usize; 7];
    for value in &residual {
        let slot = (value + 3).clamp(0, 6) as usize;
        histogram[slot] += 1;
    }
    println!("残差分布（-3..+3）：{:?}", histogram);

    println!("按 (x%2, y%2) 分组的平均残差：");
    for y_parity in 0..2 {
        for x_parity in 0..2 {
            let mut sum = 0i64;
            let mut count = 0i64;
            for y in 0..HEIGHT {
                for x in 0..WIDTH {
                    if x % 2 == x_parity && y % 2 == y_parity {
                        sum += residual[y * WIDTH + x] as i64;
                        count += 1;
                    }
                }
            }
            println!("  x%2={} y%2={} 平均 {:.4}（{} 个）", x_parity, y_parity, sum as f64 / count as f64, count);
        }
    }

    println!("按 (x%4, y%4) 分组的平均残差：");
    for y_mod in 0..4 {
        let mut line = String::new();
        for x_mod in 0..4 {
            let mut sum = 0i64;
            let mut count = 0i64;
            for y in 0..HEIGHT {
                for x in 0..WIDTH {
                    if x % 4 == x_mod && y % 4 == y_mod {
                        sum += residual[y * WIDTH + x] as i64;
                        count += 1;
                    }
                }
            }
            line.push_str(&format!("{:+.3} ", sum as f64 / count as f64));
        }
        println!("  y%4={} {}", y_mod, line);
    }

    // 误差扩散：残差是否与左邻残差相关
    let mut same = 0i64;
    let mut total = 0i64;
    for y in 0..HEIGHT {
        for x in 1..WIDTH {
            let index = y * WIDTH + x;
            if residual[index] == residual[index - 1] {
                same += 1;
            }
            total += 1;
        }
    }
    println!("残差与左邻相同的比例：{:.4}", same as f64 / total as f64);

    // 奇偶像素分别搜索整数系数
    for parity in 0..2usize {
        let mut best = (0usize, 0, 0, 0, 0, 0);
        for a in 60..=72 {
            for b in 120..=140 {
                for c in 20..=32 {
                    for k in [0, 64, 128, 192] {
                        for base in [15, 16, 17] {
                            let mut hits = 0usize;
                            for index in (parity..PIXELS).step_by(2) {
                                let value = ((a * red[index] + b * green[index] + c * blue[index] + k) >> 8) + base;
                                if value.clamp(16, 235) == observed[index] {
                                    hits += 1;
                                }
                            }
                            if hits > best.0 {
                                best = (hits, a, b, c, k, base);
                            }
                        }
                    }
                }
            }
        }
        println!(
            "奇偶={} 最佳整数公式：命中 {} / {}  系数R={} 系数G={} 系数B={} 偏移={} 基数={}",
            parity,
            best.0,
            PIXELS / 2,
            best.1,
            best.2,
            best.3,
            best.4,
            best.5
        );
    }
    ExitCode::SUCCESS
}
