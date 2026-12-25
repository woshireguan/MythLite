param(
    [string]$InstallDir = 'C:\MythLite\rust',
    [string]$TaskName = 'MythLite Rust',
    [string]$StageDir = '',
    [switch]$SkipBuild
)

# 安装 Rust 版为开机自启动：先构建到仓库根 dist 暂存目录（可用 -StageDir 指定），构建通过后再替换安装目录并注册 SYSTEM 计划任务。
# 任务定义自带 BootTrigger 与每分钟重复触发器，不依赖其他任务作为回退落点。

$ErrorActionPreference = 'Stop'

$ws = $PSScriptRoot
if ([string]::IsNullOrWhiteSpace($StageDir)) { $StageDir = Join-Path (Split-Path $ws -Parent) 'dist' }

$identity = [System.Security.Principal.WindowsIdentity]::GetCurrent()
$principal = New-Object System.Security.Principal.WindowsPrincipal($identity)
if (-not $principal.IsInRole([System.Security.Principal.WindowsBuiltInRole]::Administrator)) {
    throw '需要管理员权限：请以管理员身份运行本脚本'
}

$exe = Join-Path $InstallDir 'mythlite.exe'
$logFile = Join-Path $InstallDir 'logs\mythlite.log'

# 构建到暂存目录：构建失败时线上目录与计划任务都没有被动过。
$buildArgs = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', (Join-Path $ws 'build.ps1'), '-OutDir', $StageDir)
if ($SkipBuild) { $buildArgs += '-SkipBuild' }
$buildPreference = $ErrorActionPreference
$ErrorActionPreference = 'Continue'
$buildOutput = & powershell.exe @buildArgs 2>&1
$buildExit = $LASTEXITCODE
$ErrorActionPreference = $buildPreference
foreach ($line in $buildOutput) { Write-Output ($line.ToString()) }
if ($buildExit -ne 0) { throw '构建或组装失败，线上目录与计划任务未改动' }
foreach ($required in @((Join-Path $StageDir 'mythlite.exe'), (Join-Path $StageDir 'mythlite-config.exe'), (Join-Path $StageDir 'config.json'), (Join-Path $StageDir 'fonts'), (Join-Path $StageDir 'modules'))) {
    if (-not (Test-Path -LiteralPath $required)) { throw ('暂存目录缺少 ' + $required) }
}

# 先停掉并注销旧任务，避免复制文件期间每分钟触发器又拉起旧进程。
$existing = Get-ScheduledTask -TaskName $TaskName -ErrorAction SilentlyContinue
if ($null -ne $existing) {
    Stop-ScheduledTask -TaskName $TaskName -ErrorAction SilentlyContinue
    Unregister-ScheduledTask -TaskName $TaskName -Confirm:$false
    Write-Output ('旧计划任务 ' + $TaskName + ' 已停止并注销')
}

# 结束安装目录下的进程，否则 mythlite.exe 被占用无法覆盖。
$stale = Get-CimInstance Win32_Process | Where-Object {
    $_.ExecutablePath -and $_.ExecutablePath.StartsWith($InstallDir, [System.StringComparison]::OrdinalIgnoreCase)
}
foreach ($p in $stale) {
    Write-Output ('结束旧进程 pid=' + $p.ProcessId + ' name=' + $p.Name)
    Stop-Process -Id $p.ProcessId -Force -ErrorAction Ignore
}
if ($null -ne $stale) { Start-Sleep -Seconds 3 }
$left = Get-CimInstance Win32_Process | Where-Object {
    $_.ExecutablePath -and $_.ExecutablePath.StartsWith($InstallDir, [System.StringComparison]::OrdinalIgnoreCase)
}
if ($null -ne $left) {
    throw ('安装目录下还有进程没结束：pid=' + (($left | ForEach-Object { $_.ProcessId }) -join ',') + '，先手动结束再装')
}

# 只复制运行需要的文件：主程序、配置、字体、驱动模块；日志目录保留。
if (-not (Test-Path -LiteralPath $InstallDir)) { New-Item -ItemType Directory -Path $InstallDir | Out-Null }
foreach ($sub in @('fonts', 'modules', 'logs')) {
    $d = Join-Path $InstallDir $sub
    if (-not (Test-Path -LiteralPath $d)) { New-Item -ItemType Directory -Path $d | Out-Null }
}
Copy-Item -LiteralPath (Join-Path $StageDir 'mythlite.exe') -Destination $exe -Force
Copy-Item -LiteralPath (Join-Path $StageDir 'mythlite-config.exe') -Destination (Join-Path $InstallDir 'mythlite-config.exe') -Force
Copy-Item -LiteralPath (Join-Path $StageDir 'config.json') -Destination (Join-Path $InstallDir 'config.json') -Force
Get-ChildItem -LiteralPath (Join-Path $StageDir 'fonts') -File -Filter '*.ttf' | ForEach-Object {
    Copy-Item -LiteralPath $_.FullName -Destination (Join-Path (Join-Path $InstallDir 'fonts') $_.Name) -Force
}
Get-ChildItem -LiteralPath (Join-Path $StageDir 'modules') -File | ForEach-Object {
    Copy-Item -LiteralPath $_.FullName -Destination (Join-Path (Join-Path $InstallDir 'modules') $_.Name) -Force
}
if (-not (Test-Path -LiteralPath $exe)) { throw ('找不到 ' + $exe) }

