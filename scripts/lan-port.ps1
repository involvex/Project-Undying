# SPDX-License-Identifier: AGPL-3.0-or-later
# Port and process helpers for the Cursed Mists LAN stack.
# Dot-source from lan-up.ps1, lan-down.ps1, lan-infra-down.ps1, and infra.ps1.

$script:LanGameBins = @(
    'edge-http.exe',
    'world-director.exe',
    'social.exe',
    'sim.exe',
    'rep-gateway.exe',
    'mists-admin.exe'
)

function Test-LanTcpPort([int]$Port) {
    try {
        $c = [System.Net.Sockets.TcpClient]::new()
        $c.Connect('127.0.0.1', $Port)
        $c.Close()
        return $true
    } catch {
        return $false
    }
}

function Test-LanUdpPort([int]$Port) {
    $owners = @(Get-LanUdpPortOwner -Port $Port)
    return ($owners.Count -gt 0)
}

function Get-LanPidFileEntries([string]$PidFile) {
    if (-not (Test-Path $PidFile)) { return @() }
    try {
        $entries = Get-Content $PidFile -Raw | ConvertFrom-Json
        if ($null -eq $entries) { return @() }
        if ($entries -isnot [System.Array]) { $entries = @($entries) }
        return @($entries)
    } catch {
        return @()
    }
}

function Get-LanProcessPath([int]$ProcessId) {
    try {
        $proc = Get-Process -Id $ProcessId -ErrorAction Stop
        if ($proc.Path) { return $proc.Path }
    } catch {}
    try {
        $cim = Get-CimInstance -ClassName Win32_Process -Filter "ProcessId=$ProcessId" -ErrorAction Stop
        if ($cim -and $cim.ExecutablePath) { return $cim.ExecutablePath }
    } catch {}
    return $null
}

function Get-LanProcessName([int]$ProcessId) {
    try {
        return (Get-Process -Id $ProcessId -ErrorAction Stop).ProcessName
    } catch {
        return $null
    }
}

function Get-LanTcpPortOwner([int]$Port) {
    $rows = @()
    try {
        # Do not filter -State Listen: on this Windows build the State field is
        # often blank even for listeners, and the filter then returns nothing.
        $rows = @(Get-NetTCPConnection -LocalPort $Port -ErrorAction SilentlyContinue |
            Where-Object { $_.RemotePort -eq 0 -or $_.State -eq 'Listen' })
    } catch {
        $rows = @()
    }
    $pids = @($rows | Select-Object -ExpandProperty OwningProcess -Unique | Where-Object { $_ -and $_ -ne 0 })
    if ($pids.Count -eq 0 -and (Test-LanTcpPort $Port)) {
        $pids = @(Get-LanNetstatPids -Port $Port -Protocol 'TCP')
    }
    $out = @()
    foreach ($procId in $pids) {
        $out += [pscustomobject]@{
            Port = $Port
            Protocol = 'TCP'
            Pid = [int]$procId
            Name = Get-LanProcessName -ProcessId ([int]$procId)
            Path = Get-LanProcessPath -ProcessId ([int]$procId)
        }
    }
    if ($out.Count -eq 0 -and (Test-LanTcpPort $Port)) {
        $out = @(Get-LanInferredPortOwner -Port $Port)
    }
    return $out
}

function Get-LanUdpPortOwner([int]$Port) {
    $pids = @()
    try {
        $rows = @(Get-NetUDPEndpoint -LocalPort $Port -ErrorAction SilentlyContinue)
        $pids = @($rows | Select-Object -ExpandProperty OwningProcess -Unique | Where-Object { $_ -and $_ -ne 0 })
    } catch {
        $pids = @()
    }
    if ($pids.Count -eq 0) {
        $pids = @(Get-LanNetstatPids -Port $Port -Protocol 'UDP')
    }
    $out = @()
    foreach ($procId in $pids) {
        $out += [pscustomobject]@{
            Port = $Port
            Protocol = 'UDP'
            Pid = [int]$procId
            Name = Get-LanProcessName -ProcessId ([int]$procId)
            Path = Get-LanProcessPath -ProcessId ([int]$procId)
        }
    }
    if ($out.Count -eq 0) {
        $out = @(Get-LanInferredPortOwner -Port $Port)
    }
    return $out
}

function Get-LanNetstatPids([int]$Port, [string]$Protocol) {
    $pids = @()
    $lines = @()
    try {
        $lines = @(netstat -ano)
    } catch {
        return @()
    }
    $portToken = ':' + $Port
    foreach ($line in $lines) {
        if ($line -notmatch '^\s*(TCP|UDP)\s+') { continue }
        $parts = @($line -split '\s+' | Where-Object { $_ })
        if ($parts.Count -lt 4) { continue }
        $kind = $parts[0]
        if ($Protocol -eq 'TCP' -and $kind -ne 'TCP') { continue }
        if ($Protocol -eq 'UDP' -and $kind -ne 'UDP') { continue }
        $local = $parts[1]
        if ($local -notmatch [regex]::Escape($portToken) + '$') { continue }
        # German Windows prints ABHÖREN instead of LISTENING. A TCP listener's
        # remote endpoint is 0.0.0.0:0 or [::]:0, which is locale-independent.
        if ($Protocol -eq 'TCP') {
            $remote = $parts[2]
            if ($remote -ne '0.0.0.0:0' -and $remote -ne '[::]:0' -and $remote -ne '*:*') { continue }
        }
        $pidText = $parts[-1]
        $parsed = 0
        if ([int]::TryParse($pidText, [ref]$parsed) -and $parsed -gt 0) {
            $pids += $parsed
        }
    }
    return @($pids | Select-Object -Unique)
}

