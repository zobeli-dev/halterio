# Rebuild and rerun the whole Windows app in one step: stop this checkout's
# running app and background engine, `cargo build -p halterio` (the app and
# halterio-engine.exe), then start the app, which starts the new engine.
#
#   ./scripts/run-windows-dev.ps1              # debug build, your normal data
#   ./scripts/run-windows-dev.ps1 -Release     # optimized build
#   ./scripts/run-windows-dev.ps1 -Isolated    # separate data dir and IPC port
#
# The background engine outlives the app by design, so rebuilding the app alone
# leaves it talking to the old engine. Halterio dev builds from other checkouts
# or T3 worktrees share the default port and data, so they are stopped too
# (not with -Isolated); an installed Halterio is never stopped, only reported.
# Stopping an engine interrupts the agent sessions it runs; they are recovered
# when the new engine starts.
# Extra arguments go to halterio.exe. The script stays attached until the app
# exits, with its log output in this terminal.
param(
    [switch]$Release,
    [switch]$Isolated,
    [Parameter(ValueFromRemainingArguments = $true)]
    [string[]]$AppArgs
)
$ErrorActionPreference = 'Stop'
if ($env:OS -ne 'Windows_NT') { throw 'run-windows-dev.ps1 runs on Windows; on macOS use scripts/run-macos-dev.sh' }

$root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
Push-Location $root
try {
    $targetDir = (cargo metadata --no-deps --format-version 1 | ConvertFrom-Json).target_directory
    if ($LASTEXITCODE -ne 0) { throw 'cargo metadata failed' }
    $buildProfile = if ($Release) { 'release' } else { 'debug' }
    $binDir = [IO.Path]::GetFullPath((Join-Path $targetDir $buildProfile)).TrimEnd('\') + '\'
    $app = Join-Path $binDir 'halterio.exe'


    # Halterio processes started from any cargo target directory: this
    # checkout's, another checkout's, or a T3 worktree's. Installed copies
    # (anywhere else) are never stopped.
    $devBuild = '\\target\\(debug|release)\\halterio(-engine)?\.exe$'
    function Get-Halterio {
        @(Get-Process -Name 'halterio', 'halterio-engine' -ErrorAction SilentlyContinue | Where-Object { $_.Path })
    }
    function Test-Ours($process) {
        $process.Path.StartsWith($binDir, [StringComparison]::OrdinalIgnoreCase)
    }
    function Wait-Exit($processes, [int]$seconds) {
        foreach ($process in $processes) {
            if (-not $process.WaitForExit($seconds * 1000)) { return $false }
        }
        return $true
    }
    function Stop-Halterio($processes) {
        $apps = @($processes | Where-Object { $_.ProcessName -eq 'halterio' })
        $engines = @($processes | Where-Object { $_.ProcessName -eq 'halterio-engine' })
        foreach ($app in $apps) {
            Write-Host "Closing the app (pid $($app.Id)): $($app.Path)"
            [void]$app.CloseMainWindow()
        }
        if ($apps.Count -and -not (Wait-Exit $apps 10)) {
            Write-Host 'The app did not close; stopping it'
            $apps | Stop-Process -Force -ErrorAction SilentlyContinue
            [void](Wait-Exit $apps 10)
        }
        foreach ($engine in $engines) {
            Write-Host "Stopping the background engine (pid $($engine.Id)): $($engine.Path)"
        }
        $engines | Stop-Process -Force -ErrorAction SilentlyContinue
        if ($engines.Count -and -not (Wait-Exit $engines 15)) {
            throw 'A background engine did not stop; end halterio-engine.exe in Task Manager and retry'
        }
    }
    # Clear the way for this build: its own processes always go (the build
    # replaces their executables). Sharing the default port and data, any other
    # engine would be attached to instead of this one: other dev builds are
    # stopped, an installed Halterio has to be quit by hand.
    function Clear-Conflicts {
        # Classify before stopping anything: an exited process has no path.
        $found = Get-Halterio
        $stop = @($found | Where-Object { (Test-Ours $_) -or (-not $Isolated -and $_.Path -match $devBuild) })
        $installed = @($found | Where-Object { -not $Isolated -and -not (Test-Ours $_) -and $_.Path -notmatch $devBuild })
        if ($installed.Count) {
            $paths = ($installed | ForEach-Object { "  $($_.Path) (pid $($_.Id))" }) -join "`n"
            throw "An installed Halterio is running and this build would attach to its engine:`n$paths`nQuit it, or rerun with -Isolated."
        }
        Stop-Halterio $stop
    }

    if ($Isolated) {
        $env:HALTERIO_DATA_DIR = Join-Path $targetDir 'windows-dev\data'
        $env:HALTERIO_IPC_PORT = '49777'
        New-Item -ItemType Directory -Force -Path $env:HALTERIO_DATA_DIR | Out-Null
    }
    $dataDir = if ($Isolated) { $env:HALTERIO_DATA_DIR } else { Join-Path $env:LOCALAPPDATA 'Halterio' }

    Clear-Conflicts

    $build = @('build', '-p', 'halterio')
    if ($Release) { $build += '--release' }
    Write-Host "cargo $($build -join ' ')"
    cargo @build
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed (exit $LASTEXITCODE); the app was not started" }
    Write-Host 'Build finished'

    # Builds take minutes; something may have started meanwhile.
    Clear-Conflicts

    $env:HALTERIO_AUTO_UPDATE = '0'
    $mode = if ($Isolated) { "isolated: data $dataDir, IPC $env:HALTERIO_IPC_PORT" } else { "data $dataDir" }
    Write-Host "Running $app ($mode). Close the window to return here."
    $start = @{ FilePath = $app; NoNewWindow = $true; Wait = $true; PassThru = $true }
    if ($AppArgs) { $start.ArgumentList = $AppArgs }
    $started = Get-Date
    $exit = (Start-Process @start).ExitCode
    $seconds = [int]((Get-Date) - $started).TotalSeconds
    if ($seconds -lt 15) {
        Write-Warning "Halterio exited after $seconds s (exit $exit). Its log: $(Join-Path $dataDir 'logs\halterio-headed.log')"
    } else {
        Write-Host "Halterio exited (exit $exit). The background engine keeps running; the next run replaces it."
    }
    exit $exit
} finally {
    Pop-Location
}
