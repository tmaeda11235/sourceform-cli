#requires -Version 7.0
param(
    [Parameter(Mandatory)][ValidatePattern('^[0-9a-f]{40}$')][string]$Revision,
    [Parameter(Mandatory)][string]$Binary,
    [Parameter(Mandatory)][string]$Msi,
    [Parameter(Mandatory)][string]$Output
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$root = (Resolve-Path "$PSScriptRoot/../../..").Path
$files = @(Import-Csv -LiteralPath "$PSScriptRoot/notices.tsv" -Delimiter "`t")
if ($files.Count -ne 63 -or ($files.path | Sort-Object -Unique).Count -ne 63) { throw 'Unexpected notice list.' }
$msiHash = (Get-FileHash -LiteralPath $Msi).Hash.ToLowerInvariant()
if ($msiHash -ne (Get-Content -LiteralPath "$Msi.sha256" -Raw).Trim()) { throw 'MSI hash changed.' }
$exeHash = (Get-FileHash -LiteralPath $Binary).Hash.ToLowerInvariant()
$body = (Get-Content -LiteralPath "$PSScriptRoot/BINARY-NOTICES.txt.in" -Raw -Encoding utf8).
    Replace('@revision@', $Revision).Replace('@MSI@', $msiHash).Replace('@daw.exe@', $exeHash)
$out = (New-Item -Type Directory -Path $Output).FullName
$archive = Join-Path $out 'Sourceform-CLI-0.1.0-notices.zip'
$zip = [IO.Compression.ZipFile]::Open($archive, 'Create')
try {
    foreach ($row in $files) {
        if ($row.path -notmatch '^[A-Za-z0-9_.+/-]+$' -or $row.path -match '(^/|\.\.)') {
            throw "Invalid notice path: $($row.path)"
        }
        $path = Join-Path $root $row.path
        if ((Get-FileHash -LiteralPath $path).Hash -ne $row.sha256) { throw "Notice mismatch: $($row.path)" }
        [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip, $path, $row.path)
    }
    $entry = $zip.CreateEntry('BINARY-NOTICES.txt').Open()
    try { $entry.Write([Text.Encoding]::UTF8.GetBytes($body)) } finally { $entry.Dispose() }
} finally {
    $zip.Dispose()
}
$package = Join-Path $out 'Sourceform-CLI-x64.msi'
Copy-Item -LiteralPath $Msi -Destination $package
if ((Get-FileHash -LiteralPath $package).Hash -ne $msiHash) { throw 'MSI copy mismatch.' }
$zipHash = (Get-FileHash -LiteralPath $archive).Hash.ToLowerInvariant()
@(
    "$msiHash  Sourceform-CLI-x64.msi"
    "$zipHash  Sourceform-CLI-0.1.0-notices.zip"
) | Set-Content "$out/SHA256SUMS.txt" -Encoding ascii
