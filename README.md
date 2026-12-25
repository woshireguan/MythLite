# MythLite

[![License: MITNC-1.1](https://img.shields.io/badge/License-MITNC--1.1-red.svg)](https://github.com/the-shop/mitnc/blob/v1.1/LICENSE)

MythLite 是 Myth.Cool 480×480 USB 水冷屏的轻量显示程序，用来替代厂商原版 `MythCool.exe`。程序自行采集 CPU、显卡、内存、主板风扇与整机功耗读数，用 GDI+ 绘制 480×480 仪表盘，再通过 libusb-0.1 直接推送到水冷头屏幕。

当前版本：**v2.0.0（Rust 版）**，可执行文件见 [v2.0.0 Release](https://github.com/woshireguan/MythLite/releases/tag/v2.0.0)。本仓库只提供这一版的下载。根目录里的旧 C# 源码原位保留并标记为旧版，已停止维护。

- 厂商原版 `MythCool.exe` 常驻内存约 1.18 GB。
- 旧 C# 版整套约 130 MB（主程序 + node 进程）。
- v2.0.0 单进程私有内存 3.4–3.7 MB，工作集 7.0–7.3 MB。
- 内存优化到此为止，本项目结束：不再继续压缩内存，不再新增功能。

## 屏幕与硬件规格

| 项目 | 数值 |
| --- | --- |
| 面板分辨率 | 480 × 480 |
| 面板尺寸 | 3.95 英寸（B360-GT 类方形 IPS 面板） |
| 像素密度 | 约 **171.9 PPI** |
| 点距 | 约 0.148 毫米 |
| 面板边长 | 约 70.95 毫米 |
| 面板类型 | IPS |
| USB 设备 | `VID_345F` / `PID_9132`（`0x345F` / `0x9132`） |
| 显示接口 | MI_03（接口 3），由 `libusb0.sys` 驱动 |
| 批量输出端点 | `0x04`，配置值 `1` |
| 命令层 | HID 特性报告 `SET_REPORT` / `GET_REPORT`，`wValue` 为 `0x0300`，初始化序列 162 条 |
| 线上帧长 | 460,816 字节 = 8 字节帧头 + 460,800 字节像素 + 8 字节尾标 |

像素密度按面板对角线计算：分辨率对角线 √(480² + 480²) ≈ 678.82 像素，除以 3.95 英寸得到 171.9 PPI；点距为 70.95 毫米除以 480 ≈ 0.1478 毫米。尺寸依据是设备序列号前缀 `MCVKA120480*0480S…` 与开源项目 libre-panel 里 B360-GT 的识别规则一致，以及超能网 B360-GT 评测列出的 3.95 英寸、480×480、IPS 规格。如果水冷屏是别的尺寸规格，按同一公式重新计算。

## 工作方式

1. **采集**：CPU 温度、有效频率、封装功耗与主板风扇经 PawnIO 驱动读取（`AMDFamily17`、`RyzenSMU`、`LpcIO` 模块；温度取 SMN 的 `THM_TCON_CUR_TMP`，功耗取 `MSRC001_0299` / `MSRC001_029B` 能量计数，频率取 `MSRC000_00E7` / `MSRC000_00E8`，风扇访问 Nuvoton NCT6798D 或 NCT6797D 的计数寄存器）；CPU 占用取各逻辑处理器空闲时间；显卡读数经 AMD Display Library（`atiadlxx.dll`）的 Overdrive 接口或电源管理日志；显存占用按 D3DKMT → ADL → 性能计数器的顺序读取，任一级取到即止；物理内存用 `GlobalMemoryStatusEx`。
2. **渲染**：固定 480×480 画布，每像素 4 字节 BGRA。普通文字用 GDI+ DrawString 绘制（西文用 Microsoft Sans Serif，中文用 Microsoft YaHei），内存主数字用 Rajdhani 字体轮廓描边填充（ab_glyph 轮廓按 C# 版 GraphicsPath 的画法绘制）；图形元素直接写像素。画布常驻，每轮只重填底色再绘制；画布与两块编码帧缓冲放在页文件映射段里。
3. **旋转与编码**：画面逆时针旋转 90°，alpha 固定为 255；BGRA 转成线上 UYVY（每两个相邻像素一组 U、Y1、V、Y2，BT.601 有限范围整数系数），每像素 2 字节。帧头 `FF 00 00 00 00 1E 01 E0`，尾标 `FF C0 00 00 00 00 00 00`。
4. **推屏**：通过 `libusb0.dll` 动态加载 libusb-0.1，打开设备后重放初始化序列、首帧前补发序列、开视频序列与保活序列（内嵌在 `rust/crates/ml-usb/data/`）；独立写帧线程按不低于 16 毫秒的间隔重发最新一帧，并每 500 毫秒发一次保活、每 405 毫秒读一次设备描述符。主循环只投递最新一帧，写帧阻塞不会拖住主循环。线上实测约 34 帧/秒。

驱动与自启动：

- 程序自身不带也不安装内核驱动；运行时使用系统里已安装的 PawnIO 驱动（官方签名，服务名 `PawnIO`，程序启动时按需拉起）与 libusb0 驱动。
- 单实例由全局互斥量 `Global\MythLite` 保证；看门狗线程在主循环或推帧超过 15 秒没有进展时退出进程，写帧超过 30 秒同样视为卡住并退出，由计划任务每分钟拉起。
- 计划任务 `MythLite Rust` 以 SYSTEM 身份运行，带开机触发器与每分钟重复触发器（`P3650D`），多实例策略 `IgnoreNew`，失败重试 3 次（间隔 1 分钟），不限执行时限，允许电池供电。

## 内存与运行成绩

| 对象 | 口径 | 数值 |
| --- | --- | --- |
| 厂商原版 `MythCool.exe` | 常驻内存 | 约 1.18 GB |
| 旧 C# 版整套（主程序 + node） | 工作集 | 约 130 MB |
| v2.0.0 私有内存 | 30 分钟长采样（120 点） | 3.38–3.50 MB，均值 3.45 MB |
| v2.0.0 私有内存 | 连续运行约 18 小时时点（2026-12-25 20:06） | 3.68 MB |
| v2.0.0 工作集 | 30 分钟长采样 | 7.00–7.29 MB |
| v2.0.0 工作集 | 连续运行约 18 小时时点（2026-12-25 20:06） | 7.30 MB |
| 线程与句柄 | 长采样与 18 小时时点 | 4 个线程、182–183 个句柄 |
| 推屏节奏 | 线上小时统计 | 约 34 帧/秒 |

MB 按 10⁶ 字节计。30 分钟采样的私有内存拟合斜率为 +33 KB/小时（标准误 20.7 KB，t = 1.62），采样窗口内没有检出增长趋势。18 小时时点读数取自 2026-12-25 20:06:53 的进程查询，该进程启动于 2026-12-25 01:51:08。

内存优化到此为止，本项目结束。后续不再继续压缩占用，也不再扩展功能。

## 目录结构

- `LICENSE`：MITNC-1.1 许可证全文。
- `README.md`：本文件。
- `rust/`：v2.0.0 Rust 版全部内容。
  - `crates/mythlite/`：主程序 `mythlite` 与配置程序 `mythlite-config`（`src/bin/mythlite-config.rs`）。
  - `crates/ml-core/`：配置解析、日志（256 KB 轮转）、快照结构。
  - `crates/ml-pawnio/`：PawnIO 设备与模块加载。
  - `crates/ml-sensor-cpu/`：CPU 温度、频率、功耗、占用与主板风扇。
  - `crates/ml-sensor-gpu/`：显卡 ADL 读数、显存与物理内存。
  - `crates/ml-render/`：GDI+ 文字、BGRA 画布与逆时针旋转。
  - `crates/ml-usb/`：libusb-0.1 动态加载、初始化序列、帧编码与批量推屏。
  - `assets/fonts/`：Rajdhani 三个字重（OFL-1.1，随仓库提供）。
  - `modules/`：PawnIO 四个模块 bin 与 `COPYING`（LGPL-2.1，随仓库提供）。
  - `config.json`：默认配置。
  - `build.ps1`、`install.ps1`、`uninstall.ps1`：构建、安装、卸载脚本。
  - `Cargo.toml`、`Cargo.lock`：crate 工作区定义与依赖锁定。
- 旧 C# 版文件（原位保留，仅作历史参考，不维护、不提供构建与下载）：`MythLite.cs`、`MythLiteConfig.cs`、`UsbDisplay.cs`、`app.manifest`、`config.json`、`build.ps1`、`install.ps1`、`uninstall.ps1`、`icon/`、`resources/`、`screenhost/`、`docs/`、`README.txt`。

## 使用（Rust v2.0.0）

### 前置条件

- Windows 10 / 11 x64。
- AMD Ryzen 平台（CPU 与主板风扇读数走 AMD 专用模块）与 Nuvoton NCT6798D / NCT6797D Super-I/O。
- AMD 显卡与驱动提供的 `atiadlxx.dll`（显卡读数走 ADL）。
- 已安装 PawnIO 驱动（服务名 `PawnIO`，来自 [namazso/PawnIO.Setup](https://github.com/namazso/PawnIO.Setup)）。PawnIO 设备只允许 SYSTEM 与管理员访问，主程序需要以管理员或 SYSTEM 身份运行。
- 显示接口 MI_03 绑定 `libusb0.sys`，系统存在 `libusb0.dll`（`C:\Windows\System32\libusb0.dll` 或程序目录）。装过厂商 Myth.Cool 的机器上驱动由厂商程序安装。
- 自行构建需要 Rust stable 工具链（MSVC 目标），`cargo` 在 PATH 中。
- 配套文件 `rust/assets/fonts/`、`rust/modules/` 与 `rust/config.json` 随仓库提供。Release 只附带两个 exe；配套文件请从源码仓库获取，或用 `rust/build.ps1` 一次构建并组装。

### 构建

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File rust\build.ps1
```

- 默认输出到仓库根 `dist\`，默认编译目录 `rust\target\`。
- 参数：`-OutDir` 输出目录；`-TargetDir` 编译目录（写入 `CARGO_TARGET_DIR`）；`-SkipBuild` 跳过编译，只复制与组装。
- 组装内容：`mythlite.exe`、`mythlite-config.exe`、`config.json`、`fonts\`、`modules\`、`logs\`。
- 结束时打印 `mythlite.exe` 的 SHA256 与暂存目录总体积。

### 安装

以管理员身份运行：

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File rust\install.ps1
```

- 参数：`-InstallDir`（默认 `C:\MythLite\rust`）、`-TaskName`（默认 `MythLite Rust`）、`-StageDir`（默认仓库根 `dist`）、`-SkipBuild`。
- 流程：检查管理员权限 → 调用 `rust\build.ps1` 构建并组装到暂存目录（构建失败时线上目录与计划任务不动）→ 停掉并注销旧任务 → 结束安装目录下的进程 → 复制程序、配置、字体与模块（日志保留）→ 注册并启用 SYSTEM 计划任务 → 启动任务 → 最多等 180 秒，等到日志出现帧数大于零的推帧行（`usb 推帧 1 帧，首帧已写出` 或小时统计行）才报告成功。
- `-SkipBuild` 跳过编译；此时 `rust\target\release` 里必须已有构建产物。

### 配置

`config.json` 与 `mythlite.exe` 同目录，改完需要重启任务生效（配置程序的“保存并应用”会自动重启 `MythLite Rust`）。

```json
{
  "refreshMs": 1000,
  "showCpuPower": true,
  "showGpuPower": true,
  "showGpuHotspot": true,
  "showFans": true,
  "showTime": false,
  "showVram": true,
  "overheadW": 70
}
```

| 字段 | 类型 | 默认 | 含义 |
| --- | --- | --- | --- |
| `refreshMs` | 整数 | 1000 | 采样与渲染间隔，毫秒；最小 200，配置程序提供 1 秒 / 2 秒 / 5 秒三档 |
| `showCpuPower` | 布尔 | true | 处理器行显示频率与功耗 |
| `showGpuPower` | 布尔 | true | 显卡行显示功耗与风扇转速 |
| `showGpuHotspot` | 布尔 | true | 显卡温度角标显示热点温度，关闭后显示温度 |
| `showFans` | 布尔 | true | 底部显示水泵与机箱风扇行 |
| `showTime` | 布尔 | false | 解析但页面不渲染，配置程序固定写 false |
| `showVram` | 布尔 | true | 显卡标题行显示显存占用；关闭后页面不显示显存数据（底层仍会读取显存，该开关只决定是否写入快照与显示） |
| `overheadW` | 整数 | 70 | 平台估算功耗，瓦；整机功耗 ≈ CPU 功耗 + 显卡功耗 + `overheadW` |

配置程序 `mythlite-config.exe`：

- 运行时会请求管理员权限（UAC）。
- “保存并应用”把当前表单写入 `config.json`（固定 JSON 格式，`showTime` 写 `false`），随后执行 `schtasks /end`、等待约 1.2 秒、`schtasks /run` 重启 `MythLite Rust` 任务。
- “生成预览”先保存当前表单，再调用同目录的 `mythlite.exe --preview`，把未旋转的第一帧画在配置窗口里。
- “恢复默认”只重置界面字段，点“保存并应用”后才写入文件。

### 预览与自检

```powershell
mythlite.exe --preview
```

- 需要管理员权限（打开 PawnIO 设备）；不打开 USB 设备，不占单实例互斥量。
- 间隔约 1.1 秒采集两次，写出 `preview.bgra`（未旋转）与 `preview_rotated.bgra`（逆时针旋转 90°）各 921,600 字节，日志追加 `preview written`。
- 程序本身不把 bgra 转成图片，可以用这两个文件核对渲染内容与旋转方向。

### 日志与排障

日志在 `logs\mythlite.log`，每行格式 `HH:MM:SS.mmm 消息`。文件超过 256 KB 时改名为 `mythlite.log.1`，只保留一份备份；改名失败会在当前日志里留下 `日志轮转失败: ...` 原因并继续追加。

- 首帧写出：`usb 推帧 1 帧，首帧已写出`
- 每小时统计：`usb 推帧 N 帧，X.X 帧每秒` 与一条 `metric ...` 传感器快照
- 启动：`MythLite starting, args=...`；已有实例时 `already running, exit`
- PawnIO：`PawnIO service running`、`PawnIO service started, state=4`（4 表示运行中）、`PawnIO service start failed: 错误码 ...`、`PawnIO 服务不存在或无权访问，错误码 ...`
- 初始化失败：`FATAL: 采集初始化失败 ...`、`FATAL: 自建 USB 通道初始化失败 ...`；进程退出，计划任务每分钟重新拉起，依赖没修好之前会反复失败
- 写帧失败：`usb 写帧失败 ...` 与 `transport error: ...，退出进程等计划任务重新拉起`
- 看门狗：`watchdog: 主循环或推帧超过 15 秒没有进展，退出进程等计划任务重新拉起`
- 传感器：`CPU 传感器读取失败: ...`（内容变化时记录）、`gpu diag ...`（诊断摘要变化时记录）

排障：

1. **屏幕不亮或找不到设备**：查看日志里的 `FATAL: 自建 USB 通道初始化失败 ...`。确认设备管理器里 `VID_345F&PID_9132` 的 MI_03 接口绑定 `libusb0.sys`，系统存在 `libusb0.dll`，并且设备没有被其他程序独占。
2. **启动后立刻退出并报 `FATAL: 采集初始化失败`**：检查 PawnIO 服务与 `modules\` 目录下的四个模块文件（`AMDFamily17.bin`、`LpcIO.bin`、`RyzenSMU.bin`、`SmbusNCT6793.bin`）；检查 AMD 显卡驱动与 `atiadlxx.dll`；查看日志里前一行 PawnIO 记录。
3. **CPU 温度、频率、功耗或风扇显示 `--`**：查看 `CPU 传感器读取失败: ...` 的具体原因；主板风扇转速低于 50 转的通道按未接风扇处理。
4. **显卡读数显示 `--`**：查看 `gpu diag ...` 里的失败项。
5. **画面方向**：默认送帧方向为逆时针 90°。若面板安装方向不同，需要改 `rust/crates/mythlite/src/transport_usb.rs` 中的 `Rotation::CounterClockwise90` 再重新构建。
6. **进程退出**：计划任务每分钟触发会重新拉起进程；查日志最后一行定位退出原因。查询计划任务需要管理员权限。
7. **卸载**：管理员运行 `powershell -NoProfile -ExecutionPolicy Bypass -File rust\uninstall.ps1`。参数 `-TaskName`、`-InstallDir`；停止并注销任务、结束安装目录下的进程，安装目录文件保留。

## 许可证

本项目自有代码、文档与脚本使用 **MIT + No Capture License (MITNC-1.1)**，全文见 [LICENSE](LICENSE)，版权人 `woshireguan`。

- 该许可在 MIT 许可的基础上加入禁止捕获条款（No Capture）。第 2(a) 节把符合以下条件的实体列为 Excluded Party：其 Controlled Group 在公开的第三方作品上训练、后训练或委托训练通用或基础 AI 模型，并且该模型、模型家族或后续版本存在下列任一情形：
  - (i) 不对等研究限制：向公众提供的模型通过政策、分类器或能力上限阻断或明显削弱合法的科学、软件、防御安全或 AI/ML 研究（包括预训练、架构、分词器、优化器与扩展），同时其内部或特权模型不受该限制或上限约束；
  - (ii) 不对等 VIP 开放：向受邀、酌情审核、政府指定或独家伙伴群体对外提供或部署通用前沿模型或能力档位，却没有以实际可获得、非歧视的公开条款向公众提供实质同等的能力。
- 条款还包含安全港、连续 30 天公开可验证改正全部触发行为后自动恢复权利、不得转授等细则，并允许独立非排除被许可人把作品用于第三方 AI 服务的临时会话推理；完整条款以 [LICENSE](LICENSE) 原文为准。
- MITNC-1.1 属于源码可用许可（Source-Available License），不符合 OSI 开源定义；GitHub 把许可证显示为 Other / 自定义。SPDX 标识符为 `LicenseRef-MITNC-1.1`。
- 第三方组件按各自许可分发：
  - `rust/modules/` 的四个 PawnIO 模块与 `COPYING`：LGPL-2.1。
  - `rust/assets/fonts/` 的 Rajdhani 字体：SIL Open Font License 1.1。
  - Rust 依赖（`windows-sys`、`ttf-parser`、`ab_glyph`、`memmap2` 等，见 `rust/Cargo.lock`）：各自的原许可，主要为 MIT 或 Apache-2.0。
  - PawnIO 驱动本体不随仓库分发，从 [namazso/PawnIO.Setup](https://github.com/namazso/PawnIO.Setup) 安装，按 PawnIO 自身的许可使用。
- 旧 C# 版文件仅作历史保留。旧版曾使用 LibreHardwareMonitor（MPL-2.0）、LibreHardwareMonitor 0.9.6 与 PawnIO 读取传感器；旧 C# 版的依赖获取与部署说明见根目录 `README.txt`。
