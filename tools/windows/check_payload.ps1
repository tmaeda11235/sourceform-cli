#requires -Version 7.0
param(
    [Parameter(Mandatory)] [string] $Directory,
    [Parameter(Mandatory)] [string] $Binary
)
$ErrorActionPreference = 'Stop'
$files = @(Get-ChildItem -LiteralPath $Directory -Force)
if ($files.Count -ne 1 -or $files[0].Name -cne 'daw.exe' -or $files[0].PSIsContainer) {
    throw 'Expected only daw.exe in the cabinet.'
}
if ((Get-FileHash -LiteralPath $files[0].FullName).Hash -ne (Get-FileHash -LiteralPath $Binary).Hash) {
    throw 'Cabinet output differs from release binary.'
}
