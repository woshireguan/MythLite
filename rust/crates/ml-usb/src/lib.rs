//! 自建 USB 通道：不经过厂商插件 MSDisplayAddon.node，自己把 480x480 画面推到水冷头屏幕上。
//!
//! 通道分两层：
//! - 命令层走 HID 特性报告（SET_REPORT / GET_REPORT，wValue 恒为 0x0300），
//!   厂商的初始化序列就是这一层的 162 条控制传输，原样嵌在 data/init_seq.txt 里；
//! - 图像层走批量输出端点，一帧 460816 字节。
//!
//! 设备 VID_345F&PID_9132 是复合设备，显示功能（MI_0003）由 libusb0.sys 驱动，
//! hidusb.sys 没有接管这个接口，所以 Win32 HID API 与 WinUSB 都够不着它，
//! 这里用 libusb-0.1 直接与设备通信。

pub mod frame;
pub mod initseq;
pub mod libusb;

use std::time::{Duration, Instant};

pub use frame::Rotation;
pub use initseq::{InitReport, InitStep};

/// 显示功能所在的接口号（复合设备里的 MI_03）。
pub const DEFAULT_INTERFACE: i32 = 3;
/// 图像层的批量输出端点地址，设备实测值 0x04。
pub const DEFAULT_BULK_ENDPOINT: u8 = 0x04;
/// USB 配置值，设备实测值 1。
pub const DEFAULT_CONFIGURATION_VALUE: u8 = 1;

/// 读描述符的控制传输请求类型：设备到主机，标准请求。
pub const REQUEST_TYPE_GET_DESCRIPTOR: u8 = 0x80;
/// 标准请求码：取描述符。
pub const REQUEST_GET_DESCRIPTOR: u8 = 0x06;
/// wValue：设备描述符，索引 0。
pub const VALUE_DEVICE_DESCRIPTOR: u16 = 0x0100;
/// 设备描述符的长度。
pub const DEVICE_DESCRIPTOR_BYTES: usize = 18;
/// 心跳的控制传输超时，单位毫秒。
pub const HEARTBEAT_TIMEOUT_MS: u32 = 100;

/// 厂商 ID。
pub const VENDOR_ID: u16 = 0x345F;
/// 产品 ID。
pub const PRODUCT_ID: u16 = 0x9132;

/// 打开通道时可调的参数。
#[derive(Clone, Debug)]
pub struct Options {
    /// 显示功能所在的接口号。留空用 DEFAULT_INTERFACE。
    pub interface: Option<i32>,
    /// 图像层的批量输出端点地址。留空用 DEFAULT_BULK_ENDPOINT。
    pub bulk_endpoint: Option<u8>,
    /// USB 配置值。留空用 DEFAULT_CONFIGURATION_VALUE。
    pub configuration_value: Option<u8>,
    /// 初始化序列文本。留空则用内嵌的厂商序列。
    pub init_sequence: Option<String>,
    /// 首帧之前补发的序列文本。留空则用内嵌的厂商序列。
    pub preface_sequence: Option<String>,
    /// 第一帧发出之后补发的开视频序列文本。留空则用内嵌的厂商序列。
    pub video_on_sequence: Option<String>,
    /// 保活序列文本。留空则用内嵌的厂商序列。
    pub keepalive_sequence: Option<String>,
    /// 控制传输的 wIndex。厂商 ioctl 结构里这一项抓不到，旧 C# 通道用 0 时 162 条全部成功。
    pub control_index: u16,
    /// 初始化序列两条请求之间的等待，单位毫秒。厂商一次完整初始化 162 条约 975 毫秒。
    pub init_delay_ms: u64,
    /// 控制传输超时，单位毫秒。
    pub control_timeout_ms: u32,
    /// 批量写超时，单位毫秒。
    pub bulk_timeout_ms: u32,
    /// 送帧时的旋转方式。厂商模块不旋转，默认就是不旋转。
    pub rotation: Rotation,
    /// 送帧节奏的下限，单位毫秒。0 表示不限速。厂商线上实测约 57 帧每秒。
    pub frame_interval_ms: u64,
    /// 保活间隔，单位毫秒。0 表示不发保活。厂商推流期间实测约 500 毫秒一次。
    pub keepalive_ms: u64,
    /// 设备描述符心跳的间隔，单位毫秒。0 表示不发心跳。厂商约 405 毫秒读一次设备描述符。
    pub heartbeat_ms: u64,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            interface: None,
            bulk_endpoint: None,
            configuration_value: None,
            init_sequence: None,
            preface_sequence: None,
            video_on_sequence: None,
            keepalive_sequence: None,
            control_index: 0,
            init_delay_ms: 6,
            control_timeout_ms: 1000,
            bulk_timeout_ms: 3000,
            rotation: Rotation::None,
            frame_interval_ms: 16,
            keepalive_ms: 500,
            heartbeat_ms: 405,
        }
    }
}

