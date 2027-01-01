# SPDX-License-Identifier: AGPL-3.0-or-later
# Restart the LAN sim after Studio Apply. Other servers stay up; the sim reloads world files.
[CmdletBinding()]
param()

$ErrorActionPreference = 'Stop'
$Root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
Set-Location $Root

$EnvFile = Join-Path $Root 'local-data\m3-test.env'
$LogDir = Join-Path $Root 'local-data\logs'
$PidFile = Join-Path $LogDir 'lan-pids.json'

if (Test-Path $EnvFile) {
    Get-Content $EnvFile | ForEach-Object {
        $line = $_.Trim()
        if (-not $line -or $line.StartsWith('#')) { return }
        $i = $line.IndexOf('=')
        if ($i -lt 1) { return }
        Set-Item -Path ("Env:" + $line.Substring(0, $i)) -Value $line.Substring($i + 1)
    }
}

$candidates = @()
if ($env:CURSED_MISTS_BIN_DIR) { $candidates += $env:CURSED_MISTS_BIN_DIR }
if ($env:UNDYING_BIN_DIR) { $candidates += $env:UNDYING_BIN_DIR }
$candidates += (Join-Path $Root 'target-lan\release')
if ($env:CARGO_TARGET_DIR) { $candidates += (Join-Path $env:CARGO_TARGET_DIR 'release') }
$BinDir = $candidates | Where-Object { Test-Path (Join-Path $_ 'sim.exe') } | Select-Object -First 1
if (-not $BinDir) { throw "No sim.exe found under: $($candidates -join ', ')" }

Get-Process -Name 'sim' -ErrorAction SilentlyContinue | ForEach-Object {
    Write-Host "Stopping sim pid=$($_.Id)"
    Stop-Process -Id $_.Id -Force -ErrorAction SilentlyContinue
}
Start-Sleep -Seconds 2

$log = Join-Path $LogDir 'sim.log'
if (Test-Path $log) { Remove-Item $log -Force }
$exe = Join-Path $BinDir 'sim.exe'
$cmdLine = "/c `"`"$exe`" >> `"$log`" 2>&1`""
Start-Process -FilePath 'cmd.exe' -ArgumentList $cmdLine -WorkingDirectory $Root -WindowStyle Hidden | Out-Null

$deadline = (Get-Date).AddSeconds(180)
while ((Get-Date) -lt $deadline) {
    if ((Test-Path $log) -and (Select-String -Path $log -Pattern 'serving' -SimpleMatch -Quiet -ErrorAction SilentlyContinue)) {
        Write-Host 'sim serving'
        if (Test-Path $PidFile) {
            try {
                $entries = @(Get-Content $PidFile -Raw | ConvertFrom-Json)
                $sim = Get-Process -Name 'sim' -ErrorAction SilentlyContinue | Select-Object -First 1
                if ($sim) {
                    foreach ($entry in $entries) {
                        if ($entry.Name -eq 'sim') { $entry.Pid = $sim.Id }
                    }
                    $entries | ConvertTo-Json | Set-Content $PidFile -Encoding utf8
                }
            } catch {}
        }
        exit 0
    }
    Start-Sleep -Milliseconds 500
}
throw "Timed out waiting for sim serving in $log"
