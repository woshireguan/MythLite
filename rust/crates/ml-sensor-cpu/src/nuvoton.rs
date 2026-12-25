//! Nuvoton NCT6798D 与 NCT6797D 主板风扇读取。
//!
//! Super-I/O 的配置端口有两个槽位：槽位 0 是 0x2E/0x2F，槽位 1 是 0x4E/0x4F。进入配置模式后
//! 可以读到芯片 ID、版本与硬件监控逻辑设备（LDN 0x0B）的运行基地址。两个槽位依次探测，
//! 按芯片 ID 与版本组合识别 NCT6798D（0xD4/0x2B）与 NCT6797D（0xD4/0x51）。
//!
//! 硬件监控的运行基地址指向一对扩展索引/数据端口（基地址 +5 与基地址 +6），
//! 扩展寄存器按 12 位地址访问：先向索引端口写 0x4E，再向数据端口写 bank 号，
//! 然后向索引端口写寄存器下标，从数据端口读回。两种芯片的基地址不同，读取时以 LDN 0x0B
//! 给出的值为准。
//!
//! PawnIO 的 LpcIO 模块只允许访问当前槽位的配置端口与 find_bars 登记下来的端口范围，
//! 因此必须先调用 find_bars，运行基地址 +5/+6 才会被放行。

use crate::pawn::LpcIo;

/// 依次探测的 Super-I/O 配置端口槽位。
const CONFIG_SLOTS: [i64; 2] = [0, 1];
/// 硬件监控运行基地址相对扩展索引端口的偏移。
const ADDRESS_REGISTER_OFFSET: u16 = 0x05;
/// 硬件监控运行基地址相对扩展数据端口的偏移。
const DATA_REGISTER_OFFSET: u16 = 0x06;
/// 写这个值到扩展索引端口，表示接下来访问的是扩展 bank。
const BANK_SELECT_REGISTER: u8 = 0x4E;

const CHIP_ID_REGISTER: u8 = 0x20;
const CHIP_REVISION_REGISTER: u8 = 0x21;
const DEVICE_SELECT_REGISTER: u8 = 0x07;
/// 硬件监控运行基地址寄存器，低字节。
const BASE_ADDRESS_REGISTER: u8 = 0x60;
/// 硬件监控空间的 I/O 锁定寄存器，bit 4 置位表示锁定。
const IO_SPACE_LOCK_REGISTER: u8 = 0x28;
/// I/O 锁定寄存器里代表锁定位的那一位。
const IO_SPACE_LOCK_BIT: u8 = 0x10;
/// 硬件监控逻辑设备号。
const HARDWARE_MONITOR_LDN: u8 = 0x0B;

/// 支持的芯片：芯片 ID、版本与名称。
const SUPPORTED_CHIPS: [(u8, u8, &str); 2] = [(0xD4, 0x2B, "NCT6798D"), (0xD4, 0x51, "NCT6797D")];

/// 风扇计数寄存器，每个风扇占两个字节。
const FAN_COUNT_REGISTERS: [u16; 7] = [0x4B0, 0x4B2, 0x4B4, 0x4B6, 0x4B8, 0x4BA, 0x4CC];
/// 13 位计数器上限，超过说明读数无效。
const MAX_FAN_COUNT: u32 = 0x1FFF;
/// 13 位计数器的最小有效值，低于它表示这一路没有接风扇。
const MIN_FAN_COUNT: u32 = 0x15;
/// 转速换算系数：RPM = 1_350_000 / 计数。
const FAN_RPM_NUMERATOR: f32 = 1_350_000.0;

/// NCT6798D 与 NCT6797D 风扇读取器。
pub struct NuvotonFanReader {
    lpc: LpcIo,
    /// 硬件监控运行基地址，扩展索引端口是它 +5，数据端口是它 +6。
    base: u16,
    /// 已选槽位的 Super-I/O 配置端口（索引），运行期进出配置模式时使用。
    config_port: u16,
}

/// 硬件监控 I/O 空间的锁定位复核结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockState {
    /// 复核后锁定位是解除的。
    Unlocked,
    /// 复核发现锁定位被重新置位，本次采样前已经重新解除。
    Recovered,
}

impl LockState {
    /// 复核结果的文字描述。
    pub fn text(&self) -> &'static str {
        match self {
            LockState::Unlocked => "锁定位复核结果为解除状态",
            LockState::Recovered => "锁定位复核时发现被重新置位并已解除",
        }
    }
}

/// 一次风扇采样的结果：各路转速、锁定位复核结果与自检发现的问题。
pub struct FanSample {
    /// 各路风扇转速，单位 RPM，未接风扇的一路是 `None`。
    pub speeds: Vec<Option<f32>>,
    /// 自检发现的问题，交给上层记进 `last_errors`。
    pub issues: Vec<String>,
    /// 采样前复核硬件监控 I/O 锁定位的结果。
    pub lock_state: LockState,
}

