# Fetch the pinned Artifact Signing client (SignTool's Azure.CodeSigning dlib),
# write its metadata, and point scripts/windows-sign.ps1 at both through
# $GITHUB_ENV. CI only (release.yml and windows-sign-check.yml).
$ErrorActionPreference = 'Stop'

# Bump both together; the hash is the .nupkg from nuget.org.
$version = '1.0.128'
$sha256 = '74bd7d27e6ce1051409c38d9b46bc8df0400ecd643d51ffbf2ac00869061e40b'
# The Artifact Signing account in Azure (rg-halterio-signing, East US).
$metadata = [ordered]@{
    Endpoint               = 'https://eus.codesigning.azure.net/'
    CodeSigningAccountName = 'halterio-signing'
    CertificateProfileName = 'public-trust'
}

$package = Join-Path $env:RUNNER_TEMP 'artifact-signing-client.zip'
Invoke-WebRequest -UseBasicParsing -OutFile $package `
    -Uri "https://www.nuget.org/api/v2/package/Microsoft.ArtifactSigning.Client/$version"
$actual = (Get-FileHash -LiteralPath $package -Algorithm SHA256).Hash.ToLowerInvariant()
if ($actual -ne $sha256) { throw "Microsoft.ArtifactSigning.Client $version is $actual, expected $sha256" }
$client = Join-Path $env:RUNNER_TEMP 'artifact-signing-client'
Expand-Archive -LiteralPath $package -DestinationPath $client -Force
$dlib = Join-Path $client 'bin/x64/Azure.CodeSigning.Dlib.dll'
if (-not (Test-Path -LiteralPath $dlib)) { throw "No dlib in the package: $dlib" }

$metadataPath = Join-Path $env:RUNNER_TEMP 'artifact-signing.json'
$metadata | ConvertTo-Json | Set-Content -Encoding utf8NoBOM -LiteralPath $metadataPath
"WINDOWS_SIGN_DLIB=$dlib" >> $env:GITHUB_ENV
"WINDOWS_SIGN_METADATA=$metadataPath" >> $env:GITHUB_ENV
