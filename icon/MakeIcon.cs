using System;
using System.Collections.Generic;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.Drawing.Imaging;
using System.IO;
using System.Runtime.InteropServices;

// 生成 MythLite 应用图标：紫底 + 白色小屏幕轮廓，与程序界面的紫色主题一致。
// 用法：MakeIcon.exe <输出 ico 路径>
// 只依赖 System.Drawing，不引入第三方库。
internal static class MakeIcon
{
    // 主题色：取自 MythLite 界面的紫色主色 #8072D4
    private static readonly Color Top = Color.FromArgb(0xFF, 0x8E, 0x7E, 0xE2);
    private static readonly Color Bottom = Color.FromArgb(0xFF, 0x6A, 0x5C, 0xC4);
    private static readonly Color Ink = Color.FromArgb(0xFF, 0xFF, 0xFF, 0xFF);

    private const int SuperSample = 4;

    private static readonly int[] Sizes = new int[] { 16, 32, 48, 256 };

    private static void Main(string[] args)
    {
        string outPath = args.Length > 0 ? args[0] : "MythLite.ico";
        byte[][] images = new byte[Sizes.Length][];
        for (int i = 0; i < Sizes.Length; i++)
        {
            using (Bitmap bmp = Render(Sizes[i]))
            {
                images[i] = Sizes[i] >= 256 ? EncodePng(bmp) : EncodeDib(bmp);
            }
        }

        string dir = Path.GetDirectoryName(Path.GetFullPath(outPath));
        if (!string.IsNullOrEmpty(dir) && !Directory.Exists(dir)) Directory.CreateDirectory(dir);

        using (FileStream fs = new FileStream(outPath, FileMode.Create, FileAccess.Write))
        using (BinaryWriter w = new BinaryWriter(fs))
        {
            w.Write((ushort)0);
            w.Write((ushort)1);
            w.Write((ushort)Sizes.Length);
            int offset = 6 + 16 * Sizes.Length;
            for (int i = 0; i < Sizes.Length; i++)
            {
                byte dim = Sizes[i] >= 256 ? (byte)0 : (byte)Sizes[i];
                w.Write(dim);
                w.Write(dim);
                w.Write((byte)0);
                w.Write((byte)0);
                w.Write((ushort)1);
                w.Write((ushort)32);
                w.Write((uint)images[i].Length);
                w.Write((uint)offset);
                offset += images[i].Length;
            }
            for (int i = 0; i < Sizes.Length; i++) w.Write(images[i]);
        }

        Console.WriteLine("icon written: " + Path.GetFullPath(outPath));
        for (int i = 0; i < Sizes.Length; i++)
        {
            Console.WriteLine("  size " + Sizes[i] + " -> " + images[i].Length + " bytes");
        }
    }

    // 先按 4 倍尺寸绘制再缩小，得到平滑边缘
    private static Bitmap Render(int size)
    {
        int big = size * SuperSample;
        using (Bitmap canvas = new Bitmap(big, big, PixelFormat.Format32bppArgb))
        {
            using (Graphics g = Graphics.FromImage(canvas))
            {
                g.SmoothingMode = SmoothingMode.AntiAlias;
                g.PixelOffsetMode = PixelOffsetMode.HighQuality;
                g.Clear(Color.Transparent);

                // 紫色圆角底板
                using (GraphicsPath bg = RoundedRect(new RectangleF(0, 0, big, big), big * 0.22f))
                using (LinearGradientBrush fill = new LinearGradientBrush(
                    new RectangleF(0, 0, big, big), Top, Bottom, LinearGradientMode.Vertical))
                {
                    g.FillPath(fill, bg);
                }

                // 白色屏幕轮廓
                float sx = big * 0.185f;
                float sy = big * 0.175f;
                float sw = big * 0.63f;
                float sh = big * 0.375f;
                using (GraphicsPath screen = RoundedRect(new RectangleF(sx, sy, sw, sh), big * 0.075f))
                using (Pen pen = new Pen(Ink, Math.Max(2f, big * 0.055f)))
                {
                    pen.LineJoin = LineJoin.Round;
                    g.DrawPath(pen, screen);
                }

                // 屏幕支柱与底座
                float stemW = big * 0.075f;
                float stemTop = sy + sh + big * 0.03f;
                float stemBottom = big * 0.70f;
                using (SolidBrush ink = new SolidBrush(Ink))
                {
                    g.FillRectangle(ink, (big - stemW) / 2f, stemTop, stemW, stemBottom - stemTop);
                    float baseW = big * 0.34f;
                    float baseH = big * 0.07f;
                    using (GraphicsPath basePath = RoundedRect(
                        new RectangleF((big - baseW) / 2f, stemBottom, baseW, baseH), baseH * 0.45f))
                    {
                        g.FillPath(ink, basePath);
                    }
                }
            }

            Bitmap result = new Bitmap(size, size, PixelFormat.Format32bppArgb);
            using (Graphics g = Graphics.FromImage(result))
            {
                g.CompositingMode = CompositingMode.SourceCopy;
                g.InterpolationMode = InterpolationMode.HighQualityBicubic;
                g.PixelOffsetMode = PixelOffsetMode.HighQuality;
                g.SmoothingMode = SmoothingMode.AntiAlias;
                g.DrawImage(canvas, new Rectangle(0, 0, size, size));
            }
            return result;
        }
    }

