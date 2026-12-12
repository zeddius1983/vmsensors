#Requires -RunAsAdministrator
<#
.SYNOPSIS
    Installs vmsensors-win, registers Perflib v2 counters, and starts the Windows Service.
#>
[CmdletBinding()]
param(
    [string]$InstallDir = "C:\Program Files\vmsensors",
    [string]$ConfigDir  = "$env:ProgramData\vmsensors",
    [string]$ServiceName = "vmsensors"
)

$ErrorActionPreference = "Stop"
$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path

$ExeSrc      = Join-Path $ScriptDir "vmsensors-win.exe"
$ManifestSrc = Join-Path $ScriptDir "vmsensors.man"
$ConfigSrc   = Join-Path $ScriptDir "guest.example.toml"

if (-not (Test-Path $ExeSrc)) {
    throw "vmsensors-win.exe not found next to install.ps1 ($ExeSrc)"
}
if (-not (Test-Path $ManifestSrc)) {
    throw "vmsensors.man not found next to install.ps1 ($ManifestSrc)"
}

# Stop existing service if upgrading
$existing = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue
if ($existing) {
    Write-Host "Stopping existing $ServiceName service..."
    Stop-Service -Name $ServiceName -Force -ErrorAction SilentlyContinue
    sc.exe delete $ServiceName | Out-Null
    Start-Sleep -Seconds 1
}

New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
New-Item -ItemType Directory -Force -Path $ConfigDir  | Out-Null

$ExeDst      = Join-Path $InstallDir "vmsensors-win.exe"
$ManifestDst = Join-Path $InstallDir "vmsensors.man"
$ConfigDst   = Join-Path $ConfigDir  "guest.toml"

Copy-Item -Force $ExeSrc $ExeDst

# Patch applicationIdentity in manifest if installing to a non-default path
$manifestContent = Get-Content -Raw -Path $ManifestSrc
$manifestContent = $manifestContent -replace 'applicationIdentity="[^"]+"', "applicationIdentity=`"$ExeDst`""
Set-Content -Path $ManifestDst -Value $manifestContent -Encoding UTF8

if ((Test-Path $ConfigSrc) -and -not (Test-Path $ConfigDst)) {
    Copy-Item $ConfigSrc $ConfigDst
    Write-Host "Created default config at $ConfigDst"
}

Write-Host "Registering Perflib v2 counter manifest..."
& unlodctr.exe "/m:$ManifestDst" 2>$null | Out-Null
& lodctr.exe "/m:$ManifestDst"
if ($LASTEXITCODE -ne 0) {
    throw "lodctr.exe failed with exit code $LASTEXITCODE"
}

Write-Host "Creating and starting Windows Service '$ServiceName'..."
& sc.exe create $ServiceName "binPath= `"$ExeDst`" --config `"$ConfigDst`"" start= auto DisplayName= "vmsensors Host Telemetry" | Out-Null
if ($LASTEXITCODE -ne 0) {
    throw "sc.exe create failed with exit code $LASTEXITCODE"
}
& sc.exe description $ServiceName "Streams Linux hypervisor hardware telemetry over virtio-serial into Windows Performance Counters." | Out-Null
& sc.exe failure $ServiceName reset= 86400 actions= restart/5000/restart/5000/restart/10000 | Out-Null

Start-Service -Name $ServiceName
Write-Host "vmsensors installed and running. Verify with: Get-Counter '\Host CPU Package\Temperature (0.1 C)'"
