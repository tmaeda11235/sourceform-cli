#requires -Version 7.0
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$GnuRoot,
    [Parameter(Mandatory)][string]$CargoWix,
    [Parameter(Mandatory)][string]$WixBin,
    [Parameter(Mandatory)][string]$Output,
    [Parameter(Mandatory)][ValidatePattern('^[0-9a-f]{40}$')][string]$Revision,
    [string]$DependencyHome
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$root = (Resolve-Path "$PSScriptRoot/../../..").Path
$windows = Join-Path $root 'tools/windows'
$gnu = (Resolve-Path -LiteralPath $GnuRoot).Path
$CargoWix = (Resolve-Path -LiteralPath $CargoWix).Path
$WixBin = (Resolve-Path -LiteralPath $WixBin).Path
# A checkout of the private development tree does not contain these release inputs.
if ((& "$windows/release_path.ps1").Target -ne 'x86_64-pc-windows-gnu' -or
    !(Test-Path "$root/THIRD-PARTY-NOTICES/README.txt") -or
    (Test-Path "$root/vendor") -or (Test-Path "$root/rust/.cargo/config.toml")) {
    throw 'Expected the GNU source-only release snapshot.'
}
if ((Get-FileHash "$root/rust/Cargo.lock").Hash -ne 'D3761D52F0BFB504FD36A654090D3C4AEE36418A84A246B6EDB51E65E98C77EF') {
    throw 'Review dependency notices before accepting a changed Cargo.lock.'
}
$out = (New-Item -ItemType Directory -Path $Output).FullName
if ($out.Contains(',')) { throw 'The GNU linker map path cannot contain commas.' }
$deps = if ($DependencyHome) {
    (Resolve-Path -LiteralPath $DependencyHome).Path
} else {
    (New-Item -ItemType Directory -Path "$out/cargo-home").FullName
}
$env:CARGO_HOME = $deps
$env:CARGO = Join-Path $gnu 'bin/cargo.exe'
$env:RUSTC = Join-Path $gnu 'bin/rustc.exe'
$env:CARGO_TARGET_DIR = $out
Push-Location "$root/rust"
try {
    & $env:CARGO fetch --locked --target x86_64-pc-windows-gnu
    if ($LASTEXITCODE) { throw 'Cargo.lock dependency fetch failed.' }
    $env:CARGO_NET_OFFLINE = 'true'
    & "$PSScriptRoot/build_release.ps1" -GnuRoot $gnu -TargetDir $out -DependencyHome $deps
    & "$windows/build_installer.ps1" -CargoWix $CargoWix -WixBin $WixBin -OutputDirectory "$out/packaged"
} finally {
    Pop-Location
}
# Exercise the verified cabinet payload without installing it or changing PATH.
$exe = "$out/packaged/build/verified/daw.exe"
$msi = "$out/packaged/Sourceform-CLI-x64.msi"
Push-Location (New-Item -Type Directory -Path "$out/first-song").FullName
try {
    $version = & $exe --version
    if ($LASTEXITCODE -or $version -ne 'daw 0.1.0') { throw 'Unexpected CLI version.' }
    $help = & $exe score generate --help
    if ($LASTEXITCODE -or ($help -join ' ') -notmatch '内蔵の鍵盤') { throw 'Missing first-song help.' }
    & $exe score generate generator.keys song.toml | Out-Null
    if ($LASTEXITCODE) { throw 'Score generation failed.' }
    & $exe score check song.toml | Out-Null
    if ($LASTEXITCODE) { throw 'Score validation failed.' }
    & $exe score build song.toml --format both | Out-Null
    if ($LASTEXITCODE) { throw 'Score export failed.' }
    $song = @(Get-ChildItem -Directory -Path '.score-build/rust-*')
    if ($song.Count -ne 1) { throw 'Expected one score generation.' }
    $wav = [IO.File]::ReadAllBytes((Join-Path $song[0].FullName 'mix.wav'))
    $midi = [IO.File]::ReadAllBytes((Join-Path $song[0].FullName 'song.mid'))
    if ([Text.Encoding]::ASCII.GetString($wav,0,4) -ne 'RIFF' -or
        [Text.Encoding]::ASCII.GetString($wav,8,4) -ne 'WAVE' -or
        [Text.Encoding]::ASCII.GetString($midi,0,4) -ne 'MThd') { throw 'Unexpected audio or MIDI header.' }
} finally {
    Pop-Location
}
& "$PSScriptRoot/notices.ps1" -Revision $Revision -Binary $exe -Msi $msi -Output "$out/artifacts"
