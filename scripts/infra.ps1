# SPDX-License-Identifier: AGPL-3.0-or-later
# One entry point for the native Windows LAN stack: infra, game processes, and mists-admin.
# Does not start CursedMistsLauncher or NewWorld.exe.
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [ValidateSet('Up', 'Down', 'Status', 'Restart')]
    [string]$Action,
    [switch]$Infra,
    [switch]$SkipAdmin,
    [int]$ReadyTimeoutSec = 180
)

$ErrorActionPreference = 'Stop'
$Root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
Set-Location $Root
. (Join-Path $PSScriptRoot 'lan-port.ps1')

$EnvFile = Join-Path $Root 'local-data\m3-test.env'
$LogDir = Join-Path $Root 'local-data\logs'
$PidFile = Join-Path $LogDir 'lan-pids.json'
$AdminLog = Join-Path $LogDir 'mists-admin.log'
$AdminPort = 9181

function Import-LanEnvFile([string]$Path) {
    if (-not (Test-Path $Path)) { throw "Missing $Path — run scripts\lan-setup.ps1 first" }
    Get-Content $Path | ForEach-Object {
        $line = $_.Trim()
        if (-not $line -or $line.StartsWith('#')) { return }
        $i = $line.IndexOf('=')
        if ($i -lt 1) { return }
        Set-Item -Path ("Env:" + $line.Substring(0, $i)) -Value $line.Substring($i + 1)
    }
}

function Get-LanBinDir {
    $candidates = @()
    if ($env:CURSED_MISTS_BIN_DIR) { $candidates += $env:CURSED_MISTS_BIN_DIR }
    if ($env:UNDYING_BIN_DIR) { $candidates += $env:UNDYING_BIN_DIR }
    $candidates += (Join-Path $Root 'target-lan\release')
    if ($env:CARGO_TARGET_DIR) { $candidates += (Join-Path $env:CARGO_TARGET_DIR 'release') }
    $candidates += (Join-Path $Root 'target\release')
    $found = $candidates | Where-Object { Test-Path (Join-Path $_ 'edge-http.exe') } | Select-Object -First 1
    if (-not $found) { throw "No edge-http.exe found under: $($candidates -join ', ')" }
    return $found
}

function Add-LanPidEntry([string]$Name, [int]$ProcessId, [string]$Log) {
    $entries = @(Get-LanPidFileEntries -PidFile $PidFile)
    $entries = @($entries | Where-Object { $_.Name -ne $Name })
    $entries += [pscustomobject]@{ Name = $Name; Pid = $ProcessId; Log = $Log }
    $entries | ConvertTo-Json | Set-Content $PidFile -Encoding utf8
}

function Start-MistsAdmin {
    if ($SkipAdmin) {
        Write-Host 'Skipping mists-admin (-SkipAdmin).'
        return
    }
    $binDir = Get-LanBinDir
    $exe = Join-Path $binDir 'mists-admin.exe'
    if (-not (Test-Path $exe)) {
        throw "Missing $exe — cargo build --release -p mists-admin first"
    }
    if (Test-LanTcpPort $AdminPort) {
        $owners = @(Get-LanTcpPortOwner -Port $AdminPort)
        $ours = @($owners | Where-Object { Test-LanStackProcess -ProcessId $_.Pid -Root $Root -PidFile $PidFile })
        if ($ours.Count -gt 0) {
            Write-Host "mists-admin already listening on $AdminPort"
            Add-LanPidEntry -Name 'mists-admin' -ProcessId $ours[0].Pid -Log $AdminLog
            return
        }
    }
    Import-LanEnvFile $EnvFile
    $opensslBin = Join-Path $env:USERPROFILE 'scoop\apps\openssl\current\bin'
    if (Test-Path $opensslBin) { $env:Path = "$opensslBin;$env:Path" }
    New-Item -ItemType Directory -Force -Path $LogDir | Out-Null
    if (Test-Path $AdminLog) { Remove-Item $AdminLog -Force }
    $before = @(Get-Process -Name 'mists-admin' -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Id)
    $cmdLine = "/c `"`"$exe`" serve >> `"$AdminLog`" 2>&1`""
    $wrapper = Start-Process -FilePath 'cmd.exe' -ArgumentList $cmdLine -WorkingDirectory $Root -PassThru -WindowStyle Hidden
    $child = $null
    $deadline = (Get-Date).AddSeconds(60)
    while ((Get-Date) -lt $deadline) {
        $after = @(Get-Process -Name 'mists-admin' -ErrorAction SilentlyContinue)
        $child = $after | Where-Object { $before -notcontains $_.Id } | Select-Object -First 1
        if ($child) { break }
        if ($wrapper.HasExited) { break }
        Start-Sleep -Milliseconds 400
    }
    if (-not $child) {
        $tail = if (Test-Path $AdminLog) { Get-Content $AdminLog -Tail 40 | Out-String } else { '(no log yet)' }
        throw "Failed to start mists-admin (wrapper pid $($wrapper.Id)). Log: $tail"
    }
    $readyDeadline = (Get-Date).AddSeconds($ReadyTimeoutSec)
    $ready = $false
    while ((Get-Date) -lt $readyDeadline) {
        if (-not (Get-Process -Id $child.Id -ErrorAction SilentlyContinue)) {
            $tail = if (Test-Path $AdminLog) { Get-Content $AdminLog -Tail 20 | Out-String } else { '(no log)' }
            throw "mists-admin exited early. See $AdminLog`n$tail"
        }
        if (Test-LanTcpPort $AdminPort) { $ready = $true; break }
        Start-Sleep -Milliseconds 400
    }
    if (-not $ready) { throw "mists-admin did not open $AdminPort within ${ReadyTimeoutSec}s. See $AdminLog" }
    Add-LanPidEntry -Name 'mists-admin' -ProcessId $child.Id -Log $AdminLog
    Write-Host "mists-admin listening on $AdminPort"
}

