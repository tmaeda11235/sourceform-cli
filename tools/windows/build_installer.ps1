#requires -Version 7.0
[CmdletBinding()]
param(
    [string] $CargoWix = "$PSScriptRoot/../../.local/bin/cargo-wix.exe",
    [string] $WixBin = "$PSScriptRoot/../../.local/wix314",
    [string] $Binary = (& "$PSScriptRoot/release_path.ps1").Binary,
    [string] $OutputDirectory = (Join-Path $PSScriptRoot "../../.local/windows/setup-$([guid]::NewGuid())")
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
if (-not $IsWindows) { throw 'Windows Installer and WiX are required.' }
$exe = Get-Item -LiteralPath $Binary
& "$PSScriptRoot/check_runtime.ps1" -ForDistribution -Binary $exe.FullName
if (![Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes($exe.FullName)).Contains('PathReceipt')) {
    throw 'This MSI needs a PATH-aware basic release. Run build_release.ps1 again.'
}
$out = (New-Item -ItemType Directory -Path $OutputDirectory).FullName
$work = (New-Item -ItemType Directory -Path "$out/build").FullName
$msi = Join-Path $out 'Sourceform-CLI-x64.msi'
$WixBin = (Get-Item -LiteralPath $WixBin).FullName
$CargoWix = (Get-Item -LiteralPath $CargoWix).FullName
foreach ($tool in 'candle.exe','light.exe') {
    if ((Get-Item -LiteralPath "$WixBin/$tool").VersionInfo.FileVersion -ne '3.14.1.8722') {
        throw 'Expected WiX 3.14.1.8722.'
    }
}
if ((& $CargoWix wix --version) -ne 'cargo-wix-wix 0.3.8' -or $LASTEXITCODE -ne 0) {
    throw 'Expected cargo-wix 0.3.8.'
}
$previousExe = $env:DAW_RELEASE
$previousTarget = $env:CARGO_TARGET_DIR
try {
    $env:DAW_RELEASE = $exe.FullName
    $env:CARGO_TARGET_DIR = $work
    & $CargoWix wix --no-build --nocapture -b $WixBin -I "$PSScriptRoot/sourceform.wxs" -o $msi "$PSScriptRoot/../../rust/Cargo.toml" | Out-Host
    if ($LASTEXITCODE -ne 0) { throw 'cargo-wix failed.' }
} finally {
    $env:DAW_RELEASE = $previousExe
    $env:CARGO_TARGET_DIR = $previousTarget
}
# Pin the generated file independently of the extraction used for later tests.
$hash = (Get-FileHash -LiteralPath $msi).Hash
& "$PSScriptRoot/check_installer.ps1" -Wix -Msi $msi -Binary $exe.FullName -Work $work -ExpectedHash $hash | Out-Null
Set-Content -LiteralPath "$msi.sha256" -Value $hash -Encoding ascii
Write-Output $msi
