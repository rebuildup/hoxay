# hoxay install — artifact-based, no toolchain required (Windows 11).
#
# Downloads a published release artifact (hoxay-windows-x64.zip),
# verifies its sha256 against the release manifest, extracts it under
# %LOCALAPPDATA%\Programs\hoxay\<tag>\ and selects it via the
# current_app marker + Start Menu shortcut. Product-owned install path
# (rebuildup/hoxay#1666); the managed-state markers match pc-setup's
# so existing managed installs migrate by running this once.
#
# Usage: install.ps1 [-Ref <tag>] [-AllowRestart]
#   -AllowRestart (or $env:HOXAY_ALLOW_RESTART=1): consent to stop and
#   replace a running managed app. Without it, activating while hoxay
#   is running is refused — same contract as pc-setup's install.ps1.
param(
    [string]$Ref = "",
    [switch]$AllowRestart
)

$ErrorActionPreference = "Stop"

$Here = Split-Path -Parent $MyInvocation.MyCommand.Path
. (Join-Path $Here "state.ps1")

Move-LegacyHoxayStateDir
$StateDir = Resolve-HoxayStateDir
$InstallDir = Resolve-HoxayInstallDir
$CurrentFile = Join-Path $StateDir "current"
$PrevFile = Join-Path $StateDir "previous"
$AppFile = Join-Path $StateDir "current_app"
$InstalledFile = Join-Path $StateDir "installed"
$FlavorFile = Join-Path $StateDir "flavor"
$PendingFile = Join-Path $StateDir "pending"
$LogDir = Join-Path $StateDir "logs"
New-Item -ItemType Directory -Force -Path $InstallDir, $LogDir | Out-Null

$tag = Resolve-HoxayTag -Tag $Ref
$name = $tag -replace '[/\\:]', '_'
Write-HoxayLog "fetching $tag"
$null = Install-HoxayReleaseArtifact -Tag $tag -InstallDir $InstallDir -StateDir $StateDir
$commit = $script:HoxayReleaseCommit
Save-HoxayReleaseCommit -StateDir $StateDir -Tag $name
$exe = Join-Path $InstallDir "$name\hoxay.exe"
if (-not (Test-Path -LiteralPath $exe)) { Stop-HoxayError "no hoxay.exe under $exe" }

# Switching the selected release while a managed app is running is the
# user's explicit choice only (rebuildup/hoxay#1606). Only processes
# whose executable lives under the managed roots count — a same-named
# dev build or another install's fixture is not this install
# (rebuildup/pc-setup#584, rebuildup/hoxay#1682).
$managedRunning = @(Get-HoxayProcessesInManagedRoots -StateDir $StateDir -InstallDir $InstallDir)
if ($managedRunning.Count -gt 0 -and -not (Test-HoxayRestartConsent $AllowRestart)) {
    Stop-HoxayError "hoxay is running; refusing to switch the installed release without consent. Stage with update.ps1 and apply with update.ps1 -Apply, or pass -AllowRestart."
}

$prevCurrent = if (Test-Path $CurrentFile) { (Get-Content $CurrentFile -Raw).Trim() } else { $null }
$prevApp = if (Test-Path $AppFile) { (Get-Content $AppFile -Raw).Trim() } else { $null }
$prevShortcut = Get-HoxayShortcutTarget
$prevFlavorContent = if (Test-Path $FlavorFile) { (Get-Content $FlavorFile -Raw).Trim() } else { $null }

try {
    Set-Content $CurrentFile $name
    Set-Content $AppFile $exe
    Set-Content $FlavorFile "cpui"
    Set-HoxayShortcut -ExePath $exe
    Remove-LegacyHoxayShortcut -ExePath $exe
} catch {
    if ($null -ne $prevCurrent) { Set-Content $CurrentFile $prevCurrent } else { Remove-Item $CurrentFile -Force -ErrorAction SilentlyContinue }
    if ($null -ne $prevApp) { Set-Content $AppFile $prevApp } else { Remove-Item $AppFile -Force -ErrorAction SilentlyContinue }
    if ($null -ne $prevFlavorContent) { Set-Content $FlavorFile $prevFlavorContent } else { Remove-Item $FlavorFile -Force -ErrorAction SilentlyContinue }
    if ($prevShortcut) { try { Set-HoxayShortcut -ExePath $prevShortcut } catch { } }
    Stop-HoxayError "shortcut registration failed; previous selection restored"
}
Set-Content $InstalledFile "$name`n$commit`n"
Remove-Item $PendingFile -Force -ErrorAction SilentlyContinue
Write-HoxayLog "installed $name ($commit, cpui) -> $exe"

if ($prevCurrent -and $prevCurrent -ne $name) {
    Set-Content $PrevFile "$prevCurrent`n" -NoNewline
}

# Prune superseded artifact releases — keep current + previous only.
$keep = @($name)
if ($prevCurrent -and $prevCurrent -ne $name) { $keep += $prevCurrent }
foreach ($dir in Get-ChildItem -Path $InstallDir -Directory -ErrorAction SilentlyContinue) {
    if ($dir.Name -like "*.staging-*") { Remove-Item $dir.FullName -Recurse -Force -ErrorAction SilentlyContinue; continue }
    if ($keep -contains $dir.Name) { continue }
    Remove-Item $dir.FullName -Recurse -Force -ErrorAction SilentlyContinue
}

# Converge the pinned hoxay-plugins set (rebuildup/hoxay#1675) —
# best-effort, never rolls back the install.
Invoke-HoxayPluginConverge