function Test-LanStackAlreadyUp {
    $neededTcp = @(8443, 8080, 9181)
    if ($SkipAdmin) { $neededTcp = @(8443, 8080) }
    foreach ($port in $neededTcp) {
        if (-not (Test-LanTcpPort $port)) { return $false }
    }
    if (-not (Test-LanPidFileAlive -PidFile $PidFile)) { return $false }
    $holders = @(Get-LanPortHolders -Root $Root -PidFile $PidFile)
    $foreign = @($holders | Where-Object { -not $_.Stack })
    if ($foreign.Count -gt 0) { return $false }
    return $true
}

function Show-LanStatus {
    $entries = @(Get-LanPidFileEntries -PidFile $PidFile)
    $components = @(
        @{ Name = 'postgres'; Ports = @(5432); Protocol = 'TCP' },
        @{ Name = 'redis'; Ports = @(6379); Protocol = 'TCP' },
        @{ Name = 'nats'; Ports = @(4222, 8222); Protocol = 'TCP' },
        @{ Name = 'edge-http'; Ports = @(8443, 8080, 9100); Protocol = 'TCP' },
        @{ Name = 'rep-gateway'; Ports = @(9101); Protocol = 'TCP'; Udp = 33435 },
        @{ Name = 'sim'; Ports = @(9102); Protocol = 'TCP' },
        @{ Name = 'world-director'; Ports = @(9103); Protocol = 'TCP' },
        @{ Name = 'social'; Ports = @(9111); Protocol = 'TCP' },
        @{ Name = 'mists-admin'; Ports = @(9181); Protocol = 'TCP' }
    )
    Write-Host ('{0,-16} {1,-8} {2,-8} {3,-10} {4}' -f 'Component', 'Pid', 'Alive', 'Ports', 'Path')
    foreach ($comp in $components) {
        $entry = $entries | Where-Object { $_.Name -eq $comp.Name } | Select-Object -First 1
        $procId = if ($entry -and $entry.Pid) { [int]$entry.Pid } else { 0 }
        $alive = $false
        $path = ''
        if ($procId -gt 0) {
            $alive = [bool](Get-Process -Id $procId -ErrorAction SilentlyContinue)
            $path = Get-LanProcessPath -ProcessId $procId
        }
        $portBits = @()
        foreach ($port in $comp.Ports) {
            $open = Test-LanTcpPort $port
            $owners = @()
            if ($open) { $owners = @(Get-LanTcpPortOwner -Port $port) }
            $ownerPid = if ($owners.Count -gt 0) { $owners[0].Pid } else { 0 }
            $mark = if (-not $open) { 'closed' } elseif ($procId -gt 0 -and $ownerPid -eq $procId) { 'open' } elseif ($ownerPid -gt 0 -and (Test-LanStackProcess -ProcessId $ownerPid -Root $Root -PidFile $PidFile)) { 'open-stack' } elseif ($open) { 'FOREIGN' } else { 'closed' }
            $portBits += ("{0}:{1}" -f $port, $mark)
            if ($ownerPid -gt 0 -and $procId -eq 0) {
                $procId = $ownerPid
                $alive = $true
                $path = Get-LanProcessPath -ProcessId $ownerPid
            }
        }
        if ($comp.Udp) {
            $udpOwners = @(Get-LanUdpPortOwner -Port $comp.Udp)
            $udpMark = if ($udpOwners.Count -eq 0) { 'closed' } elseif (Test-LanStackProcess -ProcessId $udpOwners[0].Pid -Root $Root -PidFile $PidFile) { 'open-stack' } else { 'FOREIGN' }
            $portBits += ("{0}/udp:{1}" -f $comp.Udp, $udpMark)
        }
        $log = if ($entry -and $entry.Log) { $entry.Log } else { Join-Path $LogDir ($comp.Name + '.log') }
        Write-Host ('{0,-16} {1,-8} {2,-8} {3,-10} {4}' -f $comp.Name, $procId, $alive, ($portBits -join ','), $(if ($path) { $path } else { $log }))
    }
}

