using System;
using System.Drawing;
using System.Drawing.Imaging;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;

internal sealed class UsbDisplay
{
    private const int W = 480;
    private const int H = 480;
    private const int FrameSize = 460816;
    private const int PayloadSize = W * H * 2;
    private const int Endpoint = 0x04;
    private const int Interface = 3;

    private static readonly byte[] Header = new byte[] { 0xFF, 0x00, 0x00, 0x00, 0x00, 0x1E, 0x01, 0xE0 };
    private static readonly byte[] Trailer = new byte[] { 0xFF, 0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00 };

    private readonly string root;
    private readonly string logPath;
    // 日志轮转上限：超过该大小就把当前日志移为同名 .1
    private const long LogRotateBytes = 8L * 1024 * 1024;
    // 日志写入与轮转共用一把锁，避免并发写时丢行、轮转时破坏备份
    private static readonly object logLock = new object();
    // 轮转失败提示只记一次，避免持续失败时反复刷屏
    private static bool logRotateWarned;
    private readonly object sync = new object();
    private readonly byte[] frame = new byte[FrameSize];
    private IntPtr handle = IntPtr.Zero;
    private Thread sender;
    private volatile bool running;
    private volatile bool reconnect;
    private DateTime lastReopen = DateTime.MinValue;

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct DeviceDescriptor
    {
        public byte bLength;
        public byte bDescriptorType;
        public ushort bcdUSB;
        public byte bDeviceClass;
        public byte bDeviceSubClass;
        public byte bDeviceProtocol;
        public byte bMaxPacketSize0;
        public ushort idVendor;
        public ushort idProduct;
        public ushort bcdDevice;
        public byte iManufacturer;
        public byte iProduct;
        public byte iSerialNumber;
        public byte bNumConfigurations;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct UsbDevice
    {
        public IntPtr next;
        public IntPtr prev;
        [MarshalAs(UnmanagedType.ByValArray, SizeConst = 512)]
        public byte[] filename;
        public IntPtr bus;
        public DeviceDescriptor descriptor;
        public IntPtr config;
        public IntPtr dev;
        public byte devnum;
        public byte num_children;
        public IntPtr children;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 1)]
    private struct UsbBus
    {
        public IntPtr next;
        public IntPtr prev;
        [MarshalAs(UnmanagedType.ByValArray, SizeConst = 512)]
        public byte[] dirname;
        public IntPtr devices;
        public uint location;
        public IntPtr root_dev;
    }

    [DllImport("libusb0.dll")]
    private static extern void usb_init();

    [DllImport("libusb0.dll")]
    private static extern int usb_find_busses();

    [DllImport("libusb0.dll")]
    private static extern int usb_find_devices();

    [DllImport("libusb0.dll")]
    private static extern IntPtr usb_get_busses();

    [DllImport("libusb0.dll")]
    private static extern IntPtr usb_open(IntPtr dev);

    [DllImport("libusb0.dll")]
    private static extern int usb_close(IntPtr dev);

    [DllImport("libusb0.dll")]
    private static extern int usb_set_configuration(IntPtr dev, int configuration);

    [DllImport("libusb0.dll")]
    private static extern int usb_claim_interface(IntPtr dev, int interfaceNumber);

    [DllImport("libusb0.dll")]
    private static extern int usb_release_interface(IntPtr dev, int interfaceNumber);

    [DllImport("libusb0.dll")]
    private static extern int usb_bulk_write(IntPtr dev, int ep, byte[] data, int size, int timeout);

    [DllImport("libusb0.dll")]
    private static extern int usb_control_msg(IntPtr dev, int requesttype, int request, int value, int index, [In, Out] byte[] data, int size, int timeout);

    [DllImport("libusb0.dll")]
    private static extern IntPtr usb_strerror();

    public UsbDisplay(string root)
    {
        this.root = root;
        this.logPath = Path.Combine(root, "logs", "usb.log");
        Array.Copy(Header, 0, frame, 0, Header.Length);
        Array.Copy(Trailer, 0, frame, FrameSize - Trailer.Length, Trailer.Length);
    }

