using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.Drawing.Imaging;
using System.Drawing.Text;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Management;
using System.Runtime.InteropServices;
using System.ServiceProcess;
using System.Text;
using System.Threading;
using LibreHardwareMonitor.Hardware;

namespace MythLite
{
    internal static class Program
    {
        private const int W = 480;
        private const int H = 480;
        private const int FrameBytes = W * H * 4;

        private static readonly string Root = AppDomain.CurrentDomain.BaseDirectory;
        private static readonly string LogPath = Path.Combine(Root, "logs", "mythlite.log");
        private static readonly object LogLock = new object();
        // 日志轮转上限：超过该大小就把当前日志移为同名 .1
        private const long LogRotateBytes = 8L * 1024 * 1024;
        // 轮转失败提示只记一次，避免持续失败时反复刷屏
        private static bool logRotateWarned;

        private static readonly Color Bg = Color.FromArgb(0x80, 0x72, 0xD4);
        private static readonly Color White = Color.FromArgb(0xFF, 0xFF, 0xFF);
        private static readonly Color Gray = Color.FromArgb(0x90, 0x93, 0x99);
        private static readonly Color Lav = Color.FromArgb(0xE8, 0xE6, 0xF7);
        private static readonly Color Green = Color.FromArgb(0x48, 0xC8, 0x37);
        private static readonly Color Amber = Color.FromArgb(0xF6, 0xAF, 0x45);
        private static readonly Color Hair = Color.FromArgb(70, 0xFF, 0xFF, 0xFF);

        private static Computer pc;
        private static Process node;
        private static readonly object NodeLock = new object();
        private static DateTime lastNodeStart = DateTime.MinValue;

        // node 进程代号：每次启动自增，用来区分旧进程残留的输出与写失败
        private static long nodeGen;
        // 最后一次收到 node 标准输出/错误输出的时刻（DateTime.Ticks）
        private static long lastNodeOutputTicks;
        // 写帧失败标记，看门狗据此结束并重启 node
        private static bool nodeWriteFailed;
        // node 静默超过该秒数即判定卡死
        // node 侧初始化三步与 30 秒一次的设备确认读都是同步 USB 调用，单次阻塞可能远超 20 秒，
        // 阈值取 60 秒，与 node 侧 15 秒心跳有 4 倍余量
        private const int NodeSilentSeconds = 60;
        // 单帧写入超过该秒数即判定 node 不再消费 stdin
        private const int NodeWriteStallSeconds = 30;

        // node 侧初始化序列的阶段标记：按 DisplayStart → EVENT/ATTACH → 读 SN → AddVideoParam
        // → SetVideoParam resolve 0 → 首帧 → alive 确认 attached=true initOk=true 的顺序推进
        private const int AttachStageDisplayStart = 1;
        private const int AttachStageEvent = 2;
        private const int AttachStageSn = 3;
        private const int AttachStageVideoParam = 4;
        private const int AttachStageSetParam = 5;
        private const int AttachStageFirstFrame = 6;
        private const int AttachStageReady = 7;
        // node 启动后必须在该秒数内走完初始化序列，否则结束该进程整段重来
        private const int AttachReadySeconds = 60;
        // attach 序列连续失败的整段重试上限
        private const int AttachMaxRetries = 3;
        // attach 进度：阶段号与就绪标记由 node 输出回调写、看门狗读，都用 Interlocked 读写。
        // 用 long 是因为 .NET 4.0 的 Interlocked.Read 只有 ref long 重载
        private static long attachStage;
        private static long attachReady;
        // 连续失败的整段重试次数，attach 就绪后清零
        private static long attachRetryCount;
        // attach 判据的时限（Stopwatch 时间戳，不受系统墙钟跳变影响），StartNode 时重新给；
        // 看门狗与 node 输出回调分属两个线程，用 Interlocked 读写避免读到半更新的值
        private static long attachDeadlineStamp;

        // 传感器连续为空触发 LHM 重初始化的判定参数：
        // 连续 SensorEmptyStreak 次为空才触发，单次为空不触发
        private const int SensorEmptyStreak = 5;
        // 重初始化的频率上限：SensorReinitWindowSeconds 秒内最多 SensorReinitMaxPerWindow 次
        private const int SensorReinitWindowSeconds = 600;
        private const int SensorReinitMaxPerWindow = 3;
        // 连续为空的计数
        private static int sensorEmptyStreak;
        // 重初始化的时间点，用来按窗口限频
        private static readonly List<DateTime> sensorReinitTimes = new List<DateTime>();
        // 启动后的采样计数与硬件清单是否已写入
        private static int sampleCount;
        private static bool inventoryLogged;

        // 最新帧槽位：只保留最新一帧，后来的帧覆盖前面的，写线程取走后槽位清空
        private static readonly object FrameLock = new object();
        private static readonly byte[][] FrameSlots = { new byte[FrameBytes], new byte[FrameBytes] };
        private static int pendingSlot = -1;
        private static int writingSlot = -1;
        private static long writeStartedTicks;

        private static PrivateFontCollection pfc;
        private static Font fNumHuge, fNumBig, fNumMid, fNumSmall;
        private static Font fEnLabel, fEnTiny;
        private static Font fCnBig, fCnMid, fCnSmall;
        // 内存行白底专用：更大且加粗，白底上才有足够对比度
        private static Font fEnRam, fCnRam;
        // 内存行数字用的真实 Rajdhani 字体族。new Font(族名, ...) 按名字查找只认系统已装字体，
        // 会回落成 Microsoft Sans Serif，必须传字体族对象才能用上私有字体。
        private static FontFamily famRajdhani;

        private static Config cfg;
        private static GpuMemory gpuMem;
        private static UsbDisplay usb;
        private static Bitmap canvas;
        private static Graphics canvasG;
        private static byte[] frameBuffer;
        private static Mutex singleInstance;

        private sealed class Config
        {
            public int RefreshMs = 1000;
            public bool ShowCpuPower = true;
            public bool ShowGpuPower = true;
            public bool ShowGpuHotspot = true;
            public bool ShowFans = true;
            public bool ShowTime = true;
            public bool ShowVram = true;
            public int OverheadW = 70;
            public string Transport = "node";
        }

        private sealed class Snapshot
        {
            public string CpuName = "CPU";
            public string GpuName = "GPU";
            public float? CpuTemp, CpuLoad, CpuClock, CpuPower;
            public float? GpuTemp, GpuHot, GpuLoad, GpuClock, GpuMemClock, GpuFanRpm, GpuFanPct, GpuPower;
            public float? RamUsedGb, RamTotalGb, RamLoad;
            public float? VramUsedMb, VramTotalMb;
            public float? SystemPower;
            public List<float> Fans = new List<float>();
        }

