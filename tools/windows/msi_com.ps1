# Windows Installer exposes a late-bound COM interface in PowerShell 7.
function Invoke-MsiMethod($Object, $Member, [object[]] $Arguments = @()) {
    $result = $Object.GetType().InvokeMember($Member,'InvokeMethod',$null,$Object,$Arguments)
    if ($null -ne $result) { return $result }
}
function Get-MsiProperty($Object, $Member, [object[]] $Arguments = @()) {
    $Object.GetType().InvokeMember($Member,'GetProperty',$null,$Object,$Arguments)
}