function Get-LanInferredPortOwner([int]$Port) {
    $map = @{
        5432  = @{ Names = @('postgres'); Kind = 'postgres' }
        6379  = @{ Names = @('redis-server'); Kind = 'infra' }
        4222  = @{ Names = @('nats-server'); Kind = 'infra' }
        8222  = @{ Names = @('nats-server'); Kind = 'infra' }
        8443  = @{ Names = @('edge-http'); Kind = 'game' }
        8080  = @{ Names = @('edge-http'); Kind = 'game' }
        9100  = @{ Names = @('edge-http'); Kind = 'game' }
        9101  = @{ Names = @('rep-gateway'); Kind = 'game' }
        9102  = @{ Names = @('sim'); Kind = 'game' }
        9103  = @{ Names = @('world-director'); Kind = 'game' }
        9111  = @{ Names = @('social'); Kind = 'game' }
        9181  = @{ Names = @('mists-admin'); Kind = 'game' }
        33435 = @{ Names = @('rep-gateway'); Kind = 'game' }
    }
    if (-not $map.ContainsKey($Port)) { return @() }
    $spec = $map[$Port]
    $root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
    $out = @()
    foreach ($name in $spec.Names) {
        foreach ($proc in @(Get-Process -Name $name -ErrorAction SilentlyContinue)) {
            $path = Get-LanProcessPath -ProcessId $proc.Id
            $fakePidFile = Join-Path $root 'local-data\logs\lan-pids.json'
            if (Test-LanStackProcess -ProcessId $proc.Id -Root $root -PidFile $fakePidFile) {
                $out += [pscustomobject]@{
                    Port = $Port
                    Protocol = $(if ($Port -eq 33435) { 'UDP' } else { 'TCP' })
                    Pid = $proc.Id
                    Name = $proc.ProcessName
                    Path = $path
                }
            }
        }
    }
    return $out
}

function Test-LanStackProcess {
    param(
        [Parameter(Mandatory = $true)][int]$ProcessId,
        [Parameter(Mandatory = $true)][string]$Root,
        [string]$PidFile
    )
    if ($ProcessId -le 0) { return $false }
    if ($PidFile) {
        $entries = @(Get-LanPidFileEntries -PidFile $PidFile)
        foreach ($entry in $entries) {
            if ($entry.Pid -and ([int]$entry.Pid -eq $ProcessId)) { return $true }
        }
    }
    $path = Get-LanProcessPath -ProcessId $ProcessId
    if (-not $path) { return $false }
    $full = [System.IO.Path]::GetFullPath($path)
    $release = [System.IO.Path]::GetFullPath((Join-Path $Root 'target-lan\release'))
    $infra = [System.IO.Path]::GetFullPath((Join-Path $Root 'local-data\infra'))
    $pgBin = [System.IO.Path]::GetFullPath((Join-Path $env:USERPROFILE 'scoop\apps\postgresql\current'))
    $leaf = [System.IO.Path]::GetFileName($full)
    if ($full.StartsWith($release, [System.StringComparison]::OrdinalIgnoreCase)) {
        return ($script:LanGameBins -contains $leaf)
    }
    if ($full.StartsWith($infra, [System.StringComparison]::OrdinalIgnoreCase)) {
        return $true
    }
    # Scoop PostgreSQL is this box's LAN database, not a repo-local binary.
    if ($full.StartsWith($pgBin, [System.StringComparison]::OrdinalIgnoreCase)) {
        $pgLeaf = $leaf.ToLowerInvariant()
        return ($pgLeaf -eq 'postgres.exe' -or $pgLeaf -eq 'pg_ctl.exe')
    }
    return $false
}

function Stop-LanStackProcess {
    param(
        [Parameter(Mandatory = $true)][int]$ProcessId,
        [string]$Label
    )
    $proc = Get-Process -Id $ProcessId -ErrorAction SilentlyContinue
    if (-not $proc) { return }
    $name = if ($Label) { $Label } else { $proc.ProcessName }
    Write-Host "Stopping $name pid=$ProcessId"
    try { $null = $proc.CloseMainWindow() } catch {}
    $deadline = (Get-Date).AddSeconds(15)
    while (-not $proc.HasExited -and (Get-Date) -lt $deadline) {
        Start-Sleep -Milliseconds 400
        $proc.Refresh()
    }
    if (-not $proc.HasExited) {
        Write-Host "Force-stopping $name pid=$ProcessId"
        Stop-Process -Id $ProcessId -Force -ErrorAction SilentlyContinue
    }
}