impl NuvotonFanReader {
    /// 依次探测两个配置端口槽位，识别受支持的 Super-I/O 芯片并取到硬件监控运行基地址。
    ///
    /// 单个槽位出现端口访问错误或读到不支持的芯片时，记录原因后继续探测下一个槽位。
    pub fn detect(lpc: LpcIo) -> Result<NuvotonFanReader, String> {
        let mut attempts = Vec::new();
        for slot in CONFIG_SLOTS {
            let config_port = match config_port_for_slot(slot) {
                Some(config_port) => config_port,
                None => return Err(format!("Super-I/O 槽位 {} 没有配置端口", slot)),
            };
            let slot_label = format!("槽位 {} 配置端口 0x{:02X}", slot, config_port);
            if let Err(message) = lpc.select_slot(slot) {
                attempts.push(format!("{} 选择槽位失败: {}", slot_label, message));
                continue;
            }
            let guard = match ConfigModeGuard::enter(&lpc, config_port) {
                Ok(guard) => guard,
                Err(message) => {
                    attempts.push(format!("{} 进入配置模式失败: {}", slot_label, message));
                    continue;
                }
            };

            let chip = match lpc.superio_inb(CHIP_ID_REGISTER).and_then(|id| {
                lpc.superio_inb(CHIP_REVISION_REGISTER)
                    .map(|revision| (id, revision))
            }) {
                Ok(chip) => chip,
                Err(message) => {
                    attempts.push(format!("{} 读取芯片 ID 与版本失败: {}", slot_label, message));
                    continue;
                }
            };
            let (id, revision) = chip;
            if chip_name(id, revision).is_none() {
                attempts.push(format!(
                    "{} 芯片 ID 0x{:02X}, 版本 0x{:02X}",
                    slot_label, id, revision
                ));
                continue;
            }

            // find_bars 要在配置模式里、芯片 ID 有效时调用，它会把硬件监控的运行基地址
            // 登记进可用端口范围，之后才能访问扩展索引/数据端口。
            lpc.find_bars()?;
            lpc.superio_outb(DEVICE_SELECT_REGISTER, HARDWARE_MONITOR_LDN)?;

            let base = read_runtime_base(&lpc)?;
            if base < 0x100 {
                return Err(format!("硬件监控运行基地址无效: 0x{:X}", base));
            }

            // 解除硬件监控空间的 I/O 锁定，否则扩展寄存器读出来是空的。
            clear_io_space_lock(&lpc)?;

            // 守卫持有 lpc 的引用，交出所有权之前先让它退出配置模式。
            drop(guard);
            return Ok(NuvotonFanReader {
                lpc,
                base,
                config_port,
            });
        }
        Err(format!(
            "Super-I/O 未识别到受支持的芯片（{}）: {}",
            SUPPORTED_CHIPS
                .iter()
                .map(|(id, revision, name)| format!("{} 0x{:02X}/0x{:02X}", name, id, revision))
                .collect::<Vec<String>>()
                .join(" 或 "),
            attempts.join("；")
        ))
    }

    /// 读全部风扇转速，单位 RPM。接了风扇但停转的一路返回 0，未接的一路返回 `None`。
    ///
    /// 采样前复核硬件监控 I/O 锁定位，采样后检查这批计数是不是整体落在无效值上，
    /// 避免锁定位被重新置位时风扇列表静默变空。
    pub fn read_fans(&self) -> Result<FanSample, String> {
        let lock_state = self.ensure_io_unlocked()?;
        let index_port = self.base + ADDRESS_REGISTER_OFFSET;
        let data_port = self.base + DATA_REGISTER_OFFSET;
        let mut counts = Vec::with_capacity(FAN_COUNT_REGISTERS.len());
        let mut bank = None;
        for register in FAN_COUNT_REGISTERS.iter() {
            let high = self.read_bank_byte(index_port, data_port, *register, &mut bank)?;
            let low = self.read_bank_byte(index_port, data_port, *register + 1, &mut bank)?;
            counts.push(((high as u32) << 5) | (low as u32 & 0x1F));
        }
        let speeds = counts
            .iter()
            .map(|count| fan_count_to_rpm(*count))
            .collect::<Vec<Option<f32>>>();
        let mut issues = Vec::new();
        if let Some(message) = invalid_counts_reason(&counts, lock_state) {
            issues.push(message);
        }
        Ok(FanSample {
            speeds,
            issues,
            lock_state,
        })
    }

