#Requires -RunAsAdministrator
<#
.SYNOPSIS
    Stops and removes the vmsensors Windows Service and unregisters Perflib v2 counters.
#>
[CmdletBinding()]
param(
    [string]$InstallDir = "C:\Program Files\vmsensors",
    [string]$ServiceName = "vmsensors",
    [switch]$PurgeConfig
)

$ErrorActionPreference = "Stop"

$existing = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue
if ($existing) {
    Write-Host "Stopping $ServiceName service..."
    Stop-Service -Name $ServiceName -Force -ErrorAction SilentlyContinue
    Write-Host "Deleting $ServiceName service..."
    & sc.exe delete $ServiceName | Out-Null
    Start-Sleep -Seconds 1
}

$ManifestPath = Join-Path $InstallDir "vmsensors.man"
if (Test-Path $ManifestPath) {
    Write-Host "Unregistering Perflib v2 counter manifest..."
    & unlodctr.exe "/m:$ManifestPath" | Out-Null
}

if (Test-Path $InstallDir) {
    Write-Host "Removing $InstallDir..."
    Remove-Item -Recurse -Force $InstallDir
}

if ($PurgeConfig) {
    $ConfigDir = "$env:ProgramData\vmsensors"
    if (Test-Path $ConfigDir) {
        Write-Host "Removing $ConfigDir..."
        Remove-Item -Recurse -Force $ConfigDir
    }
}

Write-Host "vmsensors uninstalled."
