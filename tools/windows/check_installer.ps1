#requires -Version 7.0
# Inspect a locally generated, trusted MSI without running an installation.
param(
    [Parameter(Mandatory)] [string] $Msi,
    [Parameter(Mandatory)] [string] $Binary,
    [Parameter(Mandatory)] [string] $Work,
    [Parameter(Mandatory)] [ValidatePattern('^[0-9a-fA-F]{64}$')] [string] $ExpectedHash,
    [switch] $Wix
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
Assert-MsiValue 'SELECT `FileName` FROM `File`' 'daw.exe'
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
Assert-MsiValue 'SELECT `Name` FROM `Registry`' 'InstallDir'
Assert-MsiValue 'SELECT `Value` FROM `Property` WHERE `Property` = ''UpgradeCode''' '{01544F36-A66E-4080-A227-B70763C1A543}'
Assert-MsiValue 'SELECT `Root` FROM `Registry`' '1'
Assert-MsiValue 'SELECT `Value` FROM `Registry`' '[DawDir]'
Assert-MsiValue 'SELECT `Key` FROM `Registry`' 'Software\Headless DAW'
Assert-MsiValue 'SELECT `ComponentId` FROM `Component`' '{EFB3899F-B296-4C7F-9D81-C1ED04B7FE24}'
Assert-MsiValue 'SELECT `Component_` FROM `Registry`' 'Cli'
Assert-MsiValue 'SELECT `Component_` FROM `File`' 'Cli'
Assert-MsiValue 'SELECT `KeyPath` FROM `Component` WHERE `Component` = ''Cli''' 'InstallDir'
Assert-MsiValue 'SELECT `Directory_` FROM `Component`' 'DawDir'
Assert-MsiValue 'SELECT `Attributes` FROM `Component`' '260'
Assert-MsiValue 'SELECT `File` FROM `File`' 'daw.exe'
Assert-MsiValue 'SELECT `Feature_` FROM `FeatureComponents` WHERE `Component_` = ''Cli''' 'Main'
Assert-MsiValue 'SELECT `Value` FROM `Property` WHERE `Property` = ''ARPNOMODIFY''' '1'
Assert-MsiValue 'SELECT `Argument` FROM `ControlEvent` WHERE `Dialog_` = ''Maintenance'' AND `Control_` = ''Remove'' AND `Event` = ''Remove'' AND `Ordering` = 1' 'ALL'
Assert-MsiValue 'SELECT `Argument` FROM `ControlEvent` WHERE `Dialog_` = ''Maintenance'' AND `Control_` = ''Cancel'' AND `Event` = ''EndDialog''' 'Exit'
if ($Wix) {
    Assert-MsiValue 'SELECT `Value` FROM `Property` WHERE `Property` = ''ProductCode''' '{D7909D8E-CFCE-4FA9-A788-86839BDE1E2B}'
    Assert-MsiValue 'SELECT `Value` FROM `Property` WHERE `Property` = ''ProductVersion''' '0.1.2'
} else {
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
    Assert-MsiValue 'SELECT `VersionMax` FROM `Upgrade` WHERE `ActionProperty` = ''WIX_UPGRADE_DETECTED''' '0.1.2'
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
& "$env:SystemRoot/System32/expand.exe" '-R' $embedded $verified | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'Cabinet extraction failed.' }
& "$PSScriptRoot/check_payload.ps1" -Directory $verified -Binary $exe.FullName
Write-Output "$verified/daw.exe"
