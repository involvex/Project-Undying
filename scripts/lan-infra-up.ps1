# SPDX-License-Identifier: AGPL-3.0-or-later
# Start local PostgreSQL (scoop), Redis, and NATS on 127.0.0.1 for the LAN stack.
[CmdletBinding()]
param()

$ErrorActionPreference = 'Stop'
$Root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$Infra = Join-Path $Root 'local-data\infra'
$PgBin = Join-Path $env:USERPROFILE 'scoop\apps\postgresql\current\bin'
$PgData = Join-Path $env:USERPROFILE 'scoop\apps\postgresql\current\data'

function Test-LocalPort([int]$Port) {
    try {
        $c = [System.Net.Sockets.TcpClient]::new()
        $c.Connect('127.0.0.1', $Port)
        $c.Close()
        return $true
    } catch {
        return $false
    }
}

if (-not (Test-LocalPort 5432)) {
    if (-not (Test-Path (Join-Path $PgBin 'pg_ctl.exe'))) {
        throw 'PostgreSQL not found under scoop. Install with: scoop install postgresql'
    }
    & (Join-Path $PgBin 'pg_ctl.exe') -D $PgData -l (Join-Path $env:USERPROFILE 'scoop\apps\postgresql\current\pgsql.log') start
} else {
    Write-Host 'PostgreSQL already on 127.0.0.1:5432'
}

if (-not (Test-LocalPort 6379)) {
    $redis = Join-Path $Infra 'redis\redis-server.exe'
    $conf = Join-Path $Infra 'redis\lan-redis.conf'
    if (-not (Test-Path $redis)) { throw "Missing $redis" }
    Start-Process -FilePath $redis -ArgumentList 'lan-redis.conf' -WorkingDirectory (Split-Path $redis) -WindowStyle Hidden
} else {
    Write-Host 'Redis already on 127.0.0.1:6379'
}

if (-not (Test-LocalPort 4222)) {
    $nats = Get-ChildItem (Join-Path $Infra 'nats') -Recurse -Filter 'nats-server.exe' | Select-Object -First 1 -ExpandProperty FullName
    if (-not $nats) { throw "Missing nats-server.exe under $Infra\nats" }
    Start-Process -FilePath $nats -ArgumentList '-a', '127.0.0.1', '-p', '4222', '--http_port', '8222' -WorkingDirectory $Infra -WindowStyle Hidden
} else {
    Write-Host 'NATS already on 127.0.0.1:4222'
}

Start-Sleep -Seconds 2
if (-not (Test-LocalPort 5432)) { throw 'PostgreSQL failed to listen on 5432' }
if (-not (Test-LocalPort 6379)) { throw 'Redis failed to listen on 6379' }
if (-not (Test-LocalPort 4222)) { throw 'NATS failed to listen on 4222' }
try {
    $h = Invoke-WebRequest -Uri 'http://127.0.0.1:8222/healthz' -UseBasicParsing -TimeoutSec 5
    Write-Host "NATS health $($h.StatusCode)"
} catch {
    throw "NATS healthz failed: $_"
}
Write-Host 'Infrastructure is up on 127.0.0.1 (5432/6379/4222).'
