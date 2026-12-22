#requires -Version 7.0
param(
    [Parameter(Mandatory)][ValidatePattern('^[0-9a-f]{40}$')][string]$Revision,
    [Parameter(Mandatory)][string]$Binary,
    [Parameter(Mandatory)][string]$VoiceBuild,
    [Parameter(Mandatory)][string]$Output
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$root = (Resolve-Path "$PSScriptRoot/../../..").Path
$files = @(Import-Csv -LiteralPath "$PSScriptRoot/notices.tsv" -Delimiter "`t")
if (!$files.Count -or @($files.path | Sort-Object -Unique).Count -ne $files.Count) {
    throw 'Empty notice list or duplicate path.'
}
$exeHash = (Get-FileHash -LiteralPath $Binary).Hash.ToLowerInvariant()
$body = (Get-Content -LiteralPath "$PSScriptRoot/BINARY-NOTICES.txt.in" -Raw -Encoding utf8).
    Replace('@revision@', $Revision).Replace('@daw.exe@', $exeHash)
$text = [Text.StringBuilder]::new($body)
foreach ($dll in 'daw_probe.dll', 'daw_world.dll', 'onnxruntime.dll') {
    $hash = (Get-FileHash -LiteralPath "$VoiceBuild/runtime/$dll" -ErrorAction Stop).Hash.ToLowerInvariant()
    [void]$text.AppendLine("$dll SHA-256: $hash")
}
# Read the original notices from the packages used for this build.
$voice = @(
    @{path='ort/LICENSE'; sha256='c250d6278f0b47a6439fb7592b08b58a55eb9f535aa49a1db63211c3f982b674'}
    @{path='ort/ThirdPartyNotices.txt'; sha256='fac5bb85f568b38fd8f3a6aea32737985841f23a1a43e9ce952f79474f883aa9'}
    @{path='pyworld-0.3.5/lib/World/LICENSE.txt'; sha256='6921ef0a65a931509b4055075fd847d7257c4094609075dd0615e8e997215f7e'}
)
foreach ($row in $voice + $files) {
    if ($row.path -notmatch '^[A-Za-z0-9_.+/-]+$' -or $row.path -match '(^/|\.\.)') {
        throw "Invalid notice path: $($row.path)"
    }
    $base = if ($row -in $voice) { $VoiceBuild } else { $root }
    $bytes = [IO.File]::ReadAllBytes((Join-Path $base $row.path))
    if ((Get-FileHash -InputStream ([IO.MemoryStream]::new($bytes))).Hash -ne $row.sha256) {
        throw "Notice mismatch: $($row.path)"
    }
    [void]$text.AppendLine().AppendLine().AppendLine("===== $($row.path) =====")
    [void]$text.Append([Text.Encoding]::UTF8.GetString($bytes))
}
$text.ToString() -replace '\r?\n', "`r`n" | Out-File -LiteralPath $Output -Encoding utf8 -NoNewline -NoClobber