    private static GraphicsPath RoundedRect(RectangleF rect, float radius)
    {
        float d = radius * 2f;
        if (d > rect.Width) d = rect.Width;
        if (d > rect.Height) d = rect.Height;
        GraphicsPath path = new GraphicsPath();
        path.AddArc(rect.X, rect.Y, d, d, 180, 90);
        path.AddArc(rect.Right - d, rect.Y, d, d, 270, 90);
        path.AddArc(rect.Right - d, rect.Bottom - d, d, d, 0, 90);
        path.AddArc(rect.X, rect.Bottom - d, d, d, 90, 90);
        path.CloseFigure();
        return path;
    }

    // 256 尺寸用 PNG 压缩存放，小尺寸用传统 DIB，兼容所有 Windows 版本
    private static byte[] EncodePng(Bitmap bmp)
    {
        using (MemoryStream ms = new MemoryStream())
        {
            bmp.Save(ms, ImageFormat.Png);
            return ms.ToArray();
        }
    }

    // DIB 形式：BITMAPINFOHEADER + 自下而上的 BGRA 像素 + 1 位 AND 掩码
    private static byte[] EncodeDib(Bitmap bmp)
    {
        int w = bmp.Width;
        int h = bmp.Height;
        int xorSize = w * h * 4;
        int andStride = ((w + 31) / 32) * 4;
        int andSize = andStride * h;
        byte[] data = new byte[40 + xorSize + andSize];

        WriteInt32(data, 0, 40);
        WriteInt32(data, 4, w);
        WriteInt32(data, 8, h * 2);
        WriteInt16(data, 12, 1);
        WriteInt16(data, 14, 32);
        WriteInt32(data, 16, 0);
        WriteInt32(data, 20, xorSize + andSize);

        BitmapData bd = bmp.LockBits(new Rectangle(0, 0, w, h), ImageLockMode.ReadOnly, PixelFormat.Format32bppArgb);
        try
        {
            int dst = 40;
            for (int y = h - 1; y >= 0; y--)
            {
                IntPtr src = IntPtr.Add(bd.Scan0, y * bd.Stride);
                Marshal.Copy(src, data, dst, w * 4);
                dst += w * 4;
            }
        }
        finally
        {
            bmp.UnlockBits(bd);
        }
        // AND 掩码保持全 0：32 位带 alpha 的图标由 alpha 通道决定透明
        return data;
    }

    private static void WriteInt16(byte[] data, int offset, int value)
    {
        data[offset] = (byte)(value & 0xFF);
        data[offset + 1] = (byte)((value >> 8) & 0xFF);
    }

    private static void WriteInt32(byte[] data, int offset, int value)
    {
        data[offset] = (byte)(value & 0xFF);
        data[offset + 1] = (byte)((value >> 8) & 0xFF);
        data[offset + 2] = (byte)((value >> 16) & 0xFF);
        data[offset + 3] = (byte)((value >> 24) & 0xFF);
    }
}
