//! 采集诊断：把「硬件不报这个值」与「接口调用失败」分开记录
//!
//! 面板上某一项显示 `--` 有两种完全不同的原因：这一项硬件与驱动本来就不提供，
//! 或者对应的接口调用返回了失败状态码。这里把两者分开记录，调用方能直接说明原因。
//!
//! 口径与 `ml-sensor-cpu` 的 `last_errors()` 对齐：取不到值的项都带上原因。

use std::fmt::Write as _;

/// 一个采集项的诊断状态
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GpuDiagStatus {
    /// 取到了值
    Ok,
    /// 硬件与驱动都不提供这一项
    Unsupported,
    /// ADL 里没有对应的导出函数
    Missing,
    /// 接口调用失败，携带状态码
    Failed(i32),
    /// 这一项存在，但这一次没有取到数据
    NoData,
}

impl GpuDiagStatus {
    /// 严重程度，数值越大越需要处理
    pub(crate) fn severity(&self) -> u8 {
        match self {
            GpuDiagStatus::Ok => 0,
            GpuDiagStatus::Unsupported => 1,
            GpuDiagStatus::NoData => 2,
            GpuDiagStatus::Missing => 3,
            GpuDiagStatus::Failed(_) => 4,
        }
    }
}

/// 一个采集项的诊断信息
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuDiagnostic {
    /// 采集项名称，与面板上的项对应
    pub item: &'static str,
    /// 这一项的状态
    pub status: GpuDiagStatus,
    /// 失败原因，状态是 Ok 时为空
    pub reason: String,
}

impl GpuDiagnostic {
    /// 取到了值的项
    pub fn ok(item: &'static str) -> GpuDiagnostic {
        GpuDiagnostic {
            item,
            status: GpuDiagStatus::Ok,
            reason: String::new(),
        }
    }

    /// 这一项是否没有取到值。取不到值时面板上显示 --
    pub fn is_failure(&self) -> bool {
        !matches!(self.status, GpuDiagStatus::Ok)
    }

    /// 把单项的可读描述写进已有字符串，不另建临时字符串
    pub fn describe_into(&self, out: &mut String) {
        match &self.status {
            GpuDiagStatus::Ok => {
                write!(out, "{} 正常", self.item).expect("写诊断描述失败");
            }
            GpuDiagStatus::Failed(code) => {
                write!(out, "{} {}（状态码 {code}）", self.item, self.reason)
                    .expect("写诊断描述失败");
            }
            _ => {
                write!(out, "{} {}", self.item, self.reason).expect("写诊断描述失败");
            }
        }
    }

    /// 单项的可读描述
    pub fn describe(&self) -> String {
        let mut out = String::new();
        self.describe_into(&mut out);
        out
    }
}

/// 把一轮采集的诊断信息拼成一行摘要，写进已有字符串
pub fn summarize_into(diags: &[GpuDiagnostic], out: &mut String) {
    out.clear();
    let failures = diags.iter().filter(|diag| diag.is_failure()).count();
    if failures == 0 {
        write!(out, "共 {} 项，全部正常", diags.len()).expect("写诊断摘要失败");
        return;
    }
    write!(out, "共 {} 项，失败 {} 项：", diags.len(), failures).expect("写诊断摘要失败");
    let mut first = true;
    for diag in diags.iter().filter(|diag| diag.is_failure()) {
        if !first {
            out.push('；');
        }
        diag.describe_into(out);
        first = false;
    }
}

/// 把一轮采集的诊断信息拼成一行摘要
pub fn summarize(diags: &[GpuDiagnostic]) -> String {
    let mut out = String::new();
    summarize_into(diags, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_ok_summary_only_counts_items() {
        let diags = vec![GpuDiagnostic::ok("核心温度"), GpuDiagnostic::ok("热点温度")];
        assert_eq!(summarize(&diags), "共 2 项，全部正常");
    }

    #[test]
    fn failed_summary_keeps_reason_and_status_code() {
        let diags = vec![
            GpuDiagnostic::ok("核心温度"),
            GpuDiagnostic {
                item: "显存已用",
                status: GpuDiagStatus::Failed(-1),
                reason: "ADL2_Adapter_DedicatedVRAMUsage_Get 调用失败".to_string(),
            },
        ];
        let summary = summarize(&diags);
        assert!(summary.contains("共 2 项，失败 1 项"));
        assert!(summary.contains("ADL2_Adapter_DedicatedVRAMUsage_Get 调用失败"));
        assert!(summary.contains("状态码 -1"));
    }

    #[test]
    fn unsupported_differs_from_failed() {
        let unsupported = GpuDiagnostic {
            item: "热点温度",
            status: GpuDiagStatus::Unsupported,
            reason: "硬件与驱动都不提供这一项".to_string(),
        };
        let failed = GpuDiagnostic {
            item: "热点温度",
            status: GpuDiagStatus::Failed(7),
            reason: "ADL2_OverdriveN_Temperature_Get 调用失败".to_string(),
        };
        assert!(unsupported.is_failure());
        assert!(failed.is_failure());
        assert_ne!(unsupported.status, failed.status);
        assert!(!unsupported.describe().contains("状态码"));
        assert!(failed.describe().contains("状态码 7"));
    }
}
