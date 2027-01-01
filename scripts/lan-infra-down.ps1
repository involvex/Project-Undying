# SPDX-License-Identifier: AGPL-3.0-or-later
# Stop local PostgreSQL (scoop), Redis, and NATS started by lan-infra-up.ps1.
# Never kills a foreign process that happens to hold 5432/6379/4222/8222.
[CmdletBinding()]
param()

$ErrorActionPreference = 'Stop'
$Root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
. (Join-Path $PSScriptRoot 'lan-port.ps1')

$Infra = Join-Path $Root 'local-data\infra'
$PgBin = Join-Path $env:USERPROFILE 'scoop\apps\postgresql\current\bin'
$PgData = Join-Path $env:USERPROFILE 'scoop\apps\postgresql\current\data'
$PidFile = Join-Path $Root 'local-data\logs\lan-pids.json'

Assert-LanNoForeignHolders -Root $Root -PidFile $PidFile

function Get-InfraOwners([int]$Port) {
    return @(Get-LanTcpPortOwner -Port $Port)
}

if (Test-LanTcpPort 5432) {
    $owners = @(Get-InfraOwners 5432)
    $stack = @($owners | Where-Object { Test-LanStackProcess -ProcessId $_.Pid -Root $Root -PidFile $PidFile })
    if ($stack.Count -gt 0) {
        $pgCtl = Join-Path $PgBin 'pg_ctl.exe'
        if (Test-Path $pgCtl) {
            Write-Host 'Stopping PostgreSQL with pg_ctl...'
            & $pgCtl -D $PgData stop -m fast
        } else {
            foreach ($row in $stack) { Stop-LanStackProcess -ProcessId $row.Pid -Label 'postgres' }
        }
    }
} else {
    Write-Host 'PostgreSQL already down on 127.0.0.1:5432'
}

if (Test-LanTcpPort 6379) {
    $owners = @(Get-InfraOwners 6379)
    $stack = @($owners | Where-Object { Test-LanStackProcess -ProcessId $_.Pid -Root $Root -PidFile $PidFile })
    if ($stack.Count -gt 0) {
        $cli = Join-Path $Infra 'redis\redis-cli.exe'
        if (Test-Path $cli) {
            Write-Host 'Stopping Redis with redis-cli shutdown...'
            & $cli -h 127.0.0.1 -p 6379 shutdown
            if ($LASTEXITCODE -ne 0) {
                foreach ($row in $stack) { Stop-LanStackProcess -ProcessId $row.Pid -Label 'redis-server' }
            }
        } else {
            foreach ($row in $stack) { Stop-LanStackProcess -ProcessId $row.Pid -Label 'redis-server' }
        }
    }
} else {
    Write-Host 'Redis already down on 127.0.0.1:6379'
}

$natsPorts = @(4222, 8222)
$natsStopped = $false
foreach ($port in $natsPorts) {
    if (-not (Test-LanTcpPort $port)) { continue }
    $owners = @(Get-InfraOwners $port)
    $stack = @($owners | Where-Object { Test-LanStackProcess -ProcessId $_.Pid -Root $Root -PidFile $PidFile })
    foreach ($row in $stack) {
        Stop-LanStackProcess -ProcessId $row.Pid -Label 'nats-server'
        $natsStopped = $true
    }
}
if (-not $natsStopped) {
    Write-Host 'NATS already down on 127.0.0.1:4222/8222'
}

Start-Sleep -Seconds 2
$left = @()
foreach ($port in @(5432, 6379, 4222, 8222)) {
    if (Test-LanTcpPort $port) { $left += $port }
}
if ($left.Count -gt 0) {
    throw ("Infrastructure ports still open after stop: {0}" -f ($left -join ', '))
}
Write-Host 'Infrastructure is down (5432/6379/4222/8222).'
