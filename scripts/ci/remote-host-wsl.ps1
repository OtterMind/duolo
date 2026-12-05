# The standalone Linux duolo in a real WSL distro, exactly as the desktop runs it: detected from the registry,
# installed through wsl.exe, served, driven and disconnected (crates/duolo-host/tests/remote_host.rs).
#
#   pwsh scripts/ci/remote-host-wsl.ps1 -Archive target\remote-host\duolo-linux.tar.gz [-Distro Ubuntu] [-WslVersion 2]
#
# Without -Distro it uses the default distro. With -WslVersion the test also checks the version Duolo detects.
param(
    [Parameter(Mandatory = $true)][string]$Archive,
    [string]$Distro,
    [string]$WslVersion
)
$ErrorActionPreference = 'Stop'
# wsl.exe's own output in UTF-8, not UTF-16.
$env:WSL_UTF8 = '1'

$Archive = (Resolve-Path $Archive).Path
Write-Host "archive: $Archive ($((Get-Item $Archive).Length) bytes)"
Write-Host '== wsl --version'
wsl.exe --version
Write-Host '== wsl --list --verbose'
wsl.exe --list --verbose
Write-Host '== registry'
Get-ChildItem 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Lxss' -ErrorAction SilentlyContinue |
    ForEach-Object { Get-ItemProperty $_.PSPath | Select-Object DistributionName, Version, State } | Format-Table
foreach ($service in 'WslService', 'LxssManager') {
    $found = Test-Path "HKLM:\SYSTEM\CurrentControlSet\Services\$service"
    Write-Host "service ${service}: $found"
}

if (-not $Distro) {
    # The name a distro is registered under isn't always the one it was installed as (Ubuntu-22.04 -> Ubuntu).
    $lxss = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Lxss'
    $default = (Get-ItemProperty $lxss).DefaultDistribution
    $Distro = (Get-ItemProperty "$lxss\$default").DistributionName
    Write-Host "default distro: $Distro"
}

$env:DUOLO_TEST_WSL_DISTRO = $Distro
$env:DUOLO_TEST_WSL_VERSION = $WslVersion
$env:DUOLO_TEST_ARCHIVE = $Archive
# What the desktop installs from for a build that isn't released.
$env:DUOLO_WSL_ARCHIVE = $Archive
$started = Get-Date
cargo test --locked -p duolo-host --test remote_host installs_and_serves_in_wsl -- --ignored --exact --nocapture
$code = $LASTEXITCODE
$seconds = [int]((Get-Date) - $started).TotalSeconds

$result = if ($code -eq 0) { 'ok' } else { 'FAILED' }
if ($env:GITHUB_STEP_SUMMARY) {
    "### Remote host in WSL $WslVersion`n| distro | detect + install + serve + disconnect | time |`n|---|---|---|`n| $Distro | $result | ${seconds}s |" |
        Out-File -Append -Encoding utf8 $env:GITHUB_STEP_SUMMARY
}
exit $code
