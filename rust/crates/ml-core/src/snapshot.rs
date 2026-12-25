/// 一帧画面用到的全部读数，空值表示这一项没有取到，页面上显示 --
#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    pub cpu_name: String,
    pub gpu_name: String,
    pub cpu_temp: Option<f32>,
    pub cpu_load: Option<f32>,
    pub cpu_clock: Option<f32>,
    pub cpu_power: Option<f32>,
    pub gpu_temp: Option<f32>,
    pub gpu_hot: Option<f32>,
    pub gpu_load: Option<f32>,
    pub gpu_clock: Option<f32>,
    pub gpu_mem_clock: Option<f32>,
    pub gpu_fan_rpm: Option<f32>,
    pub gpu_fan_pct: Option<f32>,
    pub gpu_power: Option<f32>,
    pub ram_used_gb: Option<f32>,
    pub ram_total_gb: Option<f32>,
    pub ram_load: Option<f32>,
    pub vram_used_mb: Option<f32>,
    pub vram_total_mb: Option<f32>,
    pub system_power: Option<f32>,
    /// 主板风扇转速，从高到低排好序，第一个当水泵
    pub fans: Vec<f32>,
}
