# Installs and removes the MSI on a GitHub runner and checks what that does to the user's Path
# and to start on login. An entry such as %USERPROFILE%\bin only works while the value is a
# REG_EXPAND_SZ. -Newer is the same program packed as a later version, to update to.
param([Parameter(Mandatory)][string]$Msi, [Parameter(Mandatory)][string]$Newer)
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted') {
    throw 'This changes the Path of the user who runs it, so it only runs on a machine of GitHub.'
}

$Msi = (Resolve-Path $Msi).Path
$Newer = (Resolve-Path $Newer).Path
$own = "$env:LOCALAPPDATA\screen-mark\"
$environment = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $true)
# By its name each time: Windows Installer deletes a key it has emptied, and an open one goes with it
$startup = 'HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Run'
function Read-UserPath {
    $value = $environment.GetValue('Path', $null, 'DoNotExpandEnvironmentNames')
    [pscustomobject]@{ Value = $value; Kind = if ($null -ne $value) { $environment.GetValueKind('Path') } }
}
function Invoke-Installer([string]$Action, [string]$File = $Msi) {
    $run = Start-Process msiexec.exe -ArgumentList $Action, "`"$File`"", '/qn', '/norestart', '/l*v', 'msi.log' -Wait -PassThru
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

    # What "Start on login" in the tray menu writes, here and in a copy unpacked from the ZIP.
    # Each step: the action, the file, the entry before it and the one that has to be there after it.
    $login = "`"${own}screen-mark.exe`""
    $other = '"C:\portable\screen-mark.exe"'
    foreach ($step in @('/i', $Msi, $login, $login), @('/i', $Newer, $login, $login), @('/x', $Newer, $login, $null),
                      @('/i', $Msi, $null, $null), @('/x', $Msi, $other, $other)) {
        if ($step[2]) { [Microsoft.Win32.Registry]::SetValue($startup, 'screen-mark', $step[2]) }
        else { Remove-ItemProperty "Registry::$startup" -Name screen-mark -ErrorAction Ignore }
        Invoke-Installer $step[0] $step[1]
        $now = [Microsoft.Win32.Registry]::GetValue($startup, 'screen-mark', $null)
        "Start on login, $($step[0]) $(Split-Path $step[1] -Leaf): $($step[2] ?? 'off') -> $($now ?? 'off')"
        if ($now -ne $step[3]) { $failed = $true; "::error::Expected $($step[3] ?? 'no entry')." }
    }
    if (Test-Path "${own}screen-mark.exe") { $failed = $true; '::error::The program is still there.' }
} finally {
    Remove-ItemProperty "Registry::$startup" -Name screen-mark -ErrorAction Ignore
    if ($null -eq $original.Value) { $environment.DeleteValue('Path', $false) }
    else { $environment.SetValue('Path', $original.Value, $original.Kind) }
    Remove-Item msi.log -ErrorAction Ignore
}
if ($failed) { exit 1 }
