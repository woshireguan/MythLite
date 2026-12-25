# Rust 版构建与暂存目录组装：默认输出到仓库根 dist（可用 -OutDir 指定），不动线上目录
param(
    [string]$OutDir = '',
    [string]$TargetDir = '',
    [switch]$SkipBuild
)
$ErrorActionPreference = 'Stop'
$ws = $PSScriptRoot
if ([string]::IsNullOrWhiteSpace($OutDir)) { $OutDir = Join-Path (Split-Path $ws -Parent) 'dist' }
if ([string]::IsNullOrWhiteSpace($TargetDir)) { $TargetDir = Join-Path $ws 'target' }
if (-not $SkipBuild -and $null -eq (Get-Command cargo -ErrorAction SilentlyContinue)) {
    throw '找不到 cargo：先把 Rust 工具链加入 PATH'
}
$env:CARGO_TARGET_DIR = $TargetDir

$fontDir = Join-Path $ws 'assets\fonts'
$cfgSrc = Join-Path $ws 'config.json'
if (-not (Test-Path -LiteralPath $fontDir)) { throw ('找不到字体目录 ' + $fontDir) }
if (-not (Test-Path -LiteralPath $cfgSrc)) { throw ('找不到配置源 ' + $cfgSrc) }

if (-not $SkipBuild) {
    Push-Location $ws
    cargo build --release -p mythlite
    if ($LASTEXITCODE -ne 0) { Pop-Location; throw '主程序构建失败' }
    Pop-Location
}

$exe = Join-Path $TargetDir 'release\mythlite.exe'
$configExe = Join-Path $TargetDir 'release\mythlite-config.exe'
if (-not (Test-Path -LiteralPath $exe)) { throw ('找不到产物 ' + $exe) }
if (-not (Test-Path -LiteralPath $configExe)) { throw ('找不到配置程序产物 ' + $configExe) }

foreach ($d in @($OutDir, (Join-Path $OutDir 'fonts'), (Join-Path $OutDir 'modules'), (Join-Path $OutDir 'logs'))) {
    if (-not (Test-Path -LiteralPath $d)) { New-Item -ItemType Directory -Path $d | Out-Null }
}
Copy-Item -LiteralPath $exe -Destination (Join-Path $OutDir 'mythlite.exe') -Force
Copy-Item -LiteralPath $configExe -Destination (Join-Path $OutDir 'mythlite-config.exe') -Force
Get-ChildItem -LiteralPath (Join-Path $ws 'modules') -File | ForEach-Object {
    Copy-Item -LiteralPath $_.FullName -Destination (Join-Path (Join-Path $OutDir 'modules') $_.Name) -Force
}
Get-ChildItem -LiteralPath $fontDir -Filter '*.ttf' | ForEach-Object {
    Copy-Item -LiteralPath $_.FullName -Destination (Join-Path (Join-Path $OutDir 'fonts') $_.Name) -Force
}
Copy-Item -LiteralPath $cfgSrc -Destination (Join-Path $OutDir 'config.json') -Force

$i = Get-Item -LiteralPath (Join-Path $OutDir 'mythlite.exe')
Write-Output ('产物 ' + $i.FullName + ' ' + [math]::Round($i.Length / 1MB, 2) + ' MB (' + $i.Length + ' 字节) SHA256 ' + (Get-FileHash -LiteralPath $i.FullName -Algorithm SHA256).Hash)
$sum = (Get-ChildItem -LiteralPath $OutDir -Recurse -File | Measure-Object -Property Length -Sum).Sum
Write-Output ('暂存目录总体积 ' + [math]::Round($sum / 1MB, 2) + ' MB (' + $sum + ' 字节)')
