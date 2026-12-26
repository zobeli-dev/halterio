param([string] $Repo = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path)
# Builds the Halterio app icon from the hand-authored butterfly "H" mark
# (dist/halterio-mark.svg): the tiled app SVG, the 1024px PNGs and the Windows
# ICO. The in-app monochrome mark (crates/ui/assets/icons/halterio-logo.svg) is
# authored by hand. Needs resvg on PATH (`cargo install resvg`).
$ErrorActionPreference = 'Stop'
if (-not (Get-Command resvg -ErrorAction SilentlyContinue)) { throw 'resvg not found on PATH' }

# The mark's viewBox is "150 30 1130 980", centred on (715, 520).
$mark = [IO.File]::ReadAllText((Join-Path $Repo 'dist/halterio-mark.svg'))
$inner = [regex]::Match($mark, '(?s)<svg[^>]*>(.*)</svg>').Groups[1].Value.Trim()
$scale = 0.6
$tx = 512 - 715 * $scale; $ty = 512 - 520 * $scale

# App icon: deep indigo rounded square (macOS grid: 824px tile, 100px margin).
$appSvg = @"
<svg width="1024" height="1024" viewBox="0 0 1024 1024" fill="none" xmlns="http://www.w3.org/2000/svg">
<defs>
<linearGradient id="tile" x1="0" y1="0" x2="0" y2="1">
<stop offset="0" stop-color="#1A1D45"/><stop offset="1" stop-color="#0B0C1F"/></linearGradient>
</defs>
<rect x="100" y="100" width="824" height="824" rx="185.4" fill="url(#tile)"/>
<g transform="translate($tx $ty) scale($scale)">
$inner
</g>
</svg>
"@
$appPath = Join-Path $Repo 'dist/halterio.svg'
[IO.File]::WriteAllText($appPath, $appSvg + "`n")

function Save-Png([int] $size, [string] $path) {
    resvg -w $size -h $size $appPath $path
    if ($LASTEXITCODE) { throw "resvg failed for $path" }
}

Save-Png 1024 (Join-Path $Repo 'dist/halterio.png')
Save-Png 1024 (Join-Path $Repo 'dist/macos/icon-1024.png')

# ICO with PNG-compressed entries (valid since Windows Vista), each frame
# rendered from the vector at its own size rather than downscaled.
$tmp = Join-Path ([IO.Path]::GetTempPath()) "halterio-ico-$PID"
New-Item -ItemType Directory -Force $tmp | Out-Null
$sizes = 16, 24, 32, 48, 64, 128, 256
$pngs = foreach ($s in $sizes) {
    $p = Join-Path $tmp "$s.png"; Save-Png $s $p; , [IO.File]::ReadAllBytes($p)
}
Remove-Item -Recurse -Force $tmp
$out = New-Object System.IO.MemoryStream
$bw = New-Object System.IO.BinaryWriter($out)
$bw.Write([UInt16]0); $bw.Write([UInt16]1); $bw.Write([UInt16]$sizes.Count)
$offset = 6 + 16 * $sizes.Count
for ($i = 0; $i -lt $sizes.Count; $i++) {
    $s = $sizes[$i]; $dim = if ($s -ge 256) { 0 } else { $s }
    $bw.Write([byte]$dim); $bw.Write([byte]$dim); $bw.Write([byte]0); $bw.Write([byte]0)
    $bw.Write([UInt16]1); $bw.Write([UInt16]32)
    $bw.Write([UInt32]$pngs[$i].Length); $bw.Write([UInt32]$offset)
    $offset += $pngs[$i].Length
}
foreach ($p in $pngs) { $bw.Write($p) }
$bw.Flush()
[IO.File]::WriteAllBytes((Join-Path $Repo 'dist/windows/halterio.ico'), $out.ToArray())
'logo assets written'
