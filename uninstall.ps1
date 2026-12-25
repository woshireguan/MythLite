$ErrorActionPreference = 'Continue'

# 同样需要管理员权限：停计划任务、删服务项都要管理员权限
$isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
if (-not $isAdmin) {
    Write-Host '需要管理员权限：请以管理员身份打开 PowerShell 后再执行本脚本。'
    exit 1
}

$root = Split-Path -Parent $MyInvocation.MyCommand.Path

Get-ScheduledTask -TaskName 'MythLite' -ErrorAction SilentlyContinue | Stop-ScheduledTask -ErrorAction SilentlyContinue
Unregister-ScheduledTask -TaskName 'MythLite' -Confirm:$false -ErrorAction SilentlyContinue

Get-Process MythLite -ErrorAction SilentlyContinue | Stop-Process -Force
Get-CimInstance Win32_Process -Filter "Name='node.exe'" | Where-Object { $_.CommandLine -match [regex]::Escape($root) } | ForEach-Object {
    Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue
}

if (Get-ScheduledTask -TaskName 'Myth.Cool' -ErrorAction SilentlyContinue) {
    Enable-ScheduledTask -TaskName 'Myth.Cool' | Out-Null
}

Remove-Item (Join-Path $env:ProgramData 'Microsoft\Windows\Start Menu\Programs\MythLite 配置.lnk') -Force -ErrorAction SilentlyContinue
Remove-Item (Join-Path $env:PUBLIC 'Desktop\MythLite 配置.lnk') -Force -ErrorAction SilentlyContinue

# 与 install.ps1 对称：清掉旧版留下的驱动服务与驱动文件，
# 退回厂商软件后机器上不留易受攻击驱动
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
        Write-Host 'Leftover MythLite.sys is still there (可能还被已加载的驱动占用，重启后再清理)'
    } else {
        Write-Host 'Removed leftover MythLite.sys'
    }
}

Write-Host 'MythLite removed. Vendor task Myth.Cool re-enabled.'
