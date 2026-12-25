//! 自测入口：打印显卡各项读数、显存与物理内存读数，以及每一项取不到值的原因
//!
//! 运行：cargo run --release -p ml-sensor-gpu --example gpu_readings
use ml_sensor_gpu::{collect_diagnostics, memory_diagnostics, read_memory, summarize, GpuSensors};

/// 打印一个读数项，取不到显示 --
fn item(name: &str, value: Option<f32>, unit: &str) {
    match value {
        Some(v) => println!("  {:<10} {:>10.2} {}", name, v, unit),
        None => println!("  {:<10} {:>10} {}", name, "--", unit),
    }
}

fn main() {
    println!("=== 显卡读数 ===");
    match GpuSensors::new() {
        Ok(mut sensors) => {
            println!("能力: {}", sensors.capabilities());
            // 连采三次，第一次可能还没有稳定值
            for round in 1..=3 {
                let r = sensors.read();
                println!("--- 第 {} 次采集 ---", round);
                println!("  {:<10} {}", "名称", r.name);
                item("核心温度", r.temp, "C");
                item("热点温度", r.hot, "C");
                item("核心占用", r.load, "%");
                item("核心频率", r.clock, "MHz");
                item("显存频率", r.mem_clock, "MHz");
                item("风扇转速", r.fan_rpm, "RPM");
                item("风扇占空比", r.fan_pct, "%");
                item("显卡功耗", r.power, "W");
                item("显存已用", r.vram_used_mb, "MB");
                item("显存总量", r.vram_total_mb, "MB");
                item("显存已用ADL", sensors.vram_used_mb_adl(), "MB");
                item("显存已用计数器", sensors.vram_used_mb_pdh(), "MB");
                // 诊断信息：每一项取不到值的原因
                let diags = collect_diagnostics(&sensors);
                println!("  诊断: {}", summarize(&diags));
                for diag in diags.iter().filter(|diag| diag.is_failure()) {
                    println!("    失败: {}", diag.describe());
                }
                std::thread::sleep(std::time::Duration::from_millis(1100));
            }
        }
        Err(e) => println!("打开显卡传感器失败: {}", e),
    }

    println!();
    println!("=== 物理内存读数 ===");
    let m = read_memory();
    item("已用", m.used_gb, "GB");
    item("总量", m.total_gb, "GB");
    item("占用率", m.load, "%");
    for diag in memory_diagnostics() {
        println!("  诊断: {}", diag.describe());
    }
}
