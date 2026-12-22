# Offline reproduction of voice-runtime-1 from verified archives.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$OrtPackage,
    [Parameter(Mandatory)][string]$PyworldSource,
    [Parameter(Mandatory)][string]$BuildDirectory,
    [switch]$ForRelease
)
$ErrorActionPreference = 'Stop'

$runtimePins = Get-Content -LiteralPath "$PSScriptRoot/../../../src/voice/windows_runtime.json" -Raw | ConvertFrom-Json
$world = "pyworld-$($runtimePins.pyworld_version)/lib/World"

function Assert-VoiceDigest([string]$Path, [string]$Expected) {
    $digest = (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash
    if ($digest -ne $Expected) { throw "SHA-256 mismatch for $Path ($digest)" }
}

Assert-VoiceDigest $OrtPackage $runtimePins.sha256.ort_archive
Assert-VoiceDigest $PyworldSource $runtimePins.sha256.pyworld_archive
if ($ForRelease) {
    # Run in a separate PowerShell process so MSVC settings do not reach the GNU build.
    $vswhere = "${env:ProgramFiles(x86)}/Microsoft Visual Studio/Installer/vswhere.exe"
    $vs = & $vswhere -latest -products '*' -version '[17.0,18.0)' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
    if (!$vs) { throw 'Visual Studio 2022 x64 C++ tools are required.' }
    . "$vs/Common7/Tools/Launch-VsDevShell.ps1" -Arch amd64 -HostArch amd64 -SkipAutomaticLocation
}
$build = (New-Item -ItemType Directory -Path $BuildDirectory).FullName
$native = "$build/ort/runtimes/win-x64/native"
$src = "$PSScriptRoot/../../../native/voice"
$zip = [IO.Compression.ZipFile]::OpenRead((Resolve-Path -LiteralPath $OrtPackage).Path)
try {
    foreach ($entry in $zip.Entries) {
        if ($entry.FullName -cmatch '^(LICENSE|ThirdPartyNotices\.txt|build/native/include/.+\.h|runtimes/win-x64/native/onnxruntime\.(dll|lib))$') {
            $path = Join-Path "$build/ort" $entry.FullName
            [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($path))
            [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $path)
        }
    }
} finally { $zip.Dispose() }
tar.exe -xf $PyworldSource -C $build "$world/src" "$world/LICENSE.txt"
if ($LASTEXITCODE) { throw 'Cannot extract WORLD sources.' }

$previous = $env:LINK
try {
    $env:LINK = '/Brepro'
    # MSVC object layout depends on the source path. Use a fixed relative name.
    Copy-Item -LiteralPath "$src/ort_probe.cpp" -Destination $native
    Push-Location -LiteralPath $native
    try {
        cl.exe /nologo /LD /MD /EHsc /std:c++17 /O2 /I../../../build/native/include ort_probe.cpp onnxruntime.lib /link /OUT:daw_probe.dll
    } finally { Pop-Location }
    if ($LASTEXITCODE) { throw 'ORT adapter build failed.' }
    & "$src/build_world.cmd" "$build/$world/src" "$build/world"
    if ($LASTEXITCODE) { throw 'WORLD adapter build failed.' }
} finally { $env:LINK = $previous }

# Keep unverified outputs outside the install directory.
Assert-VoiceDigest "$native/onnxruntime.dll" $runtimePins.sha256.onnxruntime
# The release build pins its own two compiled adapters in the matching executable.
if (!$ForRelease) {
    Assert-VoiceDigest "$native/daw_probe.dll" $runtimePins.sha256.daw_probe
    Assert-VoiceDigest "$build/world/daw_world.dll" $runtimePins.sha256.daw_world
}
$runtime = (New-Item -ItemType Directory -Path "$build/runtime").FullName
Copy-Item -LiteralPath "$native/onnxruntime.dll","$native/daw_probe.dll","$build/world/daw_world.dll" -Destination $runtime
Write-Output $runtime
