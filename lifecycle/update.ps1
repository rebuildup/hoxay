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
    # Staging the currently selected release is refused, not re-staged:
    # its payload is the bytes the installed app runs from
    # (rebuildup/pc-setup#589, rebuildup/hoxay#1682).
    if (Test-Path $CurrentFile) {
        $currentName = (Get-Content $CurrentFile -Raw).Trim()
        if ($currentName -eq $name) {
            Stop-HoxayError "staging $name would rewrite the currently selected release; it is already installed"
        }
    }
    Write-HoxayLog "fetching $tag"
    $null = Install-HoxayReleaseArtifact -Tag $tag -InstallDir $InstallDir -StateDir $StateDir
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

# Artifact flavors must carry a real commit identity end-to-end: a
# missing/unknown pending commit would otherwise skip both checks
# below and reach the swap. Electron is the legacy exemption — it has
# no `--version` commit contract (rebuildup/hoxay#1703; update.sh parity).
if ($pendingFlavor -ne "electron" -and $pendingCommit -eq "unknown") {
    Stop-HoxayError "pending marker has no commit identity for $pendingFlavor release $pendingName"
}

# The staged release must still be at the commit the stage recorded —
# a tampered pending marker or a replaced payload invalidates the
# pending update (rebuildup/pc-setup#584, rebuildup/hoxay#1682).
$stagedCommitFile = Join-Path $StateDir "releases\$pendingName\commit"
$stagedCommit = if (Test-Path $stagedCommitFile) { (Get-Content $stagedCommitFile -Raw).Trim() } else { "" }
if (($pendingFlavor -ne "electron" -or $pendingCommit -ne "unknown") -and $stagedCommit -ne $pendingCommit) {
    Stop-HoxayError "pending commit mismatch: marker recorded $pendingCommit but releases\$pendingName\commit holds '${stagedCommit:-none}'"
}

$exe = Get-HoxayReleaseExecutable -StateDir $StateDir -InstallDir $InstallDir -Name $pendingName
if (-not $exe) { Stop-HoxayError "pending release $pendingName has no executable" }

# The staged executable itself must report the commit the stage
# recorded — HEAD/marker agreement alone does not prove the artifact
# bytes (rebuildup/pc-setup#584 audit). cpui artifact exes answer
# `<exe> --version` with a JSON commit; flavors without that contract
# are verified by exe-path identity only.
if ($pendingFlavor -ne "electron") {
    $exeCommit = Get-HoxayExeCommit -ExePath $exe
    if (-not $exeCommit) { Stop-HoxayError "cannot read commit identity from staged exe $exe" }
    if ($exeCommit -ne $pendingCommit) {
        Stop-HoxayError "staged exe reports commit $exeCommit, expected $pendingCommit ($exe)"
    }
}

