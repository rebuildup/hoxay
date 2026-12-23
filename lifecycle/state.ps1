# Shared helpers for the hoxay-owned lifecycle (Windows 11).
#
# Dot-source this file. Product-owned counterpart of pc-setup's
# hoxay/state.ps1 (rebuildup/hoxay#1666): installs and updates hoxay
# from the published release *artifacts* — no git clone, no source
# build, no mise/bun/Rust toolchain.
#
# The managed-state marker contract is identical to pc-setup's
# (current/previous/current_app/installed/pending/flavor under the
# state dir). Unlike macOS there is no apps-dir staging: each release
# extracts to its own directory under the install root and
# `current_app` + the Start Menu shortcut select the active one —
# the same selection model pc-setup's Windows lifecycle uses.
#
# Layout:
#   state dir   %LOCALAPPDATA%\hoxay            (markers, logs, releases/ checkouts)
#   install dir %LOCALAPPDATA%\Programs\hoxay   (<tag>\hoxay.exe per release)

# Release feed contract — mirrors crates/ui-cpui/src/state/update.rs
# and scripts/release/manifest.ts. Env overrides exist for tests.
$script:HoxayReleasesApi = if ($env:HOXAY_RELEASES_API) { $env:HOXAY_RELEASES_API } else { "https://api.github.com/repos/rebuildup/hoxay/releases/latest" }
$script:HoxayReleaseDlBase = if ($env:HOXAY_RELEASE_DOWNLOAD_BASE) { $env:HOXAY_RELEASE_DOWNLOAD_BASE } else { "https://github.com/rebuildup/hoxay/releases/download" }
$script:HoxayReleaseManifest = "hoxay-release-manifest.json"
$script:HoxayWindowsAsset = "hoxay-windows-x64.zip"

$script:HoxayManagedProcessNames = @("hoxay", "herdr-t3", "hoxay-cpui")

function Write-HoxayLog($msg) { Write-Host "[hoxay] $msg" }
function Stop-HoxayError($msg) { Write-Host "[hoxay] ERROR: $msg" -ForegroundColor Red; exit 1 }

function Resolve-HoxayStateDir {
    if ($env:HOXAY_STATE_DIR) { return $env:HOXAY_STATE_DIR }
    return (Join-Path $env:LOCALAPPDATA "hoxay")
}

function Get-LegacyHoxayStateDir {
    if ($env:HERDR_T3_STATE_DIR) { return $env:HERDR_T3_STATE_DIR }
    return (Join-Path $env:LOCALAPPDATA "herdr-t3")
}

# One-time rename of the managed state dir — same contract as
# pc-setup's state.ps1 so pre-rename installs migrate transparently.
function Move-LegacyHoxayStateDir {
    if ($env:HOXAY_STATE_DIR) { return }
    $legacy = Get-LegacyHoxayStateDir
    $current = Resolve-HoxayStateDir
    if ($legacy -eq $current) { return }
    if (Test-Path $current) { return }
    if (-not (Test-Path $legacy)) { return }
    Move-Item -LiteralPath $legacy -Destination $current
    $appFile = Join-Path $current "current_app"
    if (Test-Path $appFile) {
        $app = (Get-Content $appFile -Raw).Trim()
        if ($app -and $app.StartsWith($legacy, [System.StringComparison]::OrdinalIgnoreCase)) {
            Set-Content -Path $appFile -Value ("$current" + $app.Substring($legacy.Length))
        }
    }
    Write-HoxayLog "state dir renamed: $legacy -> $current"
}

# Install root for artifact payloads. Versioned per release so the
# superseded build stays on disk for rollback; `current_app` and the
# Start Menu shortcut select the active one.
function Resolve-HoxayInstallDir {
    if ($env:HOXAY_INSTALL_DIR) { return $env:HOXAY_INSTALL_DIR }
    return (Join-Path $env:LOCALAPPDATA "Programs\hoxay")
}

