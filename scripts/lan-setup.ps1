# SPDX-License-Identifier: AGPL-3.0-or-later
# One-time LAN setup for Cursed Mists on Windows without Docker.
# Writes secrets and edge config under local-data/, mkcert certs, launcher override.
# Hosts + firewall need elevation: re-run with -ElevateNetwork or approve the UAC prompt.
[CmdletBinding()]
param(
    [switch]$ElevateNetwork,
    [string]$LanIp = '',
    [string]$NwPassword = ''
)

$ErrorActionPreference = 'Stop'
$Root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
Set-Location $Root

$Domain = 'lan.projectundying.com'
$GameDirCandidates = @(
    'F:\SteamLibrary\steamapps\common\New World',
    'C:\Program Files (x86)\Steam\steamapps\common\New World'
)
$GameDir = $GameDirCandidates | Where-Object { Test-Path (Join-Path $_ 'Bin64\NewWorld.exe') } | Select-Object -First 1
if (-not $GameDir) { throw "NewWorld.exe not found under: $($GameDirCandidates -join '; ')" }
$ContentDir = Join-Path $Root 'local-data\content'
$EdgeDir = Join-Path $Root 'local-data\edge-http'
$EnvFile = Join-Path $Root 'local-data\m3-test.env'
$SecretsFile = Join-Path $Root 'local-data\infra\installer-secrets.env'
$Marker = '# project-undying-lan'

