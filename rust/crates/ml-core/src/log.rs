use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

/// 日志轮转上限：超过就把当前日志改名为同名 .1
const ROTATE_BYTES: u64 = 256 * 1024;

/// 日志落盘的目标：文件句柄常开。
///
/// 每条日志都开关一次文件的话，每次开关都要更新文件元数据，
/// 实际写盘量远大于日志本身的字节数。句柄留着只写数据，元数据写入降到一次。
struct Sink {
    path: PathBuf,
    /// 打开着的文件句柄，轮转时先放开
    file: Option<File>,
    /// 已经写进当前文件的字节数，轮转按它判断
    written: u64,
    /// 轮转上限
    rotate_bytes: u64,
    /// 最近一次轮转改名失败的原因，改名成功后清空
    rotate_error: Option<String>,
}

impl Sink {
    fn new(path: PathBuf, rotate_bytes: u64) -> Sink {
        let written = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        Sink {
            path,
            file: None,
            written,
            rotate_bytes,
            rotate_error: None,
        }
    }

    fn append(&mut self, line: &str) {
        if self.written > self.rotate_bytes {
            self.rotate();
        }
        if self.file.is_none() {
            match OpenOptions::new().create(true).append(true).open(&self.path) {
                Ok(f) => self.file = Some(f),
                Err(_) => return,
            }
        }
        if let Some(f) = self.file.as_mut() {
            if f.write_all(line.as_bytes()).is_ok() {
                self.written += line.len() as u64;
            }
        }
    }

    /// 轮转：先放开句柄再改名，旧句柄否则还指着备份文件，再写就写进备份里去了。
    ///
    /// 改名失败时保留字节计数，上限继续生效，下一次写入再试；
    /// 失败原因写进当前日志，每个失败周期只写一次。
    fn rotate(&mut self) {
        self.file = None;
        let backup = self.path.with_extension("log.1");
        match fs::rename(&self.path, &backup) {
            Ok(()) => {
                self.written = 0;
                self.rotate_error = None;
            }
            Err(e) => {
                let first = self.rotate_error.is_none();
                self.rotate_error = Some(format!(
                    "{} -> {}: {}",
                    self.path.display(),
                    backup.display(),
                    e
                ));
                if first {
                    self.write_rotate_error();
                }
            }
        }
    }

    /// 把轮转失败的原因写进当前日志文件。文件被外部删掉时这里会重新建出来。
    fn write_rotate_error(&mut self) {
        let reason = match self.rotate_error.clone() {
            Some(reason) => reason,
            None => return,
        };
        if self.file.is_none() {
            match OpenOptions::new().create(true).append(true).open(&self.path) {
                Ok(f) => self.file = Some(f),
                Err(_) => return,
            }
        }
        if let Some(f) = self.file.as_mut() {
            let note = format!("{} 日志轮转失败: {}\n", now_text(), reason);
            if f.write_all(note.as_bytes()).is_ok() {
                self.written += note.len() as u64;
            }
        }
    }
}

static SINK: Mutex<Option<Sink>> = Mutex::new(None);

pub fn init(root: &Path) {
    let dir = root.join("logs");
    if let Err(e) = fs::create_dir_all(&dir) {
        eprintln!("创建日志目录失败 {}: {}", dir.display(), e);
        return;
    }
    *SINK.lock().unwrap() = Some(Sink::new(dir.join("mythlite.log"), ROTATE_BYTES));
}

fn now_text() -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let secs = now.as_secs() as i64;
    let millis = now.subsec_millis();
    let (_, _, _, h, mi, s) = local_time(secs);
    format!("{h:02}:{mi:02}:{s:02}.{millis:03}")
}

