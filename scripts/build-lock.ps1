# SPDX-License-Identifier: AGPL-3.0-or-later
# Windows stand-in for scripts/build-lock.sh. Serialises LAN cargo builds with a lock file
# under target-lan (or CARGO_TARGET_DIR). Dot-source, then call Enter-BuildLock / Exit-BuildLock.

function Get-BuildLockPath {
    $repo = Split-Path -Parent $PSScriptRoot
    if ($env:CARGO_LOW_LOCK) { return $env:CARGO_LOW_LOCK }
    $target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $repo 'target-lan' }
    return (Join-Path $target '.cargo-build.lock')
}

function Enter-BuildLock {
    param([int]$WaitSeconds = 3600)
    $path = Get-BuildLockPath
    $dir = Split-Path -Parent $path
    if (-not (Test-Path $dir)) { New-Item -ItemType Directory -Path $dir | Out-Null }
    $deadline = (Get-Date).AddSeconds($WaitSeconds)
    while ($true) {
        try {
            $script:BuildLockStream = [System.IO.File]::Open(
                $path,
                [System.IO.FileMode]::OpenOrCreate,
                [System.IO.FileAccess]::ReadWrite,
                [System.IO.FileShare]::None
            )
            return
        } catch {
            if ((Get-Date) -gt $deadline) { throw "timed out waiting for build lock $path" }
            Start-Sleep -Seconds 2
        }
    }
}

function Exit-BuildLock {
    if ($script:BuildLockStream) {
        $script:BuildLockStream.Close()
        $script:BuildLockStream = $null
    }
}