function Resolve-HoxayFlavor {
    param([string]$Requested = "", [string]$Fallback = "electron")
    $flavor = $Requested
    if (-not $flavor) { $flavor = $env:HOXAY_FLAVOR }
    if (-not $flavor) {
        $flavorFile = Join-Path (Resolve-HoxayStateDir) "flavor"
        if (Test-Path $flavorFile) { $flavor = (Get-Content $flavorFile -Raw).Trim() }
    }
    if (-not $flavor) { $flavor = $Fallback }
    if ($flavor -notin @("electron", "native", "cpui", "artifact")) {
        throw "unknown hoxay flavor: $flavor"
    }
    return $flavor
}

# Print the built executable of a pc-setup source checkout (empty when
# the release has no build output). Ported from pc-setup's state.ps1 —
# needed so rollback across the managed -> artifact boundary still
# resolves releases/<name> checkouts.
function Get-HoxayCheckoutExecutable {
    param(
        [Parameter(Mandatory = $true)][string]$ReleaseDir,
        [string]$Flavor = "electron"
    )
    if ($Flavor -eq "native" -or $Flavor -eq "cpui") {
        $bundle = if ($Flavor -eq "cpui") { "hoxay-cpui-windows-x64" } else { "hoxay-windows-x64" }
        $dist = Join-Path $ReleaseDir "native-dist.noindex\$bundle"
        if (-not (Test-Path $dist)) { return $null }
        foreach ($name in @("hoxay.exe", "hoxay-cpui.exe", "herdr-ui.exe")) {
            $candidate = Join-Path $dist $name
            if (Test-Path $candidate) { return $candidate }
        }
        $fallback = Get-ChildItem -Path $dist -Filter "*.exe" -File | Select-Object -First 1
        if ($fallback) { return $fallback.FullName }
        return $null
    }
    $unpacked = Join-Path $ReleaseDir "release\win-unpacked"
    if (-not (Test-Path $unpacked)) { return $null }
    $package = Join-Path $ReleaseDir "package.json"
    if (Test-Path $package) {
        $meta = Get-Content $package -Raw | ConvertFrom-Json
        if ($meta.name) {
            $expected = Join-Path $unpacked "$($meta.name).exe"
            if (Test-Path $expected) { return $expected }
        }
    }
    $fallback = Get-ChildItem -Path $unpacked -Filter "*.exe" -File |
        Where-Object { $_.Name -notlike "Uninstall*" } | Select-Object -First 1
    if ($fallback) { return $fallback.FullName }
    return $null
}

# Print the executable a release name resolves to: the artifact payload
# under the install dir first, then a pc-setup checkout under the state
# dir's releases/. Empty when neither exists.
function Get-HoxayReleaseExecutable {
    param(
        [Parameter(Mandatory = $true)][string]$StateDir,
        [Parameter(Mandatory = $true)][string]$InstallDir,
        [Parameter(Mandatory = $true)][string]$Name
    )
    $artifact = Join-Path $InstallDir "$Name\hoxay.exe"
    if (Test-Path -LiteralPath $artifact -PathType Leaf) { return $artifact }
    $releaseDir = Join-Path $StateDir "releases\$Name"
    if (-not (Test-Path $releaseDir)) { return $null }
    foreach ($f in @("electron", "native", "cpui")) {
        $exe = Get-HoxayCheckoutExecutable $releaseDir -Flavor $f
        if ($exe) { return $exe }
    }
    return $null
}

function Get-HoxayProcess {
    param([Parameter(Mandatory = $true)][string]$ExePath)
    $path = Convert-Path -LiteralPath $ExePath -ErrorAction SilentlyContinue
    if (-not $path) { return }
    $name = [IO.Path]::GetFileNameWithoutExtension($path)
    Get-Process -Name $name -ErrorAction SilentlyContinue | Where-Object {
        [string]::Equals($_.Path, $path, [StringComparison]::OrdinalIgnoreCase)
    }
}

function Get-HoxayManagedProcesses {
    return @(Get-Process -Name $script:HoxayManagedProcessNames -ErrorAction SilentlyContinue)
}