function Invoke-LanUp {
    Import-LanEnvFile $EnvFile
    Assert-LanNoForeignHolders -Root $Root -PidFile $PidFile
    if (Test-LanStackAlreadyUp) {
        Write-Host 'LAN stack is already up. Use scripts\infra.ps1 -Action Restart to recycle game processes.'
        Show-LanStatus
        return
    }
    $gameUp = (Test-LanTcpPort 8443) -and (Test-LanTcpPort 8080) -and (Test-LanPidFileAlive -PidFile $PidFile)
    if ($gameUp -and -not $SkipAdmin -and -not (Test-LanTcpPort $AdminPort)) {
        Write-Host 'Game stack is already up; starting mists-admin only.'
        Start-MistsAdmin
        Write-Host 'Whole LAN stack is up (infra + game + admin). Stop with: powershell -File scripts\infra.ps1 -Action Down'
        return
    }
    # Healthy infra is reused by lan-infra-up. Reclaim only leftover game/admin holders.
    $infraRoles = @('postgres', 'redis', 'nats', 'nats-http')
    $stale = @(Get-LanPortHolders -Root $Root -PidFile $PidFile | Where-Object { $_.Stack -and ($infraRoles -notcontains $_.Role) })
    if ($stale.Count -gt 0) {
        Write-Host 'Reclaiming stale Cursed Mists game/admin processes that still hold stack ports...'
        $seen = @{}
        foreach ($row in $stale) {
            if ($row.Pid -le 0 -or $seen.ContainsKey($row.Pid)) { continue }
            $seen[$row.Pid] = $true
            Stop-LanStackProcess -ProcessId $row.Pid -Label ("{0} on {1}/{2}" -f $row.Name, $row.Protocol, $row.Port)
        }
        Start-Sleep -Seconds 2
        if (Test-Path $PidFile) { Remove-Item $PidFile -Force }
    }
    & (Join-Path $PSScriptRoot 'lan-infra-up.ps1')
    if ($LASTEXITCODE -and $LASTEXITCODE -ne 0) { throw "lan-infra-up.ps1 failed with $LASTEXITCODE" }
    & (Join-Path $PSScriptRoot 'lan-up.ps1') -ReadyTimeoutSec $ReadyTimeoutSec
    if ($LASTEXITCODE -and $LASTEXITCODE -ne 0) { throw "lan-up.ps1 failed with $LASTEXITCODE" }
    Start-MistsAdmin
    Write-Host 'Whole LAN stack is up (infra + game + admin). Stop with: powershell -File scripts\infra.ps1 -Action Down'
}

function Invoke-LanDown {
    & (Join-Path $PSScriptRoot 'lan-down.ps1')
    if ($LASTEXITCODE -and $LASTEXITCODE -ne 0) { throw "lan-down.ps1 failed with $LASTEXITCODE" }
    if ($Infra) {
        & (Join-Path $PSScriptRoot 'lan-infra-down.ps1')
        if ($LASTEXITCODE -and $LASTEXITCODE -ne 0) { throw "lan-infra-down.ps1 failed with $LASTEXITCODE" }
    } else {
        Write-Host 'Infra (Postgres/Redis/NATS) left running. Stop it with: powershell -File scripts\infra.ps1 -Action Down -Infra'
    }
}

switch ($Action) {
    'Status' { Show-LanStatus }
    'Down' { Invoke-LanDown }
    'Up' { Invoke-LanUp }
    'Restart' {
        & (Join-Path $PSScriptRoot 'lan-down.ps1')
        if ($LASTEXITCODE -and $LASTEXITCODE -ne 0) { throw "lan-down.ps1 failed with $LASTEXITCODE" }
        Invoke-LanUp
    }
}
