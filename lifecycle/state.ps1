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

# Directory holding this lifecycle bundle — plugins/pluginSet.ps1 is a
# sibling shipped inside the same bundled lifecycle dir.
$script:HoxayLifecycleDir = Split-Path -Parent $PSCommandPath

# "hoxay.exe" covers pwsh-on-Unix process names (the contract test runs
# the same lifecycle code there); Windows ProcessName never carries the
# extension, so the bare names remain the production set
# (rebuildup/hoxay#1682).
$script:HoxayManagedProcessNames = @("hoxay", "hoxay.exe", "herdr-t3", "hoxay-cpui")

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
    # pwsh-on-Unix reports ProcessName with the extension intact
    # ("hoxay.exe"); Windows never does. Query both spellings — the
    # Path comparison remains the identity check
    # (rebuildup/hoxay#1682).
    $candidates = @(
        Get-Process -Name $name -ErrorAction SilentlyContinue
        Get-Process -Name "$name.exe" -ErrorAction SilentlyContinue
    )
    $candidates | Where-Object {
        $procPath = Get-HoxayProcessPath $_
        $procPath -and [string]::Equals($procPath, $path, [StringComparison]::OrdinalIgnoreCase)
    }
}

function Get-HoxayManagedProcesses {
    return @(Get-Process -Name $script:HoxayManagedProcessNames -ErrorAction SilentlyContinue)
}

# Print the managed hoxay processes whose executable lives under the
# managed roots: the artifact install dir AND the state dir's releases/
# (pc-setup checkouts reachable through the managed -> artifact
# migration boundary). A same-named process outside those roots — a dev
# build, another HOXAY_STATE_DIR/HOXAY_INSTALL_DIR fixture — is a
# different install and must never be signalled by lifecycle operations
# (rebuildup/pc-setup#584, ported for rebuildup/hoxay#1682).
function Get-HoxayProcessesInManagedRoots {
    param(
        [Parameter(Mandatory = $true)][string]$StateDir,
        [Parameter(Mandatory = $true)][string]$InstallDir
    )
    $sep = [IO.Path]::DirectorySeparatorChar
    $alt = [IO.Path]::AltDirectorySeparatorChar
    $roots = @(
        ($InstallDir.TrimEnd($sep, $alt) + $sep),
        ((Join-Path $StateDir "releases").TrimEnd($sep, $alt) + $sep)
    )
    return @(Get-HoxayManagedProcesses | Where-Object {
        $exe = Get-HoxayProcessPath $_
        if (-not $exe) { return $false }
        foreach ($root in $roots) {
            if ($exe.StartsWith($root, [System.StringComparison]::OrdinalIgnoreCase)) { return $true }
        }
        return $false
    })
}

# Print the executable path of a process (empty when unreadable).
function Get-HoxayProcessPath {
    param($Process)
    try { return $Process.Path } catch { return $null }
}

# Print the process creation identity — executable path plus start
# time — or nothing when either cannot be read. PID+path alone cannot
# distinguish a recycled PID running the same executable; the start
# time separates generations (rebuildup/pc-setup#584 re-audit).
function Get-HoxayProcessIdentity {
    param($Process)
    $path = Get-HoxayProcessPath $Process
    if (-not $path) { return $null }
    $started = $null
    try { $started = $Process.StartTime } catch { return $null }
    if (-not $started) { return $null }
    return [pscustomobject]@{ Path = $path; StartedTicks = $started.Ticks }
}

# Print the commit a managed exe reports via `<exe> --version` (JSON
# "commit" field); nothing when the exe does not report one or cannot
# be launched. This probes the on-disk binary — a launch-adapter
# substitute for the running process's own build identity — so callers
# must also require a live verified pid on that exe path
# (rebuildup/pc-setup#584 audit; mirrors managed_running_commit in the
# POSIX lifecycle).
function Get-HoxayExeCommit {
    param([Parameter(Mandatory = $true)][string]$ExePath)
    if (-not (Test-Path -LiteralPath $ExePath -PathType Leaf)) { return $null }
    $out = ""
    $prevEap = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    try { $out = (& $ExePath --version 2>$null | Out-String) } finally { $ErrorActionPreference = $prevEap }
    if ($LASTEXITCODE -ne 0 -or -not $out) { return $null }
    if ($out -match '"commit"\s*:\s*"([0-9a-fA-F]{40})"') { return $Matches[1].ToLower() }
    return $null
}

# Print the "DOMAIN\user" owner of process $1, or nothing. Used to
# relaunch into the session a replaced app ran in when the apply
# caller lives in a different (e.g. non-interactive) session —
# rebuildup/hoxay#1714. Non-Windows hosts always return nothing.
function Get-HoxayProcessOwner {
    param([Parameter(Mandatory = $true)][int]$ProcessId)
    if (-not $IsWindows) { return $null }
    try {
        $p = Get-Process -Id $ProcessId -IncludeUserName -ErrorAction Stop
        if ($p.UserName) { return $p.UserName }
    } catch { }
    return $null
}

