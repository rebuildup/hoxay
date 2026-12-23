# Update the stable hoxay install (Windows 11) — staged, then
# user-applied (rebuildup/hoxay#1606, artifact-based per
# rebuildup/hoxay#1666).
#
# The user's everyday app must stay independent of development and
# automation: a new release artifact is downloaded, verified and
# staged quietly in the background, and the running app is only
# stopped, replaced and relaunched when the user explicitly chooses
# "update & restart".
#
#   update.ps1 [-Ref <tag>]              stage: download + verify the
#           release artifact into the install dir and record it as
#           pending. Never stops a running app, never flips pointers.
#   update.ps1 -Apply [-Ref <tag>]       apply: perform the pending
#           staged update — stop the running app, select the new
#           release (current/previous pointers + Start Menu shortcut;
#           rollback via rollback.ps1 stays available) and relaunch
#           the app if it was running. -Apply IS the explicit user
#           consent; passing -Ref stages that release first.
param(
    [string]$Ref = "",
    [switch]$Apply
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
New-Item -ItemType Directory -Force -Path $InstallDir, (Join-Path $StateDir "logs") | Out-Null

function stage-release {
    param([string]$TagArg = "")
    $tag = Resolve-HoxayTag -Tag $TagArg
    $name = $tag -replace '[/\\:]', '_'
    Write-HoxayLog "fetching $tag"
    $null = Install-HoxayReleaseArtifact -Tag $tag -InstallDir $InstallDir
    Save-HoxayReleaseCommit -StateDir $StateDir -Tag $name
    $exe = Join-Path $InstallDir "$name\hoxay.exe"
    if (-not (Test-Path -LiteralPath $exe)) { Stop-HoxayError "no hoxay.exe under $exe" }
    Set-Content -Path $PendingFile -Value "name=$name`ncommit=$($script:HoxayReleaseCommit)`nflavor=cpui`n" -NoNewline
    Write-HoxayLog "staged $name ($($script:HoxayReleaseCommit)) -> $InstallDir\$name"
}

if (-not $Apply) {
    # Stage only: download, verify and record the target release. The
    # running app, the pointers and the shortcut are untouched.
    stage-release -TagArg $Ref
    if (-not (Test-Path $PendingFile)) { Stop-HoxayError "stage finished but no pending marker at $PendingFile" }
    $stagedName = ""
    foreach ($line in (Get-Content $PendingFile)) {
        if ($line -like "name=*") { $stagedName = $line.Substring(5) }
    }
    Write-HoxayLog "staged $stagedName; hoxay was not touched"
    Write-HoxayLog "when you are ready: update.ps1 -Apply"
    exit 0
}

# Apply: the explicit user choice ("update & restart"). An explicit
# -Ref re-stages first so `-Apply -Ref vX.Y.Z` is a one-shot
# update+restart.
if ($Ref) { stage-release -TagArg $Ref }
if (-not (Test-Path $PendingFile)) { Stop-HoxayError "no staged update; run update.ps1 first" }

$pendingName = ""; $pendingCommit = ""; $pendingFlavor = ""
foreach ($line in (Get-Content $PendingFile)) {
    if ($line -like "name=*") { $pendingName = $line.Substring(5) }
    elseif ($line -like "commit=*") { $pendingCommit = $line.Substring(7) }
    elseif ($line -like "flavor=*") { $pendingFlavor = $line.Substring(7) }
}
if (-not $pendingName -or -not $pendingFlavor) { Stop-HoxayError "pending marker is malformed: $PendingFile" }
if (-not $pendingCommit) { $pendingCommit = "unknown" }

$exe = Get-HoxayReleaseExecutable -StateDir $StateDir -InstallDir $InstallDir -Name $pendingName
if (-not $exe) { Stop-HoxayError "pending release $pendingName has no executable" }

# Remember whether the user had the app open: -Apply restarts it only
# in that case ("update & restart", never a surprise launch).
$wasRunning = @(Get-HoxayManagedProcesses).Count -gt 0

# -Apply is the explicit consent to stop and replace the running app.
Stop-HoxayProcesses -Processes @(Get-HoxayManagedProcesses)

$prevCurrent = if (Test-Path $CurrentFile) { (Get-Content $CurrentFile -Raw).Trim() } else { $null }
$prevApp = if (Test-Path $AppFile) { (Get-Content $AppFile -Raw).Trim() } else { $null }
$prevShortcut = Get-HoxayShortcutTarget
$prevFlavorContent = if (Test-Path $FlavorFile) { (Get-Content $FlavorFile -Raw).Trim() } else { $null }

try {
    Set-Content $CurrentFile $pendingName
    Set-Content $AppFile $exe
    Set-Content $FlavorFile $pendingFlavor
    Set-HoxayShortcut -ExePath $exe
    Remove-LegacyHoxayShortcut -ExePath $exe
} catch {
    if ($null -ne $prevCurrent) { Set-Content $CurrentFile $prevCurrent } else { Remove-Item $CurrentFile -Force -ErrorAction SilentlyContinue }
    if ($null -ne $prevApp) { Set-Content $AppFile $prevApp } else { Remove-Item $AppFile -Force -ErrorAction SilentlyContinue }
    if ($null -ne $prevFlavorContent) { Set-Content $FlavorFile $prevFlavorContent } else { Remove-Item $FlavorFile -Force -ErrorAction SilentlyContinue }
    if ($prevShortcut) { try { Set-HoxayShortcut -ExePath $prevShortcut } catch { } }
    Stop-HoxayError "shortcut registration failed; previous selection restored"
}
Set-Content $InstalledFile "$pendingName`n$pendingCommit`n"
Remove-Item $PendingFile -Force -ErrorAction SilentlyContinue

if ($prevCurrent -and $prevCurrent -ne $pendingName) {
    Set-Content $PrevFile "$prevCurrent`n" -NoNewline
}

# Prune superseded artifact releases — keep current + previous only.
$keep = @($pendingName)
if ($prevCurrent -and $prevCurrent -ne $pendingName) { $keep += $prevCurrent }
foreach ($dir in Get-ChildItem -Path $InstallDir -Directory -ErrorAction SilentlyContinue) {
    if ($dir.Name -like "*.staging-*") { Remove-Item $dir.FullName -Recurse -Force -ErrorAction SilentlyContinue; continue }
    if ($keep -contains $dir.Name) { continue }
    Remove-Item $dir.FullName -Recurse -Force -ErrorAction SilentlyContinue
}

if ($wasRunning) {
    try {
        Start-Process -FilePath $exe
    } catch {
        Write-Warning "relaunch failed; start hoxay manually"
    }
}
Write-HoxayLog "applied $pendingName; roll back with: rollback.ps1"
