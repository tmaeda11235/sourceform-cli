#requires -Version 7.0
param(
    [Parameter(Mandatory)][ValidatePattern('^[0-9a-f]{40}$')][string]$Revision,
    [Parameter(Mandatory)][string]$Binary,
    [Parameter(Mandatory)][string]$VoiceBuild,
    [Parameter(Mandatory)][string]$GnuRoot,
    [Parameter(Mandatory)][string]$Output
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$root = (Resolve-Path "$PSScriptRoot/../../..").Path
# Read the same target, lock file and cache as the release build.
$cargo = Join-Path $GnuRoot 'bin/cargo.exe'
$target = 'x86_64-pc-windows-gnu'
$options = @('--frozen', '--manifest-path', "$root/Cargo.toml", '--features', 'basic-release')
$metadata = & $cargo metadata @options --format-version 1 --filter-platform $target | ConvertFrom-Json
if ($LASTEXITCODE) { throw 'Could not resolve locked dependencies.' }
$normal = & $cargo tree @options --target $target --edges normal --prefix none
if ($LASTEXITCODE) { throw 'Could not identify runtime dependencies.' }
$lock = Get-Content -LiteralPath "$root/Cargo.lock" -Raw
$index = [Text.StringBuilder]::new("Sourceform CLI - Cargo packages (basic-release, $target)`n")
$packages = foreach ($p in $metadata.packages) {
    if ($p.id -eq $metadata.resolve.root) { continue }
    $id = "$($p.name)-$($p.version)"
    if ($p.source -cne 'registry+https://github.com/rust-lang/crates.io-index') {
        throw "Review non-registry dependency: $id"
    }
    $name = [regex]::Escape($p.name)
    $version = [regex]::Escape($p.version)
    $entry = '(?m)^name = "{0}"\r?\nversion = "{1}"\r?\nsource = [^\n]+\nchecksum = "([a-f0-9]+)"'
    if ($lock -cnotmatch ($entry -f $name, $version) -or $Matches[1].Length -ne 64) {
        throw "Missing Cargo.lock checksum: $id"
    }
    $sha = $Matches[1]
    $scope = if ($normal -ccontains "$($p.name) v$($p.version)") { 'normal' } else { 'build only' }
    $dir = Split-Path -Parent $p.manifest_path
    $originals = @(Get-ChildItem -LiteralPath $dir -File |
        Where-Object Name -Match '^(LICENSE|LICENCE|UNLICENSE|COPYING|NOTICE|COPYRIGHT)([._-]|$)' |
        Sort-Object Name)
    if (!$originals.Count -or !$p.license) { throw "Review missing license information: $id" }
    [void]$index.AppendLine().AppendLine("$id ($scope)").AppendLine("Declared license: $($p.license)").
        AppendLine("Source: https://crates.io/crates/$($p.name)/$($p.version)").AppendLine("Archive SHA-256: $sha").
        AppendLine("Files in ${id}/: $($originals.Name -join ', ')")
    foreach ($file in $originals) {
        @{path="licenses/THIRD-PARTY-NOTICES/$id/$($file.Name)"; text=[IO.File]::ReadAllText($file.FullName)}
    }
}
if (!$packages) { throw 'Missing Cargo notices.' }
$toolchain = @(& "$PSScriptRoot/toolchain-notices.ps1" -GnuRoot $GnuRoot)
if (!$toolchain) { throw 'Missing toolchain notices.' }
$exeHash = (Get-FileHash -LiteralPath $Binary).Hash.ToLowerInvariant()
$etk = Invoke-WebRequest -Uri 'https://raw.githubusercontent.com/oatsu-gh/enunu_training_kit/v2.0.0/hed/LICENSE.md'
if ((Get-FileHash -InputStream $etk.RawContentStream).Hash -ne '4aac9bbc5dc87b84d8046bcbf10d957f3b060c024b045054d0177cbce9d80a61') {
    throw 'Notice mismatch: ENUNU Training Kit v2.0.0 hed/LICENSE.md'
}
$licenseText = ($etk.Content -split '### License text', 2)[1].Trim("`r", "`n")
$runtimePins = Get-Content -LiteralPath "$PSScriptRoot/../../../src/voice/windows_runtime.json" -Raw | ConvertFrom-Json
$body = (Get-Content -LiteralPath "$PSScriptRoot/BINARY-NOTICES.txt.in" -Raw -Encoding utf8).
    Replace('@canon-version@', (& "$PSScriptRoot/../release_path.ps1").CanonVersion).
    Replace('@revision@', $Revision).Replace('@daw.exe@', $exeHash).Replace('@etk-license@', $licenseText).
    Replace('@ort-version@', $runtimePins.ort_version).Replace('@pyworld-version@', $runtimePins.pyworld_version)
$text = [Text.StringBuilder]::new($body)
foreach ($dll in 'daw_probe.dll', 'daw_world.dll', 'onnxruntime.dll') {
    $hash = (Get-FileHash -LiteralPath "$VoiceBuild/runtime/$dll" -ErrorAction Stop).Hash.ToLowerInvariant()
    [void]$text.AppendLine("$dll SHA-256: $hash")
}
# Read the original notices from the packages used for this build.
$voice = @(
    @{path='ort/LICENSE'; sha256='c250d6278f0b47a6439fb7592b08b58a55eb9f535aa49a1db63211c3f982b674'}
    @{path='ort/ThirdPartyNotices.txt'; sha256='fac5bb85f568b38fd8f3a6aea32737985841f23a1a43e9ce952f79474f883aa9'}
    @{path="pyworld-$($runtimePins.pyworld_version)/lib/World/LICENSE.txt"; sha256='6921ef0a65a931509b4055075fd847d7257c4094609075dd0615e8e997215f7e'}
)
$files = @(
    @{path='LICENSE'; sha256='0d96a4ff68ad6d4b6f1f30f713b18d5184912ba8dd389f86aa7710db079abcb0'}
    @{path='licenses/THIRD-PARTY-NOTICES/README.txt'; text=$index.ToString()}
)
$seen = @{}
foreach ($row in $voice + $files + $packages + $toolchain) {
    if ($row.path -notmatch '^[A-Za-z0-9_.+/-]+$' -or $row.path -match '(^/|\.\.)') {
        throw "Invalid notice path: $($row.path)"
    }
    if ($seen.ContainsKey($row.path)) { throw "Duplicate notice: $($row.path)" }
    $seen[$row.path] = $true
    if ($row.ContainsKey('sha256')) {
        $base = if ($row -in $voice) { $VoiceBuild } else { $root }
        $bytes = [IO.File]::ReadAllBytes((Join-Path $base $row.path))
        if ((Get-FileHash -InputStream ([IO.MemoryStream]::new($bytes))).Hash -ne $row.sha256) {
            throw "Notice mismatch: $($row.path)"
        }
        $row.text = [Text.Encoding]::UTF8.GetString($bytes)
    }
    if ([string]::IsNullOrWhiteSpace($row.text)) { throw "Empty notice: $($row.path)" }
    [void]$text.AppendLine().AppendLine().AppendLine("===== $($row.path) =====")
    [void]$text.Append($row.text)
}
$text.ToString() -replace '\r?\n', "`r`n" | Out-File -LiteralPath $Output -Encoding utf8 -NoNewline -NoClobber