    public bool IsOpen
    {
        get { return handle != IntPtr.Zero; }
    }

    public bool Open()
    {
        lock (sync)
        {
            CloseInternal();
            try
            {
                usb_init();
                int nb = usb_find_busses();
                int nd = usb_find_devices();
                Log("busses changed=" + nb + " devices changed=" + nd);
                IntPtr busPtr = usb_get_busses();
                int busCount = 0;
                int devCount = 0;
                while (busPtr != IntPtr.Zero)
                {
                    busCount++;
                    UsbBus bus = (UsbBus)Marshal.PtrToStructure(busPtr, typeof(UsbBus));
                    IntPtr devPtr = bus.devices;
                    while (devPtr != IntPtr.Zero)
                    {
                        devCount++;
                        UsbDevice dev = (UsbDevice)Marshal.PtrToStructure(devPtr, typeof(UsbDevice));
                        if (devCount <= 5)
                            Log("dev vid=" + dev.descriptor.idVendor.ToString("X4") + " pid=" + dev.descriptor.idProduct.ToString("X4"));
                        if (dev.descriptor.idVendor == 0x345F && dev.descriptor.idProduct == 0x9132)
                        {
                            handle = usb_open(devPtr);
                            if (handle == IntPtr.Zero)
                            {
                                Log("usb_open failed: " + ErrorText());
                                return false;
                            }
                            usb_set_configuration(handle, 1);
                            int rc = usb_claim_interface(handle, Interface);
                            if (rc != 0)
                            {
                                Log("claim_interface failed rc=" + rc + " " + ErrorText());
                                CloseInternal();
                                return false;
                            }
                            Log("device opened");
                            ReplayControls();
                            return true;
                        }
                        devPtr = dev.next;
                    }
                    busPtr = bus.next;
                }
                Log("busses=" + busCount + " devices=" + devCount);
                Log("device not found");
            }
            catch (Exception ex)
            {
                Log("open error: " + ex.Message);
            }
            return false;
        }
    }

    public void Close()
    {
        running = false;
        lock (sync)
        {
            CloseInternal();
        }
    }

    private void CloseInternal()
    {
        if (handle != IntPtr.Zero)
        {
            try { usb_release_interface(handle, Interface); } catch { }
            try { usb_close(handle); } catch { }
            handle = IntPtr.Zero;
        }
    }

    private void ReplayControls()
    {
        string path = Path.Combine(root, "init_seq.txt");
        if (!File.Exists(path))
        {
            Log("init_seq.txt missing");
            return;
        }
        int count = 0;
        foreach (string raw in File.ReadAllLines(path))
        {
            string line = raw.Trim();
            if (line.Length == 0 || line[0] == '#') continue;
            string[] parts = line.Split(' ');
            if (parts.Length < 4) continue;
            try
            {
                int rt = Convert.ToInt32(parts[0], 16);
                int req = Convert.ToInt32(parts[1], 16);
                int val = Convert.ToInt32(parts[2], 16);
                byte[] data = HexToBytes(parts[3]);
                int rc = usb_control_msg(handle, rt, req, val, 0, data, data.Length, 1000);
                if (rc < 0) Log("ctrl " + count + " rc=" + rc + " " + ErrorText());
                count++;
                Thread.Sleep(2);
            }
            catch (Exception ex)
            {
                Log("ctrl parse error: " + ex.Message);
            }
        }
        Log("controls replayed: " + count);
    }

    public void StartSender()
    {
        running = true;
        sender = new Thread(SenderLoop);
        sender.IsBackground = true;
        sender.Name = "usb-sender";
        sender.Start();
    }

