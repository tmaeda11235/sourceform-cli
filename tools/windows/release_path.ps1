#requires -Version 7.0
param([string] $TargetDir = $env:CARGO_TARGET_DIR)
if (!$TargetDir) { $TargetDir = Join-Path $PSScriptRoot '../../target' }
$dir = Join-Path ([IO.Path]::GetFullPath($TargetDir, $PWD.Path)) 'windows-basic'
$target = 'x86_64-pc-windows-gnu'
$canon = (Get-Content -LiteralPath "$PSScriptRoot/../../src/voice/canon_revision.txt" -Raw).Trim()
if ($canon -cnotmatch '^[a-f0-9]{40}$') { throw 'Invalid Canon revision.' }
[pscustomobject]@{
    CanonVersion = $canon.Substring(0, 7)
    TargetDir = $dir
    Target = $target
    Binary = Join-Path $dir "$target/release/daw.exe"
}