# 计划任务定义：SYSTEM 最高权限，开机触发 + 每分钟重复触发，忽略新实例，失败重试三次。
$startBoundary = (Get-Date).AddMinutes(2).ToString('yyyy-MM-ddTHH:mm:sszzz')
$xmlTemplate = @'
<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.3" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <URI>__URI__</URI>
  </RegistrationInfo>
  <Principals>
    <Principal id="Author">
      <UserId>S-1-5-18</UserId>
      <RunLevel>HighestAvailable</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <Enabled>true</Enabled>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <RestartOnFailure>
      <Count>3</Count>
      <Interval>PT1M</Interval>
    </RestartOnFailure>
    <StartWhenAvailable>true</StartWhenAvailable>
    <IdleSettings>
      <Duration>PT10M</Duration>
      <WaitTimeout>PT1H</WaitTimeout>
      <StopOnIdleEnd>true</StopOnIdleEnd>
      <RestartOnIdle>false</RestartOnIdle>
    </IdleSettings>
    <UseUnifiedSchedulingEngine>true</UseUnifiedSchedulingEngine>
  </Settings>
  <Triggers>
    <BootTrigger />
    <TimeTrigger>
      <StartBoundary>__START__</StartBoundary>
      <Repetition>
        <Interval>PT1M</Interval>
        <Duration>P3650D</Duration>
        <StopAtDurationEnd>true</StopAtDurationEnd>
      </Repetition>
    </TimeTrigger>
  </Triggers>
  <Actions Context="Author">
    <Exec>
      <Command>__EXE__</Command>
      <WorkingDirectory>__DIR__</WorkingDirectory>
    </Exec>
  </Actions>
</Task>
'@
$xml = $xmlTemplate.Replace('__URI__', ('\' + $TaskName)).Replace('__START__', $startBoundary).Replace('__EXE__', $exe).Replace('__DIR__', $InstallDir)
Register-ScheduledTask -TaskName $TaskName -Xml $xml -Force | Out-Null
Enable-ScheduledTask -TaskName $TaskName | Out-Null
$registered = Get-ScheduledTask -TaskName $TaskName -ErrorAction SilentlyContinue
if ($null -eq $registered) { throw ('注册后查不到任务 ' + $TaskName) }
if ($registered.State -eq 'Disabled') { throw ('任务 ' + $TaskName + ' 注册后仍是禁用状态') }
Write-Output ('计划任务 ' + $TaskName + ' 已注册并启用')

# 记下启动前日志长度，只认这之后新写入且帧数大于零的推帧行。
$logOffset = 0
if (Test-Path -LiteralPath $logFile) { $logOffset = (Get-Item -LiteralPath $logFile).Length }
function Find-FrameLine([string]$Path, [long]$Offset) {
    $info = Get-Item -LiteralPath $Path
    $from = $Offset
    if ($info.Length -lt $from) { $from = 0 }
    $stream = [System.IO.File]::Open($Path, [System.IO.FileMode]::Open, [System.IO.FileAccess]::Read, [System.IO.FileShare]::ReadWrite)
    $null = $stream.Seek($from, [System.IO.SeekOrigin]::Begin)
    $reader = New-Object System.IO.StreamReader($stream, [System.Text.Encoding]::UTF8)
    $text = $reader.ReadToEnd()
    $reader.Close()
    $stream.Close()
    $found = $null
    foreach ($line in ($text -split '\r?\n')) {
        if ($line -match '^\d{2}:\d{2}:\d{2}\.\d{3} usb \S+ (\d+) ' -and [int]$Matches[1] -gt 0) { $found = $line }
    }
    return $found
}

Start-ScheduledTask -TaskName $TaskName
$deadline = (Get-Date).AddSeconds(180)
$frameLine = $null
while ((Get-Date) -lt $deadline) {
    if (Test-Path -LiteralPath $logFile) {
        $frameLine = Find-FrameLine $logFile $logOffset
        if ($null -ne $frameLine) { break }
    }
    Start-Sleep -Seconds 5
}
Get-ScheduledTask -TaskName $TaskName | Select-Object TaskName, State | Format-List

$run = Get-CimInstance Win32_Process | Where-Object {
    $_.ExecutablePath -and $_.ExecutablePath.StartsWith($InstallDir, [System.StringComparison]::OrdinalIgnoreCase)
}
if ($null -eq $run) { throw '安装目录下没有进程在跑' }
if (-not (Test-Path -LiteralPath $logFile)) { throw ('没有生成日志 ' + $logFile) }
if ($null -eq $frameLine) { throw '等到 180 秒上限，日志里仍没有启动之后、帧数大于零的推帧统计行' }
Write-Output ('安装目录 ' + $InstallDir)
Write-Output ('推帧进程 pid=' + (($run | ForEach-Object { $_.ProcessId }) -join ','))
Write-Output ('取证行 ' + $frameLine)
