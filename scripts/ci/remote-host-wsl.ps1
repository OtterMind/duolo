# The standalone Linux duolo in real WSL distros, exactly as the desktop runs it: detected from the registry,
# installed through wsl.exe, served, driven, stopped under it and disconnected
# (crates/duolo-host/tests/remote_host.rs, the `wsl_` scenarios).
#
# The distros come from a pinned Ubuntu 24.04 WSL image checked against its SHA-256 and imported with
# `wsl --import` (as Orca's CI does), so every run starts from the same system: one named Ubuntu-24.04, and a copy
# with a non-ASCII name. Every scenario runs -Repeat times, and the job fails unless each one ran and passed every
# time (an ignored test that matches nothing "passes" with 0 tests).
#
#   pwsh scripts/ci/remote-host-wsl.ps1 -Archive target\remote-host\duolo-linux.tar.gz -WslVersion 2 -Repeat 3
param(
    [Parameter(Mandatory = $true)][string]$Archive,
    [ValidateSet('1', '2')][string]$WslVersion = '2',
    [int]$Repeat = 1,
    [string]$Logs = 'target/remote-host/logs'
)
$ErrorActionPreference = 'Stop'
# wsl.exe's own output in UTF-8 where it supports it.
$env:WSL_UTF8 = '1'
New-Item -ItemType Directory -Force $Logs | Out-Null
$Logs = (Resolve-Path $Logs).Path
$Archive = (Resolve-Path $Archive).Path
Write-Host "archive: $Archive ($((Get-Item $Archive).Length) bytes)"

function Section($title) { Write-Host "::group::$title" }
function EndSection { Write-Host '::endgroup::' }

# The WSL built into older Windows (LxssManager) ignores WSL_UTF8 and prints UTF-16: its output is read as such,
# and only its (cargo's output stays UTF-8).
$inbox = -not (Test-Path 'HKLM:\SYSTEM\CurrentControlSet\Services\WslService')
function Wsl {
    $previous = [Console]::OutputEncoding
    if ($inbox) { [Console]::OutputEncoding = [System.Text.Encoding]::Unicode }
    try { & wsl.exe @args | Write-Host } finally { [Console]::OutputEncoding = $previous }
}

Section "WSL on this runner ($(if ($inbox) { 'built into Windows' } else { 'from the Store' }))"
Wsl --version
Wsl --status
EndSection

Section 'Import the pinned Ubuntu 24.04'
$rootfs = Join-Path $env:RUNNER_TEMP 'ubuntu-24.04.wsl'
$url = 'https://releases.ubuntu.com/24.04.4/ubuntu-24.04.4-wsl-amd64.wsl'
$sha256 = '9b2f7730dc68227dd04a9f3e5eab86ad85caf556b8606ad94f1f29ff5c4fd3f5'
for ($try = 1; $try -le 3; $try++) {
    try { Invoke-WebRequest $url -OutFile $rootfs; break } catch { if ($try -eq 3) { throw }; Start-Sleep 10 }
}
if ((Get-FileHash $rootfs -Algorithm SHA256).Hash.ToLowerInvariant() -ne $sha256) { throw 'Ubuntu image checksum mismatch' }
$distro = 'Ubuntu-24.04'
Wsl --import $distro (Join-Path $env:RUNNER_TEMP 'wsl-ubuntu') $rootfs --version $WslVersion
if ($LASTEXITCODE -ne 0) { throw "wsl --import $distro failed: $LASTEXITCODE" }
Wsl --set-default $distro
wsl.exe --distribution $distro --exec /usr/bin/true
if ($LASTEXITCODE -ne 0) { throw "$distro did not start: $LASTEXITCODE" }
# A second copy with an unusual name (Orca #51540: a non-ASCII name was garbled). Current WSL refuses non-ASCII
# names ("Invalid distribution name"), so then it is the oddest name it accepts.
$odd = $null
foreach ($name in 'Übuntu-测试', 'Duolo.e2e_test-1') {
    Wsl --import $name (Join-Path $env:RUNNER_TEMP "wsl-odd-$([guid]::NewGuid())") $rootfs --version $WslVersion
    if ($LASTEXITCODE -eq 0) { $odd = $name; break }
    Write-Host "WSL refused the distro name $name ($LASTEXITCODE)"
}
if (-not $odd) { throw 'WSL refused every unusual distro name' }
Write-Host "unusual distro name: $odd"
$env:DUOLO_TEST_WSL_ODD_DISTRO = $odd
$skip = @()
Wsl --list --verbose
EndSection

Section 'What the registry says'
$lxss = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Lxss'
Get-ChildItem $lxss | ForEach-Object { Get-ItemProperty $_.PSPath } |
    Select-Object DistributionName, Version, @{ n = 'Flags'; e = { '0x{0:x}' -f $_.Flags } }, State | Format-Table | Out-String | Write-Host
foreach ($service in 'WslService', 'LxssManager') {
    Write-Host "service ${service}: $(Test-Path "HKLM:\SYSTEM\CurrentControlSet\Services\$service")"
}
EndSection