/// 一条已经打开的 USB 显示通道。
pub struct UsbDisplay {
    api: libusb::Api,
    handle: libusb::UsbDevHandle,
    interface: i32,
    bulk_endpoint: u8,
    configuration_value: u8,
    rotation: Rotation,
    frame_interval_ms: u64,
    bulk_timeout_ms: u32,
    last_frame: Option<Instant>,
    frame_buffer: Vec<u8>,
    init_report: InitReport,
    preface_report: InitReport,
    video_on_steps: Vec<InitStep>,
    keepalive_steps: Vec<InitStep>,
    control_index: u16,
    init_delay_ms: u64,
    control_timeout_ms: u32,
    keepalive_ms: u64,
    /// 开视频那一段已经发过了没有。第一帧写完之后才发。
    video_on_done: bool,
    /// 上一次控制传输的时间，保活按它算间隔。
    last_control: Option<Instant>,
    /// 已经成功写出的帧数。
    frames_sent: u64,
    /// 设备描述符心跳的间隔，单位毫秒。0 表示不发。
    heartbeat_ms: u64,
    /// 上一次心跳的时间。
    last_heartbeat: Option<Instant>,
    /// 心跳的统计。
    heartbeat_stats: HeartbeatStats,
}

impl UsbDisplay {
    /// 用默认参数打开显示通道。
    pub fn open() -> Result<UsbDisplay, String> {
        UsbDisplay::open_with(&Options::default())
    }