        private static void Main(string[] args)
        {
            Directory.CreateDirectory(Path.Combine(Root, "logs"));
            bool preview = args.Any(a => a.Equals("--preview", StringComparison.OrdinalIgnoreCase));
            if (!preview)
            {
                bool created;
                singleInstance = new Mutex(true, "Global\\MythLite", out created);
                if (!created)
                {
                    Log("already running, exit");
                    return;
                }
            }
            Log("MythLite starting, args=" + string.Join(" ", args));
            cfg = LoadConfig();
            LoadFonts();
            gpuMem = new GpuMemory();

            if (preview)
            {
                try
                {
                    if (!InitSensors()) return;
                    // 先空采一次预热：性能计数器要过一个刷新间隔才有值，
                    // GPU 风扇也要第二次更新才出数，预热后再采样，预览图才与线上稳态一致
                    ReadSensors();
                    Thread.Sleep(1100);
                    var snap = ReadSensors();
                    LogHardwareInventory(snap);
                    Log("preview sensors cpuT=" + Fmt(snap.CpuTemp) + " cpuL=" + Fmt(snap.CpuLoad) + " cpuC=" + Fmt(snap.CpuClock) + " gpuT=" + Fmt(snap.GpuTemp) + " gpuL=" + Fmt(snap.GpuLoad) + " fan=" + Fmt(snap.GpuFanRpm));
                    var bmp = Render(snap, DateTime.Now);
                    bmp.Save(Path.Combine(Root, "preview.png"), ImageFormat.Png);
                    var rotated = RotateToBuffer(bmp);
                    using (var fs = File.Create(Path.Combine(Root, "preview_raw.bin"))) fs.Write(rotated, 0, rotated.Length);
                    Log("preview written");
                }
                catch (Exception ex)
                {
                    Log("preview error: " + ex.GetType().FullName + " " + ex.Message);
                    Log(ex.StackTrace ?? "");
                }
                return;
            }

            if (!InitSensors()) return;
            if (cfg.Transport == "usb")
            {
                usb = new UsbDisplay(Root);
                if (!usb.Open()) Log("usb open failed; will retry");
                var firstSnap = ReadSensors();
                var firstBmp = Render(firstSnap, DateTime.Now);
                usb.UpdateFrame(firstBmp);
                usb.StartSender();
            }
            else
            {
                KillOrphanNode();
                StartNode();
                var writer = new Thread(FrameWriterLoop) { IsBackground = true };
                writer.Start();
                var watchdog = new Thread(Watchdog) { IsBackground = true };
                watchdog.Start();
            }

            int tick = 0;
            while (true)
            {
                try
                {
                    var snap = ReadSensors();
                    sampleCount++;
                    // 硬件清单等第二次采样再写：GPU 风扇这类传感器要第二次更新才出数，
                    // 第一遍采样写出来的清单会误判成读不到
                    if (!inventoryLogged && sampleCount >= 2)
                    {
                        LogHardwareInventory(snap);
                        inventoryLogged = true;
                    }
                    // 关键指标连续为空时重新初始化 LHM
                    CheckSensorHealth(snap);
                    if ((tick++ % 30) == 0)
                        Log("tick cpuT=" + Fmt(snap.CpuTemp) + " cpuL=" + Fmt(snap.CpuLoad) + " cpuC=" + Fmt(snap.CpuClock) + " gpuT=" + Fmt(snap.GpuTemp) + " gpuL=" + Fmt(snap.GpuLoad));
                    var bmp = Render(snap, DateTime.Now);
                    if (usb != null)
                        usb.UpdateFrame(bmp);
                    else
                        PublishFrame(RotateToBuffer(bmp));
                }
                catch (Exception ex)
                {
                    Log("loop error: " + ex.Message);
                }
                Thread.Sleep(Math.Max(200, cfg.RefreshMs));
            }
        }

        private static Config LoadConfig()
        {
            var path = Path.Combine(Root, "config.json");
            var c = new Config();
            try
            {
                if (!File.Exists(path)) return c;
                var text = File.ReadAllText(path);
                c.RefreshMs = ReadInt(text, "refreshMs", c.RefreshMs);
                c.ShowCpuPower = ReadBool(text, "showCpuPower", c.ShowCpuPower);
                c.ShowGpuPower = ReadBool(text, "showGpuPower", c.ShowGpuPower);
                c.ShowGpuHotspot = ReadBool(text, "showGpuHotspot", c.ShowGpuHotspot);
                c.ShowFans = ReadBool(text, "showFans", c.ShowFans);
                c.ShowTime = ReadBool(text, "showTime", c.ShowTime);
                c.ShowVram = ReadBool(text, "showVram", c.ShowVram);
                c.OverheadW = ReadInt(text, "overheadW", c.OverheadW);
                c.Transport = ReadString(text, "transport", c.Transport);
            }
            catch (Exception ex) { Log("config error: " + ex.Message); }
            return c;
        }

        private static int ReadInt(string json, string key, int def)
        {
            var m = System.Text.RegularExpressions.Regex.Match(json, "\"" + key + "\"\\s*:\\s*(\\d+)");
            return m.Success ? int.Parse(m.Groups[1].Value) : def;
        }

        private static bool ReadBool(string json, string key, bool def)
        {
            var m = System.Text.RegularExpressions.Regex.Match(json, "\"" + key + "\"\\s*:\\s*(true|false)", System.Text.RegularExpressions.RegexOptions.IgnoreCase);
            return m.Success ? bool.Parse(m.Groups[1].Value) : def;
        }

        private static string ReadString(string json, string key, string def)
        {
            var m = System.Text.RegularExpressions.Regex.Match(json, "\"" + key + "\"\\s*:\\s*\"([^\"]*)\"");
            return m.Success ? m.Groups[1].Value : def;
        }

        private static void LoadFonts()
        {
            pfc = new PrivateFontCollection();
            foreach (var f in new[] { "Rajdhani-Bold.ttf", "Rajdhani-SemiBold.ttf", "Rajdhani-Medium.ttf" })
            {
                var p = Path.Combine(Root, "fonts", f);
                if (File.Exists(p)) pfc.AddFontFile(p);
            }
            var en = pfc.Families.Length > 0 ? pfc.Families[0].Name : "Bahnschrift";
            fNumHuge = new Font(en, 46f, FontStyle.Bold, GraphicsUnit.Pixel);
            fNumBig = new Font(en, 32f, FontStyle.Bold, GraphicsUnit.Pixel);
            fNumMid = new Font(en, 24f, FontStyle.Bold, GraphicsUnit.Pixel);
            fNumSmall = new Font(en, 17f, FontStyle.Bold, GraphicsUnit.Pixel);
            fEnLabel = new Font(en, 12f, FontStyle.Bold, GraphicsUnit.Pixel);
            fEnTiny = new Font(en, 11f, FontStyle.Regular, GraphicsUnit.Pixel);
            var cn = "Microsoft YaHei";
            fCnBig = new Font(cn, 16f, FontStyle.Bold, GraphicsUnit.Pixel);
            fCnMid = new Font(cn, 14f, FontStyle.Bold, GraphicsUnit.Pixel);
            fCnSmall = new Font(cn, 12f, FontStyle.Regular, GraphicsUnit.Pixel);
            fCnRam = new Font(cn, 20f, FontStyle.Bold, GraphicsUnit.Pixel);
            famRajdhani = pfc.Families.Length > 0 ? pfc.Families[0] : FontFamily.GenericSansSerif;
            fEnRam = new Font(famRajdhani, 20f, FontStyle.Bold, GraphicsUnit.Pixel);
        }

