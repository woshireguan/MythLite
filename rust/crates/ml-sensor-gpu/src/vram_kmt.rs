//! 显存占用：用 D3DKMT 查询本机显卡的本地显存占用
//!
//! 口径与 ADL 的 DedicatedVRAMUsage、PDH 的 GPU Adapter Memory\Dedicated Usage 一致：
//! 本机实测（2026-12-25）两者都等于 D3DKMT 段组 LOCAL 的 BytesResident，
//! 也就是 AllocatedBytes + ModifiedBytes，按 MiB 向下取整。
//!
//! 这条查询不加载额外模块，也不产生常驻分配：ADL 的 DedicatedVRAMUsage
//! 第一次调用会常驻约 5 MB，所以显存占用不再调用它。

use std::ffi::c_void;

use windows_sys::Wdk::Graphics::Direct3D::{
    D3DKMTCloseAdapter, D3DKMTEnumAdapters2, D3DKMTQueryAdapterInfo, D3DKMTQueryStatistics,
    D3DKMTOpenAdapterFromLuid, D3DKMT_ADAPTERINFO, D3DKMT_ADAPTERREGISTRYINFO,
    D3DKMT_CLOSEADAPTER, D3DKMT_ENUMADAPTERS2, D3DKMT_OPENADAPTERFROMLUID,
    D3DKMT_QUERYADAPTERINFO, D3DKMT_QUERYSTATISTICS, D3DKMT_QUERYSTATISTICS_QUERY_SEGMENT_GROUP_USAGE,
    D3DKMT_QUERYSTATISTICS_SEGMENT_GROUP_USAGE,
    KMTQAITYPE_ADAPTERREGISTRYINFO,
};
use windows_sys::Win32::Foundation::LUID;

/// 一次枚举最多容纳的适配器数量
const MAX_ADAPTERS: usize = 16;
/// 物理适配器序号，单芯显卡固定是 0
const PHYSICAL_ADAPTER_INDEX: u16 = 0;
/// 本地显存段组
const SEGMENT_GROUP_LOCAL: u16 = 0;
/// 一 MiB 的字节数
const BYTES_PER_MB: u64 = 1024 * 1024;

/// 一块按名称匹配好的显卡，用来查询独占显存占用
pub struct VramKmt {
    luid: LUID,
}

impl VramKmt {
    /// 在 D3DKMT 的适配器列表里按 ADL 给出的显卡名找到同一块显卡
    pub fn open_for(adapter_name: &str) -> Result<VramKmt, String> {
        let mut adapters = [unsafe { std::mem::zeroed::<D3DKMT_ADAPTERINFO>() }; MAX_ADAPTERS];
        let mut list = D3DKMT_ENUMADAPTERS2 {
            NumAdapters: MAX_ADAPTERS as u32,
            pAdapters: adapters.as_mut_ptr(),
        };
        let status = unsafe { D3DKMTEnumAdapters2(&mut list) };
        if status < 0 {
            return Err(format!("D3DKMTEnumAdapters2 失败，状态码 {status}"));
        }
        let count = list.NumAdapters as usize;
        if count > MAX_ADAPTERS {
            return Err(format!(
                "D3DKMTEnumAdapters2 返回了 {count} 块适配器，超出 {MAX_ADAPTERS} 的上限"
            ));
        }
        let mut named: Vec<(LUID, String)> = Vec::new();
        for info in adapters[..count].iter() {
            if let Some(name) = adapter_registry_name(info.AdapterLuid) {
                named.push((info.AdapterLuid, name));
            }
        }
        let luid = pick_adapter(adapter_name, &named)?;
        Ok(VramKmt { luid })
    }

