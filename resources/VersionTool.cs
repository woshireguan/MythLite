using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Resources;
using System.Runtime.InteropServices;
using System.Text;

// 版本资源工具：以 AppVersion.resx 为唯一数据源，产出三样东西
//   1) <base>.resources   托管资源，供 csc /resource: 嵌入
//   2) <base>.Assembly.cs 程序集特性，供 csc 编译进元数据
//   3) <base>.vinfo       原生 Win32 版本资源（VS_VERSIONINFO），由 apply 模式写回 exe
// 用法：
//   VersionTool gen <resx 路径> <输出目录> <基础名>
//   VersionTool apply <exe 路径> <vinfo 文件>
internal static class VersionTool
{
    private const int RT_VERSION = 16;
    // 与 csc 产出的版本资源保持一致：语言中立 + Unicode 代码页
    private const string TableKey = "000004b0";
    private const ushort Translation = 0x0000;
    private const ushort CodePage = 0x04B0;

    [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    private static extern IntPtr BeginUpdateResourceW(string file, bool deleteExisting);

    [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    private static extern bool UpdateResourceW(IntPtr update, IntPtr type, IntPtr name, ushort lang, byte[] data, uint size, ushort reserved);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool EndUpdateResourceW(IntPtr update, bool discard);

    [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    private static extern IntPtr LoadLibraryW(string file);

    [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    private static extern bool EnumResourceLanguagesW(IntPtr module, IntPtr type, IntPtr name, EnumResLangProc proc, IntPtr param);

    [UnmanagedFunctionPointer(CallingConvention.Winapi)]
    private delegate bool EnumResLangProc(IntPtr module, IntPtr type, IntPtr name, IntPtr lang, IntPtr param);

    private static void Main(string[] args)
    {
        if (args.Length < 1)
        {
            Console.Error.WriteLine("用法：VersionTool gen <resx> <输出目录> <基础名> | VersionTool apply <exe> <vinfo>");
            Environment.Exit(2);
        }

        if (args[0] == "gen")
        {
            if (args.Length < 4) throw new ArgumentException("gen 模式需要 resx、输出目录、基础名三个参数");
            Generate(args[1], args[2], args[3]);
            return;
        }
        if (args[0] == "apply")
        {
            if (args.Length < 3) throw new ArgumentException("apply 模式需要 exe 与 vinfo 两个参数");
            Apply(args[1], args[2]);
            return;
        }
        throw new ArgumentException("未知模式：" + args[0]);
    }

    private static void Generate(string resxPath, string outDir, string baseName)
    {
        Dictionary<string, string> values = ReadResx(resxPath);
        string[] required = new string[]
        {
            "CompanyName", "ProductName", "FileDescription", "FileVersion",
            "ProductVersion", "LegalCopyright", "OriginalFilename", "InternalName", "Comments"
        };
        foreach (string key in required)
        {
            if (!values.ContainsKey(key) || values[key].Length == 0)
                throw new InvalidDataException(resxPath + " 缺少必需字段：" + key);
        }

        if (!Directory.Exists(outDir)) Directory.CreateDirectory(outDir);

        // 1) 托管资源
        string resPath = Path.Combine(outDir, baseName + ".resources");
        using (ResourceWriter rw = new ResourceWriter(resPath))
        {
            foreach (KeyValuePair<string, string> kv in values) rw.AddResource(kv.Key, kv.Value);
        }

        // 2) 程序集特性源码
        string csPath = Path.Combine(outDir, baseName + ".Assembly.cs");
        File.WriteAllText(csPath, BuildAssemblySource(values), new UTF8Encoding(true));

        // 3) 原生版本资源
        string vinfoPath = Path.Combine(outDir, baseName + ".vinfo");
        File.WriteAllBytes(vinfoPath, BuildVersionResource(values));

        Console.WriteLine("resx      : " + Path.GetFullPath(resxPath));
        Console.WriteLine("resources : " + Path.GetFullPath(resPath));
        Console.WriteLine("attributes: " + Path.GetFullPath(csPath));
        Console.WriteLine("vinfo     : " + Path.GetFullPath(vinfoPath) + " (" + new FileInfo(vinfoPath).Length + " bytes)");
    }

    private static void Apply(string exePath, string vinfoPath)
    {
        byte[] blob = File.ReadAllBytes(vinfoPath);
        IntPtr handle = BeginUpdateResourceW(exePath, false);
        if (handle == IntPtr.Zero)
            throw new InvalidOperationException("BeginUpdateResource 失败：" + Marshal.GetLastWin32Error());
        try
        {
            // 先删掉编译器自带的版本资源，保证同名同 ID 只有一份
            foreach (ushort lang in ListVersionLanguages(exePath))
            {
                if (!UpdateResourceW(handle, new IntPtr(RT_VERSION), new IntPtr(1), lang, null, 0, 0))
                    throw new InvalidOperationException("删除旧版本资源失败：" + Marshal.GetLastWin32Error());
            }
            if (!UpdateResourceW(handle, new IntPtr(RT_VERSION), new IntPtr(1), 0, blob, (uint)blob.Length, 0))
                throw new InvalidOperationException("写入版本资源失败：" + Marshal.GetLastWin32Error());
        }
        finally
        {
            EndUpdateResourceW(handle, false);
        }
        Console.WriteLine("version resource applied: " + Path.GetFullPath(exePath) + " (" + blob.Length + " bytes)");
    }

    private static List<ushort> ListVersionLanguages(string exePath)
    {
        List<ushort> langs = new List<ushort>();
        IntPtr module = LoadLibraryW(exePath);
        if (module == IntPtr.Zero) return langs;
        try
        {
            EnumResLangProc proc = delegate(IntPtr h, IntPtr t, IntPtr n, IntPtr lang, IntPtr p)
            {
                langs.Add((ushort)lang.ToInt64());
                return true;
            };
            EnumResourceLanguagesW(module, new IntPtr(RT_VERSION), new IntPtr(1), proc, IntPtr.Zero);
        }
        finally
        {
            // 释放数据文件映射
            FreeLibrary(module);
        }
        return langs;
    }

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool FreeLibrary(IntPtr module);

    private static Dictionary<string, string> ReadResx(string path)
    {
        Dictionary<string, string> map = new Dictionary<string, string>(StringComparer.Ordinal);
        using (ResXResourceReader reader = new ResXResourceReader(path))
        {
            IDictionaryEnumerator it = reader.GetEnumerator();
            while (it.MoveNext())
            {
                if (it.Key is string) map[(string)it.Key] = it.Value == null ? string.Empty : it.Value.ToString();
            }
        }
        return map;
    }

    private static string BuildAssemblySource(Dictionary<string, string> v)
    {
        StringBuilder sb = new StringBuilder();
        sb.AppendLine("// 由 VersionTool 从 AppVersion.resx 生成，请勿手工修改");
        sb.AppendLine("using System.Reflection;");
        sb.AppendLine();
        sb.AppendLine("[assembly: AssemblyTitle(" + Quote(v["FileDescription"]) + ")]");
        sb.AppendLine("[assembly: AssemblyDescription(" + Quote(v["Comments"]) + ")]");
        sb.AppendLine("[assembly: AssemblyCompany(" + Quote(v["CompanyName"]) + ")]");
        sb.AppendLine("[assembly: AssemblyProduct(" + Quote(v["ProductName"]) + ")]");
        sb.AppendLine("[assembly: AssemblyCopyright(" + Quote(v["LegalCopyright"]) + ")]");
        if (v.ContainsKey("LegalTrademarks")) sb.AppendLine("[assembly: AssemblyTrademark(" + Quote(v["LegalTrademarks"]) + ")]");
        if (v.ContainsKey("PrivateBuild")) sb.AppendLine("[assembly: AssemblyConfiguration(" + Quote(v["PrivateBuild"]) + ")]");
        sb.AppendLine("[assembly: AssemblyVersion(" + Quote(v["ProductVersion"]) + ")]");
        sb.AppendLine("[assembly: AssemblyFileVersion(" + Quote(v["FileVersion"]) + ")]");
        sb.AppendLine("[assembly: AssemblyInformationalVersion(" + Quote(v["ProductVersion"]) + ")]");
        return sb.ToString();
    }

    private static string Quote(string s)
    {
        StringBuilder sb = new StringBuilder("\"");
        foreach (char c in s)
        {
            if (c == '\\' || c == '\"') sb.Append('\\');
            sb.Append(c);
        }
        sb.Append('\"');
        return sb.ToString();
    }

    // 构造 VS_VERSIONINFO，字段与结构对齐 Windows 资源编译器的输出
    private static byte[] BuildVersionResource(Dictionary<string, string> v)
    {
        List<string[]> strings = new List<string[]>();
        strings.Add(new string[] { "Comments", v["Comments"] });
        strings.Add(new string[] { "CompanyName", v["CompanyName"] });
        strings.Add(new string[] { "FileDescription", v["FileDescription"] });
        strings.Add(new string[] { "FileVersion", v["FileVersion"] });
        strings.Add(new string[] { "InternalName", v["InternalName"] });
        strings.Add(new string[] { "LegalCopyright", v["LegalCopyright"] });
        if (v.ContainsKey("LegalTrademarks")) strings.Add(new string[] { "LegalTrademarks", v["LegalTrademarks"] });
        strings.Add(new string[] { "OriginalFilename", v["OriginalFilename"] });
        strings.Add(new string[] { "ProductName", v["ProductName"] });
        strings.Add(new string[] { "ProductVersion", v["ProductVersion"] });
        if (v.ContainsKey("PrivateBuild")) strings.Add(new string[] { "PrivateBuild", v["PrivateBuild"] });
        strings.Add(new string[] { "Assembly Version", v["ProductVersion"] });

        // VarFileInfo -> Translation
        byte[] translation = new byte[4];
        WriteU16(translation, 0, Translation);
        WriteU16(translation, 2, CodePage);
        byte[] translationNode = BuildNode("Translation", 4, 0, translation, new byte[0][]);
        byte[] varFileInfo = BuildNode("VarFileInfo", 0, 1, null, new byte[][] { translationNode });

        // StringFileInfo -> 字符串表 -> 各字符串
        List<byte[]> stringNodes = new List<byte[]>();
        foreach (string[] pair in strings)
        {
            byte[] value = Encoding.Unicode.GetBytes(pair[1] + "\0");
            stringNodes.Add(BuildNode(pair[0], value.Length / 2, 1, value, new byte[0][]));
        }
        byte[] table = BuildNode(TableKey, 0, 1, null, stringNodes.ToArray());
        byte[] stringFileInfo = BuildNode("StringFileInfo", 0, 1, null, new byte[][] { table });

        byte[] fixedInfo = BuildFixedFileInfo(v["FileVersion"], v["ProductVersion"]);
        return BuildNode("VS_VERSION_INFO", fixedInfo.Length, 0, fixedInfo, new byte[][] { varFileInfo, stringFileInfo });
    }

    private static byte[] BuildFixedFileInfo(string fileVersion, string productVersion)
    {
        Version fv = ParseVersion(fileVersion, "FileVersion");
        Version pv = ParseVersion(productVersion, "ProductVersion");
        byte[] data = new byte[52];
        WriteU32(data, 0, 0xFEEF04BD);       // dwSignature
        WriteU32(data, 4, 0x00010000);       // dwStrucVersion
        WriteU32(data, 8, (uint)((fv.Major << 16) | fv.Minor));
        WriteU32(data, 12, (uint)((fv.Build << 16) | fv.Revision));
        WriteU32(data, 16, (uint)((pv.Major << 16) | pv.Minor));
        WriteU32(data, 20, (uint)((pv.Build << 16) | pv.Revision));
        WriteU32(data, 24, 0x0000003F);      // dwFileFlagsMask
        WriteU32(data, 28, 0x00000000);      // dwFileFlags
        WriteU32(data, 32, 0x00000004);      // dwFileOS = VOS__WINDOWS32
        WriteU32(data, 36, 0x00000001);      // dwFileType = VFT_APP
        WriteU32(data, 40, 0x00000000);      // dwFileSubtype
        WriteU32(data, 44, 0x00000000);      // dwFileDateMS
        WriteU32(data, 48, 0x00000000);      // dwFileDateLS
        return data;
    }

    private static Version ParseVersion(string text, string field)
    {
        Version ver;
        if (!Version.TryParse(text, out ver))
            throw new InvalidDataException(field + " 不是合法版本号：" + text);
        if (ver.Build < 0) ver = new Version(ver.Major, ver.Minor, 0, 0);
        if (ver.Revision < 0) ver = new Version(ver.Major, ver.Minor, ver.Build, 0);
        return ver;
    }

    // 节点布局：wLength / wValueLength / wType / szKey(UTF-16，含结束符) / 对齐 / value / 对齐 / 子节点
    private static byte[] BuildNode(string key, int valueLength, int type, byte[] value, byte[][] children)
    {
        byte[] keyBytes = Encoding.Unicode.GetBytes(key + "\0");
        int head = 6 + keyBytes.Length;
        int valueOff = Align4(head);
        int valueSize = value == null ? 0 : value.Length;
        int childStart = Align4(valueOff + valueSize);
        int childTotal = 0;
        foreach (byte[] child in children) childTotal += child.Length;
        int total = childStart + childTotal;

        byte[] data = new byte[total];
        WriteU16(data, 0, total);
        WriteU16(data, 2, valueLength);
        WriteU16(data, 4, type);
        Buffer.BlockCopy(keyBytes, 0, data, 6, keyBytes.Length);
        if (valueSize > 0) Buffer.BlockCopy(value, 0, data, valueOff, valueSize);
        int off = childStart;
        foreach (byte[] child in children)
        {
            Buffer.BlockCopy(child, 0, data, off, child.Length);
            off += child.Length;
        }
        return data;
    }

    private static int Align4(int value)
    {
        return (value + 3) & ~3;
    }

    private static void WriteU16(byte[] data, int offset, int value)
    {
        data[offset] = (byte)(value & 0xFF);
        data[offset + 1] = (byte)((value >> 8) & 0xFF);
    }

    private static void WriteU32(byte[] data, int offset, uint value)
    {
        data[offset] = (byte)(value & 0xFF);
        data[offset + 1] = (byte)((value >> 8) & 0xFF);
        data[offset + 2] = (byte)((value >> 16) & 0xFF);
        data[offset + 3] = (byte)((value >> 24) & 0xFF);
    }
}