        private static bool InitSensors()
        {
            EnsurePawnIoService();
            pc = new Computer
            {
                IsCpuEnabled = true,
                IsGpuEnabled = true,
                IsMemoryEnabled = true,
                IsMotherboardEnabled = true,
                IsControllerEnabled = true
            };
            pc.Open();
            Log("LHM opened");
            return true;
        }

        // LibreHardwareMonitor 0.9.6 读 CPU 温度、真实频率与主板风扇全部走 PawnIO 驱动，
        // 它自己只打开 PawnIO 的设备对象，不会去启动服务。PawnIO 的服务是按需启动，
        // 重启系统后驱动不会自己加载，所以这里在 Open 之前先把服务拉起来。
        // 拉不起来只记日志：GPU 与内存不依赖驱动，屏幕照常出数，缺的那几项显示 --
        private static void EnsurePawnIoService()
        {
            try
            {
                using (var svc = new ServiceController("PawnIO"))
                {
                    if (svc.Status == ServiceControllerStatus.Running)
                    {
                        Log("PawnIO service running");
                        return;
                    }
                    svc.Start();
                    svc.WaitForStatus(ServiceControllerStatus.Running, TimeSpan.FromSeconds(15));
                    Log("PawnIO service started, status=" + svc.Status);
                }
            }
            catch (Exception ex)
            {
                Log("PawnIO service start failed: " + ex.GetType().FullName + " " + ex.Message);
            }
        }

        private static void UpdateAll()
        {
            // 重初始化失败后 pc 为空，这里就地报错，不让空引用在别处炸
            if (pc == null) throw new InvalidOperationException("LHM 未初始化");
            foreach (var h in pc.Hardware)
            {
                try { h.Update(); } catch { }
                foreach (var sub in h.SubHardware)
                {
                    try { sub.Update(); } catch { }
                }
            }
        }

        private static Snapshot ReadSensors()
        {
            UpdateAll();
            var s = new Snapshot();
            var cpu = pc.Hardware.FirstOrDefault(h => h.HardwareType == HardwareType.Cpu);
            if (cpu != null) s.CpuName = ShortCpu(cpu.Name);
            var gpu = pc.Hardware.FirstOrDefault(h => h.HardwareType == HardwareType.GpuAmd || h.HardwareType == HardwareType.GpuNvidia);
            if (gpu != null) s.GpuName = ShortGpu(gpu.Name);

            s.CpuTemp = Find(cpu, SensorType.Temperature, "Core (Tctl/Tdie)")
                        ?? Find(cpu, SensorType.Temperature, "CCDs Max (Tdie)")
                        ?? Find(cpu, SensorType.Temperature, "CPU Core Max")
                        ?? Find(cpu, SensorType.Temperature, "Core Max");
            // PawnIO 驱动没起来时 LHM 读不到 MSR，会返回 0 而不是空值，这里按空值处理，页面显示 -- 而不是 0.0 假温度
            if (s.CpuTemp.HasValue && s.CpuTemp.Value <= 0) s.CpuTemp = null;
            s.CpuLoad = Find(cpu, SensorType.Load, "CPU Total");
            s.CpuPower = Find(cpu, SensorType.Power, "Package");
            if (!s.CpuPower.HasValue || s.CpuPower.Value <= 0) s.CpuPower = ReadRaplPackageWatts();
            s.CpuClock = EffectiveClock(cpu);

            s.GpuTemp = Find(gpu, SensorType.Temperature, "GPU Core");
            s.GpuHot = Find(gpu, SensorType.Temperature, "GPU Hot Spot");
            s.GpuLoad = Find(gpu, SensorType.Load, "GPU Core");
            s.GpuClock = Find(gpu, SensorType.Clock, "GPU Core");
            s.GpuMemClock = Find(gpu, SensorType.Clock, "GPU Memory");
            s.GpuFanRpm = Find(gpu, SensorType.Fan, "GPU Fan");
            s.GpuFanPct = Find(gpu, SensorType.Control, "GPU Fan");
            s.GpuPower = Find(gpu, SensorType.Power, "GPU Package");

            if (s.CpuPower.HasValue || s.GpuPower.HasValue)
                s.SystemPower = (s.CpuPower ?? 0) + (s.GpuPower ?? 0) + cfg.OverheadW;

            var mem = SelectPhysicalMemory();
            s.RamUsedGb = Find(mem, SensorType.Data, "Memory Used");
            var avail = Find(mem, SensorType.Data, "Memory Available");
            if (s.RamUsedGb.HasValue && avail.HasValue) s.RamTotalGb = s.RamUsedGb.Value + avail.Value;
            s.RamLoad = Find(mem, SensorType.Load, "Memory");

            if (cfg.ShowVram)
            {
                float? used;
                float? total;
                gpuMem.TryRead(out used, out total);
                s.VramUsedMb = gpuMem.UsedMb;
                s.VramTotalMb = gpuMem.TotalMb;
            }

            if (cfg.ShowFans)
            {
                var mb = pc.Hardware.FirstOrDefault(h => h.HardwareType == HardwareType.Motherboard);
                if (mb != null)
                {
                    foreach (var sub in mb.SubHardware)
                    {
                        foreach (var sen in sub.Sensors)
                        {
                            if (sen.SensorType == SensorType.Fan && sen.Value.HasValue && sen.Value.Value > 50)
                                s.Fans.Add(sen.Value.Value);
                        }
                    }
                }
                s.Fans.Sort((a, b) => b.CompareTo(a));
            }
            return s;
        }

        // 启动时把硬件清单与关键指标取值写进日志：故障后直接比对，
        // 分清是某项指标本来就读不到，还是本来有值却中途变空
        private static void LogHardwareInventory(Snapshot s)
        {
            Log("hw inventory begin");
            int idx = 0;
            foreach (var h in pc.Hardware)
            {
                Log("hw[" + idx + "] type=" + h.HardwareType + " name=" + h.Name +
                    " id=" + h.Identifier + " sensors=" + h.Sensors.Length);
                int si = 0;
                foreach (var sub in h.SubHardware)
                {
                    Log("hw[" + idx + "].sub[" + si + "] type=" + sub.HardwareType + " name=" + sub.Name +
                        " id=" + sub.Identifier + " sensors=" + sub.Sensors.Length);
                    si++;
                }
                idx++;
            }
            Log("hw count=" + idx);
            string ramAvail = (s.RamTotalGb.HasValue && s.RamUsedGb.HasValue)
                ? Fmt(s.RamTotalGb.Value - s.RamUsedGb.Value) : "null";
            Log("metric cpuTemp=" + Fmt(s.CpuTemp) + " cpuLoad=" + Fmt(s.CpuLoad) +
                " cpuClock=" + Fmt(s.CpuClock) + " cpuPower=" + Fmt(s.CpuPower) +
                " gpuTemp=" + Fmt(s.GpuTemp) + " gpuHot=" + Fmt(s.GpuHot) +
                " gpuLoad=" + Fmt(s.GpuLoad) + " gpuClock=" + Fmt(s.GpuClock) +
                " gpuMemClock=" + Fmt(s.GpuMemClock) + " gpuFanRpm=" + Fmt(s.GpuFanRpm) +
                " gpuFanPct=" + Fmt(s.GpuFanPct) + " gpuPower=" + Fmt(s.GpuPower) +
                " ramUsed=" + Fmt(s.RamUsedGb) + " ramAvail=" + ramAvail + " ramTotal=" + Fmt(s.RamTotalGb) +
                " ramLoad=" + Fmt(s.RamLoad) +
                " moboFans=" + s.Fans.Count + " moboFanSensors=" + CountMoboFanSensors() +
                " moboFanRpm=" + string.Join("/", s.Fans.Select(f => Math.Round(f).ToString("0")).ToArray()));
            Log("hw inventory end");
        }