    /// 独占显存占用，MB：本地显存段组的已常驻字节数按 MiB 向下取整
    pub fn dedicated_usage_mb(&self) -> Result<f32, i32> {
        let mut query = unsafe { std::mem::zeroed::<D3DKMT_QUERYSTATISTICS>() };
        query.Type = D3DKMT_QUERYSTATISTICS_SEGMENT_GROUP_USAGE;
        query.AdapterLuid = self.luid;
        query.Anonymous.QuerySegmentGroupUsage = D3DKMT_QUERYSTATISTICS_QUERY_SEGMENT_GROUP_USAGE {
            PhysicalAdapterIndex: PHYSICAL_ADAPTER_INDEX,
            SegmentGroup: SEGMENT_GROUP_LOCAL,
        };
        let status = unsafe { D3DKMTQueryStatistics(&query) };
        if status < 0 {
            return Err(status);
        }
        let usage = unsafe { query.QueryResult.SegmentGroupUsageInformation };
        let bytes = usage.AllocatedBytes.saturating_add(usage.ModifiedBytes);
        Ok((bytes / BYTES_PER_MB) as f32)
    }
}

/// 按名称从适配器列表里挑出唯一匹配项
fn pick_adapter(target: &str, adapters: &[(LUID, String)]) -> Result<LUID, String> {
    let target = target.trim();
    let mut found: Option<LUID> = None;
    for (luid, name) in adapters {
        if name.trim() == target {
            if found.is_some() {
                return Err(format!("显卡名 {target} 在 D3DKMT 适配器里匹配到不止一块"));
            }
            found = Some(*luid);
        }
    }
    found.ok_or_else(|| format!("D3DKMT 适配器里没有名称为 {target} 的显卡"))
}

/// 打开适配器读它的注册表名称，失败返回 None 跳过这块适配器
fn adapter_registry_name(luid: LUID) -> Option<String> {
    let mut open = D3DKMT_OPENADAPTERFROMLUID {
        AdapterLuid: luid,
        hAdapter: 0,
    };
    let status = unsafe { D3DKMTOpenAdapterFromLuid(&mut open) };
    if status < 0 {
        return None;
    }
    let mut info = unsafe { std::mem::zeroed::<D3DKMT_ADAPTERREGISTRYINFO>() };
    let mut query = D3DKMT_QUERYADAPTERINFO {
        hAdapter: open.hAdapter,
        Type: KMTQAITYPE_ADAPTERREGISTRYINFO,
        pPrivateDriverData: &mut info as *mut _ as *mut c_void,
        PrivateDriverDataSize: std::mem::size_of::<D3DKMT_ADAPTERREGISTRYINFO>() as u32,
    };
    let status = unsafe { D3DKMTQueryAdapterInfo(&mut query) };
    let close = D3DKMT_CLOSEADAPTER {
        hAdapter: open.hAdapter,
    };
    unsafe { D3DKMTCloseAdapter(&close) };
    if status < 0 {
        return None;
    }
    let end = info
        .AdapterString
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(info.AdapterString.len());
    Some(String::from_utf16_lossy(&info.AdapterString[..end]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn luid(low: u32) -> LUID {
        LUID {
            LowPart: low,
            HighPart: 0,
        }
    }

    #[test]
    fn 按名称匹配唯一适配器() {
        let adapters = vec![
            (luid(1), String::new()),
            (luid(2), "AMD Radeon RX 6700 XT".to_string()),
        ];
        let got = pick_adapter("AMD Radeon RX 6700 XT", &adapters).expect("应该匹配到");
        assert_eq!(got.LowPart, 2);
    }

    #[test]
    fn 名称两侧空白不影响匹配() {
        let adapters = vec![(luid(7), " AMD Radeon RX 6700 XT ".to_string())];
        let got = pick_adapter("AMD Radeon RX 6700 XT ", &adapters).expect("应该匹配到");
        assert_eq!(got.LowPart, 7);
    }

    #[test]
    fn 没有同名适配器要报错() {
        let adapters = vec![(luid(1), String::new())];
        assert!(pick_adapter("AMD Radeon RX 6700 XT", &adapters).is_err());
    }

    #[test]
    fn 同名适配器不止一块要报错() {
        let adapters = vec![
            (luid(1), "AMD Radeon RX 6700 XT".to_string()),
            (luid(2), "AMD Radeon RX 6700 XT".to_string()),
        ];
        assert!(pick_adapter("AMD Radeon RX 6700 XT", &adapters).is_err());
    }
}
