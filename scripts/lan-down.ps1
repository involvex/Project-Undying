# SPDX-License-Identifier: AGPL-3.0-or-later
# Stop the Cursed Mists LAN game processes started by lan-up.ps1, plus mists-admin.
[CmdletBinding()]
param()

$ErrorActionPreference = 'Stop'
$Root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$PidFile = Join-Path $Root 'local-data\logs\lan-pids.json'

# Prefer graceful close for sim/gateway so the sim can save players.
$order = @('mists-admin', 'rep-gateway', 'sim', 'social', 'world-director', 'edge-http')

function Stop-Named([string]$Name) {
    $procs = @(Get-Process -Name $Name -ErrorAction SilentlyContinue)
    foreach ($p in $procs) {
        Write-Host "Stopping $Name pid=$($p.Id)"
        try {
            $null = $p.CloseMainWindow()
        } catch {}
        $deadline = (Get-Date).AddSeconds(15)
        while (-not $p.HasExited -and (Get-Date) -lt $deadline) {
            Start-Sleep -Milliseconds 400
            $p.Refresh()
        }
        if (-not $p.HasExited) {
            Write-Host "Force-stopping $Name pid=$($p.Id)"
            Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue
        }
    }
}

if (Test-Path $PidFile) {
    try {
        $entries = Get-Content $PidFile -Raw | ConvertFrom-Json
        if ($entries -isnot [System.Array]) { $entries = @($entries) }
        foreach ($name in $order) {
            $match = $entries | Where-Object { $_.Name -eq $name }
            foreach ($m in @($match)) {
                if ($m.Pid -and (Get-Process -Id $m.Pid -ErrorAction SilentlyContinue)) {
                    Write-Host "Stopping $($m.Name) pid=$($m.Pid) from pid file"
                    $proc = Get-Process -Id $m.Pid
                    try { $null = $proc.CloseMainWindow() } catch {}
                    $deadline = (Get-Date).AddSeconds(15)
                    while (-not $proc.HasExited -and (Get-Date) -lt $deadline) {
                        Start-Sleep -Milliseconds 400
                        $proc.Refresh()
                    }
                    if (-not $proc.HasExited) {
                        Stop-Process -Id $m.Pid -Force -ErrorAction SilentlyContinue
                    }
                }
            }
        }
    } catch {
        Write-Warning ("Could not read {0}: {1}" -f $PidFile, $_)
    }
}

foreach ($name in $order) {
    Stop-Named $name
}

if (Test-Path $PidFile) {
    Remove-Item $PidFile -Force
}
Write-Host 'LAN game processes stopped.'
