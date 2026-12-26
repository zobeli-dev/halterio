param(
    [Parameter(Mandatory)][string]$ReleasesUrl,
    # Package the halterio.exe already in target/release instead of running
    # `cargo build` first. CI builds in a step of its own; a second build here
    # recompiled part of the dependency graph and relinked the fat-LTO binary,
    # about 50 minutes of a release run.
    [switch]$NoBuild
)
$ErrorActionPreference = 'Stop'
if (-not $ReleasesUrl.StartsWith('https://')) { throw 'Release feed must use HTTPS' }
$root = Split-Path $PSScriptRoot -Parent

function Find-InnoSetupCompiler {
    # Inno Setup 6 ships on GitHub's Windows runners; locally, install it with
    # `winget install JRSoftware.InnoSetup`.
    $command = Get-Command 'ISCC.exe' -ErrorAction SilentlyContinue
    if ($command) { return $command.Source }
    $bases = @(${env:ProgramFiles(x86)}, $env:ProgramFiles, "$env:LOCALAPPDATA/Programs") |
        Where-Object { $_ }
    foreach ($base in $bases) {
        $candidate = Join-Path $base 'Inno Setup 6/ISCC.exe'
        if (Test-Path -LiteralPath $candidate) { return $candidate }
    }
    throw 'Inno Setup 6 (ISCC.exe) is required to build the installer: winget install JRSoftware.InnoSetup'
}

function Get-WindowsPackageArch([string]$Path) {
    # Match halterio-update's `std::env::consts::ARCH` so the standalone .exe
    # name agrees with crates/update/src/windows.rs::artifact. Read the built
    # executable's PE machine type rather than this PowerShell process's
    # architecture: x64 PowerShell under ARM64 emulation reports X64 no matter
    # which toolchain rustc used.
    $stream = [IO.File]::OpenRead($Path)
    try {
        $reader = [IO.BinaryReader]::new($stream)
        $stream.Position = 0x3C
        $stream.Position = $reader.ReadUInt32()
        if ($reader.ReadUInt32() -ne 0x4550) { throw "Not a PE executable: $Path" }
        $machine = $reader.ReadUInt16()
    } finally { $stream.Dispose() }
    switch ($machine) {
        0x8664 { 'x86_64' }
        0xAA64 { 'aarch64' }
        default { throw ('Unsupported Windows executable machine type: 0x{0:X4}' -f $machine) }
    }
}