        // 主板及其子硬件上的风扇传感器数量：为 0 说明这块板没有风扇传感器
        private static int CountMoboFanSensors()
        {
            int n = 0;
            var mb = pc.Hardware.FirstOrDefault(h => h.HardwareType == HardwareType.Motherboard);
            if (mb == null) return n;
            foreach (var sub in mb.SubHardware)
            {
                foreach (var sen in sub.Sensors)
                {
                    if (sen.SensorType == SensorType.Fan) n++;
                }
            }
            return n;
        }

        // 参与"传感器连续为空"判定的关键指标：GPU 温度与 GPU 占用在正常硬件上必然有值。
        // CPU 温度与主板风扇依赖 PawnIO 驱动，驱动没起来时必然为空，不能作为触发条件
        private static bool KeySensorsEmpty(Snapshot s)
        {
            return !s.GpuTemp.HasValue && !s.GpuLoad.HasValue;
        }

        // 连续为空才触发重初始化，单次为空不触发
        private static void CheckSensorHealth(Snapshot s)
        {
            if (!KeySensorsEmpty(s))
            {
                sensorEmptyStreak = 0;
                return;
            }
            int streak = ++sensorEmptyStreak;
            if (streak < SensorEmptyStreak) return;
            sensorEmptyStreak = 0;
            ReinitSensors("gpuT/gpuL 连续 " + streak + " 次为空");
        }

        // 重新初始化 LHM：关掉当前 Computer，按同样的硬件组重新打开，
        // 并把缓存的性能计数器清空让它们重新建立。0.9.6 不再内嵌任何驱动，
        // 重开之前只需要确认 PawnIO 服务还在
        private static void ReinitSensors(string reason)
        {
            DateTime now = DateTime.Now;
            sensorReinitTimes.RemoveAll(t => (now - t).TotalSeconds > SensorReinitWindowSeconds);
            if (sensorReinitTimes.Count >= SensorReinitMaxPerWindow)
            {
                Log("sensor reinit skipped: " + SensorReinitWindowSeconds + " 秒内已重初始化 " +
                    sensorReinitTimes.Count + " 次，达到上限，不再重试");
                return;
            }
            sensorReinitTimes.Add(now);
            Log("sensor reinit trigger #" + sensorReinitTimes.Count + "/" + SensorReinitMaxPerWindow +
                " reason=" + reason);
            try
            {
                pc.Close();
            }
            catch (Exception ex)
            {
                Log("sensor reinit close failed: " + ex.GetType().Name + " " + ex.Message);
            }
            pc = null;
            // 性能计数器缓存随旧会话一起作废，重新建立后才能读到新会话的读数
            raplCounter = null; raplWarned = false;
            EnsurePawnIoService();
            try
            {
                pc = new Computer
                {
                    IsCpuEnabled = true,
                    IsGpuEnabled = true,
                    IsMemoryEnabled = true,
                    IsMotherboardEnabled = true,
                    IsControllerEnabled = true
                };
                pc.Open();
            }
            catch (Exception ex)
            {
                // 旧会话已关、新会话打不开，pc 是 null，主循环无法继续出帧。
                // 这里不能吞掉异常继续跑，直接退出进程，由计划任务重新拉起后重走完整初始化。
                Log("FATAL: 重初始化时打开 LHM 失败 " + ex.GetType().FullName + " " + ex.Message +
                    "，退出进程等计划任务重新拉起");
                Environment.Exit(1);
            }
            Log("LHM reopened");
            var after = ReadSensors();
            Log("sensor reinit done gpuT=" + Fmt(after.GpuTemp) + " gpuL=" + Fmt(after.GpuLoad) +
                " recovered=" + (after.GpuTemp.HasValue && after.GpuLoad.HasValue));
        }

        private static float? Find(IHardware h, SensorType type, string contains)
        {
            if (h == null) return null;
            foreach (var s in h.Sensors)
            {
                if (s.SensorType == type && s.Value.HasValue &&
                    s.Name.IndexOf(contains, StringComparison.OrdinalIgnoreCase) >= 0)
                    return s.Value.Value;
            }
            foreach (var sub in h.SubHardware)
            {
                var v = Find(sub, type, contains);
                if (v.HasValue) return v;
            }
            return null;
        }

        // CPU 封装功耗：PawnIO 驱动没起来时 LHM 读不到 MSR，改用 Windows 性能计数器
        // Energy Meter 的 RAPL 读数，实例名以 _PKG 结尾，单位毫瓦
        private static PerformanceCounter raplCounter;
        private static bool raplWarned;

        private static float? ReadRaplPackageWatts()
        {
            try
            {
                if (raplCounter == null)
                {
                    // PerformanceCounterCategory 在 .NET Framework 4.0 里不实现 IDisposable，只能直接用
                    var cat = new PerformanceCounterCategory("Energy Meter");
                    foreach (var inst in cat.GetInstanceNames())
                    {
                        if (!inst.EndsWith("_PKG", StringComparison.OrdinalIgnoreCase)) continue;
                        raplCounter = new PerformanceCounter("Energy Meter", "Power", inst, true);
                        break;
                    }
                }
                if (raplCounter == null) return null;
                float mw = (float)raplCounter.NextValue();
                return mw > 0 ? mw / 1000f : (float?)null;
            }
            catch (Exception ex)
            {
                if (!raplWarned) { raplWarned = true; Log("Energy Meter unavailable: " + ex.GetType().Name + " " + ex.Message); }
                return null;
            }
        }

        // 真实 CPU 频率：0.9.6 通过 PawnIO 读 MSR，给出每个核心的 Effective 时钟。
        // 优先用 LHM 汇总好的 Cores (Average Effective)，没有再按各核心自己求平均。
        // 不再回退到系统上报的加速频率：那个口径空闲时恒定在基频附近，会让人误以为频率没变
        private static float? EffectiveClock(IHardware cpu)
        {
            if (cpu == null) return null;
            var avg = Find(cpu, SensorType.Clock, "Cores (Average Effective)");
            if (avg.HasValue && avg.Value > 0) return avg;
            float sum = 0; int n = 0;
            foreach (var s in cpu.Sensors)
            {
                if (s.SensorType != SensorType.Clock || !s.Value.HasValue || s.Value.Value <= 0) continue;
                if (s.Name.IndexOf("(Effective)", StringComparison.OrdinalIgnoreCase) < 0) continue;
                // 汇总项不能混进平均，否则同一份数据会被重复计入一次
                if (s.Name.StartsWith("Cores (", StringComparison.OrdinalIgnoreCase)) continue;
                sum += s.Value.Value; n++;
            }
            return n > 0 ? (float?)(sum / n) : null;
        }

