# Registers chappe-host.ps1 (same folder) as a scheduled task of the current user: it starts
# at logon in a hidden window, has no execution time limit and is restarted if it fails.
# Running it again replaces the task. Remove it with: Unregister-ScheduledTask chappe-host -Confirm:$false
#
#   .\chappe-host-task.ps1 -Url https://chappe.example.com
#
# The token file is not touched and not read here.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Url,
    [string]$TaskName = 'chappe-host',
    # The folder of chappe-host.exe.
    [string]$BinDir = (Join-Path $env:LOCALAPPDATA 'chappe\bin'),
    [string]$TokenFile,
    [string]$Claude,
    [string]$Codex,
    [string]$ClaudeModel,
    [switch]$StartNow
)
$ErrorActionPreference = 'Stop'

$wrapper = Join-Path $PSScriptRoot 'chappe-host.ps1'
if (-not (Test-Path $wrapper)) { throw "chappe-host.ps1 not found next to this script" }

# Quote values for the command line of the task.
function Q([string]$v) { '"' + $v.Replace('"', '\"') + '"' }
$arguments = "-NoProfile -NonInteractive -WindowStyle Hidden -ExecutionPolicy Bypass -File $(Q $wrapper) -Url $(Q $Url) -BinDir $(Q $BinDir)"
foreach ($pair in @(@('TokenFile', $TokenFile), @('Claude', $Claude), @('Codex', $Codex), @('ClaudeModel', $ClaudeModel))) {
    if ($pair[1]) { $arguments += " -$($pair[0]) $(Q $pair[1])" }
}

$user = "$env:USERDOMAIN\$env:USERNAME"
$action = New-ScheduledTaskAction -Execute 'powershell.exe' -Argument $arguments
$trigger = New-ScheduledTaskTrigger -AtLogOn -User $user
$settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -Hidden `
    -ExecutionTimeLimit ([TimeSpan]::Zero) -RestartCount 3 -RestartInterval (New-TimeSpan -Minutes 1) `
    -MultipleInstances IgnoreNew
$principal = New-ScheduledTaskPrincipal -UserId $user -LogonType Interactive -RunLevel Limited
Register-ScheduledTask -TaskName $TaskName -Action $action -Trigger $trigger -Settings $settings -Principal $principal `
    -Description 'chappe-host: wakes idle agent sessions of this machine' -Force | Out-Null
Write-Host "Registered the scheduled task `"$TaskName`" (starts at logon)."
if ($StartNow) { Start-ScheduledTask -TaskName $TaskName; Write-Host 'Started.' }
else { Write-Host "Start it now with: Start-ScheduledTask $TaskName" }
