/// 配置项与 C# 版的 config.json 字段一一对应，缺字段时用默认值
#[derive(Debug, Clone)]
pub struct Config {
    pub refresh_ms: u32,
    pub show_cpu_power: bool,
    pub show_gpu_power: bool,
    pub show_gpu_hotspot: bool,
    pub show_fans: bool,
    pub show_time: bool,
    pub show_vram: bool,
    pub overhead_w: i32,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            refresh_ms: 1000,
            show_cpu_power: true,
            show_gpu_power: true,
            show_gpu_hotspot: true,
            show_fans: true,
            show_time: false,
            show_vram: true,
            overhead_w: 70,
        }
    }
}

impl Config {
    /// 从 JSON 文本里取值，只认扁平字段，找不到就退回默认值
    pub fn parse(text: &str) -> Config {
        let mut c = Config::default();
        if let Some(v) = find_number(text, "refreshMs") {
            c.refresh_ms = v.max(200) as u32;
        }
        if let Some(v) = find_bool(text, "showCpuPower") {
            c.show_cpu_power = v;
        }
        if let Some(v) = find_bool(text, "showGpuPower") {
            c.show_gpu_power = v;
        }
        if let Some(v) = find_bool(text, "showGpuHotspot") {
            c.show_gpu_hotspot = v;
        }
        if let Some(v) = find_bool(text, "showFans") {
            c.show_fans = v;
        }
        if let Some(v) = find_bool(text, "showTime") {
            c.show_time = v;
        }
        if let Some(v) = find_bool(text, "showVram") {
            c.show_vram = v;
        }
        if let Some(v) = find_number(text, "overheadW") {
            c.overhead_w = v as i32;
        }
        c
    }

    pub fn load(path: &std::path::Path) -> Config {
        match std::fs::read_to_string(path) {
            Ok(text) => Config::parse(&text),
            Err(_) => Config::default(),
        }
    }
}

fn field_tail<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let pat = format!("\"{key}\"");
    let idx = text.find(&pat)?;
    Some(&text[idx + pat.len()..])
}

fn find_number(text: &str, key: &str) -> Option<i64> {
    let tail = field_tail(text, key)?;
    let rest = tail.trim_start();
    let rest = rest.strip_prefix(':')?.trim_start();
    let end = rest.find(|c: char| !c.is_ascii_digit() && c != '-')?;
    rest[..end].parse().ok()
}

fn find_bool(text: &str, key: &str) -> Option<bool> {
    let tail = field_tail(text, key)?;
    let rest = tail.trim_start();
    let rest = rest.strip_prefix(':')?.trim_start();
    if rest.starts_with("true") {
        Some(true)
    } else if rest.starts_with("false") {
        Some(false)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_full_config() {
        let text = r#"{
  "refreshMs": 1000,
  "showCpuPower": true,
  "showGpuPower": true,
  "showGpuHotspot": true,
  "showFans": true,
  "showTime": false,
  "showVram": true,
  "overheadW": 70,
  "transport": "node"
}"#;
        let c = Config::parse(text);
        assert_eq!(c.refresh_ms, 1000);
        assert!(c.show_cpu_power);
        assert!(!c.show_time);
        assert_eq!(c.overhead_w, 70);
    }

    #[test]
    fn missing_fields_fall_back() {
        let c = Config::parse("{}");
        assert_eq!(c.refresh_ms, 1000);
    }
}
