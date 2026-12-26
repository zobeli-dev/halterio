# Install, inspect, and uninstall the packaged per-user installer
# (dist/windows/halterio.iss) silently. Registers and removes the real per-user
# uninstall entry and halterio:// handler, so it refuses to run outside CI unless
# -Force is given.
param(
    [string]$Setup,
    [switch]$Force
)
$ErrorActionPreference = 'Stop'
if (-not $env:CI -and -not $Force) {
    throw 'This test installs and uninstalls Halterio for the current user; pass -Force to run it outside CI'
}
if (-not $Setup) {
    $Setup = Get-ChildItem (Join-Path $PSScriptRoot '../target/package') -Filter 'halterio-*-windows-*-setup.exe' |
        Select-Object -First 1 -ExpandProperty FullName
}
if (-not $Setup) { throw 'No halterio-*-setup.exe under target/package' }
$Setup = (Resolve-Path -LiteralPath $Setup).Path
$match = [regex]::Match((Split-Path $Setup -Leaf), '\Ahalterio-(\d+\.\d+\.\d+)-windows-[a-z0-9_]+-setup\.exe\z')
if (-not $match.Success) { throw "Unexpected installer name: $Setup" }
$version = $match.Groups[1].Value
$uninstallKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\{59A716E9-0A92-4BFF-B11F-2E4875867C5F}_is1'
$protocolKey = 'HKCU:\Software\Classes\halterio'
$shortcut = Join-Path ([Environment]::GetFolderPath('Programs')) 'Halterio.lnk'
$root = if ($env:RUNNER_TEMP) { $env:RUNNER_TEMP } else { [IO.Path]::GetTempPath() }
$dir = Join-Path $root "halterio installer test $([guid]::NewGuid().ToString('N'))"

function Invoke-Checked([string]$File, [string[]]$Arguments, [string]$What) {
    $process = Start-Process -FilePath $File -ArgumentList $Arguments -Wait -PassThru
    if ($process.ExitCode -ne 0) { throw "$What exited with $($process.ExitCode)" }
}

function Wait-Until([scriptblock]$Condition, [string]$What) {
    $deadline = (Get-Date).AddSeconds(90)
    while (-not (& $Condition)) {
        if ((Get-Date) -gt $deadline) { throw "Timed out waiting for $What" }
        Start-Sleep -Milliseconds 250
    }
}

$log = Join-Path $root 'halterio-setup.log'
Invoke-Checked $Setup @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', "/DIR=`"$dir`"", "/LOG=`"$log`"") 'Setup'
$exe = Join-Path $dir 'halterio.exe'
foreach ($file in @('halterio.exe', 'agent-desktop.exe', 'halterio-update.json', 'halterio-version', 'LICENSE', 'THIRD_PARTY_NOTICES.md', 'licenses/fonts', 'unins000.exe')) {
    if (-not (Test-Path -LiteralPath (Join-Path $dir $file))) { throw "Installed file missing: $file" }
}
Write-Output 'PASS: installed files'

# A running engine reads the installed version to restart into an update.
$recorded = (Get-Content -Raw -LiteralPath (Join-Path $dir 'halterio-version')).Trim()
if ($recorded -ne $version) { throw "halterio-version says '$recorded', expected '$version'" }
Write-Output 'PASS: installed version recorded'

# Installing over a running background engine: it has no window to close, and
# the installer must still replace halterio.exe (CloseApplications=force).
$engineData = Join-Path $root "halterio installer engine $([guid]::NewGuid().ToString('N'))"
$listener = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, 0)
$listener.Start()
$enginePort = $listener.LocalEndpoint.Port
$listener.Stop()
$saved = @{}
$engineEnv = @{
    HALTERIO_MANAGED_ENGINE = '1'
    HALTERIO_DATA_DIR = $engineData
    HALTERIO_IPC_PORT = "$enginePort"
    HALTERIO_EDGE_URL = 'http://127.0.0.1:1'
    HALTERIO_WORKOS_CLIENT_ID = ''
}
foreach ($name in $engineEnv.Keys) {
    $saved[$name] = [Environment]::GetEnvironmentVariable($name)
    [Environment]::SetEnvironmentVariable($name, $engineEnv[$name])
}
try {
    $engine = Start-Process -FilePath (Join-Path $dir 'halterio.exe') -ArgumentList 'engine' -WindowStyle Hidden -PassThru
} finally {
    foreach ($name in $saved.Keys) { [Environment]::SetEnvironmentVariable($name, $saved[$name]) }
}
Wait-Until {
    $client = [Net.Sockets.TcpClient]::new()
    try { $client.Connect('127.0.0.1', $enginePort); $true } catch { $false } finally { $client.Dispose() }
} 'the background engine to listen'
Invoke-Checked $Setup @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', "/DIR=`"$dir`"", "/LOG=`"$log`"") 'Setup over a running engine'
Wait-Until { $engine.HasExited } 'the installer to end the background engine'
Write-Output 'PASS: installs over a running background engine'

