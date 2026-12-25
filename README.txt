【旧版】本文件是旧 C# 版的部署说明，旧版已停止维护，仅作历史保留；当前版本为 Rust 版 v2.0.0，用法见仓库根目录 README.md。

MythLite 说明（水冷冷头屏幕轻量显示）
====================================

当前状态
- v5（2026-12-05）：传感器库升到 LibreHardwareMonitor 0.9.6，改用官方签名的 PawnIO 驱动取数，
  CPU 温度、CPU 真实有效频率、水泵与机箱风扇转速全部有读数，内存改按物理内存口径；
  0.9.6 不再内嵌 WinRing0，程序里拦驱动的那套反射桩已整套移除。
- v4（2026-11-25）：不再安装任何内核驱动，旧版随 LibreHardwareMonitor 自动装的 WinRing0 驱动已在程序内拦掉；
  程序外壳正规化为带版本资源与应用图标的正式软件（MythLite Screen 1.0.0.0）。
- v3（2026-11-20）：MythLite.exe（LibreHardwareMonitor + GDI+）读取传感器并渲染 480×480 画面，
  把每一帧以 BGRA 原始像素通过管道交给 bin\node.exe + screenhost\screenhost.js，
  再由厂商原生模块 addon\MSDisplayAddon.node 完成 USB 推屏。
- 内存：约 129MB（MythLite 约 89MB + node 约 40MB，2026-11-21 实测），原厂商软件约 1.18GB。
- 开机自启：计划任务 MythLite（SYSTEM，开机启动 + 每分钟自愈）。
  厂商计划任务 Myth.Cool 保持禁用但不删除，随时可切回官方软件。
- 刷新：传感器每 1 秒采样一次（config.json 的 refreshMs，默认 1000）。屏上按 33 毫秒定时器重发当前帧。
  两个帧率口径要分清：node 侧 DisplaySendPicture 调用频率实测约 21 次/秒（单次同步发送约 46 毫秒）；
  线上 USB 写帧频率实测约 57 帧/秒（15 秒 858 次写，每次 460816 字节，全部返回成功），由 addon 自己按 60 帧/秒节奏发送。
  设备要的是连续视频流：只在拿到新帧时才调一次 DisplaySendPicture 的旧版本，线上只有 0.2 帧/秒，设备会退回待机画面。
- 自愈：C# 主管进程看门狗在 node 静默 60 秒或写帧阻塞 30 秒时结束并重启 node；node 侧每 15 秒输出一次 alive 心跳作为判据。设备重新枚举后由 node 重新 attach 并重下参数。
- 初始化语义：只有 DisplaySetVideoParam 的 Promise resolve 0 才算成功，此时 initOk=true 并开始推帧；
  失败每 10 秒重试一次且不设上限，期间不推帧（设上限会让面板永久黑屏，且主管进程不会重启它）。
- 日志：logs\screenhost.log 与 logs\mythlite.log 单文件上限 8 MB，超限后轮转为同名 .1 保留一份。

内核驱动与杀软误报
- 旧版随 LibreHardwareMonitor 自动安装 WinRing0 内核驱动（服务名 R0<程序名>），微软易受攻击驱动阻止列表按驱动内容识别，
  改文件名无效，Windows Defender 与国产杀毒软件会把它报成病毒或蠕虫。
- 当前版本用 LibreHardwareMonitor 0.9.6：它不再内嵌 WinRing0，也没有任何 .sys 资源。CPU 温度、CPU 频率与主板风扇改走 PawnIO
  （作者 namazso，安装包带有效数字签名，服务名 PawnIO），它不在易受攻击驱动阻止列表里。
- 0.9.6 自己只打开 PawnIO 的设备对象，不会启动服务；PawnIO 的服务是按需启动，重启系统后驱动不会自己加载，
  所以 MythLite 在打开传感器之前先把 PawnIO 服务拉起来。拉不起来只记日志，屏幕照常显示，依赖驱动的几项显示 --。
- 安装目录不会再生成 MythLite.sys。旧版留下的 R0<程序名> 驱动服务项与驱动文件由 install.ps1 / uninstall.ps1 清理；
  已经加载进内核的旧驱动要重启系统才卸载，重启之后驱动服务项会从系统里彻底消失。

厂商 addon 的线上帧格式（2026-11-21 静态逆向 + Frida 抓包 + 受控像素标定实测确认）
- PushData(buffer, 宽, 高, handle) 只把 宽*高*4 字节按原样 memcpy 进 3 槽环形队列，不做颜色转换。
- 颜色转换在 addon 内部完成：源每像素 4 字节（BGRA）变成线上每像素 2 字节，行跨度由 4*宽 变成 2*宽。
- 线上每像素 2 字节 = 一个色度字节 + 一个亮度字节，亮度按 BT.601 有限范围算：
  亮度 = 16 + 219*(0.299*R + 0.587*G + 0.114*B)/255，字节顺序是 B、G、R、A，alpha 不参与。
  受控像素标定：纯黑 16、纯蓝 41、纯绿 145、纯红 81、纯白 235，与公式逐点吻合。
- 每帧线上长度 460816 字节 = 8 字节头 + 460800 字节像素 + 8 字节尾标。
  头为 FF 00 00 00 + (宽<<12 或高) 的大端 24 位（480×480 即 1E 01 E0），尾标为 FF C0 00 00 00 00 00 00。
