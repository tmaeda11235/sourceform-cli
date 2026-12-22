#requires -Version 7.0
[CmdletBinding(DefaultParameterSetName = 'Package')]
param(
    [Parameter(Mandatory, ParameterSetName = 'Package')][string]$GnuRoot,
    [Parameter(Mandatory, ParameterSetName = 'Package')][string]$CargoWix,
    [Parameter(Mandatory, ParameterSetName = 'Package')][string]$WixBin,
    [Parameter(Mandatory, ParameterSetName = 'Package')][string]$Output,
    [Parameter(Mandatory, ParameterSetName = 'Package')][ValidatePattern('^[0-9a-f]{40}$')][string]$Revision,
    [Parameter(ParameterSetName = 'Package')][string]$DependencyHome,
    [Parameter(ParameterSetName = 'Package')][string]$VoiceInputs,
    [Parameter(ParameterSetName = 'Package')][string]$VoiceModel,
    [Parameter(Mandatory, ParameterSetName = 'Smoke')][switch]$SmokeOnly,
    [Parameter(Mandatory, ParameterSetName = 'Smoke')][string]$Binary
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
function Test-FirstSong([string]$Exe, [string]$Directory) {
    Push-Location -LiteralPath (New-Item -Type Directory -Path $Directory).FullName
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
}

if ($PSCmdlet.ParameterSetName -eq 'Smoke') {
    $path = (Resolve-Path -LiteralPath $Binary).Path
    $work = Join-Path ([IO.Path]::GetTempPath()) ('first-song-' + [guid]::NewGuid())
    Test-FirstSong -Exe $path -Directory $work
    return
}

$root = (Resolve-Path "$PSScriptRoot/../../..").Path
$windows = Join-Path $root 'tools/windows'
$gnu = (Resolve-Path -LiteralPath $GnuRoot).Path
$CargoWix = (Resolve-Path -LiteralPath $CargoWix).Path
$WixBin = (Resolve-Path -LiteralPath $WixBin).Path
# A checkout of the private development tree does not contain these release inputs.
if ((& "$windows/release_path.ps1").Target -ne 'x86_64-pc-windows-gnu' -or
    !(Test-Path "$root/licenses/THIRD-PARTY-NOTICES/README.txt") -or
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
if (!$VoiceInputs) {
    $VoiceInputs = (New-Item -ItemType Directory -Path "$out/voice-inputs").FullName
    Invoke-WebRequest -Uri 'https://api.nuget.org/v3-flatcontainer/microsoft.ml.onnxruntime/1.20.1/microsoft.ml.onnxruntime.1.20.1.nupkg' -OutFile "$VoiceInputs/ort.nupkg"
    $sdist = (Invoke-RestMethod 'https://pypi.org/pypi/pyworld/0.3.5/json').urls |
        Where-Object { $_.filename -eq 'pyworld-0.3.5.tar.gz' -and $_.packagetype -eq 'sdist' }
    if ($sdist.url -cnotmatch '^https://files\.pythonhosted\.org/packages/') { throw 'Unexpected pyworld source.' }
    Invoke-WebRequest -Uri $sdist.url -OutFile "$VoiceInputs/pyworld.tar.gz"
}
$voice = "$out/voice-build"
& pwsh -NoProfile -File "$PSScriptRoot/build_voice.ps1" -ForRelease -OrtPackage "$VoiceInputs/ort.nupkg" -PyworldSource "$VoiceInputs/pyworld.tar.gz" -BuildDirectory $voice
if ($LASTEXITCODE) { throw 'Voice runtime build failed.' }
$model = @{}
if ($VoiceModel) { $model.VoiceModel = (Resolve-Path -LiteralPath $VoiceModel).Path }
$env:CARGO_HOME = $deps
$env:CARGO = Join-Path $gnu 'bin/cargo.exe'
$env:RUSTC = Join-Path $gnu 'bin/rustc.exe'
$env:CARGO_TARGET_DIR = $out
Push-Location "$root/rust"
try {
    & $env:CARGO fetch --locked --target x86_64-pc-windows-gnu
    if ($LASTEXITCODE) { throw 'Cargo.lock dependency fetch failed.' }
    $env:CARGO_NET_OFFLINE = 'true'
    & "$PSScriptRoot/build_release.ps1" -GnuRoot $gnu -TargetDir $out -DependencyHome $deps -VoiceRuntime "$voice/runtime"
    $binary = (& "$windows/release_path.ps1").Binary
    $notices = Join-Path $out 'LICENSES.txt'
    & "$PSScriptRoot/notices.ps1" -Revision $Revision -Binary $binary -Output $notices -VoiceBuild $voice
    & "$windows/build_installer.ps1" -Notices $notices -CargoWix $CargoWix -WixBin $WixBin -OutputDirectory "$out/packaged" -VoiceRuntime "$voice/runtime" @model
} finally {
    Pop-Location
}
# Exercise the verified cabinet payload without installing it or changing PATH.
$exe = "$out/packaged/build/verified/daw.exe"
$msi = "$out/packaged/Sourceform-CLI-x64.msi"
Test-FirstSong -Exe $exe -Directory "$out/first-song"
$msiHash = (Get-FileHash -LiteralPath $msi).Hash.ToLowerInvariant()
if ($msiHash -ne (Get-Content -LiteralPath "$msi.sha256" -Raw).Trim()) { throw 'MSI hash changed.' }
$artifacts = (New-Item -Type Directory -Path "$out/artifacts").FullName
$package = Join-Path $artifacts 'Sourceform-CLI-x64.msi'
Copy-Item -LiteralPath $msi -Destination $package
if ((Get-FileHash -LiteralPath $package).Hash -ne $msiHash) { throw 'MSI copy mismatch.' }
"$msiHash  Sourceform-CLI-x64.msi" | Set-Content "$artifacts/SHA256SUMS.txt" -Encoding ascii