    /// 复核硬件监控空间的 I/O 锁定位，被重新置位时重新解除。
    ///
    /// 锁定位只在 detect() 里解除过一次，运行期被重新置位时扩展寄存器会读回
    /// 0x00 或 0xFF，风扇计数因此全部失效，所以每次采样前都复核一次。
    ///
    /// 这里不能重新调用 select_slot：LpcIO 模块的 select_slot 会清空它自己登记的
    /// BAR 端口表，扩展寄存器端口随即变成不允许访问，采样会直接失败。
    /// detect() 已经选好槽位并记录了对应的配置端口，模块一直保留着这个槽位与 BAR 表。
    fn ensure_io_unlocked(&self) -> Result<LockState, String> {
        let guard = ConfigModeGuard::enter(&self.lpc, self.config_port)?;
        self.lpc
            .superio_outb(DEVICE_SELECT_REGISTER, HARDWARE_MONITOR_LDN)?;
        let recovered = clear_io_space_lock(&self.lpc)?;
        drop(guard);
        Ok(if recovered {
            LockState::Recovered
        } else {
            LockState::Unlocked
        })
    }

    /// 通过扩展索引/数据端口读一个 12 位地址的 8 位寄存器。
    /// 同一个 bank 内只写一次 0x4E 指针与 bank 号，后续字节省掉这两次 ioctl。
    fn read_bank_byte(
        &self,
        index_port: u16,
        data_port: u16,
        address: u16,
        bank: &mut Option<u8>,
    ) -> Result<u8, String> {
        let wanted = (address >> 8) as u8;
        if *bank != Some(wanted) {
            self.lpc.pio_outb(index_port, BANK_SELECT_REGISTER)?;
            self.lpc.pio_outb(data_port, wanted)?;
            *bank = Some(wanted);
        }
        let register = (address & 0xFF) as u8;
        self.lpc.pio_outb(index_port, register)?;
        self.lpc.pio_inb(data_port)
    }
}

/// 13 位风扇计数换算成转速。没接风扇返回 `None`，计数溢出返回 0。
fn fan_count_to_rpm(count: u32) -> Option<f32> {
    if count >= MAX_FAN_COUNT {
        Some(0.0)
    } else if count < MIN_FAN_COUNT {
        None
    } else {
        Some(FAN_RPM_NUMERATOR / count as f32)
    }
}

/// 解除硬件监控空间的 I/O 锁定。返回锁定位是否被置位过。
///
/// 调用方必须已经在配置模式里，并且逻辑设备已经切到硬件监控。
fn clear_io_space_lock(lpc: &LpcIo) -> Result<bool, String> {
    let options = lpc.superio_inb(IO_SPACE_LOCK_REGISTER)?;
    if options & IO_SPACE_LOCK_BIT == 0 {
        return Ok(false);
    }
    lpc.superio_outb(IO_SPACE_LOCK_REGISTER, options & !IO_SPACE_LOCK_BIT)?;
    Ok(true)
}

/// 判定这批原始计数是不是整体落在无效值上，是的话给出原因描述。
///
/// 硬件监控 I/O 空间被重新锁定时，扩展寄存器整体读回 0x00 或 0xFF，
/// 计数会全部变成 0 或 0x1FFF，风扇列表因此静默变空。
fn invalid_counts_reason(counts: &[u32], lock_state: LockState) -> Option<String> {
    if counts.is_empty() {
        return None;
    }
    let all_invalid = counts
        .iter()
        .all(|count| *count == 0 || *count >= MAX_FAN_COUNT);
    if !all_invalid {
        return None;
    }
    let pattern = if counts.iter().all(|count| *count >= MAX_FAN_COUNT) {
        "扩展寄存器整体读回 0xFF"
    } else if counts.iter().all(|count| *count == 0) {
        "扩展寄存器整体读回 0x00"
    } else {
        "扩展寄存器读回的值全部无效"
    };
    Some(format!(
        "主板风扇计数全部无效: {} 路读回 [{}]，{}，{}",
        counts.len(),
        counts
            .iter()
            .map(|count| format!("0x{:04X}", count))
            .collect::<Vec<String>>()
            .join(", "),
        pattern,
        lock_state.text()
    ))
}

/// 读硬件监控运行基地址，读两遍确认稳定。
fn read_runtime_base(lpc: &LpcIo) -> Result<u16, String> {
    let address = read_base_once(lpc)?;
    std::thread::sleep(std::time::Duration::from_millis(1));
    let verify = read_base_once(lpc)?;
    if address != verify {
        return Err(format!(
            "硬件监控运行基地址读数不稳: 0x{:X} 与 0x{:X}",
            address, verify
        ));
    }
    Ok(address)
}

/// 读一次硬件监控运行基地址。高字节在 0x60，低字节在 0x61。
fn read_base_once(lpc: &LpcIo) -> Result<u16, String> {
    let high = lpc.superio_inb(BASE_ADDRESS_REGISTER)?;
    let low = lpc.superio_inb(BASE_ADDRESS_REGISTER + 1)?;
    Ok(((high as u16) << 8) | low as u16)
}

