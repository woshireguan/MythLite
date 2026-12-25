<#
.SYNOPSIS
    MythLite 正规软件外壳构建脚本。
.DESCRIPTION
    产出带完整版本资源与应用图标的 MythLite.exe 与 MythLiteConfig.exe：
      1. 由 icon\MakeIcon.cs 生成多尺寸应用图标（16/32/48/256），以 /win32icon: 嵌入
      2. 由 resources\AppVersion.resx 生成版本资源三件套：
         .resources（托管资源，/resource: 嵌入）、.Assembly.cs（程序集特性）、.vinfo（原生版本资源）
      3. 原生版本资源通过 Win32 UpdateResource 写回 exe，保证 InternalName 等字段精确可控
    所有中间产物与最终产物都落在构建目录，脚本可重复执行。
.PARAMETER BuildDir
    构建输出目录，默认脚本所在目录下的 build
.EXAMPLE
    powershell -NoProfile -ExecutionPolicy Bypass -File .\build.ps1
#>
param(
    [string]$BuildDir = ''
)

$ErrorActionPreference = 'Stop'

$appDir = $PSScriptRoot
if ([string]::IsNullOrEmpty($appDir)) {
    $appDir = Split-Path -Parent $MyInvocation.MyCommand.Definition
}
if ([string]::IsNullOrWhiteSpace($BuildDir)) {
    $BuildDir = Join-Path $appDir 'build'
}

$csc = Join-Path $env:WINDIR 'Microsoft.NET\Framework64\v4.0.30319\csc.exe'
$libDir = Join-Path $appDir 'lib'
$lhmDll = Join-Path $libDir 'LibreHardwareMonitorLib.dll'
$iconDir = Join-Path $appDir 'icon'
$resDir = Join-Path $appDir 'resources'
$logPath = Join-Path $BuildDir 'build.log'

$script:logLines = New-Object System.Collections.Generic.List[string]

function Write-Log {
    param([string]$Message, [string]$Level = 'INFO')
    $line = '[{0}] {1,-8} {2}' -f (Get-Date).ToString('yyyy-MM-dd HH:mm:ss'), $Level, $Message
    [void]$script:logLines.Add($line)
    Write-Host $line
}

function Save-Log {
    if (-not (Test-Path -LiteralPath $BuildDir)) { return }
    $utf8 = New-Object System.Text.UTF8Encoding($true)
    [System.IO.File]::WriteAllLines($logPath, $script:logLines, $utf8)
}

# 调用编译器，出错即中止
function Invoke-Compiler {
    param([string[]]$Arguments, [string]$Description)
    Write-Log ('编译 ' + $Description)
    $output = & $csc @Arguments 2>&1
    $code = $LASTEXITCODE
    foreach ($line in $output) {
        if ($null -ne $line -and $line.ToString().Length -gt 0) {
            Write-Log ('    csc> ' + $line) 'COMPILER'
        }
    }
    if ($code -ne 0) {
        throw ($Description + ' 编译失败，csc 退出码 ' + $code)
    }
}

# 读取 resx，作为版本字段的期望值来源
function Read-VersionData {
    param([string]$ResxPath)
    Add-Type -AssemblyName System.Windows.Forms
    $map = @{}
    $reader = New-Object System.Resources.ResXResourceReader($ResxPath)
    try {
        foreach ($entry in $reader) {
            if ($entry.Key -is [string]) {
                $map[[string]$entry.Key] = if ($null -eq $entry.Value) { '' } else { $entry.Value.ToString() }
            }
        }
    }
    finally {
        $reader.Close()
    }
    return $map
}

