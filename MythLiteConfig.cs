using System;
using System.Diagnostics;
using System.Drawing;
using System.IO;
using System.Text;
using System.Text.RegularExpressions;
using System.Threading;
using System.Windows.Forms;

internal sealed class ConfigForm : Form
{
    private static readonly string Root = AppDomain.CurrentDomain.BaseDirectory;
    private static readonly string ConfigPath = Path.Combine(Root, "config.json");
    private static readonly string PreviewPath = Path.Combine(Root, "preview.png");

    private readonly CheckBox cbCpuPower = new CheckBox();
    private readonly CheckBox cbGpuPower = new CheckBox();
    private readonly CheckBox cbGpuHot = new CheckBox();
    private readonly CheckBox cbVram = new CheckBox();
    private readonly CheckBox cbFans = new CheckBox();
    private readonly NumericUpDown numOverhead = new NumericUpDown();
    private string transport = "node";
    private readonly ComboBox cbRefresh = new ComboBox();
    private readonly PictureBox preview = new PictureBox();
    private readonly Label status = new Label();

    private static readonly Color Dark = Color.FromArgb(0x17, 0x19, 0x1E);
    private static readonly Color Card = Color.FromArgb(0x20, 0x25, 0x2D);
    private static readonly Color Purple = Color.FromArgb(0x7F, 0x71, 0xD4);
    private static readonly Color White = Color.White;
    private static readonly Color Muted = Color.FromArgb(0x9E, 0xAA, 0xC7);

    public ConfigForm()
    {
        Text = "MythLite 显示配置";
        ClientSize = new Size(780, 560);
        BackColor = Dark;
        ForeColor = White;
        Font = new Font("Microsoft YaHei", 10f);
        FormBorderStyle = FormBorderStyle.FixedSingle;
        MaximizeBox = false;
        StartPosition = FormStartPosition.CenterScreen;

        var title = new Label
        {
            Text = "MythLite",
            ForeColor = Purple,
            Font = new Font("Microsoft YaHei", 20f, FontStyle.Bold),
            Location = new Point(24, 16),
            AutoSize = true
        };
        Controls.Add(title);

        var sub = new Label
        {
            Text = "水冷屏幕显示配置 · 修改后点“保存并应用”生效",
            ForeColor = Muted,
            Font = new Font("Microsoft YaHei", 9f),
            Location = new Point(26, 58),
            AutoSize = true
        };
        Controls.Add(sub);

        var panel = new Panel
        {
            Location = new Point(24, 92),
            Size = new Size(330, 360),
            BackColor = Card
        };
        Controls.Add(panel);

        var group = new Label
        {
            Text = "显示内容",
            ForeColor = White,
            Font = new Font("Microsoft YaHei", 11f, FontStyle.Bold),
            Location = new Point(16, 12),
            AutoSize = true
        };
        panel.Controls.Add(group);

        int y = 48;
        AddCheck(panel, cbCpuPower, "显示 CPU 功耗", ref y);
        AddCheck(panel, cbGpuPower, "显示 GPU 功耗", ref y);
        AddCheck(panel, cbGpuHot, "显示 GPU 热点温度", ref y);
        AddCheck(panel, cbVram, "显示显存占用", ref y);
        AddCheck(panel, cbFans, "显示风扇 / 水泵转速", ref y);

        var lblOver = new Label
        {
            Text = "平台估算功耗",
            ForeColor = White,
            Location = new Point(16, y + 8),
            AutoSize = true
        };
        panel.Controls.Add(lblOver);

        numOverhead.Minimum = 0;
        numOverhead.Maximum = 300;
        numOverhead.Value = 70;
        numOverhead.Location = new Point(130, y + 5);
        numOverhead.Size = new Size(80, 28);
        numOverhead.BackColor = Card;
        numOverhead.ForeColor = White;
        panel.Controls.Add(numOverhead);

        var lblOverUnit = new Label
        {
            Text = "W（整机≈CPU+GPU+平台）",
            ForeColor = Muted,
            Location = new Point(214, y + 8),
            AutoSize = true
        };
        panel.Controls.Add(lblOverUnit);

        y += 42;
        var lblRefresh = new Label
        {
            Text = "刷新间隔",
            ForeColor = White,
            Location = new Point(16, y + 8),
            AutoSize = true
        };
        panel.Controls.Add(lblRefresh);

        cbRefresh.DropDownStyle = ComboBoxStyle.DropDownList;
        cbRefresh.Location = new Point(110, y + 5);
        cbRefresh.Size = new Size(180, 28);
        cbRefresh.Items.AddRange(new object[] { "1 秒", "2 秒", "5 秒" });
        panel.Controls.Add(cbRefresh);

        var btnSave = MakeButton("保存并应用", 24, 470, 150, Purple, White);
        btnSave.Click += (s, e) => Apply();
        Controls.Add(btnSave);

        var btnPreview = MakeButton("生成预览", 186, 470, 120, Card, White);
        btnPreview.Click += (s, e) => DoPreview();
        Controls.Add(btnPreview);

        var btnDefault = MakeButton("恢复默认", 318, 470, 110, Card, White);
        btnDefault.Click += (s, e) => SetDefaults();
        Controls.Add(btnDefault);

        var btnClose = MakeButton("退出", 440, 470, 90, Card, White);
        btnClose.Click += (s, e) => Close();
        Controls.Add(btnClose);

        preview.Location = new Point(372, 92);
        preview.Size = new Size(384, 384);
        preview.SizeMode = PictureBoxSizeMode.Zoom;
        preview.BackColor = Color.FromArgb(0x10, 0x12, 0x16);
        preview.BorderStyle = BorderStyle.FixedSingle;
        Controls.Add(preview);

        status.Location = new Point(24, 516);
        status.Size = new Size(732, 26);
        status.ForeColor = Muted;
        status.Text = "就绪";
        Controls.Add(status);

        LoadConfig();
        if (File.Exists(PreviewPath)) LoadPreview();
    }