/// 槽位号对应的 Super-I/O 配置端口（索引）：槽位 0 是 0x2E，槽位 1 是 0x4E。
fn config_port_for_slot(slot: i64) -> Option<u16> {
    match slot {
        0 => Some(0x2E),
        1 => Some(0x4E),
        _ => None,
    }
}

/// 按芯片 ID 与版本识别芯片名称，不支持的组合返回 None。
fn chip_name(id: u8, revision: u8) -> Option<&'static str> {
    SUPPORTED_CHIPS
        .iter()
        .find(|entry| entry.0 == id && entry.1 == revision)
        .map(|entry| entry.2)
}

/// 进入 Super-I/O 配置模式。配置端口随槽位变化。
fn enter_config_mode(lpc: &LpcIo, config_port: u16) -> Result<(), String> {
    lpc.pio_outb(config_port, 0x87)?;
    lpc.pio_outb(config_port, 0x87)
}

/// 退出 Super-I/O 配置模式。
fn exit_config_mode(lpc: &LpcIo, config_port: u16) -> Result<(), String> {
    lpc.pio_outb(config_port, 0xAA)
}

/// 配置模式守卫。进入配置模式后创建，离开作用域时退出配置模式。
///
/// 复核锁定位的路径上任何一步失败都可能把芯片留在配置模式，
/// 守卫保证退出序列一定会被写一次。
struct ConfigModeGuard<'a> {
    lpc: &'a LpcIo,
    config_port: u16,
}

impl<'a> ConfigModeGuard<'a> {
    /// 进入 Super-I/O 配置模式。
    fn enter(lpc: &'a LpcIo, config_port: u16) -> Result<ConfigModeGuard<'a>, String> {
        enter_config_mode(lpc, config_port)?;
        Ok(ConfigModeGuard { lpc, config_port })
    }
}

impl Drop for ConfigModeGuard<'_> {
    fn drop(&mut self) {
        // 退出配置模式失败时芯片可能停留在配置模式，析构里拿不到错误，
        // 只能把失败记进日志。
        if let Err(message) = exit_config_mode(self.lpc, self.config_port) {
            ml_core::log::log(&format!("退出 Super-I/O 配置模式失败: {}", message));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supported_chips_are_recognized() {
        assert_eq!(chip_name(0xD4, 0x2B), Some("NCT6798D"));
        assert_eq!(chip_name(0xD4, 0x51), Some("NCT6797D"));
        assert_eq!(chip_name(0xFF, 0xFF), None);
        assert_eq!(chip_name(0xD4, 0x2A), None);
    }

    #[test]
    fn slot_mapping_matches_detection_order() {
        assert_eq!(config_port_for_slot(0), Some(0x2E));
        assert_eq!(config_port_for_slot(1), Some(0x4E));
        assert_eq!(config_port_for_slot(2), None);
        assert_eq!(config_port_for_slot(-1), None);
        for slot in CONFIG_SLOTS {
            assert!(config_port_for_slot(slot).is_some());
        }
    }

    #[test]
    fn fan_count_conversion() {
        // 计数 500 对应 2700 转。
        assert!((fan_count_to_rpm(500).unwrap() - 2700.0).abs() < 1.0);
        // 没接风扇的通道返回 None。
        assert!(fan_count_to_rpm(0).is_none());
        assert!(fan_count_to_rpm(MIN_FAN_COUNT - 1).is_none());
        // 计数溢出返回 0。
        assert_eq!(fan_count_to_rpm(MAX_FAN_COUNT), Some(0.0));
    }

    #[test]
    fn invalid_counts_are_reported() {
        // 扩展寄存器整体读回 0xFF，计数全部是 0x1FFF，要报出来。
        let counts = vec![MAX_FAN_COUNT; 7];
        let message = invalid_counts_reason(&counts, LockState::Unlocked).unwrap();
        assert!(message.contains("0x1FFF"));
        assert!(message.contains("0xFF"));
        // 扩展寄存器整体读回 0x00，计数全部是 0，也要报出来。
        let counts = vec![0u32; 7];
        let message = invalid_counts_reason(&counts, LockState::Recovered).unwrap();
        assert!(message.contains("0x00"));
        assert!(message.contains("重新置位"));
        // 只要有一路读数正常，就不算整体失效。
        let counts = vec![500u32, 500, 0, 0, 0, 0, 0];
        assert!(invalid_counts_reason(&counts, LockState::Unlocked).is_none());
        // 计数全部有效时不报错。
        let counts = vec![500u32; 7];
        assert!(invalid_counts_reason(&counts, LockState::Unlocked).is_none());
    }
}