# 枚举 PE 资源目录，验证 RT_VERSION / RT_ICON / RT_GROUP_ICON 确实落在产物里
function Initialize-ResourceProbe {
    if ($null -ne ('MythLiteResourceProbe' -as [type])) { return }
    $code = @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
public static class MythLiteResourceProbe
{
    [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    public static extern IntPtr LoadLibraryW(string file);
    [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    public static extern bool EnumResourceNamesW(IntPtr module, IntPtr type, EnumResNameProc proc, IntPtr param);
    [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    public static extern bool EnumResourceTypesW(IntPtr module, EnumResTypeProc proc, IntPtr param);
    [DllImport("kernel32.dll", SetLastError = true)]
    public static extern bool FreeLibrary(IntPtr module);
    [UnmanagedFunctionPointer(CallingConvention.Winapi)]
    public delegate bool EnumResNameProc(IntPtr module, IntPtr type, IntPtr name, IntPtr param);
    [UnmanagedFunctionPointer(CallingConvention.Winapi)]
    public delegate bool EnumResTypeProc(IntPtr module, IntPtr type, IntPtr param);
    public static List<string> ListNames(IntPtr module, int type)
    {
        List<string> names = new List<string>();
        EnumResNameProc proc = delegate(IntPtr h, IntPtr t, IntPtr n, IntPtr p) { names.Add(n.ToInt64().ToString()); return true; };
        EnumResourceNamesW(module, new IntPtr(type), proc, IntPtr.Zero);
        return names;
    }
    public static int CountTypes(IntPtr module)
    {
        int count = 0;
        EnumResTypeProc proc = delegate(IntPtr h, IntPtr t, IntPtr p) { count++; return true; };
        EnumResourceTypesW(module, proc, IntPtr.Zero);
        return count;
    }
}
'@
    Add-Type -TypeDefinition $code -Language CSharp
}

function Get-ResourceReport {
    param([string]$ExePath)
    Initialize-ResourceProbe
    $module = [MythLiteResourceProbe]::LoadLibraryW($ExePath)
    if ($module -eq [IntPtr]::Zero) { throw ('无法加载产物读取资源：' + $ExePath) }
    try {
        $report = @{}
        $report['RT_VERSION'] = [MythLiteResourceProbe]::ListNames($module, 16).Count
        $report['RT_ICON'] = [MythLiteResourceProbe]::ListNames($module, 3).Count
        $report['RT_GROUP_ICON'] = [MythLiteResourceProbe]::ListNames($module, 14).Count
        $report['RT_MANIFEST'] = [MythLiteResourceProbe]::ListNames($module, 24).Count
        $report['RT_TYPE_COUNT'] = [MythLiteResourceProbe]::CountTypes($module)
        return $report
    }
    finally {
        [void][MythLiteResourceProbe]::FreeLibrary($module)
    }
}

# 校验产物：版本字段、资源目录、图标可解码、哈希
function Test-Artifact {
    param([string]$ExePath, [hashtable]$Expected, [string]$IconPng)

    Write-Log ('校验 ' + (Split-Path -Leaf $ExePath))

    $info = [System.Diagnostics.FileVersionInfo]::GetVersionInfo($ExePath)
    $fields = @('CompanyName', 'ProductName', 'FileDescription', 'FileVersion', 'ProductVersion',
                'LegalCopyright', 'InternalName', 'OriginalFilename', 'Comments')
    foreach ($name in $fields) {
        $actual = $info.GetType().GetProperty($name).GetValue($info, $null)
        $expect = $Expected[$name]
        if ($actual -ne $expect) {
            throw ('版本字段 ' + $name + ' 不匹配：期望 "' + $expect + '"，实际 "' + $actual + '"')
        }
        Write-Log ('    版本字段 ' + $name.PadRight(16) + ' = ' + $actual + '   [OK]')
    }

    $report = Get-ResourceReport -ExePath $ExePath
    if ($report['RT_VERSION'] -lt 1) { throw ('产物缺少 RT_VERSION 资源：' + $ExePath) }
    if ($report['RT_GROUP_ICON'] -lt 1) { throw ('产物缺少 RT_GROUP_ICON 资源：' + $ExePath) }
    if ($report['RT_ICON'] -lt 1) { throw ('产物缺少 RT_ICON 资源：' + $ExePath) }
    Write-Log ('    PE 资源       RT_VERSION=' + $report['RT_VERSION'] +
                ' RT_GROUP_ICON=' + $report['RT_GROUP_ICON'] +
                ' RT_ICON=' + $report['RT_ICON'] +
                ' RT_MANIFEST=' + $report['RT_MANIFEST'] +
                ' 资源类型数=' + $report['RT_TYPE_COUNT'] + '   [OK]')

    Add-Type -AssemblyName System.Drawing
    $icon = [System.Drawing.Icon]::ExtractAssociatedIcon($ExePath)
    if ($null -eq $icon) { throw ('无法从产物提取图标：' + $ExePath) }
    try {
        $bmp = $icon.ToBitmap()
        try {
            $bmp.Save($IconPng, [System.Drawing.Imaging.ImageFormat]::Png)
        }
        finally {
            $bmp.Dispose()
        }
        Write-Log ('    图标提取     ' + $icon.Width + 'x' + $icon.Height + ' 可解码，已导出 ' + (Split-Path -Leaf $IconPng) + '   [OK]')
    }
    finally {
        $icon.Dispose()
    }

    $hash = (Get-FileHash -LiteralPath $ExePath -Algorithm SHA256).Hash
    $size = (Get-Item -LiteralPath $ExePath).Length
    Write-Log ('    文件大小     ' + $size + ' 字节')
    Write-Log ('    SHA256       ' + $hash)
    return $hash
}

$exitOk = $false
try {
    Write-Log 'MythLite 构建开始'
    Write-Log ('    源码目录   ' + $appDir)
    Write-Log ('    输出目录   ' + $BuildDir)
    Write-Log ('    编译器     ' + $csc)

    $required = @(
        $csc,
        $lhmDll,
        (Join-Path $libDir 'HidSharp.dll'),
        (Join-Path $appDir 'MythLite.cs'),
        (Join-Path $appDir 'UsbDisplay.cs'),
        (Join-Path $appDir 'MythLiteConfig.cs'),
        (Join-Path $appDir 'app.manifest'),
        (Join-Path $iconDir 'MakeIcon.cs'),
        (Join-Path $resDir 'VersionTool.cs'),
        (Join-Path $resDir 'AppVersion.resx'),
        (Join-Path $resDir 'AppVersion.Config.resx'),
        (Join-Path $appDir 'README.txt')
    )
    foreach ($item in $required) {
        if (-not (Test-Path -LiteralPath $item)) { throw ('缺少输入文件：' + $item) }
    }
    Write-Log ('    LHM 版本   ' + [System.Reflection.AssemblyName]::GetAssemblyName($lhmDll).Version)

    # 脚本可解析性检查：PowerShell 5.1 读无 BOM 的 UTF-8 脚本按 ANSI 解码，中文注释里的
    # 字节会把引号配对搞坏，脚本要到运行那一刻才报错。这里在构建阶段就拦住，
    # 并要求这些脚本一律存成带 BOM 的 UTF-8。
    foreach ($ps1 in @((Join-Path $appDir 'install.ps1'), (Join-Path $appDir 'uninstall.ps1'), $MyInvocation.MyCommand.Path)) {
        if (-not (Test-Path -LiteralPath $ps1)) { continue }
        $bytes = [System.IO.File]::ReadAllBytes($ps1)
        if ($bytes.Length -lt 3 -or $bytes[0] -ne 0xEF -or $bytes[1] -ne 0xBB -or $bytes[2] -ne 0xBF) {
            throw ('脚本必须存为带 BOM 的 UTF-8，否则 PowerShell 5.1 按 ANSI 解码会解析失败：' + $ps1)
        }
        $tokens = $null
        $parseErrors = $null
        [void][System.Management.Automation.Language.Parser]::ParseFile($ps1, [ref]$tokens, [ref]$parseErrors)
        if ($parseErrors.Count -gt 0) {
            throw ('脚本解析失败 ' + $ps1 + '：' + (($parseErrors | ForEach-Object { $_.Message }) -join '; '))
        }
        Write-Log ('    脚本检查通过（带 BOM 且可解析）' + (Split-Path -Leaf $ps1))
    }

    if (-not (Test-Path -LiteralPath $BuildDir)) {
        [void](New-Item -ItemType Directory -Path $BuildDir)
        Write-Log ('    创建输出目录 ' + $BuildDir)
    }

    $appExe = Join-Path $BuildDir 'MythLite.exe'
    $cfgExe = Join-Path $BuildDir 'MythLiteConfig.exe'
    foreach ($old in @($appExe, $cfgExe)) {
        if (Test-Path -LiteralPath $old) { Remove-Item -LiteralPath $old -Force }
    }

    # 步骤 1：应用图标
    Write-Log '步骤 1/6 生成应用图标'
    $iconToolSrc = Join-Path $iconDir 'MakeIcon.cs'
    $iconToolExe = Join-Path $iconDir 'MakeIcon.exe'
    $iconPath = Join-Path $iconDir 'MythLite.ico'
    $needIconTool = (-not (Test-Path -LiteralPath $iconToolExe)) -or
                     ((Get-Item -LiteralPath $iconToolExe).LastWriteTime -lt (Get-Item -LiteralPath $iconToolSrc).LastWriteTime)
    if ($needIconTool) {
        $src = $iconToolSrc
        $out = $iconToolExe
        Invoke-Compiler -Description '图标生成工具 MakeIcon' -Arguments @(
            '/nologo', '/target:exe', '/platform:x64', '/codepage:65001', '/optimize+',
            "/out:$out", $src)
    }
    $needIcon = (-not (Test-Path -LiteralPath $iconPath)) -or
                ((Get-Item -LiteralPath $iconPath).LastWriteTime -lt (Get-Item -LiteralPath $iconToolExe).LastWriteTime)
    if ($needIcon) {
        $toolOutput = & $iconToolExe $iconPath 2>&1
        foreach ($line in $toolOutput) { Write-Log ('    icon> ' + $line) 'ICON' }
        if ($LASTEXITCODE -ne 0) { throw ('图标生成失败，退出码 ' + $LASTEXITCODE) }
    }
    Write-Log ('    图标文件   ' + $iconPath + '（' + (Get-Item -LiteralPath $iconPath).Length + ' 字节）')

    # 步骤 2：版本资源
    Write-Log '步骤 2/6 生成版本资源'
    $versionToolSrc = Join-Path $resDir 'VersionTool.cs'
    $versionToolExe = Join-Path $BuildDir 'VersionTool.exe'
    $src = $versionToolSrc
    $out = $versionToolExe
    Invoke-Compiler -Description '版本资源工具 VersionTool' -Arguments @(
        '/nologo', '/target:exe', '/platform:x64', '/codepage:65001', '/optimize+',
        '/r:System.Windows.Forms.dll', "/out:$out", $src)

    $appResx = Join-Path $resDir 'AppVersion.resx'
    $cfgResx = Join-Path $resDir 'AppVersion.Config.resx'
    foreach ($pair in @(@($appResx, 'AppVersion'), @($cfgResx, 'AppVersion.Config'))) {
        $resxFile = $pair[0]
        $baseName = $pair[1]
        $toolOutput = & $versionToolExe gen $resxFile $BuildDir $baseName 2>&1
        foreach ($line in $toolOutput) { Write-Log ('    version> ' + $line) 'VERSION' }
        if ($LASTEXITCODE -ne 0) { throw ('版本资源生成失败，退出码 ' + $LASTEXITCODE) }
    }

    # 步骤 3：编译主程序
    Write-Log '步骤 3/6 编译 MythLite.exe'
    $src = Join-Path $appDir 'MythLite.cs'
    $usb = Join-Path $appDir 'UsbDisplay.cs'
    $asmSrc = Join-Path $BuildDir 'AppVersion.Assembly.cs'
    $resFile = Join-Path $BuildDir 'AppVersion.resources'
    $out = $appExe
    Invoke-Compiler -Description 'MythLite.exe' -Arguments @(
        '/nologo', '/target:winexe', '/platform:x64', '/codepage:65001', '/optimize+',
        "/out:$out", "/win32icon:$iconPath", "/resource:$resFile",
        "/r:$lhmDll", '/r:System.Management.dll', '/r:System.ServiceProcess.dll',
        $asmSrc, $src, $usb)

    # 步骤 4：编译配置程序
    Write-Log '步骤 4/6 编译 MythLiteConfig.exe'
    $cfgSrc = Join-Path $appDir 'MythLiteConfig.cs'
    $cfgAsm = Join-Path $BuildDir 'AppVersion.Config.Assembly.cs'
    $cfgRes = Join-Path $BuildDir 'AppVersion.Config.resources'
    $manifest = Join-Path $appDir 'app.manifest'
    $out = $cfgExe
    Invoke-Compiler -Description 'MythLiteConfig.exe' -Arguments @(
        '/nologo', '/target:winexe', '/platform:x64', '/codepage:65001', '/optimize+',
        "/out:$out", "/win32icon:$iconPath", "/resource:$cfgRes", "/win32manifest:$manifest",
        '/r:System.Windows.Forms.dll', '/r:System.Drawing.dll',
        $cfgAsm, $cfgSrc)

    # 步骤 5：写入精确版本资源并校验
    Write-Log '步骤 5/6 写入原生版本资源并校验'
    foreach ($pair in @(@($appExe, 'AppVersion.vinfo'), @($cfgExe, 'AppVersion.Config.vinfo'))) {
        $target = $pair[0]
        $vinfo = Join-Path $BuildDir $pair[1]
        $toolOutput = & $versionToolExe apply $target $vinfo 2>&1
        foreach ($line in $toolOutput) { Write-Log ('    version> ' + $line) 'VERSION' }
        if ($LASTEXITCODE -ne 0) { throw ('版本资源写入失败，退出码 ' + $LASTEXITCODE) }
    }

    # 运行期依赖要整套拷过去：LHM 在开启主板与控制器组时会用到 HidSharp，只拷一个 dll 的话
    # 产物一启动就在 Computer.Open() 阶段因缺程序集崩溃
    Get-ChildItem -LiteralPath $libDir -Filter '*.dll' | ForEach-Object {
        Copy-Item -LiteralPath $_.FullName -Destination (Join-Path $BuildDir $_.Name) -Force
    }
    Write-Log ('    复制运行时依赖 ' + @(Get-ChildItem -LiteralPath $libDir -Filter '*.dll').Count + ' 个 dll')

    # 步骤 6：部署说明随产物一起走
    # 部署目录里的 README.txt 以前靠人工同步，源码改了说明不会跟着变。这里让构建把工作
    # 副本里的那一份拷进输出目录并核对哈希，部署时整目录拷过去就不会带旧文案回来。
    Write-Log '步骤 6/6 复制部署说明'
    $readmeSrc = Join-Path $appDir 'README.txt'
    $readmeOut = Join-Path $BuildDir 'README.txt'
    Copy-Item -LiteralPath $readmeSrc -Destination $readmeOut -Force
    $readmeSrcHash = (Get-FileHash -LiteralPath $readmeSrc -Algorithm SHA256).Hash
    $readmeOutHash = (Get-FileHash -LiteralPath $readmeOut -Algorithm SHA256).Hash
    if ($readmeSrcHash -ne $readmeOutHash) {
        throw ('部署说明复制后哈希不一致：' + $readmeSrc + ' -> ' + $readmeOut)
    }
    Write-Log ('    部署说明   ' + $readmeOut + '（' + (Get-Item -LiteralPath $readmeOut).Length + ' 字节，SHA256 ' + $readmeOutHash + '）')

    $appExpected = Read-VersionData -ResxPath $appResx
    $cfgExpected = Read-VersionData -ResxPath $cfgResx
    $appHash = Test-Artifact -ExePath $appExe -Expected $appExpected -IconPng (Join-Path $BuildDir 'MythLite.icon.png')
    $cfgHash = Test-Artifact -ExePath $cfgExe -Expected $cfgExpected -IconPng (Join-Path $BuildDir 'MythLiteConfig.icon.png')

    # 回归断言：跑一次预览，确认运行过程不落地内核驱动、不新增 R0* 驱动服务
    # 这一条把本轮的核心结论固化进构建，挡住任何让驱动重新出现的改动
    Write-Log '回归断言：运行不落地内核驱动'
    $probeDir = Join-Path $BuildDir 'regress'
    if (Test-Path -LiteralPath $probeDir) { Remove-Item -LiteralPath $probeDir -Recurse -Force }
    New-Item -ItemType Directory -Force -Path $probeDir | Out-Null
    Copy-Item -LiteralPath $appExe -Destination (Join-Path $probeDir 'MythLite.exe') -Force
    Get-ChildItem -LiteralPath $libDir -Filter '*.dll' | ForEach-Object {
        Copy-Item -LiteralPath $_.FullName -Destination (Join-Path $probeDir $_.Name) -Force
    }
    $beforeSvc = @(Get-CimInstance Win32_SystemDriver -ErrorAction SilentlyContinue | Where-Object { $_.Name -like 'R0*' } | ForEach-Object { $_.Name + '|' + $_.State + '|' + $_.PathName })
    $probe = Start-Process -FilePath (Join-Path $probeDir 'MythLite.exe') -ArgumentList '--preview' -WorkingDirectory $probeDir -WindowStyle Hidden -Wait -PassThru
    if ($probe.ExitCode -ne 0) {
        throw ('回归断言失败：预览进程退出码 ' + $probe.ExitCode)
    }
    $sysLeft = @(Get-ChildItem -LiteralPath $probeDir -Filter '*.sys' -Recurse -ErrorAction SilentlyContinue)
    $tempSys = @(Get-ChildItem -LiteralPath $env:TEMP -Filter 'WinRing0*.sys' -ErrorAction SilentlyContinue)
    $afterSvc = @(Get-CimInstance Win32_SystemDriver -ErrorAction SilentlyContinue | Where-Object { $_.Name -like 'R0*' } | ForEach-Object { $_.Name + '|' + $_.State + '|' + $_.PathName })
    $changedSvc = @($afterSvc | Where-Object { $beforeSvc -notcontains $_ })
    if ($sysLeft.Count -gt 0) {
        throw ('回归断言失败：运行后落地了内核驱动文件 ' + (($sysLeft | ForEach-Object { $_.Name }) -join ', '))
    }
    if ($tempSys.Count -gt 0) {
        throw ('回归断言失败：临时目录出现了 WinRing0 驱动文件 ' + (($tempSys | ForEach-Object { $_.Name }) -join ', '))
    }
    if ($changedSvc.Count -gt 0) {
        throw ('回归断言失败：驱动服务发生变化 ' + ($changedSvc -join ' ; '))
    }
    $removedSvc = @($beforeSvc | Where-Object { $afterSvc -notcontains $_ })
    if ($removedSvc.Count -gt 0) {
        throw ('回归断言失败：驱动服务在运行期间消失 ' + ($removedSvc -join ' ; '))
    }
    Write-Log ('    回归断言通过：无 .sys 落地、无新增驱动服务（预览退出码 ' + $probe.ExitCode + '）')
    Write-Log ('产物 MythLite.exe       SHA256 ' + $appHash)
    Write-Log ('产物 MythLiteConfig.exe SHA256 ' + $cfgHash)
    Write-Log 'MythLite 构建成功'
    $exitOk = $true
}
catch {
    Write-Log $_.Exception.Message 'ERROR'
    Write-Log $_.ScriptStackTrace 'ERROR'
    $exitOk = $false
}
finally {
    Save-Log
}

if (-not $exitOk) { exit 1 }
exit 0
