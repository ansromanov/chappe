# Wrapper for chappe-host on Windows: sets the environment the daemon needs, runs
# chappe-host.exe and starts it again, with a growing pause, if it exits.
# Register it to run at logon with chappe-host-task.ps1 (same folder).
#
#   .\chappe-host.ps1 -Url https://chappe.example.com
#
# The token is read by the daemon, never by this script, and is never printed or logged here.
# Without -TokenFile (or CHAPPE_HOST_TOKEN_FILE) the daemon uses its own rule: the first of
# $XDG_CONFIG_HOME, %APPDATA% and ~/.config that holds chappe\host-token (see docs/host.md).
[CmdletBinding()]
param(
    # The address of chappe-bus: there is no default (CHAPPE_URL).
    [string]$Url = $env:CHAPPE_URL,
    [string]$BinDir = (Join-Path $env:LOCALAPPDATA 'chappe\bin'),
    # Only if the token is not where the daemon looks by itself (CHAPPE_HOST_TOKEN_FILE).
    [string]$TokenFile = $env:CHAPPE_HOST_TOKEN_FILE,
    # Full paths of the tools, if they are not on the PATH of the task (CHAPPE_HOST_CLAUDE, CHAPPE_HOST_CODEX).
    [string]$Claude = $env:CHAPPE_HOST_CLAUDE,
    [string]$Codex = $env:CHAPPE_HOST_CODEX,
    # A cheaper model for wakes, if wanted (CHAPPE_HOST_CLAUDE_MODEL).
    [string]$ClaudeModel = $env:CHAPPE_HOST_CLAUDE_MODEL,
    [int]$MinDelaySeconds = 5,
    [int]$MaxDelaySeconds = 300
)
$ErrorActionPreference = 'Stop'

if (-not $Url) { throw 'no service address: pass -Url or set CHAPPE_URL' }
$exe = Join-Path $BinDir 'chappe-host.exe'
if (-not (Test-Path $exe)) { throw "chappe-host.exe not found in $BinDir (pass -BinDir)" }

$env:CHAPPE_URL = $Url
if ($TokenFile) { $env:CHAPPE_HOST_TOKEN_FILE = $TokenFile }
if ($Claude) { $env:CHAPPE_HOST_CLAUDE = $Claude }
if ($Codex) { $env:CHAPPE_HOST_CODEX = $Codex }
if ($ClaudeModel) { $env:CHAPPE_HOST_CLAUDE_MODEL = $ClaudeModel }
# The woken sessions inherit this PATH and must find `chappe`.
if (($env:Path -split ';') -notcontains $BinDir) { $env:Path = "$BinDir;$env:Path" }

$delay = $MinDelaySeconds
while ($true) {
    $started = Get-Date
    & $exe
    $code = $LASTEXITCODE
    # A run that lasted a minute counts as healthy: the back-off starts again.
    if (((Get-Date) - $started).TotalSeconds -ge 60) { $delay = $MinDelaySeconds }
    Write-Host "chappe-host exited with $code; starting again in $delay s"
    Start-Sleep -Seconds $delay
    $delay = [Math]::Min($delay * 2, $MaxDelaySeconds)
}
