#requires -Version 7.0
param([Parameter(Mandatory)][string]$GnuRoot)
$ErrorActionPreference = 'Stop'

# Match the components used to build Rust 1.70.0 for Windows GNU.
# The MinGW archive also ships older notices in CRLF form. Fetch their
# matching upstream text instead of downloading the entire compiler archive.
$rust = 'rust-lang/rust/1.70.0'
$gcc = 'gcc-mirror/gcc/releases/gcc-12.2.0'
$mingw = 'mingw-w64/mingw-w64/v10.0.0'
$bundled = 'mingw-w64/mingw-w64/a75ed63faee2a8417dcdd7a21a58534aa6c3f1b3'

function Get-ToolchainNotice($source, $path, $sha256) {
    $name = Split-Path $path -Leaf
    $doc = Join-Path $GnuRoot "share/doc/rust/$name"
    if ($source -eq $rust -and (Test-Path -LiteralPath $doc -PathType Leaf)) {
        $text = [IO.File]::ReadAllText($doc)
    } else {
        if ($name -eq 'COPYING.MinGW-w64-runtime.txt') {
            $name = "COPYING.MinGW-w64-runtime/$name"
        }
        $text = (Invoke-WebRequest -Uri "https://raw.githubusercontent.com/$source/$name").Content
    }
    if ($source -eq $bundled) { $text = $text -replace '\r?\n', "`r`n" }
    $bytes = [Text.Encoding]::UTF8.GetBytes($text)
    if ((Get-FileHash -InputStream ([IO.MemoryStream]::new($bytes))).Hash -ne $sha256) {
        throw "Toolchain notice mismatch: $path"
    }
    @{ path = "licenses/$path"; text = $text }
}

Get-ToolchainNotice $gcc 'gcc-12.2.0/COPYING.RUNTIME' '9d6b43ce4d8de0c878bf16b54d8e7a10d9bd42b75178153e3af6a815bdc90f74'
Get-ToolchainNotice $gcc 'gcc-12.2.0/COPYING3' '8ceb4b9ee5adedde47b31e975c1d90c73ad27b6b165a1dcd80c7c545eb65b903'
Get-ToolchainNotice $mingw 'mingw-w64/COPYING' '99a69660981156c21336fdb5661f89341b013c94e4bf9e1c7467b4745718397f'
Get-ToolchainNotice $mingw 'mingw-w64/COPYING.MinGW-w64-runtime.txt' 'e9b2dc02451ea29092a1f25fa0f3c07207ed421f1807dffb0c4e6dce69dee7bd'
Get-ToolchainNotice $bundled 'mingw-w64/toolchain/COPYING' '253aba9804544809db693d59153a57de7679be617e77f2e1fb2f9f4441f3fb61'
Get-ToolchainNotice $bundled 'mingw-w64/toolchain/COPYING.MinGW-w64-runtime.txt' 'e7a33fd8d164abd188ee629bbe3b07912419b29192a6bbfdce29de0ad4f0e7fb'
Get-ToolchainNotice $rust 'rust-1.70.0/COPYRIGHT' 'bd0581fef622b3d8b25836cf70feb7e1a7a6171ea9e440b46dfda74c46a0ed0d'
Get-ToolchainNotice $rust 'rust-1.70.0/LICENSE-APACHE' '62c7a1e35f56406896d7aa7ca52d0cc0d272ac022b5d2796e7d6905db8a3636a'
Get-ToolchainNotice $rust 'rust-1.70.0/LICENSE-MIT' '23f18e03dc49df91622fe2a76176497404e46ced8a715d9d2b67a7446571cca3'
