#requires -Version 7.0
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$GnuRoot,
    [Parameter(Mandatory)][string]$TargetDir,
    [Parameter(Mandatory)][string]$DependencyHome,
    [string]$VoiceRuntime
)
$ErrorActionPreference='Stop'
if (!$IsWindows) { throw 'Build the x64 package on Windows.' }
$paths=& "$PSScriptRoot/../release_path.ps1" -TargetDir $TargetDir
if ($paths.Target -ne 'x86_64-pc-windows-gnu') { throw 'Use the GNU source snapshot.' }
$gnu=(Resolve-Path -LiteralPath $GnuRoot).Path
$cargo=Join-Path $gnu 'bin/cargo.exe'
$rustc=Join-Path $gnu 'bin/rustc.exe'
$linker=Join-Path $gnu "lib/rustlib/$($paths.Target)/bin/self-contained/x86_64-w64-mingw32-gcc.exe"
if ((& $rustc -vV) -notcontains 'host: x86_64-pc-windows-gnu' -or
    (& $rustc --version) -notlike 'rustc 1.70.0 *' -or
    (& $cargo -V) -notlike 'cargo 1.70.0 *' -or !(Test-Path -LiteralPath $linker)) {
    throw 'Expected Rust 1.70.0 GNU x64 with rust-mingw and cargo.'
}
$root=(Resolve-Path "$PSScriptRoot/../../..").Path
$out=(New-Item -Type Directory -Path $paths.TargetDir).FullName
$homeDir=(Resolve-Path -LiteralPath $DependencyHome).Path
$tmp=(New-Item -Type Directory -Path "$out/tmp").FullName
$build=[Diagnostics.ProcessStartInfo]::new($cargo)
$build.UseShellExecute=$false
$build.WorkingDirectory=Join-Path $root 'rust'
foreach ($key in @($build.Environment.Keys)) {
    if ($key -like 'CARGO_*' -or $key -in 'RUSTFLAGS','RUSTC_WRAPPER','RUSTC_WORKSPACE_WRAPPER','RUSTDOCFLAGS','LIB','LIBPATH','INCLUDE'){
        [void]$build.Environment.Remove($key)
    }
}
$build.Environment['RUSTC']=$rustc
$build.Environment['RUSTDOC']=Join-Path $gnu 'bin/rustdoc.exe'
$build.Environment['CARGO_HOME']=$homeDir
$build.Environment['CARGO_NET_OFFLINE']='true'
$build.Environment['TEMP']=$tmp
$build.Environment['TMP']=$tmp
$build.Environment['CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER']=$linker
if ($VoiceRuntime) {
    foreach ($adapter in 'probe','world') {
        $digest = (Get-FileHash -LiteralPath "$VoiceRuntime/daw_$adapter.dll" -Algorithm SHA256).Hash
        $build.Environment["DAW_$($adapter.ToUpperInvariant())_SHA256"] = $digest.ToLowerInvariant()
    }
}
$build.Environment['CARGO_ENCODED_RUSTFLAGS']=@(
    if ($VoiceRuntime) { '--cfg=ci_voice' }
    '-Clink-self-contained=yes'
    "--remap-path-prefix=$root=/source"
    "--remap-path-prefix=$homeDir=/cargo"
    "--remap-path-prefix=$out=/target"
    "--remap-path-prefix=$gnu=/rustup"
) -join [char]31
foreach ($arg in 'rustc','--release','--frozen','--features','basic-release','--bin','daw','--target',$paths.Target,'--target-dir',$out,'--',"-Clink-arg=-Wl,-Map=$out/daw.map"){
    $build.ArgumentList.Add($arg)
}
$process=[Diagnostics.Process]::Start($build)
try {
    $process.WaitForExit()
    if($process.ExitCode) { throw "GNU build failed ($($process.ExitCode))." }
} finally {
    $process.Dispose()
}
& "$PSScriptRoot/../check_runtime.ps1" -ForDistribution -Binary $paths.Binary
$paths.Binary
