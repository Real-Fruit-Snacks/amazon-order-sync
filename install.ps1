<#
.SYNOPSIS
  Install Amazon Order Sync from the expanded Windows release.
.DESCRIPTION
  The folder containing this script is the installation. Keep it in place.
  Run again to upgrade without replacing an existing configuration or notes.
  -Uninstall stops this copy and removes its own startup entry and shortcut.
.PARAMETER NotesPath
  Folder for new Markdown notes. Only used for a new configuration.
.PARAMETER NoAutostart
  Skip start-with-Windows registration.
.PARAMETER NoShortcut
  Skip creating the desktop shortcut.
#>
[CmdletBinding()]
param(
    [string]$NotesPath = (Join-Path $env:USERPROFILE 'AmazonOrders'),
    [switch]$NoAutostart,
    [switch]$NoShortcut,
    [switch]$Uninstall
)

$ErrorActionPreference = 'Stop'
$AppName = 'amazon-order-sync'
$Root = $PSScriptRoot
$Exe = Join-Path $Root 'AmazonOrderSync.exe'
$ConfigDir = Join-Path $env:APPDATA $AppName
$Config = Join-Path $ConfigDir 'config.json'
$RunKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$RunValue = 'AmazonOrderSync'
$Startup = '"{0}" --autostart' -f $Exe

function Get-ConfiguredPort {
    if (Test-Path -LiteralPath $Config) {
        $settings = Get-Content -LiteralPath $Config -Raw -Encoding UTF8 | ConvertFrom-Json
        if ($settings.port) { return [int]$settings.port }
    }
    return 27483
}

function Get-AppHealth([int]$Port) {
    try {
        $health = Invoke-RestMethod -Uri "http://127.0.0.1:$Port/api/health" -TimeoutSec 2
        if ($health.ok -and $health.pid -and $health.port -eq $Port -and $health.version -and $health.notesPath) {
            return $health
        }
    } catch { return $null }
}

function Stop-Tray([int]$Port) {
    # Only stop processes from this installation. Another release may be
    # running in a different folder, or using the same port for another user.
    $copies = @(Get-Process -Name AmazonOrderSync -ErrorAction SilentlyContinue |
        Where-Object { $_.Path -eq $Exe })
    $health = Get-AppHealth $Port
    if ($health -and $health.pid -notin $copies.Id) {
        if ($Uninstall) { return }
        throw '[x] Another copy is running. Quit it from its tray menu before installing.'
    }
    if ($health) {
        if ($health.headlessRunning) { throw '[!] Finish or stop the active sync before continuing.' }
        Invoke-RestMethod -Method Post -Uri "http://127.0.0.1:$Port/api/shutdown" -TimeoutSec 5 | Out-Null
        Start-Sleep -Milliseconds 800
    }
    foreach ($copy in $copies) {
        if (-not $copy.HasExited) {
            # The tray stays open after the local server finishes its shutdown.
            Stop-Process -InputObject $copy -ErrorAction Stop
            if (-not $copy.WaitForExit(10000)) { throw '[x] Quit Amazon Order Sync and try again.' }
        }
    }
}

function Set-AppShortcut {
    $desktop = [Environment]::GetFolderPath('Desktop')
    if (-not $desktop) { return }
    $link = Join-Path $desktop 'Amazon Order Sync.lnk'
    $exists = Test-Path -LiteralPath $link
    if ($Uninstall -and -not $exists) { return }
    $shell = New-Object -ComObject WScript.Shell
    $shortcut = $shell.CreateShortcut($link)
    if ($exists -and $shortcut.TargetPath -ne $Exe) {
        Write-Host '[i] Kept a desktop shortcut that points to another installation.'
        return
    }
    if ($Uninstall) {
        Remove-Item -LiteralPath $link
        return
    }
    $shortcut.TargetPath = $Exe
    $shortcut.WorkingDirectory = $Root
    $shortcut.IconLocation = "$Exe,0"
    $shortcut.Description = 'Open Amazon Order Sync and the local dashboard'
    $shortcut.Save()
    Write-Host "[ok] Desktop shortcut saved to $link"
}

