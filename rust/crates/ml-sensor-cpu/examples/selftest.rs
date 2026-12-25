//! ml-sensor-cpu 自测入口。需要管理员权限运行 PawnIO 设备。
//!
//! 用法：ml_sensor_cpu_selftest <模块目录>

use std::path::PathBuf;
use std::time::Duration;

use ml_sensor_cpu::CpuSensors;

fn format_option(value: Option<f32>, unit: &str) -> String {
    match value {
        Some(value) => format!("{:.1} {}", value, unit),
        None => "--".to_string(),
    }
}

fn main() {
    let module_dir = match std::env::args().nth(1) {
        Some(argument) => PathBuf::from(argument),
        None => {
            eprintln!("用法: ml_sensor_cpu_selftest <模块目录>");
            std::process::exit(2);
        }
    };

    println!("模块目录: {}", module_dir.display());
    let mut sensors = match CpuSensors::new(&module_dir) {
        Ok(sensors) => sensors,
        Err(message) => {
            eprintln!("初始化失败: {}", message);
            std::process::exit(1);
        }
    };
    println!("CPU 名称: {}", sensors.name());
    println!("逻辑处理器: {}", sensors.processor_count());
    println!("总线互斥量: {}", if sensors.uses_bus_mutex() { "已获取" } else { "不可用" });
    match sensors.smu_version() {
        Some(version) => println!("SMU 版本: 0x{:X}", version),
        None => println!("SMU 版本: --"),
    }

    for round in 1..=3 {
        let readings = sensors.read();
        println!(
            "采样 {}: 温度 {} | 占用 {} | 有效频率 {} | 封装功耗 {} | 风扇 {}",
            round,
            format_option(readings.temp, "C"),
            format_option(readings.load, "%"),
            format_option(readings.clock, "MHz"),
            format_option(readings.power, "W"),
            if readings.fans.is_empty() {
                "--".to_string()
            } else {
                readings
                    .fans
                    .iter()
                    .map(|rpm| format!("{:.0}", rpm))
                    .collect::<Vec<String>>()
                    .join(" / ")
            }
        );
        match sensors.fan_lock_state() {
            Some(state) => println!("  自检: {}", state.text()),
            None => println!("  自检: 尚未采样"),
        }
        for message in sensors.last_errors() {
            println!("  错误: {}", message);
        }
        if round < 3 {
            std::thread::sleep(Duration::from_secs(1));
        }
    }
}