# Stop the given hoxay processes: graceful close first, force after the
# grace window. Callers decide WHICH processes may be stopped — the
# staged-update contract (rebuildup/hoxay#1606) never kills the user's
# running app without explicit consent.
function Stop-HoxayProcesses {
    param([array]$Processes)
    if (-not $Processes -or $Processes.Count -eq 0) { return }
    foreach ($p in $Processes) {
        Write-HoxayLog "stopping running $($p.ProcessName) (pid $($p.Id))"
        try { $p.CloseMainWindow() | Out-Null } catch { }
    }
    for ($i = 0; $i -lt 25; $i++) {
        $alive = @($Processes | Where-Object { Get-Process -Id $_.Id -ErrorAction SilentlyContinue })
        if ($alive.Count -eq 0) { return }
        Start-Sleep -Milliseconds 200
    }
    foreach ($p in $Processes) {
        if (Get-Process -Id $p.Id -ErrorAction SilentlyContinue) {
            Write-HoxayLog "force stopping $($p.ProcessName) (pid $($p.Id))"
            Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue
        }
    }
    Start-Sleep -Seconds 1
}

# --- Staged, user-applied updates (rebuildup/hoxay#1606) ---------------
# Same consent contract as pc-setup: stage freely; apply is itself the
# consent; direct install/rollback runs need -AllowRestart or
# HOXAY_ALLOW_RESTART=1.

function Test-HoxayRestartConsent {
    param([bool]$AllowRestart)
    return ($AllowRestart -or $env:HOXAY_ALLOW_RESTART -eq "1")
}

# --- Start Menu shortcut (same contract as pc-setup's shortcut.ps1) ---

$script:HoxayShortcutPath = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs\hoxay.lnk"
$script:LegacyHoxayShortcutPath = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs\herdr-t3.lnk"

function Set-HoxayShortcut {
    param([Parameter(Mandatory = $true)][string]$ExePath)
    if (-not (Test-Path -LiteralPath $ExePath)) { throw "shortcut target missing: $ExePath" }
    $shell = New-Object -ComObject WScript.Shell
    $shortcut = $shell.CreateShortcut($script:HoxayShortcutPath)
    $shortcut.TargetPath = $ExePath
    $shortcut.WorkingDirectory = Split-Path -Parent $ExePath
    $shortcut.Description = "hoxay $([char]0x2014) Herdr desktop client"
    $icon = Join-Path (Split-Path -Parent $ExePath) (Split-Path -Leaf $ExePath)
    if (Test-Path -LiteralPath $icon) { $shortcut.IconLocation = "$icon,0" }
    $shortcut.Save()
}

function Get-HoxayShortcutTarget {
    if (-not (Test-Path -LiteralPath $script:HoxayShortcutPath)) { return $null }
    $shell = New-Object -ComObject WScript.Shell
    return $shell.CreateShortcut($script:HoxayShortcutPath).TargetPath
}

function Remove-LegacyHoxayShortcut {
    param([Parameter(Mandatory = $true)][string]$ExePath)
    if (-not (Test-Path -LiteralPath $script:LegacyHoxayShortcutPath)) { return }
    $shell = New-Object -ComObject WScript.Shell
    $legacyTarget = $shell.CreateShortcut($script:LegacyHoxayShortcutPath).TargetPath
    if ($legacyTarget -and ($legacyTarget -eq $ExePath)) { return }
    Remove-Item -LiteralPath $script:LegacyHoxayShortcutPath -Force
    Write-HoxayLog "removed legacy Start Menu entry: $($script:LegacyHoxayShortcutPath)"
}

# ------------------------- release artifact feed ------------------------
# Mirrors lifecycle/state.sh: resolve the stable tag, fetch the release
# manifest for commit + asset sha256, download the platform zip and
# verify it, extract into the install dir. Stage-only — callers decide
# whether the payload is recorded pending or activated.

function Test-HoxayStableTag {
    param([string]$Tag)
    return ($Tag -match '^v\d+\.\d+\.\d+$')
}

