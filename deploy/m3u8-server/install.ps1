# Installs pianku-m3u8-server as a SYSTEM scheduled task that starts at boot
# and restarts on failure. Run in an elevated PowerShell next to the .exe:
#   powershell -ExecutionPolicy Bypass -File .\install.ps1
param(
    [string]$DataDir = "C:\ProgramData\pianku-m3u8",
    [string]$TaskName = "PianKuM3u8Server"
)
$ErrorActionPreference = "Stop"

$src = Join-Path $PSScriptRoot "pianku-m3u8-server.exe"
if (-not (Test-Path $src)) { throw "pianku-m3u8-server.exe not found next to install.ps1" }

New-Item -ItemType Directory -Force -Path $DataDir | Out-Null
$exe = Join-Path $DataDir "pianku-m3u8-server.exe"

if (Get-ScheduledTask -TaskName $TaskName -ErrorAction SilentlyContinue) {
    Stop-ScheduledTask -TaskName $TaskName -ErrorAction SilentlyContinue
    Start-Sleep -Seconds 2
}
Copy-Item $src $exe -Force

$cfg = Join-Path $DataDir "config.json"
if (-not (Test-Path $cfg)) {
    $bytes = New-Object byte[] 32
    [System.Security.Cryptography.RandomNumberGenerator]::Create().GetBytes($bytes)
    $token = ([System.BitConverter]::ToString($bytes) -replace "-", "").ToLower()
    $example = Get-Content (Join-Path $PSScriptRoot "config.example.json") -Raw | ConvertFrom-Json
    $example.api_token = $token
    $example.data_dir = $DataDir
    # PowerShell 5.1 "-Encoding UTF8" writes a BOM; write BOM-less UTF-8 instead.
    [System.IO.File]::WriteAllText($cfg, ($example | ConvertTo-Json), [System.Text.UTF8Encoding]::new($false))
    Write-Host "Created $cfg"
    Write-Host "API token (put it into PianKu settings): $token"
} else {
    Write-Host "Keeping existing $cfg"
}

$action = New-ScheduledTaskAction -Execute $exe -WorkingDirectory $DataDir
$trigger = New-ScheduledTaskTrigger -AtStartup
$principal = New-ScheduledTaskPrincipal -UserId "SYSTEM" -RunLevel Highest -LogonType ServiceAccount
$settings = New-ScheduledTaskSettingsSet -RestartCount 999 -RestartInterval (New-TimeSpan -Minutes 1) `
    -ExecutionTimeLimit ([TimeSpan]::Zero) -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries
Register-ScheduledTask -TaskName $TaskName -Action $action -Trigger $trigger -Principal $principal `
    -Settings $settings -Force | Out-Null

# The exe looks for config.json next to itself first, which is $DataDir.
Start-ScheduledTask -TaskName $TaskName
Start-Sleep -Seconds 2
Get-ScheduledTask -TaskName $TaskName | Select-Object TaskName, State
Write-Host "Log: $(Join-Path $DataDir 'm3u8-server.log')"