# Remember whether the user had THIS managed install's app open: -Apply
# restarts it only in that case ("update & restart", never a surprise
# launch). The approved set is correlated to the CURRENT selected
# release — the app actually being replaced — never every managed-
# named process: dev builds and other installs are not consent targets
# and are never counted or signalled (rebuildup/pc-setup#584 audit,
# rebuildup/hoxay#1682).
$currentName = if (Test-Path $CurrentFile) { (Get-Content $CurrentFile -Raw).Trim() } else { "" }
$approved = @()
if ($currentName) {
    $sep = [IO.Path]::DirectorySeparatorChar
    $currentRoots = @(
        ((Join-Path $InstallDir $currentName).TrimEnd('\', '/') + $sep),
        ((Join-Path $StateDir "releases\$currentName").TrimEnd('\', '/') + $sep)
    )
    $approved = @(Get-HoxayProcessesInManagedRoots -StateDir $StateDir -InstallDir $InstallDir | Where-Object {
        $procExe = Get-HoxayProcessPath $_
        if (-not $procExe) { return $false }
        foreach ($root in $currentRoots) {
            if ($procExe.StartsWith($root, [StringComparison]::OrdinalIgnoreCase)) { return $true }
        }
        return $false
    })
}
$wasRunning = $approved.Count -gt 0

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

# apply-result marker — the on-disk record of how the consented swap
# ended, mirroring lifecycle/update.sh (rebuildup/hoxay#1681/#1682).
$applyResultFile = Join-Path $StateDir "apply-result"
function Write-ApplyResult($status, $detail) {
    $lines = @(
        "status=$status",
        "name=$pendingName",
        "commit=$pendingCommit",
        "at=$((Get-Date).ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ssZ'))",
        "detail=$detail"
    )
    Set-Content -Path $applyResultFile -Value ($lines -join "`n") -NoNewline
}

if ($wasRunning) {
    # Capture the session(s) the replaced app ran in BEFORE stopping:
    # process objects may not answer SessionId once dead, and the
    # relaunch below must land in an interactive session — a
    # non-interactive caller (SSH, service, session 0) cannot create a
    # window-station process there via Start-Process, so the new app
    # would start and die (rebuildup/hoxay#1714, observed on
    # device-windows).
    $callerSessionId = 0
    try { $callerSessionId = (Get-Process -Id $PID).SessionId } catch { }
    # Prefer the caller's own session (a direct Start-Process lands
    # correctly there); otherwise remember the first foreign session
    # plus its owner's account for the scheduled-task relaunch.
    $callerSessionMatch = $false
    $foreignSessionId = 0
    $foreignUser = $null
    foreach ($proc in $approved) {
        $sid = 0
        try { $sid = $proc.SessionId } catch { }
        if ($sid -le 0) { continue }
        if ($sid -eq $callerSessionId) { $callerSessionMatch = $true; break }
        if ($foreignSessionId -eq 0) {
            $foreignSessionId = $sid
            $foreignUser = Get-HoxayProcessOwner -ProcessId $proc.Id
        }
    }
    $taskRelaunch = (-not $callerSessionMatch) -and ($foreignSessionId -gt 0) -and [bool]$foreignUser
    # Stop only the approved set — processes correlated to the release
    # being replaced. Stop-HoxayProcesses re-verifies the
    # (pid, exe-path, start-time) identity before every signal and
    # returns survivors; any survivor is an explicit apply failure —
    # pointers were already switched, so the message says so
    # (rebuildup/pc-setup#584 re-audit, rebuildup/hoxay#1682).
    $left = @(Stop-HoxayProcesses -Processes $approved)
    if ($left.Count -gt 0) {
        Write-ApplyResult failed "managed hoxay processes still running (pids: $($left.Id -join ', '))"
        Stop-HoxayError "apply incomplete: managed hoxay processes still running (pids: $($left.Id -join ', ')); pointers were switched — stop them and relaunch manually"
    }
    # Snapshot the pids already on the selected exe BEFORE the relaunch:
    # restart proof requires a pid absent from this set — a recycled or
    # pre-existing pid is not evidence this apply restarted the app
    # (rebuildup/pc-setup#584 re-audit).
    $preLaunchPids = @{}
    Get-HoxayProcess -ExePath $exe | ForEach-Object { $preLaunchPids[$_.Id] = $true }
    # When the replaced app ran in a different session than this
    # caller, relaunch through a one-shot scheduled task on that
    # session's interactive user — Start-Process can only create
    # processes in the caller's own session. Task-creation failure
    # falls back to the direct launch and lets the restart proof
    # below decide (rebuildup/hoxay#1714).
    $relaunchTask = $null
    if ($taskRelaunch) {
        $relaunchTask = "hoxay-apply-relaunch-$PID"
        $tr = '"' + $exe + '"'
        # schtasks /ru rejects some DOMAIN\user spellings (e.g. the
        # WORKGROUP-style owner Get-Process reports); try the full
        # owner name first, then the bare sAMAccountName.
        $ruCandidates = @($foreignUser)
        $bareUser = ($foreignUser -split '\\')[-1]
        if ($bareUser -ne $foreignUser) { $ruCandidates += $bareUser }
        foreach ($ru in $ruCandidates) {
            & schtasks.exe /create /tn $relaunchTask /sc once /st 00:00 /tr $tr /ru $ru /it /f 2>$null | Out-Null
            if ($LASTEXITCODE -eq 0) { break }
        }
        if ($LASTEXITCODE -eq 0) {
            & schtasks.exe /run /tn $relaunchTask 2>$null | Out-Null
            Write-HoxayLog "relaunch scheduled into session $foreignSessionId as $foreignUser"
        } else {
            $relaunchTask = $null
            Write-HoxayLog "scheduled-task relaunch unavailable (session $foreignSessionId as $foreignUser); falling back to caller-session launch"
        }
    }
    if (-not $relaunchTask) {
        try {
            Start-Process -FilePath $exe
        } catch {
            Write-ApplyResult failed "relaunch failed: $($_.Exception.Message)"
            Stop-HoxayError "apply incomplete: relaunch failed; start hoxay manually"
        }
    }
    $relaunched = $false
    for ($i = 0; $i -lt 20; $i++) {
        $fresh = @(Get-HoxayProcess -ExePath $exe | Where-Object { -not $preLaunchPids.ContainsKey($_.Id) })
        if ($fresh.Count -gt 0) { $relaunched = $true; break }
        Start-Sleep -Milliseconds 500
    }
    if ($relaunchTask) {
        & schtasks.exe /delete /tn $relaunchTask /f 2>$null | Out-Null
    }
    if (-not $relaunched) {
        Write-ApplyResult failed "no new managed hoxay process on $exe"
        Stop-HoxayError "apply incomplete: no NEW managed hoxay process is running the selected executable $exe"
    }
    # Restart identity: a live new pid on the selected exe is necessary
    # but not sufficient — the exe itself must still report the pending
    # commit (rebuildup/pc-setup#584 audit).
    if ($pendingCommit -ne "unknown") {
        $runCommit = Get-HoxayExeCommit -ExePath $exe
        if ($runCommit -ne $pendingCommit) {
            Write-ApplyResult failed "running exe reports commit '$runCommit', expected $pendingCommit"
            Stop-HoxayError "apply incomplete: running exe reports commit '$runCommit', expected $pendingCommit"
        }
    }
}
Write-ApplyResult ok "applied and verified"
Write-HoxayLog "applied $pendingName; roll back with: rollback.ps1"

# Converge the pinned hoxay-plugins set (rebuildup/hoxay#1675) —
# best-effort, never rolls back the apply.
Invoke-HoxayPluginConverge