# The update marker makes the in-app updater manage this install.
$config = Get-Content -Raw -LiteralPath (Join-Path $dir 'halterio-update.json') | ConvertFrom-Json
if (-not $config.releases_url.StartsWith('https://')) { throw "Unexpected update feed: $($config.releases_url)" }
Write-Output 'PASS: update-managed install'

$info = New-Object Diagnostics.ProcessStartInfo
$info.FileName = $exe
$info.Arguments = '--version'
$info.UseShellExecute = $false
$info.CreateNoWindow = $true
$info.RedirectStandardOutput = $true
$info.RedirectStandardError = $true
$process = [Diagnostics.Process]::Start($info)
try {
    $stdout = $process.StandardOutput.ReadToEndAsync()
    $null = $process.StandardError.ReadToEndAsync()
    if (-not $process.WaitForExit(10000)) { $process.Kill(); throw 'Installed version probe timed out' }
    if ($process.ExitCode -ne 0 -or $stdout.Result.Trim() -ne "halterio $version") {
        throw "Installed executable reports '$($stdout.Result.Trim())', expected 'halterio $version'"
    }
} finally { $process.Dispose() }
Write-Output "PASS: installed executable is $version"

$entry = Get-ItemProperty -LiteralPath $uninstallKey
if ($entry.DisplayVersion -ne $version) { throw "DisplayVersion is '$($entry.DisplayVersion)', expected '$version'" }
if ($entry.DisplayName -ne 'Halterio') { throw "DisplayName is '$($entry.DisplayName)'" }
$installed = [IO.Path]::GetFullPath($entry.InstallLocation).TrimEnd('\')
if ($installed -ne [IO.Path]::GetFullPath($dir).TrimEnd('\')) { throw "InstallLocation is '$installed'" }
$command = (Get-ItemProperty -LiteralPath "$protocolKey\shell\open\command").'(default)'
if ($command -ne "`"$exe`" -- `"%1`"") { throw "halterio:// handler is '$command'" }
if (-not (Test-Path -LiteralPath $shortcut)) { throw "Start menu shortcut missing: $shortcut" }
Write-Output 'PASS: uninstall entry, halterio:// handler, Start menu shortcut'

# Leftovers an in-app update can leave behind must go with the uninstall.
Set-Content -LiteralPath (Join-Path $dir 'halterio.exe.old') -Value 'previous image'
Set-Content -LiteralPath (Join-Path $dir 'halterio.exe.old-1') -Value 'numbered backup'
New-Item -ItemType Directory -Path (Join-Path $dir '.halterio-update-test') | Out-Null
Set-Content -LiteralPath (Join-Path $dir '.halterio-update-test/halterio.exe') -Value 'staged'

# The uninstaller re-launches itself from a temporary copy and returns early;
# wait for its effects rather than for the process.
Invoke-Checked (Join-Path $dir 'unins000.exe') @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART') 'Uninstall'
Wait-Until { -not (Test-Path -LiteralPath $uninstallKey) } 'the uninstall entry to disappear'
Wait-Until { -not (Test-Path -LiteralPath $exe) } 'halterio.exe to be removed'
foreach ($leftover in @('halterio.exe.old', 'halterio.exe.old-1', '.halterio-update-test', 'halterio-update.json', 'licenses')) {
    Wait-Until { -not (Test-Path -LiteralPath (Join-Path $dir $leftover)) } "$leftover to be removed"
}
if (Test-Path -LiteralPath $protocolKey) { throw 'halterio:// handler survived uninstall' }
if (Test-Path -LiteralPath $shortcut) { throw 'Start menu shortcut survived uninstall' }
Write-Output 'PASS: uninstall removes the install, update leftovers, and registrations'
