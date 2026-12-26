# Installs and removes the MSI on a GitHub runner and checks what that does to the user's Path.
# An entry such as %USERPROFILE%\bin only works while the value is a REG_EXPAND_SZ.
param([Parameter(Mandatory)][string]$Msi)
$ErrorActionPreference = 'Stop'
if (-not $env:GITHUB_ACTIONS) { throw 'This changes the Path of the user who runs it, so it only runs on GitHub.' }

$environment = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $true)
function Read-UserPath { "$($environment.GetValueKind('Path')): $($environment.GetValue('Path', '', 'DoNotExpandEnvironmentNames'))" }
function Invoke-Installer([string]$Action) {
    $run = Start-Process msiexec.exe -ArgumentList $Action, "`"$(Resolve-Path $Msi)`"", '/qn', '/norestart', '/l*v', 'msi.log' -Wait -PassThru
    if ($run.ExitCode -ne 0) { Get-Content msi.log -Tail 40; throw "msiexec $Action ended with $($run.ExitCode)" }
}

$failed = $false
foreach ($before in '%USERPROFILE%\bin;C:\kept', 'C:\kept') {
    $environment.SetValue('Path', $before, 'ExpandString')
    $start = Read-UserPath
    Invoke-Installer '/i'
    $installed = Read-UserPath
    Invoke-Installer '/x'
    $removed = Read-UserPath
    "Before     $start", "Installed  $installed", "Removed    $removed", ''
    if (-not $installed.Contains($before) -or $installed -notmatch 'screen-mark') { $failed = $true; '::error::The installer lost an entry of the Path or did not add its own.' }
    if ($before.Contains('%') -and -not ($installed.StartsWith('ExpandString') -and $removed.StartsWith('ExpandString'))) { $failed = $true; '::error::%USERPROFILE% in the Path stops working.' }
}
Remove-Item msi.log
if ($failed) { exit 1 }