/// 把 Unix 秒换成本地时间：先算 UTC 的日历值，再交给系统接口按本机时区换算，夏令时由系统处理
fn local_time(secs: i64) -> (i64, u32, u32, u32, u32, u32) {
    let (y, mo, d, h, mi, s) = civil_from_unix(secs);
    #[cfg(windows)]
    {
        use std::mem::MaybeUninit;
        #[repr(C)]
        #[derive(Clone, Copy)]
        struct SystemTime {
            year: u16,
            month: u16,
            day_of_week: u16,
            day: u16,
            hour: u16,
            minute: u16,
            second: u16,
            milliseconds: u16,
        }
        #[repr(C)]
        struct TimeZoneInfo {
            bias: i32,
            standard_name: [u16; 32],
            standard_date: SystemTime,
            standard_bias: i32,
            daylight_name: [u16; 32],
            daylight_date: SystemTime,
            daylight_bias: i32,
        }
        #[link(name = "kernel32")]
        extern "system" {
            fn GetTimeZoneInformation(tzi: *mut TimeZoneInfo) -> u32;
            fn SystemTimeToTzSpecificLocalTime(
                tzi: *const TimeZoneInfo,
                universal: *const SystemTime,
                local: *mut SystemTime,
            ) -> i32;
        }
        unsafe {
            let mut tzi = MaybeUninit::<TimeZoneInfo>::zeroed();
            if GetTimeZoneInformation(tzi.as_mut_ptr()) == 0xFFFFFFFF {
                return (y, mo, d, h, mi, s);
            }
            let utc = SystemTime {
                year: y as u16,
                month: mo as u16,
                day_of_week: 0,
                day: d as u16,
                hour: h as u16,
                minute: mi as u16,
                second: s as u16,
                milliseconds: 0,
            };
            let mut local = MaybeUninit::<SystemTime>::zeroed();
            if SystemTimeToTzSpecificLocalTime(tzi.as_ptr(), &utc, local.as_mut_ptr()) == 0 {
                return (y, mo, d, h, mi, s);
            }
            let l = local.assume_init();
            return (
                l.year as i64,
                l.month as u32,
                l.day as u32,
                l.hour as u32,
                l.minute as u32,
                l.second as u32,
            );
        }
    }
    #[cfg(not(windows))]
    {
        (y, mo, d, h, mi, s)
    }
}

/// 公历换算，返回年、月、日、时、分、秒
fn civil_from_unix(secs: i64) -> (i64, u32, u32, u32, u32, u32) {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = if m <= 2 { y + 1 } else { y };
    (
        y,
        m,
        d,
        (rem / 3600) as u32,
        ((rem % 3600) / 60) as u32,
        (rem % 60) as u32,
    )
}

