param(
    [string]$TaskName = 'MythLite Rust',
    [string]$InstallDir = 'C:\MythLite\rust'
)

# 停止并注销 Rust 版计划任务，结束安装目录下的进程；安装目录文件保留。
# 机器上已没有旧版程序，本脚本不再恢复其他计划任务。

$ErrorActionPreference = 'Stop'

$identity = [System.Security.Principal.WindowsIdentity]::GetCurrent()
$principal = New-Object System.Security.Principal.WindowsPrincipal($identity)
if (-not $principal.IsInRole([System.Security.Principal.WindowsBuiltInRole]::Administrator)) {
    throw '需要管理员权限：请以管理员身份运行本脚本'
}

$task = Get-ScheduledTask -TaskName $TaskName -ErrorAction SilentlyContinue
if ($null -ne $task) {
    Stop-ScheduledTask -TaskName $TaskName -ErrorAction SilentlyContinue
    Unregister-ScheduledTask -TaskName $TaskName -Confirm:$false
    Write-Output ('计划任务 ' + $TaskName + ' 已删除')
} else {
    Write-Output ('计划任务 ' + $TaskName + ' 不存在')
}

$procs = Get-CimInstance Win32_Process | Where-Object {
    $_.ExecutablePath -and $_.ExecutablePath.StartsWith($InstallDir, [System.StringComparison]::OrdinalIgnoreCase)
}
foreach ($p in $procs) {
    Write-Output ('结束进程 pid=' + $p.ProcessId + ' name=' + $p.Name)
    Stop-Process -Id $p.ProcessId -Force -ErrorAction SilentlyContinue
}
if ($null -ne $procs) { Start-Sleep -Seconds 3 }

$left = Get-CimInstance Win32_Process | Where-Object {
    $_.ExecutablePath -and $_.ExecutablePath.StartsWith($InstallDir, [System.StringComparison]::OrdinalIgnoreCase)
}
if ($null -ne $left) {
    throw ('安装目录 ' + $InstallDir + ' 下还有进程没结束：pid=' + (($left | ForEach-Object { $_.ProcessId }) -join ',') + '，手动结束后重跑')
}
Write-Output '已停止并注销计划任务，安装目录文件保留'
