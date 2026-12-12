# cpui-perf.ps1 — A/B terminal-repaint perf probe for hoxay CPUI (#1234/#1236).
#
# Launches a candidate hoxay-cpui binary on a private Win32 desktop against
# an isolated fixture herdr session whose pane streams sustained output,
# then measures process CPU and forensics diag.jsonl counters over a fixed
# window. Non-interfering: no foreground, no clipboard writes, no input to
# the user's session; full teardown (job kill, desktop close, fixture
# session removal, profile removal).
#
#   powershell -File cpui-perf.ps1 -ExePath <hoxay.exe|hoxay-cpui.exe> \
#       [-HerdrSession NAME] [-WarmupSec 25] [-MeasureSec 60] [-Panes N] \
#       [-NoOutput] [-OutFile path]
#
# -Panes N splits the fixture pane N ways so several terminal surfaces
# mount at once (closer to the live multi-pane repaint load). -NoOutput
# leaves panes at the shell prompt for an idle baseline. The [Iso]
# desktop/job/op helpers are shared with cpui-isolated.ps1 via
# cpui-iso.ps1 (issue #1254).
param(
  [Parameter(Mandatory=$true)][string]$ExePath,
  [string]$HerdrSession = "",
  [int]$WarmupSec = 25,
  [int]$MeasureSec = 60,
  [string]$OutFile = "",
  [int]$DeadlineSeconds = 600,
  [switch]$NoOutput,
  [int]$Panes = 1
)
$ErrorActionPreference = 'Stop'

function Note([string]$m) { Write-Host "[perf] $m" }

. (Join-Path $PSScriptRoot "cpui-iso.ps1")


