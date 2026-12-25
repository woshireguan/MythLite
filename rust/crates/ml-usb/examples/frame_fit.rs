// 线上帧拟合：用源帧与厂商线上帧反推亮度与色度的换算系数、色度取样方式和取整规则。

use std::process::ExitCode;

const WIDTH: usize = 480;
const HEIGHT: usize = 480;
const PIXELS: usize = WIDTH * HEIGHT;
const HEADER: usize = 8;

/// 高斯消元解四元一次方程组：增广矩阵四行五列。
fn solve(matrix: &mut [[f64; 5]; 4]) -> Option<[f64; 4]> {
    for column in 0..4 {
        let mut pivot = column;
        for row in (column + 1)..4 {
            if matrix[row][column].abs() > matrix[pivot][column].abs() {
                pivot = row;
            }
        }
        if matrix[pivot][column].abs() < 1e-12 {
            return None;
        }
        matrix.swap(column, pivot);
        let head = matrix[column][column];
        for item in matrix[column].iter_mut() {
            *item /= head;
        }
        for row in 0..4 {
            if row == column {
                continue;
            }
            let factor = matrix[row][column];
            if factor == 0.0 {
                continue;
            }
            for k in 0..5 {
                matrix[row][k] -= factor * matrix[column][k];
            }
        }
    }
    Some([matrix[0][4], matrix[1][4], matrix[2][4], matrix[3][4]])
}

/// 最小二乘拟合：目标值 = 常数 + 系数R·R + 系数G·G + 系数B·B。
fn fit(samples: &[(f64, f64, f64, f64)]) -> Option<[f64; 4]> {
    let mut matrix = [[0f64; 5]; 4];
    for (r, g, b, target) in samples {
        let row = [1.0, *r, *g, *b];
        for i in 0..4 {
            for j in 0..4 {
                matrix[i][j] += row[i] * row[j];
            }
            matrix[i][4] += row[i] * target;
        }
    }
    solve(&mut matrix)
}

/// 按拟合系数统计三种取整方式各命中多少个样本，以及最大偏差。
fn evaluate(samples: &[(f64, f64, f64, f64)], coefficients: &[f64; 4]) -> (usize, usize, usize, f64) {
    let mut floor_hits = 0usize;
    let mut round_hits = 0usize;
    let mut ceil_hits = 0usize;
    let mut max_error = 0f64;
    for (r, g, b, target) in samples {
        let predicted =
            coefficients[0] + coefficients[1] * r + coefficients[2] * g + coefficients[3] * b;
        let error = (predicted - target).abs();
        if error > max_error {
            max_error = error;
        }
        if predicted.floor() == *target {
            floor_hits += 1;
        }
        if predicted.round() == *target {
            round_hits += 1;
        }
        if predicted.ceil() == *target {
            ceil_hits += 1;
        }
    }
    (floor_hits, round_hits, ceil_hits, max_error)
}

fn report(name: &str, samples: &[(f64, f64, f64, f64)]) {
    let total = samples.len();
    match fit(samples) {
        Some(coefficients) => {
            let (floor_hits, round_hits, ceil_hits, max_error) = evaluate(samples, &coefficients);
            println!(
                "{name}: 样本 {total} 常数={:.6} 系数R={:.6} 系数G={:.6} 系数B={:.6} 最大偏差={:.4} 向下取整命中={floor_hits} 四舍五入命中={round_hits} 向上取整命中={ceil_hits}",
                coefficients[0], coefficients[1], coefficients[2], coefficients[3], max_error
            );
        }
        None => println!("{name}: 拟合失败，样本 {total}"),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 2 {
        eprintln!("用法：frame_fit <源帧文件> <线上帧文件>");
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

    let pixel = |index: usize| -> (f64, f64, f64) {
        (
            source[index * 4 + 2] as f64,
            source[index * 4 + 1] as f64,
            source[index * 4] as f64,
        )
    };

    // 亮度：每个像素一个 Y，在每像素第二个字节。
    let mut luma = Vec::with_capacity(PIXELS);
    for index in 0..PIXELS {
        let (r, g, b) = pixel(index);
        luma.push((r, g, b, frame[HEADER + index * 2 + 1] as f64));
    }
    report("亮度 Y", &luma);

    // 色度：每对像素一组，U 在每对第一个字节，V 在第三个字节。
    // 分别按「取左像素」「取右像素」「取两像素平均」三种取样方式拟合。
    let mut chroma_u = [Vec::new(), Vec::new(), Vec::new()];
    let mut chroma_v = [Vec::new(), Vec::new(), Vec::new()];
    for pair in 0..PIXELS / 2 {
        let left = pixel(pair * 2);
        let right = pixel(pair * 2 + 1);
        let average = (
            (left.0 + right.0) / 2.0,
            (left.1 + right.1) / 2.0,
            (left.2 + right.2) / 2.0,
        );
        let u = frame[HEADER + pair * 4] as f64;
        let v = frame[HEADER + pair * 4 + 2] as f64;
        chroma_u[0].push((left.0, left.1, left.2, u));
        chroma_u[1].push((right.0, right.1, right.2, u));
        chroma_u[2].push((average.0, average.1, average.2, u));
        chroma_v[0].push((left.0, left.1, left.2, v));
        chroma_v[1].push((right.0, right.1, right.2, v));
        chroma_v[2].push((average.0, average.1, average.2, v));
    }
    report("色度 U 取左像素", &chroma_u[0]);
    report("色度 U 取右像素", &chroma_u[1]);
    report("色度 U 取两像素平均", &chroma_u[2]);
    report("色度 V 取左像素", &chroma_v[0]);
    report("色度 V 取右像素", &chroma_v[1]);
    report("色度 V 取两像素平均", &chroma_v[2]);
    ExitCode::SUCCESS
}
