#requires -Version 7.0
# Inspect a locally generated, trusted MSI without running an installation.
param(
    [Parameter(Mandatory)] [string] $Msi,
    [Parameter(Mandatory)] [string] $Binary,
    [Parameter(Mandatory)] [string] $Work,
    [Parameter(Mandatory)] [ValidatePattern('^[0-9a-fA-F]{64}$')] [string] $ExpectedHash,
    [switch] $Wix,
    [switch] $ExpectCanon,
    [string] $Notices
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
. "$PSScriptRoot/msi_com.ps1"
$installer = New-Object -ComObject WindowsInstaller.Installer
$msi = (Get-Item -LiteralPath $Msi).FullName
$exe = Get-Item -LiteralPath $Binary
$work = (Get-Item -LiteralPath $Work).FullName
# Reopen read-only. Verify the embedded cabinet, only managed
# executable and the two confirmation paths without running msiexec.
try {
    $db = Invoke-MsiMethod $installer OpenDatabase @($msi,0)
} catch {
    throw "Cannot open MSI database: $($_.Exception.Message)"
}
if ((Get-FileHash -LiteralPath $msi).Hash -ne $ExpectedHash) {
    throw 'MSI differs from the recorded build.'
}
function Assert-MsiValue([string] $Query, [string] $Expected) {
    $queryView = Invoke-MsiMethod $db OpenView @($Query)
    Invoke-MsiMethod $queryView Execute
    $row = Invoke-MsiMethod $queryView Fetch
    if (-not $row -or (Get-MsiProperty $row StringData @(1)) -ne $Expected -or
        (Invoke-MsiMethod $queryView Fetch)) { throw "Unexpected MSI rows for $Query" }
    Invoke-MsiMethod $queryView Close
}
Assert-MsiValue 'SELECT `FileName` FROM `File` WHERE `File` = ''daw.exe'' AND `Component_` = ''Cli''' 'daw.exe'
Assert-MsiValue 'SELECT `Cabinet` FROM `Media`' '#daw.cab'
# Read the embedded _Streams payload for both current and archived installers.
$embedded = Join-Path $work 'embedded.cab'
$stream = Invoke-MsiMethod $db OpenView @('SELECT `Data` FROM `_Streams` WHERE `Name` = ''daw.cab''')
Invoke-MsiMethod $stream Execute
$payload = Invoke-MsiMethod $stream Fetch
if (-not $payload) { throw 'Missing embedded daw.cab.' }
$length = Get-MsiProperty $payload DataSize @(1)
if ($length -le 0) { throw 'Empty embedded CAB.' }
# msiReadStreamBytes (1) maps each byte to one character, including NUL.
$bytes = Invoke-MsiMethod $payload ReadStream @(1, $length, 1)
[IO.File]::WriteAllBytes($embedded, [Text.Encoding]::GetEncoding(28591).GetBytes($bytes))
Invoke-MsiMethod $stream Close
if ((Get-Item -LiteralPath $embedded).Length -ne $length) { throw 'Embedded CAB size mismatch.' }
Assert-MsiValue 'SELECT `Control_Default` FROM `Dialog` WHERE `Dialog` = ''Setup''' 'Install'
Assert-MsiValue 'SELECT `Control_Default` FROM `Dialog` WHERE `Dialog` = ''Maintenance''' 'Cancel'
Assert-MsiValue 'SELECT `Condition` FROM `InstallUISequence` WHERE `Action` = ''Maintenance''' 'Installed AND NOT REMOVE'
Assert-MsiValue 'SELECT `Argument` FROM `ControlEvent` WHERE `Event` = ''Remove''' 'ALL'
Assert-MsiValue 'SELECT `Name` FROM `Registry` WHERE `Component_` = ''Cli''' 'InstallDir'
Assert-MsiValue 'SELECT `Value` FROM `Property` WHERE `Property` = ''UpgradeCode''' '{01544F36-A66E-4080-A227-B70763C1A543}'
Assert-MsiValue 'SELECT `Root` FROM `Registry` WHERE `Component_` = ''Cli''' '1'
Assert-MsiValue 'SELECT `Value` FROM `Registry` WHERE `Component_` = ''Cli''' '[DawDir]'
Assert-MsiValue 'SELECT `Key` FROM `Registry` WHERE `Component_` = ''Cli''' 'Software\Headless DAW'
Assert-MsiValue 'SELECT `ComponentId` FROM `Component` WHERE `Component` = ''Cli''' '{EFB3899F-B296-4C7F-9D81-C1ED04B7FE24}'
Assert-MsiValue 'SELECT `KeyPath` FROM `Component` WHERE `Component` = ''Cli''' 'InstallDir'
Assert-MsiValue 'SELECT `Directory_` FROM `Component` WHERE `Component` = ''Cli''' 'DawDir'
Assert-MsiValue 'SELECT `Attributes` FROM `Component` WHERE `Component` = ''Cli''' '260'
Assert-MsiValue 'SELECT `Feature_` FROM `FeatureComponents` WHERE `Component_` = ''Cli''' 'Main'
Assert-MsiValue 'SELECT `Value` FROM `Property` WHERE `Property` = ''ARPNOMODIFY''' '1'
Assert-MsiValue 'SELECT `Argument` FROM `ControlEvent` WHERE `Dialog_` = ''Maintenance'' AND `Control_` = ''Remove'' AND `Event` = ''Remove'' AND `Ordering` = 1' 'ALL'
Assert-MsiValue 'SELECT `Argument` FROM `ControlEvent` WHERE `Dialog_` = ''Maintenance'' AND `Control_` = ''Cancel'' AND `Event` = ''EndDialog''' 'Exit'
$canon = @{}
$canonDir = 'canon-' + (& "$PSScriptRoot/release_path.ps1").CanonVersion
if ($Wix) {
    Assert-MsiValue 'SELECT `DefaultDir` FROM `Directory` WHERE `Directory` = ''VoiceDir'' AND `Directory_Parent` = ''DawDir''' 'VOICE1|voice-runtime-1'
    Assert-MsiValue 'SELECT `Directory_` FROM `Component` WHERE `Component` = ''Voice'' AND `KeyPath` = ''VoiceDirKey''' 'VoiceDir'
    Assert-MsiValue 'SELECT `Feature_` FROM `FeatureComponents` WHERE `Component_` = ''Voice''' 'Main'
    Assert-MsiValue 'SELECT `Value` FROM `Registry` WHERE `Registry` = ''VoiceDirKey'' AND `Root` = 1 AND `Component_` = ''Voice'' AND `Key` = ''Software\Headless DAW'' AND `Name` = ''VoiceDir''' '[VoiceDir]'
    $view = Invoke-MsiMethod $db OpenView @('SELECT `Directory` FROM `Directory` WHERE `Directory` = ''CanonDir''')
    Invoke-MsiMethod $view Execute
    $hasCanon = [bool](Invoke-MsiMethod $view Fetch)
    Invoke-MsiMethod $view Close
    if ($PSBoundParameters.ContainsKey('ExpectCanon') -and $hasCanon -ne $ExpectCanon) {
        throw 'Unexpected Canon packaging mode.'
    }
    if ($hasCanon) {
        Assert-MsiValue 'SELECT `DefaultDir` FROM `Directory` WHERE `Directory` = ''CanonDir'' AND `Directory_Parent` = ''DawDir''' "CANON|$canonDir"
        # Match the runtime package layout, excluding training-only inputs.
        $profileData = Get-Content -LiteralPath "$PSScriptRoot/../../src/voice/canon_profile.json" -Raw | ConvertFrom-Json -AsHashtable
        $canon['graphs/report.json'] = $profileData.report_sha256
        foreach ($key in $profileData.graph_sha256.Keys) {
            $canon["graphs/$key.onnx"] = $profileData.graph_sha256[$key]
        }
        foreach ($key in $profileData.model_sha256.Keys) {
            if ($key -like '*.yaml' -or $key -in 'out_acoustic_scaler_var.npy','out_timelag_scaler_var.npy') { continue }
            $canon["model/$key"] = $profileData.model_sha256[$key]
        }
        if ($canon.Count -ne 23) { throw 'Unexpected Canon profile.' }
        foreach ($folder in 'graphs','model') {
            $id = if ($folder -eq 'graphs') { 'CanonGraphs' } else { 'CanonModel' }
            Assert-MsiValue ('SELECT `DefaultDir` FROM `Directory` WHERE `Directory` = ''{0}Dir'' AND `Directory_Parent` = ''CanonDir''' -f $id) $folder
            Assert-MsiValue ('SELECT `Directory_` FROM `Component` WHERE `Component` = ''{0}'' AND `KeyPath` = ''{0}Key''' -f $id) "${id}Dir"
            Assert-MsiValue ('SELECT `Feature_` FROM `FeatureComponents` WHERE `Component_` = ''{0}''' -f $id) 'Main'
            foreach ($path in $canon.Keys -like "$folder/*") {
                $name = Split-Path -Leaf $path
                if ($name -notmatch '^[A-Za-z0-9_][A-Za-z0-9_.-]+$') { throw 'Invalid Canon filename.' }
                $query = 'SELECT `FileName` FROM `File` WHERE `File` = ''{0}'' AND `Component_` = ''{1}''' -f $name.Replace('-','_'),$id
                $view = Invoke-MsiMethod $db OpenView @($query)
                Invoke-MsiMethod $view Execute
                $row = Invoke-MsiMethod $view Fetch
                if (!$row -or ((Get-MsiProperty $row StringData @(1)) -split '[|]')[-1] -cne $name) { throw "Incorrect MSI file: $name" }
                Invoke-MsiMethod $view Close
            }
        }
    }
    $voiceFiles = @{ 'onnxruntime.dll'='ORT.dll'; 'daw_probe.dll'='PROBE.dll'; 'daw_world.dll'='WORLD.dll' }
    foreach ($file in $voiceFiles.Keys) {
        Assert-MsiValue ('SELECT `FileName` FROM `File` WHERE `File` = ''{0}'' AND `Component_` = ''Voice''' -f $file) "$($voiceFiles[$file])|$file"
    }
    Assert-MsiValue 'SELECT `Value` FROM `Property` WHERE `Property` = ''ProductCode''' '{60389272-3227-42E6-9480-15BEEB435E87}'
    Assert-MsiValue 'SELECT `Value` FROM `Property` WHERE `Property` = ''ProductVersion''' '0.1.3'
    Assert-MsiValue 'SELECT `File` FROM `File` WHERE `File` <> ''daw.exe'' AND `Component_` = ''Cli''' 'LICENSES.txt'
    Assert-MsiValue 'SELECT `FileName` FROM `File` WHERE `File` = ''LICENSES.txt'' AND `Component_` = ''Cli''' 'LICENSES.txt'
    Assert-MsiValue 'SELECT `Text` FROM `Control` WHERE `Dialog_` = ''Setup'' AND `Control` = ''Licenses'' AND `Type` = ''Text''' 'Sourceform CLI: AGPL-3.0-or-later. For license terms and third-party notices, see [DawDir]LICENSES.txt'
} else {
    Assert-MsiValue 'SELECT `File` FROM `File`' 'daw.exe'
    Assert-MsiValue 'SELECT `Value` FROM `Property` WHERE `Property` = ''ProductCode''' '{63FA9103-C34F-4E2B-BD7E-16BA4FA9047B}'
    Assert-MsiValue 'SELECT `Value` FROM `Property` WHERE `Property` = ''ProductVersion''' '0.1.0'
}
if ($Wix) {
    Assert-MsiValue 'SELECT `Condition` FROM `LaunchCondition` WHERE `Condition` <> ''NOT WIX_DOWNGRADE_DETECTED''' 'NOT WIX_UPGRADE_DETECTED OR (NOT RollbackDisabled AND NOT DISABLEROLLBACK)'
    Assert-MsiValue 'SELECT `Condition` FROM `LaunchCondition` WHERE `Condition` = ''NOT WIX_DOWNGRADE_DETECTED''' 'NOT WIX_DOWNGRADE_DETECTED'
    Assert-MsiValue 'SELECT `UpgradeCode` FROM `Upgrade` WHERE `ActionProperty` = ''WIX_UPGRADE_DETECTED''' '{01544F36-A66E-4080-A227-B70763C1A543}'
    Assert-MsiValue 'SELECT `Attributes` FROM `Upgrade` WHERE `ActionProperty` = ''WIX_UPGRADE_DETECTED''' '1'
    Assert-MsiValue 'SELECT `Source` FROM `CustomAction` WHERE `Action` = ''SetDawDir''' 'DawDir'
    foreach ($table in 'InstallUISequence','InstallExecuteSequence') {
        # Require unconditional detection and launch checks in both full and silent paths.
        Assert-MsiValue ('SELECT `Sequence` FROM `' + $table + '` WHERE `Action` = ''FindRelatedProducts'' AND `Condition` IS NULL') '25'
        Assert-MsiValue ('SELECT `Sequence` FROM `' + $table + '` WHERE `Action` = ''LaunchConditions'' AND `Condition` IS NULL') '100'
        Assert-MsiValue ('SELECT `Action` FROM `' + $table + '` WHERE `Action` = ''SetDawDir'' AND `Sequence` > 800 AND `Sequence` < 1000') 'SetDawDir'
    }
    Assert-MsiValue 'SELECT `Target` FROM `CustomAction` WHERE `Action` = ''SetDawDir''' '[LocalAppDataFolder]Programs\Headless DAW\'
    # The action runs the embedded basic release, never the file on the user's PATH.
    Assert-MsiValue 'SELECT `Name` FROM `Binary`' 'DawPathTool'
    $view = Invoke-MsiMethod $db OpenView @('SELECT `Data` FROM `Binary`')
    Invoke-MsiMethod $view Execute
    $row = Invoke-MsiMethod $view Fetch
    $size = Get-MsiProperty $row DataSize @(1)
    if ($size -ne $exe.Length) { throw 'PATH helper size mismatch.' }
    $data = Invoke-MsiMethod $row ReadStream @(1,$size,1)
    Invoke-MsiMethod $view Close
    $digest = [Security.Cryptography.SHA256]::HashData([Text.Encoding]::Latin1.GetBytes($data))
    if ([Convert]::ToHexString($digest) -ne (Get-FileHash -LiteralPath $exe.FullName).Hash) {
        throw 'PATH helper differs from the basic release.'
    }
    Assert-MsiValue 'SELECT `Value` FROM `Property` WHERE `Property` = ''DAW_PATH''' '1'
    Assert-MsiValue 'SELECT `Value` FROM `Property` WHERE `Property` = ''DawChecked''' '1'
    Assert-MsiValue 'SELECT `Property` FROM `Control` WHERE `Dialog_` = ''Setup'' AND `Control` = ''PathChoice''' 'DawChecked'
    Assert-MsiValue 'SELECT `Argument` FROM `ControlEvent` WHERE `Event` = ''[DAW_PATH]'' AND `Condition` = ''NOT DawChecked''' '0'
    Assert-MsiValue 'SELECT `Type` FROM `RegLocator` WHERE `Root` = 1 AND `Name` = ''PathReceipt''' '18'
    foreach ($action in 'DawAppend','DawSkip','DawForget') {
        $argument = @{DawAppend='add'; DawSkip='skip'; DawForget='remove'}[$action]
        $query = 'SELECT `Target` FROM `CustomAction` WHERE `Action` = ''{0}'' AND `Type` = 1538 AND `Source` = ''DawPathTool''' -f $action
        Assert-MsiValue $query "__msi-path $argument"
    }
    Assert-MsiValue 'SELECT `VersionMax` FROM `Upgrade` WHERE `ActionProperty` = ''WIX_UPGRADE_DETECTED''' '0.1.3'
    Assert-MsiValue 'SELECT `Sequence` FROM `InstallExecuteSequence` WHERE `Action` = ''InstallInitialize''' '1500'
    Assert-MsiValue 'SELECT `Sequence` FROM `InstallExecuteSequence` WHERE `Action` = ''InstallExecute'' AND `Condition` = ''NOT Installed''' '6500'
    Assert-MsiValue 'SELECT `Sequence` FROM `InstallExecuteSequence` WHERE `Action` = ''RemoveExistingProducts'' AND `Condition` IS NULL' '6501'
    Assert-MsiValue 'SELECT `Sequence` FROM `InstallExecuteSequence` WHERE `Action` = ''InstallFinalize''' '6600'
    foreach ($query in @(
        'SELECT `Value` FROM `Property` WHERE `Property` = ''ALLUSERS''',
        'SELECT `Name` FROM `_Tables` WHERE `Name` = ''Environment'''
    )) {
        $view = Invoke-MsiMethod $db OpenView @($query)
        Invoke-MsiMethod $view Execute
        if (Invoke-MsiMethod $view Fetch) { throw "Unexpected machine scope or PATH change: $query" }
        Invoke-MsiMethod $view Close
    }
}
[void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($db)
$verified = (New-Item -ItemType Directory -Path "$work/verified").FullName
& "$env:SystemRoot/System32/expand.exe" $embedded '-F:*' $verified | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'Cabinet extraction failed.' }
& "$PSScriptRoot/check_payload.ps1" -Directory $verified -Binary $exe.FullName -Wix:$Wix -Notices $Notices -Canon $canon
if ($Wix) {
    # expand.exe extracts cabinet identifiers flat. Reconstruct the verified MSI layout.
    if ($canon.Count) {
        foreach ($folder in 'graphs','model') {
            New-Item -ItemType Directory -Path "$verified/$canonDir/$folder" | Out-Null
        }
        foreach ($path in $canon.Keys) {
            Move-Item -LiteralPath "$verified/$((Split-Path -Leaf $path).Replace('-','_'))" -Destination "$verified/$canonDir/$path"
        }
    }
    $dir = (New-Item -ItemType Directory -Path "$verified/voice-runtime-1").FullName
    foreach ($file in $voiceFiles.Keys) {
        Move-Item -LiteralPath "$verified/$file" -Destination $dir
    }
}
Write-Output "$verified/daw.exe"