    /// 按指定参数打开显示通道。
    pub fn open_with(options: &Options) -> Result<UsbDisplay, String> {
        let api = libusb::Api::load()?;
        let (device, _filename) = find_usb_device(&api)?;

        // 显示接口 MI_03 绑着 libusb0，批量输出端点 0x04，配置值 1。
        let interface = options.interface.unwrap_or(DEFAULT_INTERFACE);
        let bulk_endpoint = options.bulk_endpoint.unwrap_or(DEFAULT_BULK_ENDPOINT);
        let configuration_value = options
            .configuration_value
            .unwrap_or(DEFAULT_CONFIGURATION_VALUE);

        // 四段序列在打开设备之前就解析好，文本写错时不会占着设备。
        let steps = initseq::parse_sequence(sequence_text(&options.init_sequence, initseq::EMBEDDED_SEQUENCE))?;
        let preface_steps =
            initseq::parse_sequence(sequence_text(&options.preface_sequence, initseq::EMBEDDED_PREFACE))?;
        let video_on_steps =
            initseq::parse_sequence(sequence_text(&options.video_on_sequence, initseq::EMBEDDED_VIDEO_ON))?;
        let keepalive_steps =
            initseq::parse_sequence(sequence_text(&options.keepalive_sequence, initseq::EMBEDDED_KEEPALIVE))?;

        let handle = api.open(device)?;
        let opened = (|| -> Result<(), String> {
            api.set_configuration(handle, configuration_value as i32)?;
            api.claim_interface(handle, interface)?;
            Ok(())
        })();
        if let Err(message) = opened {
            api.close(handle);
            return Err(message);
        }

        let init_report = match initseq::replay(
            &api,
            handle,
            &steps,
            options.control_index,
            options.init_delay_ms,
            options.control_timeout_ms,
        ) {
            Ok(report) => report,
            Err(message) => {
                api.release_interface(handle, interface);
                api.close(handle);
                return Err(message);
            }
        };
        let preface_report = match initseq::replay(
            &api,
            handle,
            &preface_steps,
            options.control_index,
            options.init_delay_ms,
            options.control_timeout_ms,
        ) {
            Ok(report) => report,
            Err(message) => {
                api.release_interface(handle, interface);
                api.close(handle);
                return Err(message);
            }
        };

        Ok(UsbDisplay {
            api,
            handle,
            interface,
            bulk_endpoint,
            configuration_value,
            rotation: options.rotation,
            frame_interval_ms: options.frame_interval_ms,
            bulk_timeout_ms: options.bulk_timeout_ms,
            last_frame: None,
            frame_buffer: Vec::new(),
            init_report,
            preface_report,
            video_on_steps,
            keepalive_steps,
            control_index: options.control_index,
            init_delay_ms: options.init_delay_ms,
            control_timeout_ms: options.control_timeout_ms,
            keepalive_ms: options.keepalive_ms,
            video_on_done: false,
            last_control: Some(Instant::now()),
            frames_sent: 0,
            heartbeat_ms: options.heartbeat_ms,
            last_heartbeat: None,
            heartbeat_stats: HeartbeatStats::default(),
        })
    }

    /// 送一帧。源缓冲是每像素 4 字节的 BGRA，长度必须是 480*480*4。
    pub fn send_frame(&mut self, bgra: &[u8]) -> Result<(), String> {
        let rotation = self.rotation;
        self.send_frame_rotated(bgra, rotation)
    }

    /// 送一帧并指定旋转方式。
    ///
    /// 第一帧写完之后补发开视频那一段，之后按 keepalive_ms 的间隔补发保活，
    /// 两段都跟厂商线上抓到的顺序一致。
    pub fn send_frame_rotated(&mut self, bgra: &[u8], rotation: Rotation) -> Result<(), String> {
        frame::build_frame(bgra, rotation, &mut self.frame_buffer)?;
        self.send_encoded()
    }

    /// 把一帧源画面编码进内部帧缓冲，不写设备。
    ///
    /// 画面没变时可以只编码一次，之后反复调用 UsbDisplay::send_encoded 写同一份缓冲，
    /// 省掉每帧一次的整幅颜色转换。
    pub fn encode_frame(&mut self, bgra: &[u8]) -> Result<(), String> {
        let rotation = self.rotation;
        frame::build_frame(bgra, rotation, &mut self.frame_buffer)
    }

    /// 把内部帧缓冲里已经编码好的一帧写出去。
    ///
    /// 第一帧写完之后补发开视频那一段，之后按 keepalive_ms 的间隔补发保活，
    /// 两段都跟厂商线上抓到的顺序一致。
    pub fn send_encoded(&mut self) -> Result<(), String> {
        if self.frame_buffer.len() != frame::FRAME_BYTES {
            return Err("内部帧缓冲还没有编码内容".to_string());
        }
        let result = self.api.bulk_write(
            self.handle,
            self.bulk_endpoint,
            &mut self.frame_buffer,
            self.bulk_timeout_ms,
        );
        self.finish_write(frame::FRAME_BYTES, result)
    }

