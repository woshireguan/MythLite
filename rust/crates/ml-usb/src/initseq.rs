//! 厂商初始化序列。
//!
//! 序列是从厂商模块上抓下来的原始控制传输记录（ctrl_seq.json）里逐条落下来的，
//! 原样保存在 data/init_seq.txt 里，编译时用 include_str! 嵌进二进制。
//! 每行四段：请求类型、请求码、wValue、数据。
//!
//! 请求类型 0x21 是主机到设备的 SET_REPORT，0xA1 是设备到主机的 GET_REPORT，
//! wValue 恒为 0x0300，也就是 HID 特性报告（feature report）编号 0。

use crate::libusb::{Api, UsbDevHandle};

/// 编译期内嵌的厂商初始化序列。
pub const EMBEDDED_SEQUENCE: &str = include_str!("../data/init_seq.txt");
/// 首帧之前补发的两条：b6f24e 与 b5f242（关内存冻结）。
pub const EMBEDDED_PREFACE: &str = include_str!("../data/preface_seq.txt");
/// 第一帧发出之后补发的开视频一段。
pub const EMBEDDED_VIDEO_ON: &str = include_str!("../data/video_on_seq.txt");
/// 推流期间的保活：b50032 写一次再回读一次。
pub const EMBEDDED_KEEPALIVE: &str = include_str!("../data/keepalive_seq.txt");

/// 主机到设备的 SET_REPORT。
pub const REQUEST_TYPE_SET_REPORT: u8 = 0x21;
/// 设备到主机的 GET_REPORT。
pub const REQUEST_TYPE_GET_REPORT: u8 = 0xA1;
/// HID 请求码：设置报告。
pub const REQUEST_SET_REPORT: u8 = 0x09;
/// HID 请求码：取报告。
pub const REQUEST_GET_REPORT: u8 = 0x01;
/// wValue：HID 特性报告，报告编号 0。
pub const REPORT_VALUE_FEATURE: u16 = 0x0300;

/// 初始化序列里的一条控制传输。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InitStep {
    pub request_type: u8,
    pub request: u8,
    pub value: u16,
    pub data: [u8; 8],
}

/// 初始化序列的执行结果。
#[derive(Clone, Debug, Default)]
pub struct InitReport {
    pub total: usize,
    pub set_count: usize,
    pub get_count: usize,
    /// GET_REPORT 的回读内容与请求内容不一致的条目。
    pub readback_mismatch: Vec<ReadbackMismatch>,
    pub elapsed_ms: u64,
}

#[derive(Clone, Debug)]
pub struct ReadbackMismatch {
    pub index: usize,
    pub expected: [u8; 8],
    pub actual: [u8; 8],
}

/// 解析初始化序列文本。每行是「请求类型 请求码 wValue 数据」。
pub fn parse_sequence(text: &str) -> Result<Vec<InitStep>, String> {
    let mut steps = Vec::new();
    for (index, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() != 4 {
            return Err(format!("第 {} 行字段数不对：{}", index + 1, line));
        }
        let request_type = u8::from_str_radix(parts[0], 16)
            .map_err(|e| format!("第 {} 行请求类型解析失败：{}", index + 1, e))?;
        let request = u8::from_str_radix(parts[1], 16)
            .map_err(|e| format!("第 {} 行请求码解析失败：{}", index + 1, e))?;
        let value = u16::from_str_radix(parts[2], 16)
            .map_err(|e| format!("第 {} 行 wValue 解析失败：{}", index + 1, e))?;
        let data = parse_hex(parts[3])
            .map_err(|e| format!("第 {} 行数据解析失败：{}", index + 1, e))?;
        steps.push(InitStep {
            request_type,
            request,
            value,
            data,
        });
    }
    Ok(steps)
}

fn parse_hex(text: &str) -> Result<[u8; 8], String> {
    if text.len() != 16 {
        return Err(format!("数据长度应为 16 个十六进制字符，实际 {}", text.len()));
    }
    let mut out = [0u8; 8];
    for (i, slot) in out.iter_mut().enumerate() {
        *slot = u8::from_str_radix(&text[i * 2..i * 2 + 2], 16)
            .map_err(|e| format!("{}", e))?;
    }
    Ok(out)
}

