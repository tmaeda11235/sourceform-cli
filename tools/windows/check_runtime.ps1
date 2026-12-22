#requires -Version 7.0
[CmdletBinding()]
param([Parameter(Mandatory)] [string] $Binary, [switch] $ForDistribution)
$ErrorActionPreference = 'Stop'
$exe = Get-Item -LiteralPath $Binary
if ($exe.Name -cne 'daw.exe') { throw 'Expected daw.exe' }
$pe = [IO.File]::ReadAllBytes($exe.FullName)
$header = [BitConverter]::ToInt32($pe, 60)
if ([BitConverter]::ToInt32($pe,$header) -ne 0x4550 -or [BitConverter]::ToUInt16($pe,$header+4) -ne 0x8664) {
    throw 'Expected an x64 Windows executable.'
}
# Catch the known optional voice experiment without launching it.
if ([Text.Encoding]::ASCII.GetString($pe).Contains('voice-runtime-trial-')) {
    throw 'Voice runtime trial build detected. Rebuild the basic CLI with tools/windows/ci/build_release.ps1.'
}
$dumpbin = $null
$tool = Get-Command dumpbin.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
if ($tool) {
    $dumpbin = $tool.Source
} else {
    $vswhere = Join-Path ([Environment]::GetFolderPath('ProgramFilesX86')) 'Microsoft Visual Studio/Installer/vswhere.exe'
    if (Test-Path -LiteralPath $vswhere) {
        $dumpbin = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -find 'VC\Tools\MSVC\**\bin\Hostx64\x64\dumpbin.exe' |
            Select-Object -First 1
    }
}
if (!$dumpbin) { throw 'Install Visual Studio C++ x64 build tools or run in a Developer PowerShell with dumpbin.exe.' }
$report = & $dumpbin /nologo /dependents $exe.FullName
if ($LASTEXITCODE) { throw "dumpbin failed ($LASTEXITCODE)." }
$dlls = @($report | ForEach-Object { $_.Trim() } | Where-Object { $_ -match '^[\w.-]+\.dll$' })
if ($dlls -notcontains 'kernel32.dll') { throw 'Could not verify Windows DLL dependencies.' }
$dynamic = $dlls -match '^(vcruntime|msvcp\d|msvcr\d|concrt\d|vcomp\d|ucrtbase|api-ms-win-crt-)'
if ($dynamic) {
    throw "Dynamic MSVC runtime dependency: $($dynamic -join ', '). Rebuild with tools/windows/ci/build_release.ps1."
}

# Check the basic build before packaging. Old installed versions remain valid migration inputs.
if ($ForDistribution -and ![Text.Encoding]::ASCII.GetString($pe).Contains('only isolated --registered workers are supported')) {
    throw 'Expected a build restricted to isolated, registered workers. Rebuild with tools/windows/ci/build_release.ps1.'
}

if ($ForDistribution) {
    # Rust's prebuilt sysroot has its own CI paths. Reject local profiles and absolute CodeView paths.
    $text = [Text.Encoding]::UTF8.GetString($pe)
    $bytes = [Text.Encoding]::Latin1.GetString($pe)
    # CodeView's RSDS signature is followed by a 16-byte GUID and 4-byte age.
    if ($bytes -match 'RSDS[\s\S]{20}(?:[A-Z]:|[\\/])') {
        throw 'Absolute PDB path in release executable. Rebuild with tools/windows/ci/build_release.ps1.'
    }
    # GitHub-hosted Windows shares a generic profile name with Rust's prebuilt
    # libraries. Check the actual build locations instead of that shared name.
    $hosted = $env:GITHUB_ACTIONS -eq 'true' -and $env:SOURCEFORM_RUNNER -eq 'github-hosted'
    $paths = @($HOME)
    if ($hosted) {
        $rustup = if ($env:RUSTUP_HOME) { $env:RUSTUP_HOME } else { Join-Path $HOME '.rustup' }
        $paths = @($env:GITHUB_WORKSPACE, $env:RUNNER_TEMP, $env:CARGO_HOME, $rustup)
        if ($paths -contains $null -or $paths -contains '') { throw 'Missing GitHub build directory.' }
    }
    $text = $text.Replace('/','\')
    foreach ($path in $paths) {
        if (!$path) { continue }
        $local = $path.Replace('/','\')
        $wide = [Text.Encoding]::Latin1.GetString([Text.Encoding]::Unicode.GetBytes($local))
        $wideSlash = [Text.Encoding]::Latin1.GetString([Text.Encoding]::Unicode.GetBytes($local.Replace('\','/')))
        if ($text.Contains($local, [StringComparison]::OrdinalIgnoreCase) -or
            $bytes.Contains($wide) -or $bytes.Contains($wideSlash)) {
            throw 'Development path in release executable. Rebuild with tools/windows/ci/build_release.ps1.'
        }
    }
}