# Stop the given hoxay processes: graceful close first, force after the
# grace window. Callers decide WHICH processes may be stopped — the
# staged-update contract (rebuildup/hoxay#1606) never kills the user's
# running app without explicit consent.
#
# Identity is the (pid, exe-path, start-time) triple captured by the
# caller. Every signal re-resolves the pid AND re-verifies the full
# identity immediately before acting: a recycled PID — even one running
# the same executable — is a different generation and is never
# signalled. Each check is tri-state: 'alive' (identity confirmed),
# 'replaced'/'exited' (the original is gone), or 'unknown' (a process
# exists at the pid but its identity cannot be confirmed). 'unknown' is
# always a survivor — an unreadable identity is never treated as a
# successful stop (rebuildup/pc-setup#584 re-audit). Returns the
# survivor processes; an empty result is the only successful stop.
function Stop-HoxayProcesses {
    param([array]$Processes)
    $expected = @{}
    foreach ($p in @($Processes)) {
        $id = Get-HoxayProcessIdentity $p
        if ($id) { $expected[$p.Id] = $id }
    }
    $verify = {
        param($proc)
        $live = @(Get-Process -Id $proc.Id -ErrorAction SilentlyContinue) | Select-Object -First 1
        if (-not $live) { return @{ State = "exited" } }
        $liveId = Get-HoxayProcessIdentity $live
        $exp = $expected[$proc.Id]
        if (-not $liveId -or -not $exp) { return @{ State = "unknown"; Process = $live } }
        if ($liveId.Path -ne $exp.Path -or $liveId.StartedTicks -ne $exp.StartedTicks) {
            return @{ State = "replaced" }
        }
        return @{ State = "alive"; Process = $live }
    }
    $targets = @()
    $survivors = @()
    foreach ($p in @($Processes)) {
        $s = & $verify $p
        if ($s.State -eq "alive") { $targets += $s.Process }
        elseif ($s.State -eq "unknown") { $survivors += $p }
    }
    if ($targets.Count -eq 0) { return $survivors }
    foreach ($p in $targets) {
        Write-HoxayLog "stopping running $($p.ProcessName) (pid $($p.Id))"
        $s = & $verify $p
        if ($s.State -eq "alive") { try { $s.Process.CloseMainWindow() | Out-Null } catch { } }
    }
    $pending = @($targets)
    for ($i = 0; $i -lt 25 -and $pending.Count -gt 0; $i++) {
        $next = @()
        foreach ($p in $pending) {
            $s = & $verify $p
            if ($s.State -eq "alive") { $next += $p }
            elseif ($s.State -eq "unknown") { $survivors += $p }
        }
        $pending = @($next)
        if ($pending.Count -gt 0) { Start-Sleep -Milliseconds 200 }
    }
    foreach ($p in $pending) {
        $s = & $verify $p
        if ($s.State -eq "alive") {
            Write-HoxayLog "force stopping $($p.ProcessName) (pid $($p.Id))"
            Stop-Process -Id $s.Process.Id -Force -ErrorAction SilentlyContinue
        }
    }
    Start-Sleep -Seconds 1
    foreach ($p in $pending) {
        $s = & $verify $p
        if ($s.State -eq "alive" -or $s.State -eq "unknown") { $survivors += $p }
    }
    return $survivors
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
# The Start Menu is a Windows shell concept; under pwsh on macOS (the
# lifecycle contract test host) there is no WScript.Shell COM object
# and no APPDATA, so every entry point degrades to a no-op instead of
# failing the apply (rebuildup/hoxay#1682).

$script:HoxayShortcutPath = if ($IsWindows) { Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs\hoxay.lnk" } else { $null }
$script:LegacyHoxayShortcutPath = if ($IsWindows) { Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs\herdr-t3.lnk" } else { $null }

function Set-HoxayShortcut {
    param([Parameter(Mandatory = $true)][string]$ExePath)
    if (-not $IsWindows) { return }
    if (-not (Test-Path -LiteralPath $ExePath)) { throw "shortcut target missing: $ExePath" }
    # Isolated APPDATA overrides (contract tests, managed migrations)
    # may not carry the shell folder tree; CreateShortcut.Save throws
    # when the parent is missing.
    $shortcutDir = Split-Path -Parent $script:HoxayShortcutPath
    if (-not (Test-Path -LiteralPath $shortcutDir)) {
        New-Item -ItemType Directory -Force -Path $shortcutDir | Out-Null
    }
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
    if (-not $IsWindows) { return $null }
    if (-not (Test-Path -LiteralPath $script:HoxayShortcutPath)) { return $null }
    $shell = New-Object -ComObject WScript.Shell
    return $shell.CreateShortcut($script:HoxayShortcutPath).TargetPath
}

function Remove-LegacyHoxayShortcut {
    param([Parameter(Mandatory = $true)][string]$ExePath)
    if (-not $IsWindows) { return }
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
#
# Non-destructive on an existing payload (rebuildup/pc-setup#589,
# rebuildup/hoxay#1682): when <InstallDir>\<Tag> already holds the
# verified payload recorded at the same commit, it is kept as-is —
# re-staging the currently selected release must not delete the bytes
# the running app executes. A dest without a matching commit record is
# refused rather than silently removed.
function Install-HoxayReleaseArtifact {
    param(
        [Parameter(Mandatory = $true)][string]$Tag,
        [Parameter(Mandatory = $true)][string]$InstallDir,
        [Parameter(Mandatory = $true)][string]$StateDir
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

        $dest = Join-Path $InstallDir $Tag
        if (Test-Path -LiteralPath $dest) {
            $commitFile = Join-Path $StateDir "releases\$Tag\commit"
            $recorded = if (Test-Path -LiteralPath $commitFile) { (Get-Content $commitFile -Raw).Trim() } else { "" }
            $destExe = Join-Path $dest "hoxay.exe"
            if ($recorded -eq $script:HoxayReleaseCommit -and (Test-Path -LiteralPath $destExe -PathType Leaf)) {
                Write-HoxayLog "release $Tag already fetched at $($script:HoxayReleaseCommit); keeping existing payload"
                return $dest
            }
            Stop-HoxayError "release payload already exists at $dest without a matching commit record (recorded: '${recorded:-none}', manifest: $($script:HoxayReleaseCommit)); remove it manually to reinstall $Tag"
        }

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
        # bsdtar ships as tar.exe on Windows and tar elsewhere (the
        # lifecycle contract test runs the same code under pwsh on
        # macOS/Linux — rebuildup/hoxay#1682). GNU tar cannot read zip
        # archives, so a failed tar extract falls back to pwsh's own
        # Expand-Archive — the published asset is a real zip since
        # rebuildup/hoxay#1686.
        $tarCmd = Get-Command tar.exe -ErrorAction SilentlyContinue
        if (-not $tarCmd) { $tarCmd = Get-Command tar -ErrorAction SilentlyContinue }
        if (-not $tarCmd) { Stop-HoxayError "tar not found; cannot extract $asset" }
        & $tarCmd.Source -xf $zip -C $staging
        if ($LASTEXITCODE -ne 0) {
            Remove-Item $staging -Recurse -Force
            New-Item -ItemType Directory -Force -Path $staging | Out-Null
            try {
                Expand-Archive -LiteralPath $zip -DestinationPath $staging -Force
            } catch {
                Stop-HoxayError "extract failed: $asset ($($_.Exception.Message))"
            }
        }

        # The zip carries a single top-level hoxay-windows-x64/ dir;
        # the release dir IS the payload (hoxay.exe + DLLs).
        $payload = Join-Path $staging "hoxay-windows-x64"
        if (-not (Test-Path (Join-Path $payload "hoxay.exe"))) {
            $nested = Get-ChildItem $staging -Directory | Select-Object -First 1
            if ($nested) { $payload = $nested.FullName }
        }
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

# Converge the pinned hoxay-plugins set after a successful activate
# (rebuildup/hoxay#1675, ported from pc-setup#511): best-effort — a
# plugin failure must never roll back a successful app install, so every
# outcome but a missing interpreter only logs. pluginSet.ps1 is
# local-only; remote SSH machines are converged by pluginSet.sh --all
# on the POSIX lifecycle. Skipped under HOXAY_LIFECYCLE_ISOLATED so
# contract tests never touch the user's real herdr plugin state
# (#1606); HOXAY_PLUGIN_SET overrides the script for tests and
# external adapters.
function Invoke-HoxayPluginConverge {
    if ($env:HOXAY_LIFECYCLE_ISOLATED -eq "1") { return }
    $pluginSet = if ($env:HOXAY_PLUGIN_SET) { $env:HOXAY_PLUGIN_SET } else { Join-Path $script:HoxayLifecycleDir "plugins\pluginSet.ps1" }
    if (-not (Test-Path -LiteralPath $pluginSet)) {
        Write-HoxayLog "WARN: pluginSet.ps1 missing — plugins not converged"
        return
    }
    # Run in a child process: pluginSet.ps1 exits nonzero on failure and
    # `exit` inside a dot-sourced/&-invoked script would kill the
    # lifecycle mid-apply. Prefer pwsh (the interpreter the GUI
    # lifecycle uses); fall back to Windows PowerShell.
    $psExe = (Get-Command pwsh -ErrorAction SilentlyContinue).Source
    if (-not $psExe) { $psExe = (Get-Command powershell -ErrorAction SilentlyContinue).Source }
    if (-not $psExe) { $psExe = (Get-Process -Id $PID).Path }
    try {
        & $psExe -NoProfile -ExecutionPolicy Bypass -File $pluginSet
        if ($LASTEXITCODE -ne 0) { Write-HoxayLog "WARN: plugin converge incomplete (exit $LASTEXITCODE)" }
    } catch {
        Write-HoxayLog "WARN: plugin converge failed: $($_.Exception.Message)"
    }
}
