# SPDX-License-Identifier: AGPL-3.0-or-later
# Start Cursed Mists game processes for a local LAN world (no Docker).
# Does not start CursedMistsLauncher or NewWorld.exe.
[CmdletBinding()]
param(
    [int]$ReadyTimeoutSec = 180
)

$ErrorActionPreference = 'Stop'
$Root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
Set-Location $Root
. (Join-Path $PSScriptRoot 'lan-port.ps1')

$EnvFile = Join-Path $Root 'local-data\m3-test.env'
$EdgeConfig = Join-Path $Root 'local-data\edge-http\edge.toml'
$LogDir = Join-Path $Root 'local-data\logs'
$PidFile = Join-Path $LogDir 'lan-pids.json'

if (-not (Test-Path $EnvFile)) { throw "Missing $EnvFile — run scripts\lan-setup.ps1 first" }
if (-not (Test-Path $EdgeConfig)) { throw "Missing $EdgeConfig — run scripts\lan-setup.ps1 first" }
if (Test-LanPidFileAlive -PidFile $PidFile) {
    throw "LAN stack already running — use scripts\infra.ps1 -Action Restart or lan-down.ps1 first"
}

# Prefer a dedicated Undying build dir (avoids shared CARGO_TARGET_DIR locks / OpenSSL fights).
$candidates = @()
if ($env:CURSED_MISTS_BIN_DIR) { $candidates += $env:CURSED_MISTS_BIN_DIR }
if ($env:UNDYING_BIN_DIR) { $candidates += $env:UNDYING_BIN_DIR }
$candidates += (Join-Path $Root 'target-lan\release')
if ($env:CARGO_TARGET_DIR) { $candidates += (Join-Path $env:CARGO_TARGET_DIR 'release') }
$candidates += (Join-Path $Root 'target\release')
$BinDir = $candidates | Where-Object { Test-Path (Join-Path $_ 'edge-http.exe') } | Select-Object -First 1
if (-not $BinDir) {
    throw "No edge-http.exe found under: $($candidates -join ', ')"
}
# Scoop OpenSSL DLLs (openssl-sys with OPENSSL_NO_VENDOR)
$opensslBin = Join-Path $env:USERPROFILE 'scoop\apps\openssl\current\bin'
if (Test-Path $opensslBin) {
    $env:Path = "$opensslBin;$env:Path"
}

$needed = @('edge-http.exe', 'world-director.exe', 'social.exe', 'sim.exe', 'rep-gateway.exe')
foreach ($name in $needed) {
    $path = Join-Path $BinDir $name
    if (-not (Test-Path $path)) { throw "Missing $path — cargo build --release those packages first" }
}

New-Item -ItemType Directory -Force -Path $LogDir | Out-Null

Get-Content $EnvFile | ForEach-Object {
    $line = $_.Trim()
    if (-not $line -or $line.StartsWith('#')) { return }
    $i = $line.IndexOf('=')
    if ($i -lt 1) { return }
    Set-Item -Path ("Env:" + $line.Substring(0, $i)) -Value $line.Substring($i + 1)
}

# Older LAN env files still name the missing C: Steam path. Prefer a live install.
$gameExe = if ($env:NW_GAME_DIR) { Join-Path $env:NW_GAME_DIR 'Bin64\NewWorld.exe' } else { '' }
if (-not $gameExe -or -not (Test-Path $gameExe)) {
    $fallback = 'F:\SteamLibrary\steamapps\common\New World'
    if (Test-Path (Join-Path $fallback 'Bin64\NewWorld.exe')) {
        $env:NW_GAME_DIR = $fallback
        $env:NW_SOCIAL_GAME_DIR = $fallback
        Write-Host "NW_GAME_DIR -> $fallback"
    }
}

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

function Wait-LogReady([string]$LogPath, [string]$Pattern, [int]$TimeoutSec, [string]$ProcessName) {
    $deadline = (Get-Date).AddSeconds($TimeoutSec)
    while ((Get-Date) -lt $deadline) {
        $alive = Get-Process -Name $ProcessName -ErrorAction SilentlyContinue
        if (-not $alive) {
            throw "Process $ProcessName exited early. See $LogPath"
        }
        if ((Test-Path $LogPath) -and (Select-String -Path $LogPath -Pattern $Pattern -SimpleMatch -Quiet -ErrorAction SilentlyContinue)) {
            return
        }
        Start-Sleep -Milliseconds 500
    }
    throw "Timed out waiting for '$Pattern' in $LogPath"
}