function Resolve-HoxayTag {
    param([string]$Tag = "")
    if (-not $Tag) {
        $resp = Invoke-RestMethod -Uri $script:HoxayReleasesApi -Headers @{ "User-Agent" = "hoxay"; "Accept" = "application/vnd.github+json" }
        $Tag = $resp.tag_name
        if (-not $Tag) { Stop-HoxayError "could not resolve the latest stable release" }
    }
    if (-not (Test-HoxayStableTag $Tag)) { Stop-HoxayError "not a stable release tag: $Tag" }
    return $Tag
}

# Download + verify + extract the windows artifact for $Tag into
# <InstallDir>\<Tag>. Returns the extracted payload dir. Sets
# $script:HoxayReleaseCommit for the caller.
function Install-HoxayReleaseArtifact {
    param(
        [Parameter(Mandatory = $true)][string]$Tag,
        [Parameter(Mandatory = $true)][string]$InstallDir
    )
    $asset = $script:HoxayWindowsAsset
    $work = Join-Path ([IO.Path]::GetTempPath()) ("hoxay-release-" + [guid]::NewGuid().ToString("N"))
    New-Item -ItemType Directory -Force -Path $work | Out-Null
    try {
        $manifestPath = Join-Path $work "manifest.json"
        Invoke-WebRequest -Uri "$($script:HoxayReleaseDlBase)/$Tag/$($script:HoxayReleaseManifest)" `
            -OutFile $manifestPath -UseBasicParsing
        $manifest = Get-Content $manifestPath -Raw | ConvertFrom-Json
        $script:HoxayReleaseCommit = $manifest.commit
        if (-not $script:HoxayReleaseCommit) { Stop-HoxayError "release manifest for $Tag has no commit" }
        $entry = @($manifest.assets | Where-Object { $_.file -eq $asset }) | Select-Object -First 1
        if (-not $entry) { Stop-HoxayError "release $Tag ships no artifact for this platform ($asset)" }

        $zip = Join-Path $work $asset
        Invoke-WebRequest -Uri "$($script:HoxayReleaseDlBase)/$Tag/$asset" `
            -OutFile $zip -UseBasicParsing
        $actual = (Get-FileHash -Algorithm SHA256 -Path $zip).Hash.ToLowerInvariant()
        if ($actual -ne $entry.sha256.ToLowerInvariant()) {
            Stop-HoxayError "checksum mismatch for $asset"
        }

        $staging = Join-Path $InstallDir ("." + $Tag + ".staging-" + $PID)
        if (Test-Path $staging) { Remove-Item $staging -Recurse -Force }
        New-Item -ItemType Directory -Force -Path $staging | Out-Null
        & tar.exe -xf $zip -C $staging
        if ($LASTEXITCODE -ne 0) { Stop-HoxayError "extract failed: $asset" }

        # The zip carries a single top-level hoxay-windows-x64/ dir;
        # the release dir IS the payload (hoxay.exe + DLLs).
        $payload = Join-Path $staging "hoxay-windows-x64"
        if (-not (Test-Path (Join-Path $payload "hoxay.exe"))) {
            $nested = Get-ChildItem $staging -Directory | Select-Object -First 1
            if ($nested) { $payload = $nested.FullName }
        }
        $dest = Join-Path $InstallDir $Tag
        if (Test-Path $dest) { Remove-Item $dest -Recurse -Force }
        Move-Item -LiteralPath $payload -Destination $dest
        Remove-Item $staging -Recurse -Force -ErrorAction SilentlyContinue
        return $dest
    } finally {
        Remove-Item $work -Recurse -Force -ErrorAction SilentlyContinue
    }
}

# Record the release commit inside the payload dir's parent marker —
# kept next to the install root as <install-dir>\<tag>.commit is not
# writable per-release; the state dir's releases\<tag>\commit file is
# the durable record instead (mirrors the POSIX layout).
function Save-HoxayReleaseCommit {
    param(
        [Parameter(Mandatory = $true)][string]$StateDir,
        [Parameter(Mandatory = $true)][string]$Tag
    )
    $dir = Join-Path $StateDir "releases\$Tag"
    New-Item -ItemType Directory -Force -Path $dir | Out-Null
    Set-Content -Path (Join-Path $dir "commit") -Value $script:HoxayReleaseCommit
}