    /// 把调用方已经编码好的一帧写出去，不占用内部帧缓冲。
    ///
    /// 写帧线程与主循环用文件映射缓冲轮换帧数据时走这条路径，
    /// 进程私有内存里不需要再留一份 460816 字节的帧缓冲。
    pub fn send_encoded_frame(&mut self, frame: &mut [u8]) -> Result<(), String> {
        if frame.len() != frame::FRAME_BYTES {
            return Err(format!(
                "线上帧长度不对：期望 {} 字节，实际 {} 字节",
                frame::FRAME_BYTES,
                frame.len()
            ));
        }
        let result = self
            .api
            .bulk_write(self.handle, self.bulk_endpoint, frame, self.bulk_timeout_ms);
        self.finish_write(frame::FRAME_BYTES, result)
    }

    /// 批量写之后的收尾：计数、首帧后的开视频序列、保活与心跳
    fn finish_write(&mut self, expected: usize, written: Result<usize, String>) -> Result<(), String> {
        let written = written?;
        if written != expected {
            return Err(format!(
                "批量写只写出 {} 字节，期望 {} 字节",
                written, expected
            ));
        }
        self.frames_sent += 1;
        self.last_frame = Some(Instant::now());
        if !self.video_on_done {
            let steps = self.video_on_steps.clone();
            initseq::replay(
                &self.api,
                self.handle,
                &steps,
                self.control_index,
                self.init_delay_ms,
                self.control_timeout_ms,
            )?;
            self.video_on_done = true;
            self.last_control = Some(Instant::now());
        }
        self.maybe_keepalive()?;
        self.maybe_heartbeat();
        Ok(())
    }

    /// 按帧间隔等待，把外包络的发送节奏固定下来
    fn wait_frame_interval(&self) {
        if self.frame_interval_ms > 0 {
            if let Some(last) = self.last_frame {
                let elapsed = last.elapsed().as_millis() as u64;
                if elapsed < self.frame_interval_ms {
                    std::thread::sleep(Duration::from_millis(self.frame_interval_ms - elapsed));
                }
            }
        }
    }

    /// 距上一次心跳超过间隔就在两帧之间读一次设备描述符。
    ///
    /// 厂商线上每约 405 毫秒读一次 18 字节的设备描述符，那不是读中断端点，
    /// 是设备还在不在的轮询。这里用标准控制传输做同一件事，失败只记进统计，不影响推帧。
    fn maybe_heartbeat(&mut self) {
        if self.heartbeat_ms == 0 {
            return;
        }
        if let Some(last) = self.last_heartbeat {
            if last.elapsed() < Duration::from_millis(self.heartbeat_ms) {
                return;
            }
        }
        self.last_heartbeat = Some(Instant::now());
        let mut buffer = [0u8; DEVICE_DESCRIPTOR_BYTES];
        // 心跳夹在两帧之间，超时取一百毫秒：设备正常应答只要几毫秒，
        // 慢应答时宁可记一次失败，也不能让画面等一秒。
        match self.api.control_msg(
            self.handle,
            REQUEST_TYPE_GET_DESCRIPTOR,
            REQUEST_GET_DESCRIPTOR,
            VALUE_DEVICE_DESCRIPTOR,
            0,
            &mut buffer,
            HEARTBEAT_TIMEOUT_MS,
        ) {
            Ok(got) => {
                self.heartbeat_stats.reads += 1;
                self.heartbeat_stats.bytes += got as u64;
                if self.heartbeat_stats.samples.len() < 4 {
                    self.heartbeat_stats.samples.push(buffer[..got].to_vec());
                }
            }
            Err(message) => {
                self.heartbeat_stats.errors += 1;
                self.heartbeat_stats.last_error = Some(message);
            }
        }
    }

    /// 距上一次控制传输超过保活间隔就补发一次保活。
    fn maybe_keepalive(&mut self) -> Result<(), String> {
        if self.keepalive_ms == 0 || self.keepalive_steps.is_empty() {
            return Ok(());
        }
        if let Some(last) = self.last_control {
            if last.elapsed() < Duration::from_millis(self.keepalive_ms) {
                return Ok(());
            }
        }
        let steps = self.keepalive_steps.clone();
        initseq::replay(
            &self.api,
            self.handle,
            &steps,
            self.control_index,
            self.init_delay_ms,
            self.control_timeout_ms,
        )?;
        self.last_control = Some(Instant::now());
        Ok(())
    }