        // 0.9.6 会把虚拟内存与物理内存都枚举成 Memory 硬件，直接取第一个拿到的是虚拟内存口径，
        // 容量与占用都会偏大，这里按 identifier 取物理内存
        private static IHardware SelectPhysicalMemory()
        {
            IHardware first = null;
            foreach (var h in pc.Hardware)
            {
                if (h.HardwareType != HardwareType.Memory) continue;
                if (first == null) first = h;
                if (string.Equals(h.Identifier.ToString(), "/ram", StringComparison.OrdinalIgnoreCase)) return h;
            }
            if (first != null) Log("物理内存硬件里没有 /ram，改用 " + first.Name + " id=" + first.Identifier);
            return first;
        }

        private static string ShortCpu(string name)
        {
            if (string.IsNullOrEmpty(name)) return "CPU";
            return name.Replace("AMD ", "").Replace("Intel ", "").Replace(" Processor", "").Trim();
        }

        private static string ShortGpu(string name)
        {
            if (string.IsNullOrEmpty(name)) return "GPU";
            return name.Replace("AMD Radeon ", "").Replace("NVIDIA ", "").Replace("GeForce ", "").Trim();
        }

        private static Bitmap Render(Snapshot s, DateTime now)
        {
            if (canvas == null)
            {
                canvas = new Bitmap(W, H, PixelFormat.Format32bppArgb);
                canvasG = Graphics.FromImage(canvas);
            }
            var bmp = canvas;
            var g = canvasG;
            {
                g.Clear(Bg);
                g.SmoothingMode = SmoothingMode.None;
                g.TextRenderingHint = TextRenderingHint.AntiAliasGridFit;
                g.InterpolationMode = InterpolationMode.NearestNeighbor;
                g.PixelOffsetMode = PixelOffsetMode.Half;

                const float L = 24f, R = 456f;

                // header
                Text(g, "MYTHLITE", fNumSmall, Amber, L, 14);
                Text(g, "硬件监控", fCnMid, White, L + 96, 18);
                var pw = s.SystemPower.HasValue ? "≈" + Watts(s.SystemPower) : "--";
                var pwW = g.MeasureString(pw, fNumSmall).Width;
                TextRight(g, pw, fNumSmall, Amber, R, 14);
                TextRight(g, "整机功耗", fCnSmall, Lav, R - pwW - 8, 18);
                HLine(g, L, R, 44, Hair);

                // CPU
                float y = 52;
                Label(g, L, y, "处理器", "CPU", s.CpuName);
                TempBox(g, L, y + 20, 120, 92, s.CpuTemp, "温度");
                Text(g, "占用", fCnSmall, White, 156, y + 22);
                Text(g, Pct(s.CpuLoad), fNumBig, Green, 156, y + 36);
                SegBar(g, 262, y + 36, 194, 30, 18, s.CpuLoad ?? 0);
                if (cfg.ShowCpuPower)
                {
                    Text(g, "频率", fCnSmall, White, 156, y + 78);
                    Text(g, Mhz(s.CpuClock), fNumSmall, White, 190, y + 74);
                    Text(g, "功耗", fCnSmall, White, 316, y + 78);
                    Text(g, Watts(s.CpuPower), fNumSmall, Amber, 350, y + 74);
                }
                HLine(g, L, R, 170, Hair);

                // GPU
                y = 182;
                Label(g, L, y, "显卡", "GPU", s.GpuName + (cfg.ShowVram ? "  " + Vram(s.VramUsedMb, s.VramTotalMb) : ""));
                TempBox(g, L, y + 20, 120, 92, s.GpuTemp, cfg.ShowGpuHotspot ? ("热点 " + Temp(s.GpuHot)) : "温度");
                Text(g, "占用", fCnSmall, White, 156, y + 22);
                Text(g, Pct(s.GpuLoad), fNumBig, Green, 156, y + 36);
                SegBar(g, 262, y + 36, 194, 30, 18, s.GpuLoad ?? 0);
                Text(g, "频率", fCnSmall, White, 156, y + 78);
                Text(g, Mhz(s.GpuClock), fNumSmall, White, 190, y + 74);
                Text(g, "显存", fCnSmall, White, 300, y + 78);
                Text(g, Mhz(s.GpuMemClock), fNumSmall, White, 334, y + 74);
                if (cfg.ShowGpuPower)
                {
                    Text(g, "功耗", fCnSmall, White, 156, y + 98);
                    Text(g, Watts(s.GpuPower), fNumSmall, Amber, 190, y + 94);
                    Text(g, "风扇", fCnSmall, White, 300, y + 98);
                    Text(g, Rpm(s.GpuFanRpm), fNumSmall, White, 334, y + 94);
                }
                HLine(g, L, R, 306, Hair);

                // RAM
                y = 318;
                // 标签行只保留 RAM 与 DDR4，中文“内存”已经在下方白条里出现，不重复
                Label(g, L, y, "", "RAM", "DDR4");
                FillRect(g, L, y + 22, 432, 28, White);
                // 白底条：三段文字紧凑成组，方便一眼读到当前数值。
                // 中文与总量用普通绘制（字号小，描边会涂死字腔），主数字加 0.5 像素黑色描边增强实体感。
                // 描边宽度上限：0.8 像素时句点会并入相邻数字，0.5 像素可让句点独立。
                // 数字用 26 像素：27 像素时「21.x」的「2」与「1」本身就连笔，与描边无关，26 像素四字符才分得开。
                // 主数字不能开抗锯齿：路径绘制受 SmoothingMode 控制，AntiAlias 的灰晕会把相邻字符桥接成一团。
                // 数字用真实 Rajdhani 族绘制：按族名 new Font 会回落成 Microsoft Sans Serif，必须传字体族对象。
                // 下面的 L+80、L+166 是按路径绘制落点标定的（路径版比 DrawString 版左移 4 像素、底边低 1 像素），改字号会漂。
                Text(g, "内存", fCnRam, Color.Black, L + 10, y + 22);
                TextStroke(g, RamUsed(s.RamUsedGb), famRajdhani, (int)FontStyle.Bold, 26f, Color.Black, Color.Black, 0.5f, L + 80, y + 19);
                Text(g, RamTotal(s.RamTotalGb), fEnRam, Color.Black, L + 166, y + 25);
                Text(g, "占用", fCnSmall, White, L, y + 58);
                Text(g, Pct(s.RamLoad), fNumSmall, Green, L + 34, y + 55);
                SegBar(g, 132, y + 58, 324, 22, 24, s.RamLoad ?? 0);

                // fans / bottom
                if (cfg.ShowFans)
                {
                    HLine(g, L, R, 408, Hair);
                    Text(g, "水泵", fCnSmall, White, L, 418);
                    Text(g, s.Fans.Count > 0 ? Rpm(s.Fans[0]) : "--", fNumMid, Amber, L + 40, 406);
                    Text(g, "机箱风扇", fCnSmall, White, 210, 418);
                    var rest = s.Fans.Skip(1).Take(3).Select(f => Rpm(f)).ToArray();
                    Text(g, rest.Length > 0 ? string.Join(" · ", rest) : "--", fEnTiny, White, 274, 420);
                }
            }
            return bmp;
        }

