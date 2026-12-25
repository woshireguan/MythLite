$ErrorActionPreference = 'Stop'

# 需要管理员权限：清理旧驱动服务与注册 SYSTEM 计划任务都要管理员权限，
# 先查清楚再动手，否则清理失败会被静默吞掉，使用者只看到后面注册任务报错
$isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
if (-not $isAdmin) {
    Write-Host '需要管理员权限：请以管理员身份打开 PowerShell 后再执行本脚本。'
    exit 1
}

$root = Split-Path -Parent $MyInvocation.MyCommand.Path
$exe = Join-Path $root 'MythLite.exe'

# 清理旧版本遗留物：旧版会随 LibreHardwareMonitor 自动安装 WinRing0 内核驱动并注册为
# R0<程序名> 服务，杀软按易受攻击驱动报它。升级时把旧的服务项与驱动文件清掉。
foreach ($oldSvc in @('R0MythLite')) {
    if (Get-Service -Name $oldSvc -ErrorAction SilentlyContinue) {
        Stop-Service -Name $oldSvc -Force -ErrorAction SilentlyContinue
        & sc.exe delete $oldSvc | Out-Null
        $rc = $LASTEXITCODE
        if ($rc -eq 0) {
            Write-Host ('Removed old driver service: ' + $oldSvc + '（服务项已删除，已经加载进内核的驱动要重启系统后才卸载）')
        } elseif ($rc -eq 1072) {
            Write-Host ('Driver service already marked for deletion: ' + $oldSvc + '（服务项已删除，已经加载进内核的驱动要重启系统后才卸载）')
        } elseif ($rc -eq 1060) {
            Write-Host ('Driver service not present: ' + $oldSvc)
        } else {
            Write-Host ('Failed to delete driver service: ' + $oldSvc + '（sc.exe 退出码 ' + $rc + '，请以管理员权限重跑一次）')
        }
    }
}
$oldSys = Join-Path $root 'MythLite.sys'
if (Test-Path -LiteralPath $oldSys) {
    try { Remove-Item -LiteralPath $oldSys -Force -ErrorAction Stop } catch { }
    if (Test-Path -LiteralPath $oldSys) {
        Write-Host 'Leftover MythLite.sys is still there (可能还被已加载的驱动占用，重启后再跑一次本脚本)'
    } else {
        Write-Host 'Removed leftover MythLite.sys'
    }
}

$action = New-ScheduledTaskAction -Execute $exe -WorkingDirectory $root
$boot = New-ScheduledTaskTrigger -AtStartup
$repeat = New-ScheduledTaskTrigger -Once -At (Get-Date).AddMinutes(1) `
    -RepetitionInterval (New-TimeSpan -Minutes 1) `
    -RepetitionDuration ([TimeSpan]::FromDays(3650))
$settings = New-ScheduledTaskSettingsSet `
    -AllowStartIfOnBatteries `
    -DontStopIfGoingOnBatteries `
    -ExecutionTimeLimit ([TimeSpan]::Zero) `
    -RestartCount 3 `
    -RestartInterval (New-TimeSpan -Minutes 1) `
    -MultipleInstances IgnoreNew `
    -StartWhenAvailable
$principal = New-ScheduledTaskPrincipal -UserId 'SYSTEM' -LogonType ServiceAccount -RunLevel Highest

Register-ScheduledTask -TaskName 'MythLite' -Action $action -Trigger @($boot, $repeat) -Settings $settings -Principal $principal -Force | Out-Null

$vendor = Get-ScheduledTask -TaskName 'Myth.Cool' -ErrorAction SilentlyContinue
if ($vendor) { Disable-ScheduledTask -TaskName 'Myth.Cool' | Out-Null }

$ws = New-Object -ComObject WScript.Shell
$sm = Join-Path $env:ProgramData 'Microsoft\Windows\Start Menu\Programs\MythLite 配置.lnk'
$lnk = $ws.CreateShortcut($sm)
$lnk.TargetPath = Join-Path $root 'MythLiteConfig.exe'
$lnk.WorkingDirectory = $root
$lnk.Description = 'MythLite 显示配置'
$lnk.Save()

$desk = Join-Path $env:PUBLIC 'Desktop\MythLite 配置.lnk'
$lnk2 = $ws.CreateShortcut($desk)
$lnk2.TargetPath = Join-Path $root 'MythLiteConfig.exe'
$lnk2.WorkingDirectory = $root
$lnk2.Description = 'MythLite 显示配置'
$lnk2.Save()

Get-Process MythLite -ErrorAction SilentlyContinue | Stop-Process -Force
Get-CimInstance Win32_Process -Filter "Name='node.exe'" | Where-Object { $_.CommandLine -match [regex]::Escape($root) } | ForEach-Object {
    Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue
}
Start-Sleep -Seconds 2
Start-ScheduledTask -TaskName 'MythLite'

Write-Host 'MythLite installed and started.'
Write-Host ('Task: ' + (Get-ScheduledTask -TaskName 'MythLite').State)
Write-Host ('Vendor task Myth.Cool: ' + (Get-ScheduledTask -TaskName 'Myth.Cool' -ErrorAction SilentlyContinue).State)