    private void SenderLoop()
    {
        int errors = 0;
        int sent = 0;
        while (running)
        {
            if (reconnect || handle == IntPtr.Zero)
            {
                if ((DateTime.Now - lastReopen).TotalSeconds >= 3)
                {
                    lastReopen = DateTime.Now;
                    Log("reconnecting");
                    Open();
                    reconnect = handle == IntPtr.Zero;
                }
                Thread.Sleep(1000);
                continue;
            }
            try
            {
                int rc = usb_bulk_write(handle, Endpoint, frame, FrameSize, 3000);
                if (rc != FrameSize)
                {
                    errors++;
                    Log("bulk rc=" + rc + " " + ErrorText());
                    reconnect = true;
                }
                else
                {
                    errors = 0;
                    if (sent < 3)
                    {
                        sent++;
                        Log("bulk ok " + rc);
                    }
                }
            }
            catch (Exception ex)
            {
                Log("bulk exception: " + ex.Message);
                reconnect = true;
            }
            Thread.Sleep(2);
        }
    }

    public void UpdateFrame(Bitmap bmp)
    {
        BitmapData bd = null;
        try
        {
            bd = bmp.LockBits(new Rectangle(0, 0, W, H), ImageLockMode.ReadOnly, PixelFormat.Format32bppArgb);
            byte[] src = new byte[W * H * 4];
            Marshal.Copy(bd.Scan0, src, 0, src.Length);
            for (int y = 0; y < H; y++)
            {
                int srcRow = y * W * 4;
                for (int x = 0; x < W; x++)
                {
                    int si = srcRow + x * 4;
                    byte b = src[si];
                    byte g = src[si + 1];
                    byte r = src[si + 2];
                    int di = 8 + (((H - 1 - x) * W + y) * 2);
                    ushort v = (ushort)(((r >> 3) << 11) | ((g >> 2) << 5) | (b >> 3));
                    frame[di] = (byte)(v & 0xFF);
                    frame[di + 1] = (byte)(v >> 8);
                }
            }
        }
        catch (Exception ex)
        {
            Log("frame build error: " + ex.Message);
        }
        finally
        {
            if (bd != null) bmp.UnlockBits(bd);
        }
    }

    private static byte[] HexToBytes(string hex)
    {
        int n = hex.Length / 2;
        byte[] data = new byte[n];
        for (int i = 0; i < n; i++)
            data[i] = Convert.ToByte(hex.Substring(i * 2, 2), 16);
        return data;
    }

    private static string ErrorText()
    {
        try
        {
            IntPtr p = usb_strerror();
            return p == IntPtr.Zero ? "" : Marshal.PtrToStringAnsi(p);
        }
        catch { return ""; }
    }

    private void Log(string msg)
    {
        try
        {
            lock (logLock)
            {
                RotateLog();
                Directory.CreateDirectory(Path.GetDirectoryName(logPath));
                File.AppendAllText(logPath, DateTime.Now.ToString("HH:mm:ss.fff") + " " + msg + Environment.NewLine);
            }
        }
        catch { }
    }

    // 日志轮转：超过上限就把当前文件移为同名 .1（覆盖旧的 .1），避免实验通道日志无限增长
    private void RotateLog()
    {
        try
        {
            var fi = new FileInfo(logPath);
            if (!fi.Exists || fi.Length <= LogRotateBytes) return;
            // 移走与删除的顺序：先把当前文件移到临时名，移动成功后才删除旧的 .1。
            // 这样并发写入导致移动失败时，旧备份不会被提前删掉，日志也不会凭空消失。
            var tmp = logPath + ".tmp";
            var bak = logPath + ".1";
            if (File.Exists(tmp)) File.Delete(tmp);
            File.Move(logPath, tmp);
            if (File.Exists(bak)) File.Delete(bak);
            File.Move(tmp, bak);
            logRotateWarned = false;
        }
        catch (Exception ex)
        {
            if (logRotateWarned) return;
            logRotateWarned = true;
            try { File.AppendAllText(logPath, DateTime.Now.ToString("HH:mm:ss.fff") + " log rotate failed: " + ex.Message + Environment.NewLine); }
            catch { }
        }
    }
}


