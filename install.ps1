# chappe installer for Windows.
#
# Downloads the prebuilt binaries from GitHub Releases, verifies their SHA-256
# checksum and installs them for the current user. No administrator rights needed.
#
# Usage (PowerShell):
#   irm https://raw.githubusercontent.com/ansromanov/chappe/main/install.ps1 | iex
#
# By default it installs `chappe` (the command agents run) and `chappe-host` (the daemon
# that wakes idle sessions of this machine).
#
# Environment overrides:
#   CHAPPE_VERSION        release tag to install (default: latest), e.g. v0.4.0
#   CHAPPE_COMPONENTS     binaries to install, space separated (default: "chappe chappe-host")
#   CHAPPE_INSTALL_DIR    directory to install into (default: %LOCALAPPDATA%\chappe\bin)
#   CHAPPE_DOWNLOAD_BASE  address or folder to download from instead of GitHub (a mirror, a test)
#   CHAPPE_HOST_TASK=1    also register a scheduled task that starts chappe-host at logon
#                         (it is not started by this script)

$ErrorActionPreference = 'Stop'

$Repo = 'ansromanov/chappe'
$Version = if ($env:CHAPPE_VERSION) { $env:CHAPPE_VERSION } else { 'latest' }
$Components = if ($env:CHAPPE_COMPONENTS) { $env:CHAPPE_COMPONENTS -split '\s+' } else { @('chappe', 'chappe-host') }
$InstallDir = if ($env:CHAPPE_INSTALL_DIR) { $env:CHAPPE_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA 'chappe\bin' }

function Info($m) { Write-Host "==> $m" }
function Fail($m) { throw "error: $m" }

if (-not [Environment]::Is64BitOperatingSystem) { Fail 'chappe needs 64-bit Windows' }
if ($env:PROCESSOR_ARCHITECTURE -eq 'ARM64') { Fail 'there is no Windows ARM build yet (x86_64 only)' }
foreach ($c in $Components) {
    if ($c -notin @('chappe', 'chappe-bus', 'chappe-host')) { Fail "unknown component: $c (chappe or chappe-host)" }
}