    private static void AddCheck(Panel panel, CheckBox cb, string text, ref int y)
    {
        cb.Text = text;
        cb.ForeColor = White;
        cb.BackColor = Card;
        cb.FlatStyle = FlatStyle.Flat;
        cb.Location = new Point(18, y);
        cb.Size = new Size(290, 26);
        panel.Controls.Add(cb);
        y += 36;
    }

    private static Button MakeButton(string text, int x, int y, int w, Color back, Color fore)
    {
        var b = new Button
        {
            Text = text,
            Location = new Point(x, y),
            Size = new Size(w, 38),
            BackColor = back,
            ForeColor = fore,
            FlatStyle = FlatStyle.Flat,
            Font = new Font("Microsoft YaHei", 10f, FontStyle.Bold)
        };
        b.FlatAppearance.BorderColor = Color.FromArgb(0x3A, 0x40, 0x4C);
        return b;
    }

    private void LoadConfig()
    {
        var text = File.Exists(ConfigPath) ? File.ReadAllText(ConfigPath) : "";
        cbCpuPower.Checked = ReadBool(text, "showCpuPower", true);
        cbGpuPower.Checked = ReadBool(text, "showGpuPower", true);
        cbGpuHot.Checked = ReadBool(text, "showGpuHotspot", true);
        cbVram.Checked = ReadBool(text, "showVram", true);
        cbFans.Checked = ReadBool(text, "showFans", true);
        numOverhead.Value = ReadInt(text, "overheadW", 70);
        int ms = ReadInt(text, "refreshMs", 1000);
        cbRefresh.SelectedIndex = ms >= 5000 ? 2 : (ms >= 2000 ? 1 : 0);
        transport = ReadString(text, "transport", "node");
    }

    private void SetDefaults()
    {
        cbCpuPower.Checked = true;
        cbGpuPower.Checked = true;
        cbGpuHot.Checked = true;
        cbVram.Checked = true;
        cbFans.Checked = true;
        numOverhead.Value = 70;
        cbRefresh.SelectedIndex = 0;
        status.Text = "已恢复默认值，记得点“保存并应用”";
    }