        private static void Label(Graphics g, float x, float y, string cn, string en, string right)
        {
            FillRect(g, x, y, 4, 14, Amber);
            // 中文标题为空时（内存行标题与下方白条里的“内存”重复）把英文标签靠左排，避免左侧留出空档
            if (!string.IsNullOrEmpty(cn)) Text(g, cn, fCnMid, White, x + 10, y - 4);
            Text(g, en, fEnLabel, Lav, string.IsNullOrEmpty(cn) ? x + 10 : x + 62, y - 1);
            if (!string.IsNullOrEmpty(right)) TextRight(g, right, fEnLabel, Lav, 456, y - 1);
        }

        private static void TempBox(Graphics g, float x, float y, float w, float h, float? v, string caption)
        {
            StrokeRect(g, x, y, w, h, White, 2);
            Text(g, caption, fCnSmall, Lav, x + 6, y + h - 17);
            var rect = new RectangleF(x + 2, y + 2, w - 4, h - 4);
            using (var sf = new StringFormat { Alignment = StringAlignment.Center, LineAlignment = StringAlignment.Center })
            using (var b = new SolidBrush(White))
                g.DrawString(Temp(v), fNumHuge, b, rect, sf);
        }

        private static void SegBar(Graphics g, float x, float y, float w, float h, int segs, float pct)
        {
            float gap = 3f;
            float sw = (w - gap * (segs - 1)) / segs;
            int lit = (int)Math.Round(Math.Max(0, Math.Min(100, pct)) / 100f * segs);
            for (int i = 0; i < segs; i++)
                FillRect(g, x + i * (sw + gap), y, sw, h, i < lit ? Green : Gray);
        }

        private static void FillRect(Graphics g, float x, float y, float w, float h, Color c)
        {
            using (var b = new SolidBrush(c)) g.FillRectangle(b, x, y, w, h);
        }

        private static void StrokeRect(Graphics g, float x, float y, float w, float h, Color c, float t)
        {
            using (var p = new Pen(c, t)) g.DrawRectangle(p, x, y, w, h);
        }

        private static void HLine(Graphics g, float x1, float x2, float y, Color c)
        {
            using (var p = new Pen(c, 1f)) g.DrawLine(p, x1, y, x2, y);
        }

        private static void Text(Graphics g, string s, Font f, Color c, float x, float y)
        {
            using (var b = new SolidBrush(c)) g.DrawString(s, f, b, x, y);
        }

        // 带描边的文字：先沿轮廓画粗笔画，再填实心，填充盖住内半侧，只留外侧 1 像素轮廓。
        // 描边顺序不能反，否则笔宽会把字腔涂死，17 像素的中文会糊成一团。
        private static void TextStroke(Graphics g, string s, FontFamily fam, int style, float emSize, Color fill, Color outline, float outlineWidth, float x, float y)
        {
            using (var path = new GraphicsPath())
            using (var pen = new Pen(outline, outlineWidth * 2f))
            using (var brush = new SolidBrush(fill))
            {
                pen.LineJoin = LineJoin.Round;
                path.AddString(s, fam, style, emSize, new PointF(x, y), StringFormat.GenericTypographic);
                g.DrawPath(pen, path);
                g.FillPath(brush, path);
            }
        }

        private static void TextRight(Graphics g, string s, Font f, Color c, float right, float y)
        {
            var w = g.MeasureString(s, f).Width;
            Text(g, s, f, c, right - w, y);
        }

        private static void TextCenter(Graphics g, string s, Font f, Color c, float cx, float y)
        {
            var w = g.MeasureString(s, f).Width;
            Text(g, s, f, c, cx - w / 2, y);
        }

        private static string Pct(float? v)
        {
            return v.HasValue ? Math.Round(v.Value).ToString("0") + "%" : "--";
        }

        private static string Fmt(float? v)
        {
            return v.HasValue ? v.Value.ToString("0.0") : "null";
        }

        private static string Temp(float? v)
        {
            return v.HasValue ? Math.Round(v.Value).ToString("0") + "°" : "--";
        }

        private static string Mhz(float? v)
        {
            return v.HasValue ? Math.Round(v.Value).ToString("0") + "MHz" : "--";
        }

        private static string Watts(float? v)
        {
            return v.HasValue ? Math.Round(v.Value).ToString("0") + "W" : "--";
        }

        private static string Rpm(float? v)
        {
            return v.HasValue ? Math.Round(v.Value).ToString("0") + "RPM" : "--";
        }

        private static string RamUsed(float? v)
        {
            return v.HasValue ? v.Value.ToString("0.0", CultureInfo.InvariantCulture) : "--";
        }

        private static string RamTotal(float? v)
        {
            return v.HasValue ? v.Value.ToString("0.0", CultureInfo.InvariantCulture) + "GB" : "--";
        }
        private static string Vram(float? used, float? total)
        {
            if (!used.HasValue) return "--";
            return Math.Round(used.Value).ToString("0") + (total.HasValue ? " / " + Math.Round(total.Value).ToString("0") + "MB" : "MB");
        }

        private static byte[] RotateToBuffer(Bitmap bmp)
        {
            var rect = new Rectangle(0, 0, W, H);
            var data = bmp.LockBits(rect, ImageLockMode.ReadOnly, PixelFormat.Format32bppArgb);
            var src = new byte[FrameBytes];
            Marshal.Copy(data.Scan0, src, 0, src.Length);
            bmp.UnlockBits(data);
            var dst = frameBuffer;
            if (dst == null)
            {
                dst = new byte[FrameBytes];
                frameBuffer = dst;
            }
            for (int y = 0; y < H; y++)
            {
                for (int x = 0; x < W; x++)
                {
                    int si = (y * W + x) * 4;
                    int nx = y;
                    int ny = H - 1 - x;
                    int di = (ny * W + nx) * 4;
                    dst[di] = src[si];
                    dst[di + 1] = src[si + 1];
                    dst[di + 2] = src[si + 2];
                    dst[di + 3] = 255;
                }
            }
            return dst;
        }

        private static void KillOrphanNode()
        {
            try
            {
                using (var searcher = new ManagementObjectSearcher("SELECT ProcessId, CommandLine FROM Win32_Process WHERE Name='node.exe'"))
                {
                    foreach (ManagementObject mo in searcher.Get())
                    {
                        try
                        {
                            var cmd = mo["CommandLine"] as string;
                            if (cmd != null && cmd.IndexOf(Path.Combine(Root, "screenhost"), StringComparison.OrdinalIgnoreCase) >= 0)
                            {
                                var pid = Convert.ToInt32(mo["ProcessId"]);
                                try { Process.GetProcessById(pid).Kill(); Log("killed orphan node " + pid); }
                                catch { }
                            }
                        }
                        catch { }
                        finally { mo.Dispose(); }
                    }
                }
            }
            catch (Exception ex) { Log("orphan cleanup failed: " + ex.Message); }
        }