function Start-Server([string]$Name, [string]$ExeName, [string[]]$ArgumentList) {
    $exe = Join-Path $BinDir $ExeName
    $log = Join-Path $LogDir "$Name.log"
    if (Test-Path $log) { Remove-Item $log -Force }
    $argLine = ($ArgumentList | ForEach-Object {
        if ($_ -match '[\s"]') { '"{0}"' -f ($_ -replace '"', '""') } else { $_ }
    }) -join ' '
    $before = @(Get-Process -Name $Name -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Id)
    # cmd.exe keeps env from this process and appends stdout/stderr to one log.
    $cmdLine = "/c `"`"$exe`" $argLine >> `"$log`" 2>&1`""
    $wrapper = Start-Process -FilePath 'cmd.exe' -ArgumentList $cmdLine -WorkingDirectory $Root -PassThru -WindowStyle Hidden
    $child = $null
    $deadline = (Get-Date).AddSeconds(60)
    while ((Get-Date) -lt $deadline) {
        $after = @(Get-Process -Name $Name -ErrorAction SilentlyContinue)
        $child = $after | Where-Object { $before -notcontains $_.Id } | Select-Object -First 1
        if ($child) { break }
        # Wrapper exited with no child: hard failure.
        if ($wrapper.HasExited -and -not (Test-Path $log)) { break }
        if ($wrapper.HasExited -and (Test-Path $log) -and -not $child) {
            # Child may have exited already; keep waiting briefly for log-only cases.
            Start-Sleep -Milliseconds 200
            break
        }
        Start-Sleep -Milliseconds 400
    }
    if (-not $child) {
        $tail = if (Test-Path $log) { Get-Content $log -Tail 40 | Out-String } else { '(no log yet)' }
        throw "Failed to start $Name (wrapper pid $($wrapper.Id)). Log: $tail"
    }
    return [pscustomobject]@{
        Name = $Name
        Pid = $child.Id
        WrapperPid = $wrapper.Id
        Log = $log
    }
}

$infraPorts = @(5432, 6379, 4222)
$downPorts = @($infraPorts | Where-Object { -not (Test-LocalPort $_) })
if ($downPorts.Count -gt 0) {
    Write-Host "Infra ports not listening ($($downPorts -join ', ')) — running scripts\lan-infra-up.ps1..."
    & (Join-Path $PSScriptRoot 'lan-infra-up.ps1')
}

# New schema needs the contact key and applied migrations before serve.
$edgeExe = Join-Path $BinDir 'edge-http.exe'
$contactKey = Join-Path $Root 'local-data\secrets\contact.key'
if (-not (Test-Path $contactKey)) {
    Write-Host 'Creating local-data\secrets\contact.key...'
    & $edgeExe --config $EdgeConfig make-contact-key
    if ($LASTEXITCODE -ne 0) { throw "edge-http make-contact-key failed with $LASTEXITCODE" }
}
Write-Host 'Running edge-http migrate...'
& $edgeExe --config $EdgeConfig migrate
if ($LASTEXITCODE -ne 0) { throw "edge-http migrate failed with $LASTEXITCODE" }

Write-Host "Binaries from $BinDir"
$started = @()

Write-Host 'Starting edge-http...'
$edge = Start-Server 'edge-http' 'edge-http.exe' @('--config', $EdgeConfig, 'serve')
$started += $edge
$deadline = (Get-Date).AddSeconds($ReadyTimeoutSec)
$edgeReady = $false
while ((Get-Date) -lt $deadline) {
    if (-not (Get-Process -Id $edge.Pid -ErrorAction SilentlyContinue)) {
        $tail = if (Test-Path $edge.Log) { Get-Content $edge.Log -Tail 20 | Out-String } else { '(no log)' }
        throw "edge-http exited early. See $($edge.Log)`n$tail"
    }
    if ((Test-LocalPort 8443) -and (Test-LocalPort 8080)) { $edgeReady = $true; break }
    Start-Sleep -Milliseconds 400
}
if (-not $edgeReady) { throw "edge-http did not open 8443/8080 within ${ReadyTimeoutSec}s. See $($edge.Log)" }
Write-Host 'edge-http listening on 8443 and 8080'

Write-Host 'Starting world-director...'
$dir = Start-Server 'world-director' 'world-director.exe' @()
$started += $dir
Wait-LogReady $dir.Log 'serving' $ReadyTimeoutSec 'world-director'
Write-Host 'world-director serving'

Write-Host 'Starting social (can take >1 minute)...'
$social = Start-Server 'social' 'social.exe' @()
$started += $social
Wait-LogReady $social.Log 'serving' ([Math]::Max($ReadyTimeoutSec, 300)) 'social'
Write-Host 'social serving'

Write-Host 'Starting sim-1...'
$sim = Start-Server 'sim' 'sim.exe' @()
$started += $sim
Wait-LogReady $sim.Log 'serving' $ReadyTimeoutSec 'sim'
Wait-LogReady $dir.Log 'blocks assigned' $ReadyTimeoutSec 'world-director'
Write-Host 'sim serving; blocks assigned'

Write-Host 'Starting rep-gateway...'
$gw = Start-Server 'rep-gateway' 'rep-gateway.exe' @('serve')
$started += $gw
Wait-LogReady $gw.Log 'serving UDP' $ReadyTimeoutSec 'rep-gateway'
Write-Host 'rep-gateway serving UDP'

$started | Select-Object Name, Pid, Log | ConvertTo-Json | Set-Content $PidFile -Encoding utf8
Write-Host "Wrote $PidFile"
Write-Host 'LAN stack is up. Start CursedMistsLauncher yourself; use Create account then Play.'
Write-Host 'Stop with: powershell -File scripts\lan-down.ps1'
