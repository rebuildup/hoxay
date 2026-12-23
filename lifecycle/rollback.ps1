# Roll back the stable hoxay app to the previously selected release.
# Pointer flip + shortcut retarget only — no download, no rebuild; the
# superseded release stays on disk. Quit and relaunch the app to apply.
#
# Resolves artifact payloads (install dir) and pc-setup checkouts
# (state releases/) alike, so rollback survives the managed ->
# standalone migration (rebuildup/hoxay#1666).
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

if (-not (Test-Path $PrevFile)) { Stop-HoxayError "no previous release recorded" }
$prev = (Get-Content $PrevFile -Raw).Trim()
$prevExe = Get-HoxayReleaseExecutable -StateDir $StateDir -InstallDir $InstallDir -Name $prev
if (-not $prevExe) { Stop-HoxayError "previous release $prev has no executable" }
$prevFlavor = "cpui"
if ($prevExe -match 'native-dist\.noindex\\hoxay-cpui-windows-x64\\') { $prevFlavor = "cpui" }
elseif ($prevExe -match 'native-dist\.noindex\\hoxay-windows-x64\\') { $prevFlavor = "native" }
elseif ($prevExe -match 'release\\win-unpacked\\') { $prevFlavor = "electron" }
$prevCurrent = if (Test-Path $CurrentFile) { (Get-Content $CurrentFile -Raw).Trim() } else { $null }
$prevApp = if (Test-Path $AppFile) { (Get-Content $AppFile -Raw).Trim() } else { $null }
$prevShortcut = Get-HoxayShortcutTarget
$prevFlavorContent = if (Test-Path $FlavorFile) { (Get-Content $FlavorFile -Raw).Trim() } else { $null }

$commitFile = Join-Path $StateDir "releases\$prev\commit"
$commit = "unknown"
if (Test-Path $commitFile) { $commit = (Get-Content $commitFile -Raw).Trim() }

try {
    Set-Content $CurrentFile $prev
    Set-Content $AppFile $prevExe
    Set-Content $FlavorFile $prevFlavor
    Set-HoxayShortcut -ExePath $prevExe
    Remove-LegacyHoxayShortcut -ExePath $prevExe
} catch {
    if ($null -ne $prevCurrent) { Set-Content $CurrentFile $prevCurrent } else { Remove-Item $CurrentFile -Force -ErrorAction SilentlyContinue }
    if ($null -ne $prevApp) { Set-Content $AppFile $prevApp } else { Remove-Item $AppFile -Force -ErrorAction SilentlyContinue }
    if ($null -ne $prevFlavorContent) { Set-Content $FlavorFile $prevFlavorContent } else { Remove-Item $FlavorFile -Force -ErrorAction SilentlyContinue }
    if ($prevShortcut) { try { Set-HoxayShortcut -ExePath $prevShortcut } catch { } }
    Stop-HoxayError "shortcut update failed; previous selection restored"
}
Set-Content $InstalledFile "$prev`n$commit`n"
# The release we are leaving becomes the new rollback target.
if ($prevCurrent) { Set-Content $PrevFile "$prevCurrent`n" -NoNewline }
Write-HoxayLog "rolled back to $prev ($prevExe, $prevFlavor); relaunch the app to apply"
