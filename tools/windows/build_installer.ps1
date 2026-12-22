#requires -Version 7.0
[CmdletBinding()]
param(
    [string] $CargoWix = "$PSScriptRoot/../../.local/bin/cargo-wix.exe",
    [string] $WixBin = "$PSScriptRoot/../../.local/wix314",
    [string] $Binary = (& "$PSScriptRoot/release_path.ps1").Binary,
    [string] $Notices,
    [string] $VoiceRuntime,
    [string] $VoiceModel,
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
if (!$Notices) { throw 'Supply -Notices with the LICENSES.txt generated for this build.' }
$license = Get-Item -LiteralPath $Notices
if ($license.PSIsContainer -or $license.Name -cne 'LICENSES.txt' -or !$license.Length) {
    throw 'Expected a nonempty LICENSES.txt.'
}
$noticeLines = Get-Content -LiteralPath $license.FullName -Encoding utf8 -TotalCount 32
if ($noticeLines -notcontains "daw.exe SHA-256: $((Get-FileHash -LiteralPath $exe.FullName).Hash)") {
    throw 'LICENSES.txt does not identify this daw.exe.'
}
if (!$VoiceRuntime) { throw 'Supply -VoiceRuntime with the pinned x64 voice DLLs.' }
$voice = (Get-Item -LiteralPath $VoiceRuntime).FullName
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
$previousNotices = $env:DAW_NOTICES
$previousCanon = $env:DAW_CANON_VERSION
$previousModel = $env:DAW_VOICE_MODEL
$previousVoice = $env:DAW_VOICE_RUNTIME
$previousTarget = $env:CARGO_TARGET_DIR
try {
    $env:DAW_CANON_VERSION = (& "$PSScriptRoot/release_path.ps1").CanonVersion
    $env:DAW_VOICE_MODEL = if ($VoiceModel) { (Get-Item -LiteralPath $VoiceModel).FullName } else { $null }
    $env:DAW_VOICE_RUNTIME = $voice
    $env:DAW_RELEASE = $exe.FullName
    $env:DAW_NOTICES = $license.FullName
    $env:CARGO_TARGET_DIR = $work
    & $CargoWix wix --no-build --nocapture -b $WixBin -I "$PSScriptRoot/sourceform.wxs" -o $msi "$PSScriptRoot/../../Cargo.toml" | Out-Host
    if ($LASTEXITCODE -ne 0) { throw 'cargo-wix failed.' }
} finally {
    $env:DAW_CANON_VERSION = $previousCanon
    $env:DAW_VOICE_MODEL = $previousModel
    $env:DAW_VOICE_RUNTIME = $previousVoice
    $env:DAW_RELEASE = $previousExe
    $env:DAW_NOTICES = $previousNotices
    $env:CARGO_TARGET_DIR = $previousTarget
}
# Pin the generated file independently of the extraction used for later tests.
$hash = (Get-FileHash -LiteralPath $msi).Hash
& "$PSScriptRoot/check_installer.ps1" -Wix -ExpectCanon:([bool]$VoiceModel) -Msi $msi -Binary $exe.FullName -Notices $license.FullName -Work $work -ExpectedHash $hash | Out-Null
Set-Content -LiteralPath "$msi.sha256" -Value $hash -Encoding ascii
Write-Output $msi
