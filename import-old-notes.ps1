<#
.SYNOPSIS
  Add missing notes and images from an AmazonOrders archive.
.DESCRIPTION
  Quit Amazon Order Sync, then run .\import-old-notes.ps1 -Zip .\AmazonOrders-old.zip.
  Existing notes and price history win. Machine-specific settings stay local.
#>
[CmdletBinding()]
param(
    [string]$Zip = (Join-Path $PSScriptRoot 'AmazonOrders-old.zip')
)
$ErrorActionPreference = 'Stop'
$Config = Join-Path $env:APPDATA 'amazon-order-sync\config.json'
if (-not (Test-Path -LiteralPath $Zip -PathType Leaf)) { throw "[x] Archive not found at $Zip" }
$cfg = Get-Content -LiteralPath $Config -Raw -Encoding UTF8 | ConvertFrom-Json
$port = if ($cfg.port) { [int]$cfg.port } else { 27483 }
$notes = if ($cfg.notesPath) { [string]$cfg.notesPath } else { '~/AmazonOrders' }
if ($notes -match '^~[\\/]') { $notes = Join-Path $env:USERPROFILE $notes.Substring(2) }
if (-not [System.IO.Path]::IsPathRooted($notes)) {
    throw '[x] Set an absolute notesPath in config.json before importing.'
}
$notes = [System.IO.Path]::GetFullPath($notes)
Write-Host "[i] Importing into $notes"

# Never stop a running service or copy into a folder it might be writing.
$health = $null
try { $health = Invoke-RestMethod -Uri "http://127.0.0.1:$port/api/health" -TimeoutSec 2 } catch { }
if ($health.ok) {
    throw '[!] Quit Amazon Order Sync from the tray before importing. No notes have changed.'
}

$tempRoot = [System.IO.Path]::GetFullPath([System.IO.Path]::GetTempPath())
$tmp = Join-Path $tempRoot ('aos-import-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $tmp -ErrorAction Stop | Out-Null
try {
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $archive = (Resolve-Path -LiteralPath $Zip).ProviderPath
    [System.IO.Compression.ZipFile]::ExtractToDirectory($archive, $tmp)
    $folders = @(Get-ChildItem -LiteralPath $tmp -Directory -Recurse |
        Where-Object { $_.Name -eq 'Orders' })
    if ($folders.Count -ne 1) {
        throw '[x] Choose an archive that contains one Orders folder. No notes have changed.'
    }
    $source = $folders[0].FullName
    $dest = Join-Path $notes 'Orders'
    $srcPh = Join-Path $folders[0].Parent.FullName '.price-history.json'
    $dstPh = Join-Path $notes '.price-history.json'
    $merged = 0
    if (Test-Path -LiteralPath $srcPh -PathType Leaf) {
        $old = Get-Content -LiteralPath $srcPh -Raw -Encoding UTF8 | ConvertFrom-Json
        $live = if (Test-Path -LiteralPath $dstPh) {
            Get-Content -LiteralPath $dstPh -Raw -Encoding UTF8 | ConvertFrom-Json
        } else { [pscustomobject]@{} }
        foreach ($property in $old.PSObject.Properties) {
            if (-not $live.PSObject.Properties[$property.Name]) {
                $live | Add-Member -NotePropertyName $property.Name -NotePropertyValue $property.Value
                $merged++
            }
        }
    }

    $added = 0
    $skipped = 0
    New-Item -ItemType Directory -Force -Path $dest | Out-Null
    foreach ($file in (Get-ChildItem -LiteralPath $source -Recurse -File)) {
        $relative = $file.FullName.Substring($source.Length).TrimStart('\')
        $target = Join-Path $dest $relative
        if (Test-Path -LiteralPath $target) { $skipped++ ; continue }
        $null = [System.IO.Directory]::CreateDirectory([System.IO.Path]::GetDirectoryName($target))
        [System.IO.File]::Copy($file.FullName, $target, $false)
        $added++
    }
    if ($merged) {
        $staged = $dstPh + '.' + [guid]::NewGuid().ToString('N')
        try {
            [System.IO.File]::WriteAllText($staged, ($live | ConvertTo-Json -Depth 64), (New-Object System.Text.UTF8Encoding $false))
            if (Test-Path -LiteralPath $dstPh) {
                $backup = $staged + '.old'
                [System.IO.File]::Replace($staged, $dstPh, $backup)
                Remove-Item -LiteralPath $backup -Force
            } else { [System.IO.File]::Move($staged, $dstPh) }
        } finally {
            if (Test-Path -LiteralPath $staged) { Remove-Item -LiteralPath $staged -Force }
        }
    }
    Write-Host "[ok] Added $added files, kept $skipped existing files and merged $merged price history entries."
    Write-Host '[i] Start Amazon Order Sync to view the imported notes.'
} finally {
    $resolved = (Resolve-Path -LiteralPath $tmp).ProviderPath
    if ($resolved -eq $tmp -and [System.IO.Path]::GetDirectoryName($resolved) -eq $tempRoot.TrimEnd('\') -and
        [System.IO.Path]::GetFileName($resolved) -match '^aos-import-[0-9a-f]{32}$') {
        Remove-Item -LiteralPath $resolved -Recurse -Force
    }
}
