# SPDX-License-Identifier: AGPL-3.0-or-later
# Windows shim for scripts/sim-tests.sh. Uses cargo-nextest when it is on PATH, otherwise
# cargo test. Honours CARGO_TARGET_DIR (LAN builds use target-lan). The Linux script's
# /proc/meminfo caps and flock stay on the bash path.
param(
    [Parameter(Mandatory = $true, Position = 0)]
    [ValidateSet('fast', 'slow')]
    [string]$Group,
    [Parameter(Position = 1)]
    [string]$Filter = 'all()'
)

$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
Set-Location $repo

if (-not $env:CARGO_TARGET_DIR) {
    $lan = Join-Path $repo 'target-lan'
    if (Test-Path $lan) { $env:CARGO_TARGET_DIR = $lan }
}

# Windows test threads default to 1 MiB; the Slayer sweeps and the honest-client clock overflow that.
if (-not $env:RUST_MIN_STACK) {
    $env:RUST_MIN_STACK = '16777216'
}

$slow = 'group(sim-slow) | group(sim-script-sweep)'
$expr = if ($Group -eq 'fast') { "(not ($slow)) & ($Filter)" } else { "($slow) & ($Filter)" }

$nextest = Get-Command cargo-nextest -ErrorAction SilentlyContinue
if ($nextest) {
    $args = @(
        'nextest', 'run',
        '-p', 'sim', '-p', 'nw-sim-core',
        '--features', 'sim/local-data',
        '--features', 'nw-sim-core/local-data',
        '--cargo-profile', 'sim-test',
        '--profile', 'sim',
        '-E', $expr
    )
    & cargo @args
    exit $LASTEXITCODE
}

Write-Warning 'cargo-nextest is not on PATH; running cargo test for sim and nw-sim-core'
& cargo test -p sim -p nw-sim-core --profile sim-test --features sim/local-data,nw-sim-core/local-data
exit $LASTEXITCODE