# ---------------------------------------------------------------------------
# Fixture herdr session (same isolation contract as cpui-isolated.ps1)
# ---------------------------------------------------------------------------
$owned = $false
if (-not $HerdrSession) {
  $HerdrSession = "hoxperf" + [guid]::NewGuid().ToString("N").Substring(0, 6)
  $owned = $true
}
$sockDir = Join-Path $env:APPDATA "herdr\sessions\$HerdrSession"
$sockPath = Join-Path $sockDir "herdr.sock"
$wasRunning = Test-Path $sockPath
if (-not $wasRunning) {
  Note "starting fixture herdr session '$HerdrSession'"
  $fixLog = Join-Path $env:TEMP ("herdr-perf-" + $HerdrSession)
  Start-Process herdr -ArgumentList @("--session", $HerdrSession, "server") -WindowStyle Hidden `
    -RedirectStandardOutput "$fixLog.out" -RedirectStandardError "$fixLog.err" | Out-Null
  $dl = (Get-Date).AddSeconds(30)
  while ((Get-Date) -lt $dl -and -not (Test-Path $sockPath)) { Start-Sleep -Milliseconds 400 }
}
if (-not (Test-Path $sockPath)) { throw "fixture socket never appeared: $sockPath" }

$ws = & herdr --session $HerdrSession workspace list 2>$null | ConvertFrom-Json -ErrorAction SilentlyContinue
if (@($ws.result.workspaces).Count -eq 0) {
  & herdr --session $HerdrSession workspace create --label perf | Out-Null
  Start-Sleep -Milliseconds 800
}
# pane list can race session init on a fresh fixture — retry briefly
$paneId = $null
$plistDeadline = (Get-Date).AddSeconds(15)
while ((Get-Date) -lt $plistDeadline -and -not $paneId) {
  $plist = & herdr --session $HerdrSession pane list 2>$null | ConvertFrom-Json -ErrorAction SilentlyContinue
  $paneId = @($plist.result.panes)[0].pane_id
  if (-not $paneId) { Start-Sleep -Milliseconds 700 }
}
if (-not $paneId) { throw "no fixture pane in session $HerdrSession" }

# Optional multi-pane canvas: split the root pane so several terminal
# surfaces mount at once (closer to the live 6-pane repaint load).
$paneIds = @($paneId)
if ($Panes -gt 1) {
  for ($i = 1; $i -lt $Panes; $i++) {
    $sp = & herdr --session $HerdrSession pane split $paneId --direction right 2>$null | ConvertFrom-Json -ErrorAction SilentlyContinue
    $newId = $null
    if ($sp -and $sp.result) { $newId = $sp.result.pane.pane_id; if (-not $newId) { $newId = $sp.result.pane_id } }
    if (-not $newId) { Note "pane split $i failed; continuing with $($paneIds.Count) panes"; break }
    $paneIds += $newId
    Start-Sleep -Milliseconds 400
  }
}
Note "fixture session=$HerdrSession panes=$($paneIds -join ',') owned=$owned"

# Clear the panes and start a sustained output stream before launch so the
# attach/paint path is hot for the whole measurement window. -NoOutput
# leaves the panes at the shell prompt for an idle baseline.
foreach ($pid_ in $paneIds) {
  & herdr --session $HerdrSession pane send-keys $pid_ C-c 2>$null | Out-Null
}
Start-Sleep -Milliseconds 500
if (-not $NoOutput) {
  foreach ($pid_ in $paneIds) {
    & herdr --session $HerdrSession pane run $pid_ 'while ($true) { 1..2000 }' 2>$null | Out-Null
  }
  Start-Sleep -Seconds 2
}

# ---------------------------------------------------------------------------
# Isolated desktop + launch
# ---------------------------------------------------------------------------
$deskName = "hoxay-perf-" + [guid]::NewGuid().ToString("N").Substring(0, 8)
$deskHandle = [Iso]::CreateDesktopNamed($deskName)
if ($deskHandle -eq [IntPtr]::Zero) { throw "CreateDesktop failed" }
Note "desktop winsta0\$deskName"

$profile = Join-Path $env:TEMP ("cpui-perf-" + [guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $profile -Force | Out-Null
$outLog = Join-Path $profile "stdout.log"
$errLog = Join-Path $profile "stderr.log"
$envOverrides = @{
  "HERDR_T3_CONFIG_DIR" = "$profile\config"
  "HERDR_SOCKET"       = $sockPath
  # machines::state_dir resolves <state>/herdr via LOCALAPPDATA on Windows;
  # without this override the app probes the user's real endpoints.json
  # machines (SSH capability/list) during startup (#1259).
  "LOCALAPPDATA"       = "$profile\localappdata"
}
$exe = (Resolve-Path $ExePath).Path
$lr = [Iso]::LaunchOnDesktop($exe, $deskName, $envOverrides, $outLog, $errLog)
$job = $null
try {
  if ($null -eq $lr -or $lr.Error) { throw "launch failed: $(if ($null -eq $lr) {'Iso unavailable'} else {$lr.Error})" }
  Note "launched pid=$($lr.Pid) exe=$exe"
  $job = [Iso]::CreateKillJob()
  [Iso]::AssignToJob($job, $lr.Process) | Out-Null
  [Iso]::ArmDeadline($job, $DeadlineSeconds)

  # settle: let attach + first paints land before the measurement window
  Start-Sleep -Seconds $WarmupSec
  if ([Iso]::HasExited($lr.Process)) { throw "process exited during warmup; see $errLog" }

  # visual proof the terminal surface is actually painting streamed output
  $shotDir = if ($OutFile) { Split-Path $OutFile -Parent } else { $env:TEMP }
  if (-not $shotDir) { $shotDir = $env:TEMP }
  $shotPath = Join-Path $shotDir ("cpui-perf-" + [guid]::NewGuid().ToString("N").Substring(0, 8) + ".png")
  $shotInfo = $null
  try {
    $shotJson = [Iso]::RunOnDesktop($deskName, "shot:$shotPath", "$($lr.Pid)")
    $shotInfo = $shotJson | ConvertFrom-Json
    if ($shotInfo.ok -and (Test-Path $shotPath)) {
      try {
        Add-Type -AssemblyName System.Drawing -ErrorAction SilentlyContinue
        $bmp = [System.Drawing.Bitmap]::FromFile($shotPath)
        $distinct = @{}
        for ($sx = 0; $sx -lt $bmp.Width; $sx += 16) {
          for ($sy = 0; $sy -lt $bmp.Height; $sy += 16) { $distinct[$bmp.GetPixel($sx, $sy).ToArgb()] = 1 }
        }
        $shotInfo | Add-Member -NotePropertyName distinctColors -NotePropertyValue $distinct.Count -Force
        $bmp.Dispose()
      } catch {}
    }
  } catch { $shotInfo = @{ error = "$_" } }

  $diagPath = Join-Path $profile "config\logs\diag.jsonl"
  $procId = $lr.Pid
  $cpu0 = (Get-Process -Id $procId).TotalProcessorTime.TotalSeconds
  $t0 = Get-Date
  $samples = @()
  $prevCpu = $cpu0
  while (((Get-Date) - $t0).TotalSeconds -lt $MeasureSec) {
    Start-Sleep -Seconds 5
    $p = Get-Process -Id $procId -ErrorAction SilentlyContinue
    if (-not $p) { break }
    $cpu = $p.TotalProcessorTime.TotalSeconds
    $el = [math]::Round(((Get-Date) - $t0).TotalSeconds, 1)
    $samples += [pscustomobject]@{ t = $el; cpuDelta5s = [math]::Round($cpu - $prevCpu, 2) }
    $prevCpu = $cpu
  }
  $wall = [math]::Round(((Get-Date) - $t0).TotalSeconds, 1)
  $cpuEnd = (Get-Process -Id $procId -ErrorAction SilentlyContinue)
  $cpuTotal = if ($cpuEnd) { [math]::Round($cpuEnd.TotalProcessorTime.TotalSeconds - $cpu0, 2) } else { $null }

  # forensics dump counters (last line = latest stall/manual dump)
  $diag = $null
  if (Test-Path $diagPath) {
    $lines = Get-Content $diagPath -ErrorAction SilentlyContinue
    $last = $lines | Where-Object { $_.Trim() } | Select-Object -Last 1
    if ($last) { try { $diag = $last | ConvertFrom-Json } catch {} }
  }
  $term = $null; $frame = $null
  if ($diag) {
    $term = $diag.terminals
    $frame = $diag.frame
  }
  $textOps = 0; $mountKeys = @()
  if ($term -and $term.mounts) {
    foreach ($prop in $term.mounts.PSObject.Properties) {
      $mountKeys += $prop.Name
      $textOps += [int64]$prop.Value.textOpsPainted
    }
  }

  $result = [ordered]@{
    exe            = $exe
    herdr_session  = $HerdrSession
    pane           = ($paneIds -join ',')
    paneCount      = $paneIds.Count
    desktop        = "winsta0\$deskName"
    warmupSec      = $WarmupSec
    measureSec     = $MeasureSec
    noOutput       = [bool]$NoOutput
    wallSec        = $wall
    cpuSeconds     = $cpuTotal
    cpuPctOneCore  = if ($null -ne $cpuTotal -and $wall -gt 0) { [math]::Round($cpuTotal / $wall * 100, 1) } else { $null }
    cpuSamples     = $samples
    processAlive   = [bool]$cpuEnd
    diagPath       = $diagPath
    diagDumps      = if (Test-Path $diagPath) { @(Get-Content $diagPath | Where-Object { $_.Trim() }).Count } else { 0 }
    paintCalls     = if ($term) { $term.paintCalls } else { $null }
    mountCount     = if ($term) { $term.mountCount } else { $null }
    textOpsPainted = $textOps
    mountKeys      = $mountKeys
    renders        = if ($frame) { $frame.renders } else { $null }
    lastRenderLatencyMs = if ($frame) { $frame.lastRenderLatencyMs } else { $null }
    appIdentity    = if ($diag -and $diag.app) { $diag.app | ConvertTo-Json -Compress } else { $null }
    screenshot     = $shotInfo
    stderrTail     = if (Test-Path $errLog) { (Get-Content $errLog -Tail 5 -ErrorAction SilentlyContinue) -join " | " } else { "" }
  }
  if ($OutFile) { $result | ConvertTo-Json -Depth 8 | Set-Content $OutFile }
  # preserve diagnostics before profile teardown removes them
  if ($OutFile) {
    $keepDir = Split-Path $OutFile -Parent
    if ($keepDir) {
      if (Test-Path $errLog) { Copy-Item $errLog (Join-Path $keepDir "$(Split-Path $OutFile -Leaf).stderr.log") -Force }
      if (Test-Path $diagPath) { Copy-Item $diagPath (Join-Path $keepDir "$(Split-Path $OutFile -Leaf).diag.jsonl") -Force }
    }
  }
  $result | ConvertTo-Json -Depth 8
} finally {
  if ($job) { try { [Iso]::TerminateJob($job) } catch {} }
  try { [Iso]::DisarmDeadline() } catch {}
  try { [Iso]::CloseDesktopHandle($deskHandle) | Out-Null } catch {}
  try { Remove-Item -Recurse -Force $profile -ErrorAction SilentlyContinue } catch {}
  if ($owned -and $HerdrSession) {
    try { & herdr --session $HerdrSession server stop 2>$null | Out-Null } catch {}
    try { & herdr session stop $HerdrSession 2>$null | Out-Null } catch {}
    try { & herdr session delete $HerdrSession 2>$null | Out-Null } catch {}
    Note "fixture session $HerdrSession cleanup attempted"
  } elseif ($wasRunning) {
    # borrowed session: leave server running, only note it
    Note "borrowed session $HerdrSession left running"
  }
}