$asset = 'chappe-windows-x86_64'
$archive = "$asset.zip"
if ($env:CHAPPE_DOWNLOAD_BASE) { $base = $env:CHAPPE_DOWNLOAD_BASE.TrimEnd('/', '\') }
elseif ($Version -eq 'latest') { $base = "https://github.com/$Repo/releases/latest/download" }
else { $base = "https://github.com/$Repo/releases/download/$Version" }

function Get-File($name, $to) {
    if ($base -match '^https?://') { Invoke-WebRequest -UseBasicParsing -Uri "$base/$name" -OutFile $to }
    else { Copy-Item -LiteralPath (Join-Path $base $name) -Destination $to }
}

$tmp = Join-Path ([IO.Path]::GetTempPath()) ("chappe-install-" + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $tmp | Out-Null
try {
    Info "Downloading $archive ($Version)"
    try { Get-File $archive (Join-Path $tmp $archive) } catch { Fail "failed to download $base/$archive (no Windows release yet?)" }
    try { Get-File 'SHA256SUMS' (Join-Path $tmp 'SHA256SUMS') } catch { Fail "failed to download $base/SHA256SUMS" }

    Info 'Verifying checksum'
    $actual = (Get-FileHash -Algorithm SHA256 -LiteralPath (Join-Path $tmp $archive)).Hash.ToLowerInvariant()
    $line = Get-Content (Join-Path $tmp 'SHA256SUMS') | Where-Object { $_ -match "^\S+\s+\*?$([regex]::Escape($archive))\s*$" } | Select-Object -First 1
    if (-not $line) { Fail "no checksum for $archive in SHA256SUMS" }
    $expected = ($line -split '\s+')[0].ToLowerInvariant()
    if ($expected -ne $actual) { Fail "checksum mismatch for $archive`n  expected: $expected`n  actual:   $actual" }

    Expand-Archive -LiteralPath (Join-Path $tmp $archive) -DestinationPath $tmp -Force
    New-Item -ItemType Directory -Path $InstallDir -Force | Out-Null
    $upgraded = @()
    foreach ($c in $Components) {
        $src = Join-Path $tmp "$asset\$c.exe"
        if (-not (Test-Path -LiteralPath $src)) { Fail "$c.exe is not in $archive" }
        # A running .exe cannot be overwritten, but it can be renamed away.
        $dest = Join-Path $InstallDir "$c.exe"
        $staged = "$dest.new"
        Copy-Item -LiteralPath $src -Destination $staged -Force
        # Copies renamed away by earlier installs; one that still runs stays.
        Get-ChildItem -LiteralPath $InstallDir -Filter "$c.exe.old-*" |
            Remove-Item -Force -ErrorAction SilentlyContinue
        $old = $null
        if (Test-Path -LiteralPath $dest) {
            $old = "$dest.old-" + [Guid]::NewGuid().ToString('N')
            Move-Item -LiteralPath $dest -Destination $old
            $upgraded += $c
        }
        try { Move-Item -LiteralPath $staged -Destination $dest }
        catch {
            if ($old) { Move-Item -LiteralPath $old -Destination $dest }
            throw
        }
        if ($old) { Remove-Item -LiteralPath $old -Force -ErrorAction SilentlyContinue }
        Info "Installed $(Join-Path $InstallDir "$c.exe")"
    }
}
finally {
    Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
}

# PATH of the user, so a new terminal (and a hook that inherits it) finds the commands.
$userPath = [string][Environment]::GetEnvironmentVariable('Path', 'User')
if (($userPath -split ';') -notcontains $InstallDir) {
    [Environment]::SetEnvironmentVariable('Path', ($userPath.TrimEnd(';') + ';' + $InstallDir).TrimStart(';'), 'User')
    Info "Added $InstallDir to your PATH (open a new terminal)"
}

if ($env:CHAPPE_HOST_TASK -eq '1' -and ($Components -contains 'chappe-host')) {
    $action = New-ScheduledTaskAction -Execute (Join-Path $InstallDir 'chappe-host.exe')
    $trigger = New-ScheduledTaskTrigger -AtLogOn -User "$env:USERDOMAIN\$env:USERNAME"
    $settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries `
        -ExecutionTimeLimit ([TimeSpan]::Zero) -RestartCount 3 -RestartInterval (New-TimeSpan -Minutes 1)
    Register-ScheduledTask -TaskName 'chappe-host' -Action $action -Trigger $trigger -Settings $settings `
        -Description 'chappe-host: wakes idle agent sessions of this machine' -Force | Out-Null
    Info 'Registered the scheduled task "chappe-host" (starts at logon; start it now with: Start-ScheduledTask chappe-host)'
}

if ($env:CHAPPE_INSTALL_HOOKS -eq '1' -and ($Components -contains 'chappe')) {
    Info 'Installing the Claude Code hooks'
    $hookArgs = @('install-hooks')
    if ($env:CHAPPE_CONFIG_DIR) { $hookArgs += @('--config-dir', $env:CHAPPE_CONFIG_DIR) }
    & (Join-Path $InstallDir 'chappe.exe') @hookArgs
    if ($LASTEXITCODE -ne 0) { Write-Warning 'could not install the hooks; see docs/hooks.md' }
}

# The installer does not restart anything: a running program stays on the old version.
if ($upgraded -contains 'chappe-host') {
    Write-Warning 'restart chappe-host to run the new version, e.g.: Stop-Process -Name chappe-host; Start-ScheduledTask chappe-host'
}
if ($upgraded -contains 'chappe-bus') { Write-Warning 'restart chappe-bus to run the new version' }

Info 'Set CHAPPE_URL and a token (%APPDATA%\chappe\token), then run: chappe doctor'
