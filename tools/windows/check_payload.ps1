#requires -Version 7.0
param(
    [Parameter(Mandatory)] [string] $Directory,
    [Parameter(Mandatory)] [string] $Binary,
    [switch] $Wix,
    [hashtable] $Canon = @{},
    [string] $Notices
)
$ErrorActionPreference = 'Stop'
$files = @(Get-ChildItem -LiteralPath $Directory -Force)
if ($Wix) {
    $license = Get-Item -LiteralPath "$Directory/LICENSES.txt"
    if ($license.Name -cne 'LICENSES.txt' -or $license.PSIsContainer -or !$license.Length) {
        throw 'Expected LICENSES.txt in the cabinet.'
    }
    if ($Notices -and (Get-FileHash -LiteralPath $license.FullName).Hash -ne (Get-FileHash -LiteralPath $Notices).Hash) {
        throw 'Cabinet output differs from license notices.'
    }
    foreach ($path in $Canon.Keys) {
        $name = (Split-Path -Leaf $path).Replace('-','_')
        if ((Get-FileHash -LiteralPath "$Directory/$name").Hash -ne $Canon[$path]) {
            throw "Unexpected Canon model file: $name"
        }
        $files = @($files | Where-Object Name -cne $name)
    }
    $dlls = 'onnxruntime.dll','daw_probe.dll','daw_world.dll'
    $files = @($files | Where-Object { $_.Name -cne 'LICENSES.txt' -and $_.Name -cnotin $dlls })
}
if ($files.Count -ne 1 -or $files[0].Name -cne 'daw.exe' -or $files[0].PSIsContainer) {
    throw 'Unexpected cabinet contents.'
}
if ((Get-FileHash -LiteralPath $files[0].FullName).Hash -ne (Get-FileHash -LiteralPath $Binary).Hash) {
    throw 'Cabinet output differs from release binary.'
}
if ($Wix) {
    $lines = Get-Content -LiteralPath $license.FullName -Encoding utf8 -TotalCount 128
    foreach ($name in $dlls) {
        $hash = (Get-FileHash -LiteralPath "$Directory/$name").Hash
        if ($lines -notcontains "$name SHA-256: $hash") {
            throw "Unexpected voice runtime file: $name"
        }
    }
}