- 帧率要求：设备要连续流。实测线上 57 帧/秒时链路稳定；掉到 0.2 帧/秒（每 5 秒一帧）设备不显示。
- SendTestData(handle) 发一整帧白画面，可用来单独验证链路是否通。
- 结论：JS 侧只要给长度正好 宽*高*4 的 4 字节每像素缓冲（BGRA），按 PushData 再 DisplaySendPicture 调用即可，
  线上格式不用自己实现。上一版关于「3 字节每像素 BGR888」的判断已被实测推翻。

为什么用厂商 addon 推屏
- 自建的 C# USB 通道（UsbDisplay.cs）能打开设备、重放 162 条初始化序列、bulk 写全部返回成功，
  但设备不显示。厂商 addon 走的是 libusb-1.0 与厂商私有帧协议，和 libusb-0.1 不同源。
- addon 初始化链里最关键的一步是 DisplaySetVideoParam，它的 Promise 必须 resolve 0 才算成功。
  旧版 screenhost.js 漏掉了这一步，这是历史上屏幕点不亮的直接原因。

文件
- MythLite.exe        主程序（传感器采集 + GDI+ 渲染 + 管道送帧）
- MythLite.cs         主程序源码
- MythLiteConfig.cs   配置器源码
- MythLiteConfig.exe  配置器（需管理员权限）
- UsbDisplay.cs       自建 USB 通道源码（实验用，当前不可显示）
- init_seq.txt        自建 USB 通道用的 162 条 HID feature report 初始化序列（与 addon attach 时自发的同一条）
- ctrl_seq.json       Frida 抓取的厂商控制请求原始记录
- screenhost\screenhost.js  node 侧推屏进程
- addon\MSDisplayAddon.node  厂商原生推屏模块
- bin\node.exe        node 运行时
- config.json         配置
- install.ps1         安装 / 开机自启
- uninstall.ps1       卸载 / 恢复厂商软件
- logs\mythlite.log   主循环与 node 输出
- logs\screenhost.log node 侧推屏日志
- logs\usb.log        自建 USB 通道日志（当前未启用）

配置（config.json）
- transport: "node"（默认，厂商 addon 通道）。填 "usb" 会切到自建实验通道，设备不显示。
- refreshMs: 渲染与采样间隔，默认 1000
- showCpuPower / showGpuPower / showGpuHotspot / showFans / showVram：显示项开关
- overheadW: 整机功耗的平台估算值，默认 70（整机功耗 ≈ CPU + GPU + overheadW）

排障
1) 屏幕不亮：看 logs\screenhost.log，正常应依次出现
   EVENT {"type":0,...} → ATTACH → SN ... → SetVideoParam resolved 0 → pushed N
   缺 SetVideoParam 说明 node 侧没起来；resolved 不是 0 说明初始化没通过，会每 10 秒重试。
   alive 心跳里的 initOk=false 表示视频参数没设成功，此时不推帧；initOk=true 表示参数已就绪。
   alive 心跳里的 pushBytes 是交给厂商模块的字节数（每帧 921600），sent 是 DisplaySendPicture 调用次数。
2) 一直没有 ATTACH：设备被别的程序独占（厂商 MythCool.exe 会独占设备），关掉它，
   MythLite 会在 3 秒后自动重扫。
3) 画面方向：送入厂商模块的是逆时针旋转 90° 后的 BGRA。
   poc\vendor_frame.bin 的像素通道统计与我们自己渲染的 preview_raw.bin 一致（首像素同为 D4 72 80 FF），
   它是本项目早期自己生成的参照帧，不能当成厂商帧的证据。面板竖装时按逆时针 90° 处理；
   若整幅画面仍差 90°，说明面板安装方向与本项目假设相反。
4) CPU 温度、水泵或机箱风扇显示 --：PawnIO 服务没起来或驱动没装，日志里对应一行
   PawnIO service start failed: ... 或 PawnIO service running。
   CPU 功耗优先取 LibreHardwareMonitor 的 Package 传感器，取不到时退回 Energy Meter 的 RAPL_Package0_PKG 计数器。
   CPU 频率取 Cores (Average Effective)，也就是各核心的真实有效频率，空闲时会明显低于基频。
5) init_seq.txt（162 条 = 87 条 SET + 75 条 GET 的 HID feature report）目前只用于自建实验通道，
   addon 通道不靠它：ctrl_seq.json 的首条记录标明这批控制请求就是厂商 addon 自己 attach 时发的
   （抓包共 164 条控制传输，其中 162 条与 init_seq.txt 逐条对应，另有 2 条厂商自己的 GET_DESCRIPTOR）。
   2026-11-21 为排除面板未初始化这一可能，曾在 attach 之后用控制传输单独补发过 87 条 SET（全部成功）。
6) 厂商 addon 在 SYSTEM 身份下写日志的目录是 LOCALAPPDATA/MythCool/OtherLogs，SYSTEM profile 下默认不存在，需要先建目录。
7) 切回厂商官方软件：管理员运行旧版安装目录下的 uninstall.ps1。
8) 水泵与机箱风扇的归属：主板 Super-I/O 只给出 Fan #1~#7 这种没有名字的转速，程序按转速从高到低排，
   最高的一路当水泵，其余当机箱风扇。本机实测水泵约 2700 转，机箱风扇约 950~1080 转。
   换主板或改接线之后如果水泵不是转速最高的那一路，判定规则要跟着改。
9) PawnIO 服务的启动分支本机尚未实测：本机该服务停不掉，程序每次启动时服务都已在运行，日志里是
   PawnIO service running。重启系统后服务不会自己加载，首启时日志应出现 PawnIO service started, status=Running；
   如果重启后 CPU 温度又变成 --，先看这一行有没有出现。
