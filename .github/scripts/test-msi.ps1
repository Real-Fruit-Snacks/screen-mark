# Installs and removes the MSI on a GitHub runner and checks what that does to the user's Path.
# An entry such as %USERPROFILE%\bin only works while the value is a REG_EXPAND_SZ.
param([Parameter(Mandatory)][string]$Msi)
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted') {
    throw 'This changes the Path of the user who runs it, so it only runs on a machine of GitHub.'
}

$Msi = (Resolve-Path $Msi).Path
$own = "$env:LOCALAPPDATA\screen-mark\"
$environment = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $true)
function Read-UserPath {
    $value = $environment.GetValue('Path', $null, 'DoNotExpandEnvironmentNames')
    [pscustomobject]@{ Value = $value; Kind = if ($null -ne $value) { $environment.GetValueKind('Path') } }
}
function Invoke-Installer([string]$Action) {
    $run = Start-Process msiexec.exe -ArgumentList $Action, "`"$Msi`"", '/qn', '/norestart', '/l*v', 'msi.log' -Wait -PassThru
    if ($run.ExitCode -ne 0) { Get-Content msi.log -Tail 40; throw "msiexec $Action ended with $($run.ExitCode)" }
}

$failed = $false
$original = Read-UserPath
try {
    foreach ($before in '%USERPROFILE%\bin;C:\kept', 'C:\kept') {
        $environment.SetValue('Path', $before, 'ExpandString')
        Invoke-Installer '/i'
        $installed = Read-UserPath
        Invoke-Installer '/x'
        $removed = Read-UserPath
        "Before     ExpandString: $before", "Installed  $($installed.Kind): $($installed.Value)", "Removed    $($removed.Kind): $($removed.Value)", ''
        if ($installed.Value -ne "$before;$own") { $failed = $true; "::error::Expected the Path to be $before;$own" }
        if ($removed.Value -ne $before) { $failed = $true; '::error::Removing the program did not bring the Path back.' }
        # Without a variable in it, the kind makes no difference.
        $kinds = if ($before.Contains('%')) { @('ExpandString') } else { 'ExpandString', 'String' }
        if ($installed.Kind -notin $kinds -or $removed.Kind -notin $kinds) { $failed = $true; '::error::The Path has changed its kind, so it stops working.' }
    }
} finally {
    if ($null -eq $original.Value) { $environment.DeleteValue('Path', $false) }
    else { $environment.SetValue('Path', $original.Value, $original.Kind) }
    Remove-Item msi.log -ErrorAction Ignore
}
if ($failed) { exit 1 }