function Get-AgentDesktop([string]$Arch, [string]$Destination) {
    # The desktop tool's CLI, pinned by dist/agent-desktop/pin.txt: a changed
    # download fails the build rather than ending up in a release.
    $pin = Get-Content -LiteralPath 'dist/agent-desktop/pin.txt'
    $target = "$Arch-pc-windows-msvc"
    $version = ($pin | Where-Object { $_ -like 'version *' }).Split(' ')[1]
    $expected = ($pin | Where-Object { $_ -like "$target *" }).Split(' ')[1]
    if (-not $version -or -not $expected) { throw "No pinned agent-desktop for $target" }
    $name = "agent-desktop-v$version-$target.tar.gz"
    $archive = Join-Path ([IO.Path]::GetTempPath()) $name
    Invoke-WebRequest -UseBasicParsing -OutFile $archive `
        -Uri "https://github.com/vercel-labs/agent-desktop/releases/download/v$version/$name"
    try {
        $actual = (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($actual -ne $expected) { throw "$name is $actual, but pin.txt says $expected" }
        & tar -xzf $archive -C $Destination agent-desktop.exe
        if ($LASTEXITCODE -ne 0) { throw "Could not unpack $name" }
    } finally { Remove-Item -LiteralPath $archive -Force }
}

Push-Location $root
try {
    if ($NoBuild) {
        if (-not (Test-Path -LiteralPath './target/release/halterio.exe')) {
            throw '-NoBuild: target/release/halterio.exe is missing; run cargo build --release --locked -p halterio first'
        }
    } else {
        cargo build --release --locked -p halterio
        if ($LASTEXITCODE -ne 0) { throw 'Windows build failed' }
    }
    # Explicit pipes also work for the GUI-subsystem executable in CI. A
    # PowerShell collection match does not populate the scalar $Matches map.
    $probe = [Diagnostics.ProcessStartInfo]::new()
    $probe.FileName = (Resolve-Path -LiteralPath './target/release/halterio.exe').Path
    $probe.Arguments = '--version'
    $probe.UseShellExecute = $false
    $probe.CreateNoWindow = $true
    $probe.RedirectStandardOutput = $true
    $probe.RedirectStandardError = $true
    $process = [Diagnostics.Process]::Start($probe)
    try {
        $stdout = $process.StandardOutput.ReadToEndAsync()
        $stderr = $process.StandardError.ReadToEndAsync()
        if (-not $process.WaitForExit(10000)) {
            $process.Kill()
            throw 'Executable version probe timed out'
        }
        $versionMatch = [regex]::Match($stdout.Result.Trim(), '\Ahalterio (\d+\.\d+\.\d+)\z')
        if ($process.ExitCode -ne 0 -or -not $versionMatch.Success) {
            throw "Cannot read executable version: $($stderr.Result)"
        }
        $version = $versionMatch.Groups[1].Value
    } finally { $process.Dispose() }
    # Authenticode only when the release job set up Artifact Signing
    # (scripts/windows-sign.ps1); local builds stay unsigned. halterio.exe is
    # signed before it's copied, so the zip, the standalone updater exe (and
    # its manifest hash) and the installer all carry the signed binary.
    $sign = [bool]($env:WINDOWS_SIGN_DLIB -or $env:WINDOWS_SIGN_METADATA)
    $signScript = Join-Path $PSScriptRoot 'windows-sign.ps1'
    if ($sign) {
        & $signScript $probe.FileName
        if (-not $?) { throw 'Signing halterio.exe failed' }
    }
    $out = Join-Path $root 'target/package'
    $arch = Get-WindowsPackageArch $probe.FileName
    $stage = Join-Path $out "halterio-$version-windows-$arch"
    if (Test-Path -LiteralPath $stage) { Remove-Item -LiteralPath $stage -Recurse -Force }
    New-Item -ItemType Directory -Force -Path $stage | Out-Null
    Copy-Item -LiteralPath './target/release/halterio.exe' -Destination (Join-Path $stage 'halterio.exe')
    Get-AgentDesktop -Arch $arch -Destination $stage
    @{ releases_url = $ReleasesUrl } | ConvertTo-Json | Set-Content -Encoding utf8NoBOM -LiteralPath (Join-Path $stage 'halterio-update.json')
    # The installed version, as in-app updates write it: an engine still
    # running an older version reads it to restart into this one.
    Set-Content -Encoding utf8NoBOM -NoNewline -LiteralPath (Join-Path $stage 'halterio-version') -Value $version
    Copy-Item -LiteralPath 'LICENSE','THIRD_PARTY_NOTICES.md' -Destination $stage
    $licenses = Join-Path $stage 'licenses/fonts'
    New-Item -ItemType Directory -Force -Path $licenses | Out-Null
    Copy-Item -Path 'crates/ui/assets/fonts/licenses/*' -Destination $licenses
    Copy-Item -LiteralPath 'crates/voice/NOTICE.md' -Destination (Join-Path $stage 'licenses/parakeet-v3.txt')
    Copy-Item -LiteralPath 'dist/agent-desktop/LICENSE' -Destination (Join-Path $stage 'licenses/agent-desktop-LICENSE.txt')
    Compress-Archive -Path "$stage/*" -DestinationPath "$stage.zip" -Force
    Copy-Item -LiteralPath './target/release/halterio.exe' -Destination "$stage.exe"
    # The per-user installer wraps the same staged directory (halterio-update.json
    # included), so installed copies update in place like the portable zip.
    $iscc = Find-InnoSetupCompiler
    # Inno Setup signs the installer and its uninstaller through the same
    # script ($q is a quote, $f the quoted file to sign).
    $innoSign = @()
    if ($sign) {
        $pwsh = (Get-Command pwsh).Source
        $innoSign = @(('/Ssigntool=$q{0}$q -NoLogo -NoProfile -NonInteractive -File $q{1}$q $f' -f $pwsh, $signScript), '/DSign')
    }
    & $iscc /Qp @innoSign "/DAppVersion=$version" "/DArch=$arch" `
        "/DPackageDir=$([IO.Path]::GetFullPath($stage))" `
        "/DOutputDir=$([IO.Path]::GetFullPath($out))" `
        ([IO.Path]::GetFullPath((Join-Path $root 'dist/windows/halterio.iss')))
    if ($LASTEXITCODE -ne 0) { throw 'Installer build failed' }
    $setup = Join-Path $out "halterio-$version-windows-$arch-setup.exe"
    if (-not (Test-Path -LiteralPath $setup)) { throw "Installer not produced: $setup" }
    if ($sign) {
        $signature = Get-AuthenticodeSignature -LiteralPath $setup
        if ($signature.Status -ne 'Valid') { throw "Installer signature is $($signature.Status)" }
    }
    $file = Split-Path "$stage.exe" -Leaf
    $hash = (Get-FileHash -LiteralPath "$stage.exe" -Algorithm SHA256).Hash.ToLowerInvariant()
    @{ version = $version; files = @{ $file = @{ sha256 = $hash } } } |
        ConvertTo-Json -Depth 4 | Set-Content -Encoding utf8NoBOM -LiteralPath (Join-Path $out 'manifest.json')
    Write-Host "Packaged $stage.zip and $setup"
} finally { Pop-Location }
