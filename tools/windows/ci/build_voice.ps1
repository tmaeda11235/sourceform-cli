# Offline reproduction of voice-runtime-1 from verified archives.
# Inputs: Microsoft.ML.OnnxRuntime 1.20.1 NuGet, pyworld 0.3.5 source archive.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$OrtPackage,
    [Parameter(Mandatory)][string]$PyworldSource,
    [Parameter(Mandatory)][string]$BuildDirectory,
    [switch]$ForRelease
)
$ErrorActionPreference = 'Stop'

function Assert-VoiceDigest([string]$Path, [string]$Expected) {
    $digest = (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash
    if ($digest -ne $Expected) { throw "SHA-256 mismatch for $Path ($digest)" }
}

Assert-VoiceDigest $OrtPackage '9c32108e9a1c78b090a95c2a219f244dd5f067d4caf68fb0f967103f3f20839c'
Assert-VoiceDigest $PyworldSource '1b93e53cddb67a0e4faa34d6cf919ac6c662feb1c8c0ed901d71b595ab396aa3'
if ($ForRelease) {
    # Run in a separate PowerShell process so MSVC settings do not reach the GNU build.
    $vswhere = "${env:ProgramFiles(x86)}/Microsoft Visual Studio/Installer/vswhere.exe"
    $vs = & $vswhere -latest -products '*' -version '[17.0,18.0)' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
    if (!$vs) { throw 'Visual Studio 2022 x64 C++ tools are required.' }
    . "$vs/Common7/Tools/Launch-VsDevShell.ps1" -Arch amd64 -HostArch amd64 -SkipAutomaticLocation
}
$build = (New-Item -ItemType Directory -Path $BuildDirectory).FullName
$native = "$build/ort/runtimes/win-x64/native"
$src = "$PSScriptRoot/../../../rust/native/voice"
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
tar.exe -xf $PyworldSource -C $build pyworld-0.3.5/lib/World/src pyworld-0.3.5/lib/World/LICENSE.txt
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
    & "$src/build_world.cmd" "$build/pyworld-0.3.5/lib/World/src" "$build/world"
    if ($LASTEXITCODE) { throw 'WORLD adapter build failed.' }
} finally { $env:LINK = $previous }

# Keep unverified outputs outside the install directory.
Assert-VoiceDigest "$native/onnxruntime.dll" '4cb41e89b8bf30578e1dd95e9c40292d61974a4bfcd666409302c4f0c5aa8ce0'
# The release build pins its own two compiled adapters in the matching executable.
if (!$ForRelease) {
    Assert-VoiceDigest "$native/daw_probe.dll" '2b95a0ce2a238bcce5613bf177934f19db61f3338afd43ad89a335a37691f49d'
    Assert-VoiceDigest "$build/world/daw_world.dll" 'a212cd8e8fd5607988920e31d18b60679107be507b864a22fa78b422095dfdb1'
}
$runtime = (New-Item -ItemType Directory -Path "$build/runtime").FullName
Copy-Item -LiteralPath "$native/onnxruntime.dll","$native/daw_probe.dll","$build/world/daw_world.dll" -Destination $runtime
Write-Output $runtime