function Test-IsAdmin {
    $id = [Security.Principal.WindowsIdentity]::GetCurrent()
    $p = [Security.Principal.WindowsPrincipal]::new($id)
    return $p.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

function Get-LanIpv4 {
    $lines = route print -4
    foreach ($line in $lines) {
        if ($line -match '^\s*0\.0\.0\.0\s+0\.0\.0\.0\s+(\d+\.\d+\.\d+\.\d+)\s+(\d+\.\d+\.\d+\.\d+)\s+') {
            $gw = $Matches[1]
            $ip = $Matches[2]
            if ($ip -eq '127.0.0.1') { continue }
            if ($ip -match '^(172\.(1[6-9]|2\d|3[01])\.|169\.254\.)') {
                # Prefer non-APIPA; Hyper-V/WSL often 172.x without default route — skip when gateway is also local-ish
            }
            return $ip
        }
    }
    throw 'Could not detect LAN IPv4 from the default route. Pass -LanIp explicitly.'
}

function New-HexSecret([int]$Bytes = 32) {
    $buf = New-Object byte[] $Bytes
    $rng = [System.Security.Cryptography.RandomNumberGenerator]::Create()
    try {
        $rng.GetBytes($buf)
    } finally {
        $rng.Dispose()
    }
    return ($buf | ForEach-Object { $_.ToString('x2') }) -join ''
}

function Restrict-File([string]$Path) {
    icacls $Path /inheritance:r /grant:r "${env:USERNAME}:(F)" | Out-Null
}

function Ensure-Writable([string]$Path) {
    if (Test-Path $Path) {
        icacls $Path /grant:r "${env:USERNAME}:(F)" | Out-Null
        $item = Get-Item -Force $Path
        if ($item.Attributes -band [System.IO.FileAttributes]::ReadOnly) {
            $item.Attributes = $item.Attributes -bxor [System.IO.FileAttributes]::ReadOnly
        }
    }
}

function Ensure-Hosts([string]$Ip) {
    $hostsPath = Join-Path $env:SystemRoot 'System32\drivers\etc\hosts'
    $block = @(
        "$Marker"
        "$Ip $Domain login.$Domain game.$Domain"
    )
    $existing = Get-Content $hostsPath -ErrorAction Stop
    if ($existing -contains $Marker) {
        $out = New-Object System.Collections.Generic.List[string]
        $skip = $false
        foreach ($line in $existing) {
            if ($line -eq $Marker) { $skip = $true; continue }
            if ($skip) {
                $skip = $false
                continue
            }
            $out.Add($line)
        }
        $existing = $out
    }
    $newContent = @($existing) + $block
    Set-Content -Path $hostsPath -Value $newContent -Encoding ascii
    Write-Host "Updated hosts for $Domain -> $Ip"
}

function Ensure-Firewall {
    $rules = @(
        @{ Name = 'Cursed Mists LAN HTTPS 8443'; Proto = 'TCP'; Port = 8443 },
        @{ Name = 'Cursed Mists LAN ping 8080'; Proto = 'TCP'; Port = 8080 },
        @{ Name = 'Cursed Mists LAN gateway UDP'; Proto = 'UDP'; Port = 33435 }
    )
    $legacy = @(
        'Project Undying LAN HTTPS 8443',
        'Project Undying LAN ping 8080',
        'Project Undying LAN gateway UDP'
    )
    foreach ($name in $legacy) { $null = netsh advfirewall firewall delete rule name="$name" 2>$null }
    foreach ($r in $rules) {
        $null = netsh advfirewall firewall delete rule name="$($r.Name)" 2>$null
        netsh advfirewall firewall add rule name="$($r.Name)" dir=in action=allow protocol=$($r.Proto) localport=$($r.Port) profile=private | Out-Null
        Write-Host "Firewall allow $($r.Proto)/$($r.Port) (Private)"
    }
}

if ($ElevateNetwork) {
    if (-not (Test-IsAdmin)) {
        throw 'ElevateNetwork requires an elevated PowerShell.'
    }
    if (-not $LanIp) { $LanIp = Get-LanIpv4 }
    Ensure-Hosts $LanIp
    Ensure-Firewall
    Write-Host 'Network elevation steps done.'
    exit 0
}

New-Item -ItemType Directory -Force -Path $EdgeDir, (Join-Path $Root 'local-data\infra'), (Join-Path $Root 'local-data\logs'), (Join-Path $Root 'local-data\rep-gateway') | Out-Null

if (-not $LanIp) { $LanIp = Get-LanIpv4 }
Write-Host "LAN IP: $LanIp"

# Load or create role password
if (-not $NwPassword -and (Test-Path $SecretsFile)) {
    foreach ($line in Get-Content $SecretsFile) {
        if ($line -match '^NW_ROLE_PASSWORD=(.*)$') { $NwPassword = $Matches[1] }
    }
}
if (-not $NwPassword) {
    $NwPassword = New-HexSecret 16
    Ensure-Writable $SecretsFile
    Add-Content -Path $SecretsFile -Value "NW_ROLE_PASSWORD=$NwPassword" -Encoding ascii
    Restrict-File $SecretsFile
}

# Preserve existing signing/PII keys on re-run so existing DB rows stay readable.
$signing = ''
$pii = ''
if (Test-Path $EnvFile) {
    foreach ($line in Get-Content $EnvFile) {
        if ($line -match '^NW_SECRET_SIGNING_KEY=(.+)$') { $signing = $Matches[1].Trim() }
        if ($line -match '^NW_SECRET_PII_KEY=(.+)$') { $pii = $Matches[1].Trim() }
    }
}
if (-not $signing) { $signing = New-HexSecret 32 }
if (-not $pii) { $pii = New-HexSecret 32 }

$envLines = @(
    '# Generated by scripts/lan-setup.ps1 — do not commit'
    "NW_SECRET_SIGNING_KEY=$signing"
    "NW_SECRET_PII_KEY=$pii"
    "NW_SECRET_GLOBAL_DATABASE_PASSWORD=$NwPassword"
    "NW_SECRET_WORLD_1_DATABASE_PASSWORD=$NwPassword"
    "NW_CONTENT_DIR=$ContentDir"
    "NW_GAME_DIR=$GameDir"
    "NW_SOCIAL_GAME_DIR=$GameDir"
    'NW_GATEWAY_WORKERS=1'
)
Ensure-Writable $EnvFile
Set-Content -Path $EnvFile -Value $envLines -Encoding ascii
Restrict-File $EnvFile
Write-Host "Wrote $EnvFile"

# Copy edge.toml and patch domain + rep_address only
$srcEdge = Join-Path $Root 'config\edge.toml'
$dstEdge = Join-Path $EdgeDir 'edge.toml'
Copy-Item $srcEdge $dstEdge -Force
$text = Get-Content $dstEdge -Raw
$text = [regex]::Replace($text, '(?m)^domain\s*=\s*".*"', "domain = `"$Domain`"")
$text = [regex]::Replace($text, '(?m)^rep_address\s*=\s*".*"', "rep_address = `"${LanIp}:33435`"")
# Windows often blocks non-admin binds on 80/443 (WSAEACCES). Use high ports like live-stack.
$text = [regex]::Replace($text, '(?m)^https_listen\s*=\s*".*"', 'https_listen = "0.0.0.0:8443"')
$text = [regex]::Replace($text, '(?m)^ping_listen\s*=\s*".*"', 'ping_listen = "0.0.0.0:8080"')
$text = [regex]::Replace($text, '(?m)^public_https_port\s*=\s*\d+', 'public_https_port = 8443')
$text = [regex]::Replace($text, '(?m)^public_ping_port\s*=\s*\d+', 'public_ping_port = 8080')
$text = [regex]::Replace($text, '(?m)^#?\s*client_patch_bundle\s*=\s*".*"', 'client_patch_bundle = "local-data/client-patch/bundle.json"')
if ($text -notmatch '(?m)^client_patch_bundle\s*=') {
    $text = $text + "`nclient_patch_bundle = `"local-data/client-patch/bundle.json`"`n"
}
$utf8 = New-Object System.Text.UTF8Encoding $false
[System.IO.File]::WriteAllText($dstEdge, $text, $utf8)
Write-Host "Wrote $dstEdge (domain=$Domain, rep_address=${LanIp}:33435, https=8443, ping=8080)"

# mkcert
Write-Host 'Installing mkcert local CA (may prompt)...'
& mkcert -install
Push-Location $EdgeDir
try {
    & mkcert -cert-file fullchain.pem -key-file privkey.pem "login.$Domain" "game.$Domain"
} finally {
    Pop-Location
}
Write-Host 'Wrote mkcert fullchain.pem and privkey.pem'

# Launcher override
$launcherDir = Join-Path $env:APPDATA 'cursed-mists-launcher'
New-Item -ItemType Directory -Force -Path $launcherDir | Out-Null
Set-Content -Path (Join-Path $launcherDir 'dev-server.txt') -Value "${Domain}:8443" -Encoding ascii
Write-Host "Wrote $launcherDir\dev-server.txt (${Domain}:8443)"

# Elevated hosts + firewall
$elevArgs = "-NoProfile -ExecutionPolicy Bypass -File `"$PSCommandPath`" -ElevateNetwork -LanIp $LanIp"
if (Test-IsAdmin) {
    Ensure-Hosts $LanIp
    Ensure-Firewall
} else {
    Write-Host 'Requesting elevation for hosts + firewall (UAC)...'
    $p = Start-Process -FilePath 'powershell.exe' -ArgumentList $elevArgs -Verb RunAs -Wait -PassThru
    if ($p.ExitCode -ne 0) {
        Write-Warning "Elevated network setup exited $($p.ExitCode). Re-run as admin: powershell -File scripts\lan-setup.ps1 -ElevateNetwork -LanIp $LanIp"
    }
}

Write-Host 'lan-setup complete.'
Write-Host "Point the launcher at $Domain (dev-server.txt already set)."
Write-Host "Next: build content, build servers, then scripts\lan-up.ps1"