$port = Get-ConfiguredPort
if ($Uninstall) {
    Stop-Tray $port
    $registered = (Get-ItemProperty -LiteralPath $RunKey -Name $RunValue -ErrorAction SilentlyContinue).$RunValue
    if ($registered -eq $Startup) { Remove-ItemProperty -LiteralPath $RunKey -Name $RunValue }
    if (-not $NoShortcut) { Set-AppShortcut }
    Write-Host '[ok] Removed startup integration for this installation.'
    Write-Host "[i] Kept your notes, $Config and the browser profile."
    Write-Host "[i] The program files remain in $Root."
    exit 0
}

foreach ($file in @($Exe, (Join-Path $Root 'browser-extension\manifest.json'))) {
    if (-not (Test-Path -LiteralPath $file -PathType Leaf)) {
        throw "[x] Missing $file. Expand the full Windows ZIP before installing."
    }
}
$version = (Get-Item -LiteralPath $Exe).VersionInfo.ProductVersion
$extension = Get-Content -LiteralPath (Join-Path $Root 'browser-extension\manifest.json') -Raw -Encoding UTF8 | ConvertFrom-Json
if (-not $version -or $version -ne $extension.version) {
    throw '[x] The program and extension versions differ. Expand the ZIP into a fresh folder.'
}
Write-Host "[i] Amazon Order Sync $version"
Stop-Tray $port

if (-not (Test-Path -LiteralPath $Config)) {
    New-Item -ItemType Directory -Force -Path $ConfigDir | Out-Null
    $NotesPath = [System.IO.Path]::GetFullPath($NotesPath)
    $defaults = [ordered]@{
        notesPath             = $NotesPath
        geminiApiKey          = ''
        port                  = 27483
        syncReminderDays      = 7
        autoSyncEnabled       = $false
        autoSyncIntervalHours = 24
        browserPath           = ''
        notificationsEnabled  = $true
    } | ConvertTo-Json
    [System.IO.File]::WriteAllText($Config, $defaults + [Environment]::NewLine, (New-Object System.Text.UTF8Encoding $false))
    Write-Host "[ok] Created $Config"
} else {
    Write-Host "[i] Using existing settings in $Config"
}

$tray = Start-Process -FilePath $Exe -WorkingDirectory $Root -WindowStyle Hidden -PassThru
for ($i = 0; $i -lt 30; $i++) {
    $health = Get-AppHealth $port
    if ($health -and $health.version -eq $version -and $health.pid -eq $tray.Id) { break }
    if ($tray.HasExited) { break }
    Start-Sleep -Milliseconds 500
}
if (-not $health -or $health.version -ne $version -or $health.pid -ne $tray.Id) {
    throw "[x] The app did not start on port $port. Check $env:LOCALAPPDATA\$AppName\tray.log and server.log."
}

if (-not $NoAutostart) {
    # Creating an existing Run key with -Force would remove unrelated entries.
    if (-not (Test-Path -LiteralPath $RunKey)) { New-Item -Path $RunKey | Out-Null }
    Set-ItemProperty -LiteralPath $RunKey -Name $RunValue -Value $Startup
    Write-Host '[ok] Amazon Order Sync will start with Windows.'
}
if (-not $NoShortcut) {
    try { Set-AppShortcut } catch { Write-Host "[!] Could not update your desktop shortcut. $($_.Exception.Message)" }
}
Write-Host "[ok] Dashboard running at http://127.0.0.1:$port/"
Write-Host "[i] Orders are saved in $($health.notesPath)"
Write-Host '[i] Open Extensions in your browser, enable Developer mode and choose Load unpacked.'
Write-Host "[i] Select $(Join-Path $Root 'browser-extension')"