$env:DUOLO_TEST_WSL_DISTRO = $distro
$env:DUOLO_TEST_WSL_VERSION = $WslVersion
$env:DUOLO_TEST_ARCHIVE = $Archive
# What the desktop installs from for a build that isn't released.
$env:DUOLO_WSL_ARCHIVE = $Archive

cargo test --locked -p duolo-host --test remote_host --no-run
if ($LASTEXITCODE -ne 0) { throw 'the scenarios did not build' }
$listed = cargo test --locked -p duolo-host --test remote_host -- --list --ignored wsl_ @skip 2>$null
$expected = @($listed | Where-Object { $_ -match ': test$' }).Count
if ($expected -eq 0) {
    $listed | Write-Host
    throw 'no wsl_ scenarios found'
}
Write-Host "$expected scenarios, $Repeat round(s)"

$rows = @()
$failed = $false
for ($round = 1; $round -le $Repeat; $round++) {
    Section "Round $round of $Repeat"
    $log = Join-Path $Logs "wsl$WslVersion-round$round.log"
    $started = Get-Date
    cargo test --locked -p duolo-host --test remote_host -- --ignored --test-threads=1 --nocapture wsl_ @skip 2>&1 |
        ForEach-Object { "$_" } | Tee-Object -FilePath $log
    $code = $LASTEXITCODE
    $seconds = [int]((Get-Date) - $started).TotalSeconds
    $passed = 0
    $result = Select-String -Path $log -Pattern 'test result: \w+\. (\d+) passed' | Select-Object -Last 1
    if ($result) { $passed = [int]$result.Matches[0].Groups[1].Value }
    $ok = ($code -eq 0 -and $passed -eq $expected)
    if (-not $ok) {
        $failed = $true
        Write-Host "::error::WSL $WslVersion round ${round}: $passed of $expected scenarios passed"
    }
    $rows += "| $round | $passed / $expected | $(if ($ok) { 'ok' } else { 'FAILED' }) | ${seconds}s |"
    EndSection
}

# The command line on this computer with the distro as a host, as the dispatch bot uses it: `duolo status --json`
# shows the distro's project as `wsl:<distro>/…`, and a command for it runs there (crates/duolo-cli/src/hosts.rs).
Section 'The command line through WSL'
$cli = 'failed'
# When wsl.exe itself stopped answering in a round (the scenarios say so), or the last round passed nothing, WSL on
# this runner is stuck: the plain wsl.exe calls below would wait for the job's whole hour, as they once did.
$hung = Select-String -Path (Join-Path $Logs "wsl$WslVersion-round*.log") -Pattern 'wsl.exe itself hangs' -Quiet
$nothingPassed = if ($rows) { $rows[-1] -match '^\| \d+ \| 0 /' } else { $false }
try {
    if ($hung -or $nothingPassed) { throw 'skipped: WSL on this runner stopped answering during the rounds' }
    cargo build --locked -p duolo-cli
    if ($LASTEXITCODE -ne 0) { throw 'duolo did not build' }
    $duolo = (Resolve-Path 'target/debug/duolo.exe').Path
    $desktop = Join-Path $env:RUNNER_TEMP 'duolo-cli-desktop'
    New-Item -ItemType Directory -Force $desktop | Out-Null
    @{ hosts = @(@{ id = "wsl:$distro"; name = $distro; launch = @{ kind = 'wsl'; distro = $distro } }) } |
        ConvertTo-Json -Depth 5 | Set-Content -Encoding utf8 (Join-Path $desktop 'hosts.json')
    wsl.exe -d $distro --exec /bin/sh -c 'mkdir -p "$HOME/cli-e2e" && "$(ls -d "$HOME"/.duolo/bin/*/duolo | head -1)" add "$HOME/cli-e2e"'
    if ($LASTEXITCODE -ne 0) { throw "adding a project in $distro failed" }
    $env:DUOLO_HOME = $desktop
    $status = & $duolo status --json | Out-String
    Remove-Item Env:DUOLO_HOME
    Write-Host $status
    $parsed = $status | ConvertFrom-Json
    $found = $parsed.projects | Where-Object { $_.id -eq "wsl:$distro/cli-e2e" -and $_.host -eq "wsl:$distro" }
    if (-not $found) { throw "duolo status didn't show $distro's project" }
    $cli = 'ok'
} catch {
    Write-Host "::error::the command line through WSL: $_"
    $failed = $true
}
EndSection
$rows += "| CLI | duolo status through wsl.exe | $cli | |"

$table = @("| round | scenarios passed | result | time |", '|---|---|---|---|') + $rows
$table | Write-Host
if ($env:GITHUB_STEP_SUMMARY) {
    $os = (Get-CimInstance Win32_OperatingSystem).Caption
    @("### Remote host in WSL $WslVersion ($os)", '') + $table | Out-File -Append -Encoding utf8 $env:GITHUB_STEP_SUMMARY
}
if ($failed) { exit 1 }
