//! PawnIO 模块的强类型封装：把模块里的 ioctl 函数名与参数布局固定下来。

use std::path::Path;

use ml_pawnio::PawnIo;

/// AMDFamily17 模块：读 MSR 与 SMN。
pub struct AmdFamily17 {
    io: PawnIo,
}

/// RyzenSMU 模块：SMU 版本与代号。
pub struct RyzenSmu {
    io: PawnIo,
}

/// LpcIO 模块：I/O 端口读写与 Super-I/O 寄存器访问。
pub struct LpcIo {
    io: PawnIo,
}

/// 读取模块文件内容。模块必须原样使用，不能改动。
fn read_module(module_dir: &Path, file_name: &str) -> Result<Vec<u8>, String> {
    let path = module_dir.join(file_name);
    std::fs::read(&path).map_err(|e| format!("读取模块 {} 失败: {}", path.display(), e))
}

impl AmdFamily17 {
    /// 打开设备并装载 AMDFamily17 模块。
    pub fn load(module_dir: &Path) -> Result<AmdFamily17, String> {
        let io = PawnIo::open()?;
        let bin = read_module(module_dir, "AMDFamily17.bin")?;
        io.load_module(&bin)?;
        Ok(AmdFamily17 { io })
    }

    /// 读 MSR，返回 EDX:EAX 拼成的 64 位值。
    pub fn read_msr(&self, index: u32) -> Result<u64, String> {
        let out = self.io.execute("ioctl_read_msr", &[index as i64], 1)?;
        out.first()
            .copied()
            .map(|value| value as u64)
            .ok_or_else(|| "读取 MSR 没有返回数据".to_string())
    }

    /// 读 SMN 寄存器，返回 32 位原始值。
    pub fn read_smn(&self, offset: u32) -> Result<u32, String> {
        let out = self.io.execute("ioctl_read_smn", &[offset as i64], 1)?;
        out.first()
            .copied()
            .map(|value| value as u32)
            .ok_or_else(|| "读取 SMN 没有返回数据".to_string())
    }
}

impl RyzenSmu {
    /// 打开设备并装载 RyzenSMU 模块。
    pub fn load(module_dir: &Path) -> Result<RyzenSmu, String> {
        let io = PawnIo::open()?;
        let bin = read_module(module_dir, "RyzenSMU.bin")?;
        io.load_module(&bin)?;
        Ok(RyzenSmu { io })
    }

    /// SMU 版本号，用来确认 SMU 通信正常。
    pub fn smu_version(&self) -> Result<u32, String> {
        let out = self.io.execute("ioctl_get_smu_version", &[], 1)?;
        out.first()
            .copied()
            .map(|value| value as u32)
            .ok_or_else(|| "读取 SMU 版本没有返回数据".to_string())
    }
}

impl LpcIo {
    /// 打开设备并装载 LpcIO 模块。
    pub fn load(module_dir: &Path) -> Result<LpcIo, String> {
        let io = PawnIo::open()?;
        let bin = read_module(module_dir, "LpcIO.bin")?;
        io.load_module(&bin)?;
        Ok(LpcIo { io })
    }

    /// 选择 Super-I/O 配置端口槽位：0 对应 0x2E/0x2F，1 对应 0x4E/0x4F。
    pub fn select_slot(&self, slot: i64) -> Result<(), String> {
        self.io.execute("ioctl_select_slot", &[slot], 0)?;
        Ok(())
    }

    /// 扫描各逻辑设备的基地址并登记成可用端口。
    /// 需要在配置模式里、芯片 ID 有效时调用。
    pub fn find_bars(&self) -> Result<(), String> {
        self.io.execute("ioctl_find_bars", &[], 0)?;
        Ok(())
    }
    /// 读 I/O 端口。
    pub fn pio_inb(&self, port: u16) -> Result<u8, String> {
        let out = self.io.execute("ioctl_pio_inb", &[port as i64], 1)?;
        out.first()
            .copied()
            .map(|value| value as u8)
            .ok_or_else(|| format!("读取 I/O 端口 0x{:X} 没有返回数据", port))
    }

    /// 写 I/O 端口。
    pub fn pio_outb(&self, port: u16, value: u8) -> Result<(), String> {
        self.io.execute("ioctl_pio_outb", &[port as i64, value as i64], 0)?;
        Ok(())
    }

    /// 读 Super-I/O 的 8 位配置寄存器。
    pub fn superio_inb(&self, register: u8) -> Result<u8, String> {
        let out = self.io.execute("ioctl_superio_inb", &[register as i64], 1)?;
        out.first()
            .copied()
            .map(|value| value as u8)
            .ok_or_else(|| format!("读取 Super-I/O 寄存器 0x{:02X} 没有返回数据", register))
    }

    /// 写 Super-I/O 的 8 位配置寄存器。
    pub fn superio_outb(&self, register: u8, value: u8) -> Result<(), String> {
        self.io.execute("ioctl_superio_outb", &[register as i64, value as i64], 0)?;
        Ok(())
    }
}