    /// 按设定的节奏把内部帧缓冲里已经编码好的一帧写出去。
    pub fn send_encoded_paced(&mut self) -> Result<(), String> {
        self.wait_frame_interval();
        self.send_encoded()
    }

    /// 按设定的节奏把调用方编码好的一帧写出去
    pub fn send_encoded_frame_paced(&mut self, frame: &mut [u8]) -> Result<(), String> {
        self.wait_frame_interval();
        self.send_encoded_frame(frame)
    }

    /// 按设定的节奏送一帧。设备要连续流，只送一次面板会退回待机画面。
    pub fn send_frame_paced(&mut self, bgra: &[u8]) -> Result<(), String> {
        self.wait_frame_interval();
        self.send_frame(bgra)
    }

    /// 初始化序列的执行结果。
    pub fn init_report(&self) -> &InitReport {
        &self.init_report
    }

    /// 首帧之前补发那一段的执行结果。
    pub fn preface_report(&self) -> &InitReport {
        &self.preface_report
    }

    /// 已经成功写出的帧数。
    pub fn frames_sent(&self) -> u64 {
        self.frames_sent
    }

    /// 开视频那一段是否已经发过。
    pub fn video_on_done(&self) -> bool {
        self.video_on_done
    }

    /// 心跳的统计。
    pub fn heartbeat_stats(&self) -> &HeartbeatStats {
        &self.heartbeat_stats
    }

    /// 正在用的接口号。
    pub fn interface(&self) -> i32 {
        self.interface
    }

    /// 正在用的批量输出端点。
    pub fn bulk_endpoint(&self) -> u8 {
        self.bulk_endpoint
    }

    /// 正在用的 USB 配置值。
    pub fn configuration_value(&self) -> u8 {
        self.configuration_value
    }

    /// 主动释放接口并关闭句柄。
    pub fn close(&mut self) {
        if !self.handle.is_null() {
            self.api.release_interface(self.handle, self.interface);
            self.api.close(self.handle);
            self.handle = libusb::null_handle();
        }
    }
}

// 通道对象整体移交给写帧线程之后只在那个线程里使用，句柄的所有权跟着线程走，
// 没有任何一个时刻会有两个线程同时碰同一个句柄。
unsafe impl Send for UsbDisplay {}

impl Drop for UsbDisplay {
    fn drop(&mut self) {
        self.close();
    }
}

/// 在 libusb 枚举结果里找这块显示设备。
fn find_usb_device(api: &libusb::Api) -> Result<(libusb::UsbDevicePtr, String), String> {
    let devices = api.enumerate()?;
    for (device, filename) in &devices {
        let (vid, pid) = api.device_ids(*device);
        if vid == VENDOR_ID && pid == PRODUCT_ID {
            return Ok((*device, filename.clone()));
        }
    }
    Err(format!(
        "没找到 VID_{:04X}&PID_{:04X} 的设备，libusb 枚举到 {} 个设备",
        VENDOR_ID,
        PRODUCT_ID,
        devices.len()
    ))
}

/// 取序列文本：调用方给了就用调用方的，没给就用内嵌的那份。
fn sequence_text<'a>(given: &'a Option<String>, embedded: &'a str) -> &'a str {
    match given {
        Some(text) => text.as_str(),
        None => embedded,
    }
}

/// 心跳的统计。
#[derive(Clone, Debug, Default)]
pub struct HeartbeatStats {
    /// 成功读到的次数。
    pub reads: u64,
    /// 累计读到的字节数。
    pub bytes: u64,
    /// 失败次数。
    pub errors: u64,
    /// 最近一次失败的原因。
    pub last_error: Option<String>,
    /// 前若干次读到的设备描述符，按先后顺序。
    pub samples: Vec<Vec<u8>>,
}