/// 重放初始化序列。
///
/// delay_ms 是两条请求之间的等待。厂商一次完整初始化大约 975 毫秒跑完 162 条，
/// 平均每条约 6 毫秒，默认值就按这个节奏取。
pub fn replay(
    api: &Api,
    handle: UsbDevHandle,
    steps: &[InitStep],
    windex: u16,
    delay_ms: u64,
    timeout_ms: u32,
) -> Result<InitReport, String> {
    use std::time::Instant;
    let started = Instant::now();
    let mut report = InitReport {
        total: steps.len(),
        ..InitReport::default()
    };
    for (index, step) in steps.iter().enumerate() {
        match step.request_type {
            REQUEST_TYPE_SET_REPORT => {
                report.set_count += 1;
                let mut buffer = step.data;
                let sent = api.control_msg(
                    handle,
                    step.request_type,
                    step.request,
                    step.value,
                    windex,
                    &mut buffer,
                    timeout_ms,
                )?;
                if sent != buffer.len() {
                    return Err(format!(
                        "第 {} 条 SET_REPORT 只写出 {} 字节，期望 {} 字节",
                        index + 1,
                        sent,
                        buffer.len()
                    ));
                }
            }
            REQUEST_TYPE_GET_REPORT => {
                report.get_count += 1;
                let mut buffer = [0u8; 8];
                let got = api.control_msg(
                    handle,
                    step.request_type,
                    step.request,
                    step.value,
                    windex,
                    &mut buffer,
                    timeout_ms,
                )?;
                if got != buffer.len() {
                    return Err(format!(
                        "第 {} 条 GET_REPORT 只读回 {} 字节，期望 {} 字节",
                        index + 1,
                        got,
                        buffer.len()
                    ));
                }
                if buffer != step.data {
                    report.readback_mismatch.push(ReadbackMismatch {
                        index,
                        expected: step.data,
                        actual: buffer,
                    });
                }
            }
            other => {
                return Err(format!("第 {} 条请求类型不对：0x{:02X}", index + 1, other));
            }
        }
        if delay_ms > 0 {
            std::thread::sleep(std::time::Duration::from_millis(delay_ms));
        }
    }
    report.elapsed_ms = started.elapsed().as_millis() as u64;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 初始化序列条数与构成与厂商抓包一致() {
        let steps = parse_sequence(EMBEDDED_SEQUENCE).expect("序列应能解析");
        assert_eq!(steps.len(), 162);
        let set = steps
            .iter()
            .filter(|s| s.request_type == REQUEST_TYPE_SET_REPORT)
            .count();
        let get = steps
            .iter()
            .filter(|s| s.request_type == REQUEST_TYPE_GET_REPORT)
            .count();
        assert_eq!(set, 87);
        assert_eq!(get, 75);
        assert!(steps
            .iter()
            .all(|s| s.value == REPORT_VALUE_FEATURE));
    }

    #[test]
    fn 每条回读请求紧跟在同一份数据的设置请求后面() {
        let steps = parse_sequence(EMBEDDED_SEQUENCE).expect("序列应能解析");
        for (index, step) in steps.iter().enumerate() {
            if step.request_type != REQUEST_TYPE_GET_REPORT {
                continue;
            }
            let previous = steps[index - 1];
            assert_eq!(previous.request_type, REQUEST_TYPE_SET_REPORT);
            assert_eq!(previous.data, step.data);
        }
    }

    #[test]
    fn 首尾两条与抓包记录一致() {
        let steps = parse_sequence(EMBEDDED_SEQUENCE).expect("序列应能解析");
        assert_eq!(steps[0].request_type, REQUEST_TYPE_SET_REPORT);
        assert_eq!(steps[0].data, [0xa6, 0x03, 0x03, 0x00, 0x00, 0x00, 0x00, 0x00]);
        let last = steps[steps.len() - 1];
        assert_eq!(last.request_type, REQUEST_TYPE_SET_REPORT);
        assert_eq!(last.data, [0xa6, 0x04, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00]);
    }

    #[test]
    fn 首帧前序列与抓包一致() {
        let steps = parse_sequence(EMBEDDED_PREFACE).expect("序列应能解析");
        assert_eq!(steps.len(), 3);
        assert_eq!(steps[0].request_type, REQUEST_TYPE_SET_REPORT);
        assert_eq!(steps[0].data, [0xb6, 0xf2, 0x4e, 0x00, 0x00, 0x00, 0x00, 0x00]);
        assert_eq!(steps[1].request_type, REQUEST_TYPE_SET_REPORT);
        assert_eq!(steps[1].data, [0xb5, 0xf2, 0x42, 0x00, 0x00, 0x00, 0x00, 0x00]);
        assert_eq!(steps[2].request_type, REQUEST_TYPE_GET_REPORT);
        assert_eq!(steps[2].data, steps[1].data);
    }

    #[test]
    fn 开视频序列与抓包一致() {
        let steps = parse_sequence(EMBEDDED_VIDEO_ON).expect("序列应能解析");
        let types: Vec<u8> = steps.iter().map(|s| s.request_type).collect();
        assert_eq!(
            types,
            vec![
                REQUEST_TYPE_SET_REPORT,
                REQUEST_TYPE_GET_REPORT,
                REQUEST_TYPE_SET_REPORT,
                REQUEST_TYPE_SET_REPORT,
                REQUEST_TYPE_SET_REPORT,
                REQUEST_TYPE_GET_REPORT
            ]
        );
        let payloads: Vec<[u8; 8]> = steps.iter().map(|s| s.data).collect();
        assert_eq!(payloads[0], [0xb5, 0xf0, 0x05, 0x00, 0x00, 0x00, 0x00, 0x00]);
        assert_eq!(payloads[2], [0xb6, 0xf0, 0x05, 0x10, 0x00, 0x00, 0x00, 0x00]);
        assert_eq!(payloads[3], [0xa6, 0x05, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00]);
        assert_eq!(payloads[4], [0xb5, 0xc5, 0x55, 0x00, 0x00, 0x00, 0x00, 0x00]);
    }

    #[test]
    fn 保活序列是写一次回读一次() {
        let steps = parse_sequence(EMBEDDED_KEEPALIVE).expect("序列应能解析");
        assert_eq!(steps.len(), 2);
        assert_eq!(steps[0].request_type, REQUEST_TYPE_SET_REPORT);
        assert_eq!(steps[1].request_type, REQUEST_TYPE_GET_REPORT);
        assert_eq!(steps[0].data, [0xb5, 0x00, 0x32, 0x00, 0x00, 0x00, 0x00, 0x00]);
        assert_eq!(steps[1].data, steps[0].data);
    }

    #[test]
    fn 四份序列的请求类型与报告值都对() {
        for text in [EMBEDDED_SEQUENCE, EMBEDDED_PREFACE, EMBEDDED_VIDEO_ON, EMBEDDED_KEEPALIVE] {
            for step in parse_sequence(text).expect("序列应能解析") {
                assert!(step.request_type == REQUEST_TYPE_SET_REPORT || step.request_type == REQUEST_TYPE_GET_REPORT);
                assert_eq!(step.value, REPORT_VALUE_FEATURE);
            }
        }
    }
}
