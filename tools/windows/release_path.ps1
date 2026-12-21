#requires -Version 7.0
param([string] $TargetDir = $env:CARGO_TARGET_DIR)
if (!$TargetDir) { $TargetDir = Join-Path $PSScriptRoot '../../rust/target' }
$dir = Join-Path ([IO.Path]::GetFullPath($TargetDir, $PWD.Path)) 'windows-basic'
$target = 'x86_64-pc-windows-gnu'
[pscustomobject]@{
    TargetDir = $dir
    Target = $target
    Binary = Join-Path $dir "$target/release/daw.exe"
}