    private void SaveConfig()
    {
        int ms = cbRefresh.SelectedIndex == 2 ? 5000 : (cbRefresh.SelectedIndex == 1 ? 2000 : 1000);
        var sb = new StringBuilder();
        sb.AppendLine("{");
        sb.AppendLine("  \"refreshMs\": " + ms + ",");
        sb.AppendLine("  \"showCpuPower\": " + Bool(cbCpuPower.Checked) + ",");
        sb.AppendLine("  \"showGpuPower\": " + Bool(cbGpuPower.Checked) + ",");
        sb.AppendLine("  \"showGpuHotspot\": " + Bool(cbGpuHot.Checked) + ",");
        sb.AppendLine("  \"showFans\": " + Bool(cbFans.Checked) + ",");
        sb.AppendLine("  \"showTime\": false,");
        sb.AppendLine("  \"showVram\": " + Bool(cbVram.Checked) + ",");
        sb.AppendLine("  \"overheadW\": " + ((int)numOverhead.Value) + ",");
        sb.AppendLine("  \"transport\": \"" + transport + "\"");
        sb.AppendLine("}");
        File.WriteAllText(ConfigPath, sb.ToString(), new UTF8Encoding(false));
    }

    private static string Bool(bool b) { return b ? "true" : "false"; }

    private void Apply()
    {
        try
        {
            SaveConfig();
            status.Text = "配置已保存，正在重启显示服务...";
            Application.DoEvents();
            Run("schtasks.exe", "/end /tn MythLite", 5000);
            Thread.Sleep(1200);
            Run("schtasks.exe", "/run /tn MythLite", 5000);
            status.Text = "已应用，屏幕将在几秒内刷新。";
        }
        catch (Exception ex)
        {
            status.Text = "应用失败：" + ex.Message;
        }
    }

    private void DoPreview()
    {
        try
        {
            SaveConfig();
            status.Text = "正在生成预览...";
            Application.DoEvents();
            var exe = Path.Combine(Root, "MythLite.exe");
            Run(exe, "--preview", 20000);
            LoadPreview();
            status.Text = "预览已更新。";
        }
        catch (Exception ex)
        {
            status.Text = "预览失败：" + ex.Message;
        }
    }

    private void LoadPreview()
    {
        if (!File.Exists(PreviewPath)) return;
        using (var fs = new FileStream(PreviewPath, FileMode.Open, FileAccess.Read, FileShare.ReadWrite))
        using (var img = Image.FromStream(fs))
        {
            preview.Image = new Bitmap(img);
        }
    }

    private static void Run(string file, string args, int timeoutMs)
    {
        var psi = new ProcessStartInfo(file, args)
        {
            UseShellExecute = false,
            CreateNoWindow = true,
            RedirectStandardOutput = true,
            RedirectStandardError = true
        };
        using (var p = Process.Start(psi))
        {
            p.WaitForExit(timeoutMs);
        }
    }

    private static bool ReadBool(string json, string key, bool def)
    {
        var m = Regex.Match(json, "\"" + key + "\"\\s*:\\s*(true|false)", RegexOptions.IgnoreCase);
        return m.Success ? bool.Parse(m.Groups[1].Value) : def;
    }

    private static int ReadInt(string json, string key, int def)
    {
        var m = Regex.Match(json, "\"" + key + "\"\\s*:\\s*(\\d+)");
        return m.Success ? int.Parse(m.Groups[1].Value) : def;
    }

    private static string ReadString(string json, string key, string def)
    {
        var m = Regex.Match(json, "\"" + key + "\"\\s*:\\s*\"([^\"]*)\"");
        return m.Success ? m.Groups[1].Value : def;
    }

    [STAThread]
    private static void Main()
    {
        Application.EnableVisualStyles();
        Application.SetCompatibleTextRenderingDefault(false);
        Application.Run(new ConfigForm());
    }
}