pub fn log(msg: &str) {
    let line = format!("{} {}
", now_text(), msg);
    print!("{}", line);
    let mut guard = SINK.lock().unwrap();
    if let Some(sink) = guard.as_mut() {
        sink.append(&line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_conversion_matches_known_dates() {
        assert_eq!(civil_from_unix(0), (1970, 1, 1, 0, 0, 0));
        assert_eq!(civil_from_unix(1_000_000_000), (2001, 9, 9, 1, 46, 40));
        assert_eq!(civil_from_unix(1_794_355_200), (2026, 11, 11, 0, 0, 0));
    }

    fn 临时日志路径(名: &str) -> PathBuf {
        let dir = std::env::temp_dir().join("mythlite_log_test");
        fs::create_dir_all(&dir).unwrap();
        dir.join(名)
    }

    /// 句柄常开：第二次写入不重新打开文件，内容按顺序追加
    #[test]
    fn 两次写入复用同一个句柄() {
        let path = 临时日志路径("handle.log");
        let _ = fs::remove_file(&path);
        let mut sink = Sink::new(path.clone(), 1024);
        assert!(sink.file.is_none(), "第一次写入之前不应该有句柄");
        sink.append("一\n");
        assert!(sink.file.is_some(), "第一次写入之后句柄应该留着");
        sink.append("二\n");
        assert!(sink.file.is_some(), "第二次写入之后句柄应该还在");
        assert_eq!(fs::read_to_string(&path).unwrap(), "一\n二\n");
        assert_eq!(sink.written, "一\n二\n".len() as u64);
        let _ = fs::remove_file(&path);
    }

    /// 超过上限后旧内容改名到备份文件，新内容写进新建的当前文件
    #[test]
    fn 超过上限后轮转到备份文件() {
        let path = 临时日志路径("rotate.log");
        let backup = path.with_extension("log.1");
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(&backup);
        let mut sink = Sink::new(path.clone(), 16);
        sink.append("一二三四五六七八九十\n");
        sink.append("新一轮\n");
        assert!(backup.exists(), "旧内容应该改名到备份文件");
        assert_eq!(fs::read_to_string(&path).unwrap(), "新一轮\n");
        assert_eq!(sink.written, "新一轮\n".len() as u64);
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(&backup);
    }

    /// 轮转之后句柄要重新指向新文件，后续内容都落在当前文件、不会写进备份
    #[test]
    fn 轮转后继续写入落在当前文件() {
        let path = 临时日志路径("rotate2.log");
        let backup = path.with_extension("log.1");
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(&backup);
        // 前两行共 32 字节，第三行写入前超过 30 字节上限，触发一次轮转
        let mut sink = Sink::new(path.clone(), 30);
        sink.append("超过上限的一行\n");
        sink.append("第二行\n");
        sink.append("第三行\n");
        sink.append("第四行\n");
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "第三行\n第四行\n",
            "轮转之后的内容应该都落在当前文件"
        );
        assert_eq!(
            fs::read_to_string(&backup).unwrap(),
            "超过上限的一行\n第二行\n",
            "轮转之前的内容应该完整留在备份文件"
        );
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(&backup);
    }

    /// 备份路径被一个目录占住时改名必然失败：失败原因要留在日志里，内容继续追加在当前文件
    #[test]
    fn 改名失败时留下原因并继续追加() {
        let path = 临时日志路径("rotate_blocked.log");
        let backup = path.with_extension("log.1");
        let _ = fs::remove_file(&path);
        let _ = fs::remove_dir_all(&backup);
        fs::create_dir(&backup).unwrap();
        let mut sink = Sink::new(path.clone(), 16);
        sink.append("一二三四五六七八九十\n");
        assert!(sink.written > 16, "第一行已经超过上限");
        sink.append("第二行\n");
        assert!(sink.rotate_error.is_some(), "改名失败应该留下原因");
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("日志轮转失败"), "失败原因应该写进当前日志");
        assert!(
            text.ends_with("第二行\n"),
            "改名失败后内容继续追加在当前文件"
        );
        // 同一个失败周期里只写一次原因，避免每行都刷一条
        sink.append("第三行\n");
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(
            text.matches("日志轮转失败").count(),
            1,
            "同一个失败周期只留一条原因"
        );
        let _ = fs::remove_file(&path);
        let _ = fs::remove_dir_all(&backup);
    }

    /// 轮转上限远大于失败说明长度时，改名失败后计数不能掉到上限以下
    #[test]
    fn 改名失败后计数仍在上限之上() {
        let path = 临时日志路径("rotate_count.log");
        let backup = path.with_extension("log.1");
        let _ = fs::remove_file(&path);
        let _ = fs::remove_dir_all(&backup);
        fs::create_dir(&backup).unwrap();
        // 上限 4096，一条失败说明只有一百多字节，两者量级不同才能分辨
        let mut sink = Sink::new(path.clone(), 4096);
        sink.append(&"填".repeat(2000));
        assert!(sink.written > 4096, "预置内容应该已经超过上限");
        sink.append("触发轮转\n");
        assert!(sink.rotate_error.is_some(), "改名应该失败");
        assert!(sink.written > 4096, "改名失败后计数不能掉到上限以下");
        let _ = fs::remove_file(&path);
        let _ = fs::remove_dir_all(&backup);
    }

    /// 当前日志被外部删掉后改名找不到源文件：失败原因写进重新建出来的文件
    #[test]
    fn 源文件被外部删除后改名失败并重建日志() {
        let path = 临时日志路径("rotate_missing.log");
        let backup = path.with_extension("log.1");
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(&backup);
        let mut sink = Sink::new(path.clone(), 16);
        sink.append("一二三四五六七八九十\n");
        // 外部清理：放开句柄再删文件，模拟运行期被别的工具删掉
        sink.file = None;
        fs::remove_file(&path).unwrap();
        sink.append("新一轮\n");
        assert!(sink.rotate_error.is_some(), "源文件不存在时改名应该失败");
        assert!(!backup.exists(), "改名失败不应该产生备份文件");
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("日志轮转失败"), "失败原因应该写进重建的文件");
        assert!(text.ends_with("新一轮\n"), "本行内容仍然写进当前文件");
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(&backup);
    }
}