function Get-LanStackPortMap {
    return @(
        @{ Port = 5432; Protocol = 'TCP'; Role = 'postgres' },
        @{ Port = 6379; Protocol = 'TCP'; Role = 'redis' },
        @{ Port = 4222; Protocol = 'TCP'; Role = 'nats' },
        @{ Port = 8222; Protocol = 'TCP'; Role = 'nats-http' },
        @{ Port = 8443; Protocol = 'TCP'; Role = 'edge-https' },
        @{ Port = 8080; Protocol = 'TCP'; Role = 'edge-ping' },
        @{ Port = 9100; Protocol = 'TCP'; Role = 'edge-metrics' },
        @{ Port = 9101; Protocol = 'TCP'; Role = 'gateway-metrics' },
        @{ Port = 9102; Protocol = 'TCP'; Role = 'sim-metrics' },
        @{ Port = 9103; Protocol = 'TCP'; Role = 'director-metrics' },
        @{ Port = 9111; Protocol = 'TCP'; Role = 'social-metrics' },
        @{ Port = 9181; Protocol = 'TCP'; Role = 'mists-admin' },
        @{ Port = 33435; Protocol = 'UDP'; Role = 'rep-gateway' }
    )
}

function Get-LanPortHolders {
    param(
        [Parameter(Mandatory = $true)][string]$Root,
        [string]$PidFile
    )
    $holders = @()
    foreach ($item in Get-LanStackPortMap) {
        $owners = @()
        if ($item.Protocol -eq 'UDP') {
            $owners = @(Get-LanUdpPortOwner -Port $item.Port)
        } else {
            if (-not (Test-LanTcpPort $item.Port)) { continue }
            $owners = @(Get-LanTcpPortOwner -Port $item.Port)
        }
        if ($owners.Count -eq 0) {
            if ($item.Protocol -eq 'TCP') {
                $holders += [pscustomobject]@{
                    Port = $item.Port
                    Protocol = $item.Protocol
                    Role = $item.Role
                    Pid = 0
                    Name = '(unknown)'
                    Path = '(owner lookup failed)'
                    Stack = $false
                }
            }
            continue
        }
        foreach ($owner in $owners) {
            $isStack = Test-LanStackProcess -ProcessId $owner.Pid -Root $Root -PidFile $PidFile
            $holders += [pscustomobject]@{
                Port = $item.Port
                Protocol = $item.Protocol
                Role = $item.Role
                Pid = $owner.Pid
                Name = $owner.Name
                Path = $owner.Path
                Stack = [bool]$isStack
            }
        }
    }
    return $holders
}

function Assert-LanNoForeignHolders {
    param(
        [Parameter(Mandatory = $true)][string]$Root,
        [string]$PidFile
    )
    $foreign = @(Get-LanPortHolders -Root $Root -PidFile $PidFile | Where-Object { -not $_.Stack })
    if ($foreign.Count -eq 0) { return }
    $lines = @('Foreign process holds a Cursed Mists LAN port. Nothing was started.')
    foreach ($row in $foreign) {
        $path = if ($row.Path) { $row.Path } else { '(path unavailable)' }
        $name = if ($row.Name) { $row.Name } else { '(name unavailable)' }
        $lines += ("  {0}/{1} ({2}) pid={3} name={4} path={5}" -f $row.Protocol, $row.Port, $row.Role, $row.Pid, $name, $path)
    }
    $lines += 'Stop that process yourself, then re-run. This script never kills a foreign process.'
    throw ($lines -join [Environment]::NewLine)
}

function Invoke-LanReclaimStaleHolders {
    param(
        [Parameter(Mandatory = $true)][string]$Root,
        [string]$PidFile
    )
    Assert-LanNoForeignHolders -Root $Root -PidFile $PidFile
    $seen = @{}
    $reclaimed = @()
    foreach ($row in @(Get-LanPortHolders -Root $Root -PidFile $PidFile | Where-Object { $_.Stack -and $_.Pid -gt 0 })) {
        if ($seen.ContainsKey($row.Pid)) { continue }
        $seen[$row.Pid] = $true
        Stop-LanStackProcess -ProcessId $row.Pid -Label ("{0} on {1}/{2}" -f $row.Name, $row.Protocol, $row.Port)
        $reclaimed += $row
    }
    if ($reclaimed.Count -gt 0) {
        Start-Sleep -Seconds 2
    }
    return $reclaimed
}

function Test-LanPidFileAlive([string]$PidFile) {
    $entries = @(Get-LanPidFileEntries -PidFile $PidFile)
    if ($entries.Count -eq 0) { return $false }
    $live = 0
    foreach ($entry in $entries) {
        if ($entry.Pid -and (Get-Process -Id ([int]$entry.Pid) -ErrorAction SilentlyContinue)) {
            $live++
        }
    }
    return ($live -gt 0)
}