        // 启动 node 并重置静默基准，返回新进程 pid（0 表示启动失败）
        private static int StartNode()
        {
            lock (NodeLock)
            {
                try
                {
                    var psi = new ProcessStartInfo
                    {
                        FileName = Path.Combine(Root, "bin", "node.exe"),
                        Arguments = "\"" + Path.Combine(Root, "screenhost", "screenhost.js") + "\"",
                        WorkingDirectory = Root,
                        UseShellExecute = false,
                        RedirectStandardInput = true,
                        RedirectStandardOutput = true,
                        RedirectStandardError = true,
                        CreateNoWindow = true
                    };
                    node = new Process { StartInfo = psi };
                    long gen = Interlocked.Increment(ref nodeGen);
                    node.OutputDataReceived += (s, e) =>
                    {
                        if (e.Data == null) return;
                        // 无论这行是否镜像进日志，都必须更新最后输出时刻，看门狗据此判定静默
                        if (gen == Interlocked.Read(ref nodeGen)) Interlocked.Exchange(ref lastNodeOutputTicks, DateTime.Now.Ticks);
                        // attach 判据全部取自 node 的标准输出
                        TrackAttachProgress(e.Data, gen);
                        // 心跳行 node 自己已经写进 screenhost.log，不再重复镜像进 mythlite.log
                        if (IsHeartbeatLine(e.Data)) return;
                        Log("node: " + e.Data);
                    };
                    node.ErrorDataReceived += (s, e) =>
                    {
                        if (e.Data == null) return;
                        if (gen == Interlocked.Read(ref nodeGen)) Interlocked.Exchange(ref lastNodeOutputTicks, DateTime.Now.Ticks);
                        Log("node! " + e.Data);
                    };
                    node.Start();
                    node.BeginOutputReadLine();
                    node.BeginErrorReadLine();
                    lastNodeStart = DateTime.Now;
                    // 重启后重置静默计时基准与写失败标记
                    Interlocked.Exchange(ref lastNodeOutputTicks, DateTime.Now.Ticks);
                    nodeWriteFailed = false;
                    // 新一代 node 的 attach 进度从头算：阶段清零、就绪标记清掉、重新给判据时限
                    Interlocked.Exchange(ref attachStage, 0);
                    Interlocked.Exchange(ref attachReady, 0);
                    Interlocked.Exchange(ref attachDeadlineStamp, Stopwatch.GetTimestamp() + AttachReadySeconds * Stopwatch.Frequency);
                    Log("node started pid=" + node.Id);
                    return node.Id;
                }
                catch (Exception ex)
                {
                    node = null;
                    Log("node start failed: " + ex.Message);
                    return 0;
                }
            }
        }

        private static void Watchdog()
        {
            while (true)
            {
                Thread.Sleep(2000);
                try
                {
                    Process p;
                    bool writeFailed;
                    lock (NodeLock)
                    {
                        p = node;
                        writeFailed = nodeWriteFailed;
                    }
                    if (p == null)
                    {
                        if ((DateTime.Now - lastNodeStart).TotalSeconds > 3) StartNode();
                        continue;
                    }
                    if (p.HasExited)
                    {
                        if ((DateTime.Now - lastNodeStart).TotalSeconds > 3)
                        {
                            Log("node exited, restarting");
                            StartNode();
                        }
                        continue;
                    }
                    // 写帧失败：管道已断，交给看门狗结束并重启
                    if (writeFailed)
                    {
                        RestartNode(p, "写入失败", 0);
                        continue;
                    }
                    // 写线程卡在管道写入里：node 还活着但不再消费 stdin
                    int slot;
                    long writeStarted;
                    lock (FrameLock)
                    {
                        slot = writingSlot;
                        writeStarted = writeStartedTicks;
                    }
                    if (slot >= 0)
                    {
                        double stalled = (DateTime.Now - new DateTime(writeStarted)).TotalSeconds;
                        if (stalled > NodeWriteStallSeconds)
                        {
                            RestartNode(p, "写入阻塞", stalled);
                            continue;
                        }
                    }
                    // node 静默：进程还活着但不再输出任何东西
                    double silent = (DateTime.Now - new DateTime(Interlocked.Read(ref lastNodeOutputTicks))).TotalSeconds;
                    if (silent > NodeSilentSeconds)
                    {
                        // 日志里的秒数取实际阈值，与 NodeSilentSeconds 一致；括号内是本次实测静默时长
                        RestartNode(p, "静默 " + NodeSilentSeconds + " 秒（实际 " + silent.ToString("F0") + " 秒）", 0);
                    }
                    // attach 序列超时：node 进程活着但初始化序列没走完，
                    // 设备没接上或初始化卡住，整段重来
                    if (Interlocked.Read(ref attachReady) == 0 && Stopwatch.GetTimestamp() >= Interlocked.Read(ref attachDeadlineStamp))
                    {
                        long tries = Interlocked.Read(ref attachRetryCount);
                        if (tries < AttachMaxRetries)
                        {
                            tries = Interlocked.Increment(ref attachRetryCount);
                            Log("node attach 超时：阶段 " + AttachStageName((int)Interlocked.Read(ref attachStage)) +
                                "，重试 " + tries + "/" + AttachMaxRetries);
                            RestartNode(p, "attach 超时", 0);
                        }
                        else
                        {
                            Log("node attach 重试已达上限 " + AttachMaxRetries + " 次，不再重试；该 node 没接上设备，它重启前屏幕不会有新画面");
                            // 把时限推远，避免看门狗每轮都重复记同一条日志
                            Interlocked.Exchange(ref attachDeadlineStamp, long.MaxValue);
                        }
                    }
                }
                catch { }
            }
        }

        // 结束卡死的 node 并重新拉起：node 静默 60 秒（实际 62 秒）→ 结束 pid X → 重启 pid Y
        private static void RestartNode(Process p, string reason, double detailSeconds)
        {
            int oldPid = 0;
            try { oldPid = p.Id; } catch { }
            try { if (!p.HasExited) p.Kill(); } catch { }
            try { p.WaitForExit(5000); } catch { }
            int newPid = StartNode();
            string detail = detailSeconds > 0 ? " " + detailSeconds.ToString("F0") + " 秒" : "";
            Log("node " + reason + detail + " → 结束 pid " + oldPid + " → 重启 pid " + newPid + (newPid == 0 ? "（启动失败）" : ""));
        }

        // 主循环只投递最新一帧：槽位里始终是最新帧，后来的覆盖前面的，不排队堆积
        private static void PublishFrame(byte[] frame)
        {
            lock (FrameLock)
            {
                int slot = writingSlot == 0 ? 1 : 0;
                Buffer.BlockCopy(frame, 0, FrameSlots[slot], 0, FrameBytes);
                pendingSlot = slot;
                Monitor.Pulse(FrameLock);
            }
        }

        // 后台写线程：整帧写入 node 的 stdin，主循环永远不等待管道
        private static void FrameWriterLoop()
        {
            while (true)
            {
                int slot;
                lock (FrameLock)
                {
                    while (pendingSlot < 0) Monitor.Wait(FrameLock, 500);
                    slot = pendingSlot;
                    pendingSlot = -1;
                    writingSlot = slot;
                    writeStartedTicks = DateTime.Now.Ticks;
                }
                WriteFrame(FrameSlots[slot]);
                lock (FrameLock) { writingSlot = -1; }
            }
        }

        // 写帧到 node 的 stdin：阻塞写不在 NodeLock 内进行，看门狗随时能结束 node
        private static void WriteFrame(byte[] frame)
        {
            Process p;
            long gen;
            lock (NodeLock)
            {
                if (node == null || node.HasExited)
                {
                    Log("node 已退出，丢弃本帧");
                    return;
                }
                p = node;
                gen = Interlocked.Read(ref nodeGen);
            }
            try
            {
                var s = p.StandardInput.BaseStream;
                s.Write(frame, 0, frame.Length);
                s.Flush();
            }
            catch (Exception ex)
            {
                Log("send frame failed: " + ex.Message);
                lock (NodeLock)
                {
                    // 进程已被换掉时不算失败，避免误伤刚拉起的 node
                    if (gen == Interlocked.Read(ref nodeGen)) nodeWriteFailed = true;
                }
            }
        }

        // 取 node 输出行的消息体：node 的 log() 先写 ISO 时间戳再写消息体，
        // 时间戳里没有空格，所以第一个空格之后就是消息体
        private static string NodeMessageBody(string line)
        {
            if (line.StartsWith("alive ", StringComparison.Ordinal)) return line;
            int sp = line.IndexOf(' ');
            return sp > 0 ? line.Substring(sp + 1) : line;
        }

        // 判断 node 的一行输出是不是心跳行：心跳消息体固定以 alive 开头
        private static bool IsHeartbeatLine(string line)
        {
            return NodeMessageBody(line).StartsWith("alive ", StringComparison.Ordinal);
        }

        // 心跳行里某个键值是否存在：消息体是空格分隔的 key=value 串，按整词比对，
        // 避免 attached=true 被别的键名误伤
        private static bool HasToken(string body, string token)
        {
            foreach (var part in body.Split(' '))
            {
                if (part == token) return true;
            }
            return false;
        }

        // 从 node 的标准输出推进 attach 阶段：DisplayStart → EVENT/ATTACH → 读 SN →
        // AddVideoParam → SetVideoParam resolve 0 → 首帧 → alive 确认 attached=true initOk=true
        private static void TrackAttachProgress(string line, long gen)
        {
            // 上一代 node 的残留输出不作数
            if (gen != Interlocked.Read(ref nodeGen)) return;
            string body = NodeMessageBody(line);
            if (body.StartsWith("alive ", StringComparison.Ordinal))
            {
                if (HasToken(body, "attached=true") && HasToken(body, "initOk=true"))
                {
                    Interlocked.Exchange(ref attachStage, AttachStageReady);
                    // 就绪后清零失败计数，后面的偶发失败有独立的重试额度
                    if (Interlocked.Exchange(ref attachReady, 1) == 0)
                    {
                        Interlocked.Exchange(ref attachRetryCount, 0);
                        Log("node attach ready: " + body);
                    }
                }
                return;
            }
            int stage = 0;
            if (body.StartsWith("DisplayStart", StringComparison.Ordinal)) stage = AttachStageDisplayStart;
            else if (body.StartsWith("EVENT ", StringComparison.Ordinal) || body.StartsWith("ATTACH ", StringComparison.Ordinal)) stage = AttachStageEvent;
            else if (body.StartsWith("SN ", StringComparison.Ordinal)) stage = AttachStageSn;
            else if (body.StartsWith("AddVideoParam", StringComparison.Ordinal)) stage = AttachStageVideoParam;
            else if (body.StartsWith("SetVideoParam resolved 0", StringComparison.Ordinal) ||
                     body.StartsWith("SetVideoParam sync 0", StringComparison.Ordinal)) stage = AttachStageSetParam;
            else if (body.StartsWith("first picture sent", StringComparison.Ordinal)) stage = AttachStageFirstFrame;
            if (stage > Interlocked.Read(ref attachStage)) Interlocked.Exchange(ref attachStage, stage);
        }

        // attach 阶段名，写日志用
        private static string AttachStageName(int stage)
        {
            switch (stage)
            {
                case AttachStageDisplayStart: return "DisplayStart";
                case AttachStageEvent: return "EVENT/ATTACH";
                case AttachStageSn: return "SN";
                case AttachStageVideoParam: return "AddVideoParam";
                case AttachStageSetParam: return "SetVideoParam=0";
                case AttachStageFirstFrame: return "first frame";
                case AttachStageReady: return "alive ready";
                default: return "none";
            }
        }

        private static void Log(string msg)
        {
            try
            {
                lock (LogLock)
                {
                    RotateLog();
                    File.AppendAllText(LogPath, DateTime.Now.ToString("HH:mm:ss.fff") + " " + msg + Environment.NewLine);
                }
            }
            catch { }
        }

        // 日志轮转：超过上限就把当前文件移为同目录同名 .1（覆盖旧的 .1），之后继续写新文件
        // 轮转失败不中断写入，记一行提示后继续写原文件
        private static void RotateLog()
        {
            try
            {
                var fi = new FileInfo(LogPath);
                if (!fi.Exists || fi.Length <= LogRotateBytes) return;
                var bak = LogPath + ".1";
                if (File.Exists(bak)) File.Delete(bak);
                File.Move(LogPath, bak);
                logRotateWarned = false;
            }
            catch (Exception ex)
            {
                if (logRotateWarned) return;
                logRotateWarned = true;
                try { File.AppendAllText(LogPath, DateTime.Now.ToString("HH:mm:ss.fff") + " log rotate failed: " + ex.Message + Environment.NewLine); }
                catch { }
            }
        }
    }

    internal sealed class GpuMemory
    {
        public float? UsedMb { get; private set; }
        public float? TotalMb { get; private set; }
        private DateTime lastRead = DateTime.MinValue;

        public void TryRead(out float? used, out float? total)
        {
            if ((DateTime.Now - lastRead).TotalSeconds < 3)
            {
                used = UsedMb; total = TotalMb; return;
            }
            lastRead = DateTime.Now;
            try
            {
                if (TotalMb == null) TotalMb = ReadTotalFromRegistry();
                var cat = new PerformanceCounterCategory("GPU Adapter Memory");
                var instances = cat.GetInstanceNames();
                double sum = 0;
                foreach (var inst in instances)
                {
                    try
                    {
                        using (var c = new PerformanceCounter("GPU Adapter Memory", "Dedicated Usage", inst, true))
                        {
                            var v = c.NextValue();
                            if (v > 0) sum += v;
                        }
                    }
                    catch { }
                }
                if (sum > 0) UsedMb = (float)(sum / (1024.0 * 1024.0));
            }
            catch { }
            used = UsedMb; total = TotalMb;
        }

        private static float? ReadTotalFromRegistry()
        {
            try
            {
                using (var baseKey = Microsoft.Win32.Registry.LocalMachine.OpenSubKey(@"SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}"))
                {
                    if (baseKey == null) return null;
                    foreach (var name in baseKey.GetSubKeyNames())
                    {
                        using (var sub = baseKey.OpenSubKey(name))
                        {
                            if (sub == null) continue;
                            var v = sub.GetValue("HardwareInformation.qwMemorySize");
                            if (v != null)
                            {
                                var bytes = Convert.ToUInt64(v);
                                return (float)(bytes / (1024.0 * 1024.0));
                            }
                        }
                    }
                }
            }
            catch { }
            return null;
        }
    }
}
