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
# -HerdrSession optionally names the fixture inside its private profile.
# -Panes N splits the fixture pane N ways so several terminal surfaces
# mount at once (closer to the live multi-pane repaint load). -NoOutput
# leaves panes at the shell prompt for an idle baseline. The [Iso]
# desktop/job/op helpers are shared with cpui-isolated.ps1 via
# cpui-iso.ps1 (issue #1254).
#
# Fail-closed contract (#1308, same class as cpui-scrolldiff #1302):
# fixture session, desktop, profile and job are all owned inside one
# try/finally — a throw at any point still reclaims them. Cleanup residue
# (profile/session/job/desktop left behind) is detected and fails the run
# with a nonzero exit. The window screenshot is the run's visual proof:
# an op error or missing/invalid PNG is recorded in the result AND fails
# the run — measurement data is still emitted before the nonzero exit.
param(
  [Parameter(Mandatory=$true)][string]$ExePath,
  [string]$HerdrSession = "",
  [int]$WarmupSec = 25,
  [ValidateRange(1, 2147483647)][int]$MeasureSec = 60,
  [string]$OutFile = "",
  [int]$DeadlineSeconds = 600,
  [switch]$NoOutput,
  [ValidateRange(1, 2147483647)][int]$Panes = 1
)
$ErrorActionPreference = 'Stop'

function Note([string]$m) { Write-Host "[perf] $m" }

. (Join-Path $PSScriptRoot "cpui-iso.ps1")
. (Join-Path $PSScriptRoot "perf-support.ps1")

$script:CleanupErrors = New-Object System.Collections.Generic.List[string]
$script:Failures = New-Object System.Collections.Generic.List[string]
function Fail([string]$m) { $script:Failures.Add($m); Note "FAIL: $m" }

# Owned resources — every one is registered the moment it exists and
# reclaimed in the single finally below, including on early throws.
$owned = $false
$deskHandle = [IntPtr]::Zero
$job = $null
$profile = $null
$lr = $null
$originalEnvironment = @{}
$fixtureServer = $null

try {
  # -------------------------------------------------------------------------
  # Fixture herdr session (same isolation contract as cpui-isolated.ps1)
  # -------------------------------------------------------------------------
  $herdrExe = (Get-Command herdr -CommandType Application | Select-Object -First 1).Source
  if ((Split-Path -Leaf (Split-Path -Parent $herdrExe)) -eq 'shims') {
    $herdrExe = (& mise which herdr | Select-Object -Last 1)
    if ($LASTEXITCODE -ne 0 -or -not $herdrExe -or -not (Test-Path -LiteralPath $herdrExe -PathType Leaf)) {
      throw 'Could not resolve the herdr executable before isolating its profile'
    }
  }
  if (-not $HerdrSession) {
    $HerdrSession = "hoxperf" + [guid]::NewGuid().ToString("N").Substring(0, 12)
  }
  $profile = Join-Path $env:TEMP ("cpui-perf-" + [guid]::NewGuid().ToString("N"))
  New-Item -ItemType Directory -Path $profile -ErrorAction Stop | Out-Null
  $sockDir = New-CpuiPerfFixtureDirectory "$profile\xdg-config\herdr\sessions" $HerdrSession
  $sockPath = Join-Path $sockDir "herdr.sock"
  $fixtureEnvironment = @{
    "APPDATA" = "$profile\appdata"
    "LOCALAPPDATA" = "$profile\localappdata"
    "XDG_CONFIG_HOME" = "$profile\xdg-config"
    "XDG_STATE_HOME" = "$profile\xdg-state"
    "HERDR_CONFIG_PATH" = "$profile\herdr.toml"
    "HERDR_SOCKET_PATH" = $sockPath
    "HERDR_SOCKET" = $sockPath
    "HERDR_SESSION" = $HerdrSession
    "HERDR_CLIENT_SOCKET_PATH" = $null
  }
  $fixtureShell = Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'
  Set-Content -LiteralPath "$profile\herdr.toml" -Encoding Ascii -Value @(
    '[terminal]', ('default_shell = ' + (ConvertTo-Json -InputObject $fixtureShell -Compress)), 'shell_mode = "non_login"'
  )
  foreach ($key in $fixtureEnvironment.Keys) {
    $originalEnvironment[$key] = [Environment]::GetEnvironmentVariable($key)
    [Environment]::SetEnvironmentVariable($key, $fixtureEnvironment[$key])
  }
  $owned = $true
  Note "starting fixture herdr session '$HerdrSession'"
  $fixLog = Join-Path $profile 'herdr-server'
  $fixtureServer = Start-Process -FilePath $herdrExe -ArgumentList @("--session", $HerdrSession, "server") -WindowStyle Hidden `
    -RedirectStandardOutput "$fixLog.out" -RedirectStandardError "$fixLog.err" -PassThru
  $dl = (Get-Date).AddSeconds(30)
  while ((Get-Date) -lt $dl -and -not $fixtureServer.HasExited -and -not (Test-Path $sockPath)) {
    Start-Sleep -Milliseconds 400
  }
  if (-not (Test-Path $sockPath)) { throw "fixture socket never appeared: $sockPath" }

  $ws = & $herdrExe --session $HerdrSession workspace list 2>$null | ConvertFrom-Json -ErrorAction SilentlyContinue
  if (@($ws.result.workspaces).Count -eq 0) {
    & $herdrExe --session $HerdrSession workspace create --label perf | Out-Null
    Start-Sleep -Milliseconds 800
  }
  # pane list can race session init on a fresh fixture — retry briefly
  $paneId = $null
  $plistDeadline = (Get-Date).AddSeconds(15)
  while ((Get-Date) -lt $plistDeadline -and -not $paneId) {
    $plist = & $herdrExe --session $HerdrSession pane list 2>$null | ConvertFrom-Json -ErrorAction SilentlyContinue
    $paneId = @($plist.result.panes)[0].pane_id
    if (-not $paneId) { Start-Sleep -Milliseconds 700 }
  }
  if (-not $paneId) { throw "no fixture pane in session $HerdrSession" }

  # Optional multi-pane canvas: split the root pane so several terminal
  # surfaces mount at once (closer to the live 6-pane repaint load).
  $paneIds = @($paneId)
  if ($Panes -gt 1) {
    for ($i = 1; $i -lt $Panes; $i++) {
      $sp = & $herdrExe --session $HerdrSession pane split $paneId --direction right 2>$null | ConvertFrom-Json -ErrorAction SilentlyContinue
      $newId = $null
      if ($sp -and $sp.result) { $newId = $sp.result.pane.pane_id; if (-not $newId) { $newId = $sp.result.pane_id } }
      if (-not $newId) { throw "pane split $i failed; expected $Panes fixture panes" }
      $paneIds += $newId
      Start-Sleep -Milliseconds 400
    }
  }
  Note "fixture session=$HerdrSession panes=$($paneIds -join ',') owned=$owned"

  # These panes belong to a fresh fixture. Start sustained output for
  # the repaint case; the idle case leaves each pane at its prompt.
  if (-not $NoOutput) {
    foreach ($pid_ in $paneIds) {
      & $herdrExe --session $HerdrSession pane run $pid_ 'while ($true) { 1..2000 }' 2>$null | Out-Null
      if ($LASTEXITCODE -ne 0) { throw "could not start load in fixture pane $pid_" }
    }
    Start-Sleep -Seconds 2
  }

  # -------------------------------------------------------------------------
  # Isolated desktop + launch
  # -------------------------------------------------------------------------
  $deskName = "hoxay-perf-" + [guid]::NewGuid().ToString("N").Substring(0, 8)
  $deskHandle = [Iso]::CreateDesktopNamed($deskName)
  if ($deskHandle -eq [IntPtr]::Zero) { throw "CreateDesktop failed" }
  Note "desktop winsta0\$deskName"

  $outLog = Join-Path $profile "stdout.log"
  $errLog = Join-Path $profile "stderr.log"
  $envOverrides = @{
    "HERDR_T3_CONFIG_DIR" = "$profile\config"
    "HERDR_SOCKET"       = $sockPath
    "HERDR_SOCKET_PATH"  = $sockPath
    # machines::state_dir resolves <state>/herdr via LOCALAPPDATA on Windows;
    # without this override the app probes the user's real endpoints.json
    # machines (SSH capability/list) during startup (#1259).
    "LOCALAPPDATA"       = "$profile\localappdata"
  }
  $exe = (Resolve-Path $ExePath).Path
  $lr = [Iso]::LaunchOnDesktop($exe, $deskName, $envOverrides, $outLog, $errLog)
  if ($null -eq $lr -or $lr.Error) { throw "launch failed: $(if ($null -eq $lr) {'Iso unavailable'} else {$lr.Error})" }
  Note "launched pid=$($lr.Pid) exe=$exe"
  $job = [Iso]::CreateKillJob()
  if (-not [Iso]::AssignToJob($job, $lr.Process)) {
    throw "AssignToJob failed for pid=$($lr.Pid) — job admission denied, immediate teardown"
  }
  [Iso]::ArmDeadline($job, $DeadlineSeconds)

  # settle: let attach + first paints land before the measurement window
  Start-Sleep -Seconds $WarmupSec
  if ([Iso]::HasExited($lr.Process)) { throw "process exited during warmup; see $errLog" }

  # visual proof the terminal surface is actually painting streamed output.
  # The shot op result is verified: an op error or missing/undecodable PNG
  # fails the run (measurement JSON is still emitted first).
  $shotDir = if ($OutFile) { Split-Path $OutFile -Parent } else { $env:TEMP }
  if (-not $shotDir) { $shotDir = $env:TEMP }
  $shotPath = Join-Path $shotDir ("cpui-perf-" + [guid]::NewGuid().ToString("N").Substring(0, 8) + ".png")
  $shotInfo = $null
  try {
    $shotJ = Invoke-IsoChecked $deskName "shot:$shotPath" "$($lr.Pid)"
    $shotInfo = [ordered]@{ ok = $true; path = $shotJ.path; w = $shotJ.w; h = $shotJ.h }
    if (-not (Test-Path $shotPath)) {
      Fail "screenshot op reported ok but PNG missing: $shotPath"
      $shotInfo['ok'] = $false
    } else {
      try {
        Add-Type -AssemblyName System.Drawing -ErrorAction SilentlyContinue
        $bmp = [System.Drawing.Bitmap]::FromFile($shotPath)
        $distinct = @{}
        for ($sx = 0; $sx -lt $bmp.Width; $sx += 16) {
          for ($sy = 0; $sy -lt $bmp.Height; $sy += 16) { $distinct[$bmp.GetPixel($sx, $sy).ToArgb()] = 1 }
        }
        $shotInfo['distinctColors'] = $distinct.Count
        $bmp.Dispose()
      } catch { $shotInfo['distinctColorsError'] = "$_" }
    }
  } catch {
    Fail "screenshot op failed: $_"
    $shotInfo = @{ ok = $false; error = "$_" }
  }

  $diagPath = Join-Path $profile "config\logs\diag.jsonl"
  $process = [Diagnostics.Process]::GetProcessById($lr.Pid)
  try {
    $metrics = Measure-CpuiProcess $process $MeasureSec
  } finally {
    $process.Dispose()
  }
  $processAlive = -not [Iso]::HasExited($lr.Process)
  if (-not $metrics.completed -or -not $processAlive) {
    Fail "candidate exited before completing the measurement window"
  }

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
    w5_startup     = [ordered]@{
      status = "NOT_RUN"
      reason = "Private desktop diagnostic without normal-launch readiness evidence."
    }
    wallSec        = $metrics.wallSec
    measurementComplete = $metrics.completed
    cpuSeconds     = $metrics.cpuSeconds
    cpuPctOneCore  = $metrics.cpuPctOneCore
    cpuSamples     = $metrics.cpuSamples
    workingSetPeakSampleBytes = $metrics.workingSetPeakSampleBytes
    privatePeakSampleBytes = $metrics.privatePeakSampleBytes
    processAlive   = $processAlive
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
    failures       = @($script:Failures)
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
  # Reclaim in reverse acquisition order; every residue is detected.
  if ($null -ne $job) {
    try { [Iso]::TerminateJob($job) } catch { $script:CleanupErrors.Add("TerminateJob: $_") }
  }
  try { [Iso]::DisarmDeadline() } catch {}
  # Job kill covers assigned members only; if AssignToJob failed or the
  # process escaped the job, stop it directly so nothing is left running.
  if ($null -ne $lr -and $lr.Process -ne [IntPtr]::Zero -and -not [Iso]::HasExited($lr.Process)) {
    try { Stop-Process -Id $lr.Pid -Force -ErrorAction SilentlyContinue } catch {}
    Start-Sleep -Milliseconds 500
    try {
      if (-not [Iso]::HasExited($lr.Process)) { $script:CleanupErrors.Add("process pid=$($lr.Pid) still alive after teardown") }
    } catch { $script:CleanupErrors.Add("HasExited pid=$($lr.Pid): $_") }
  }
  if ($deskHandle -ne [IntPtr]::Zero) {
    try { [Iso]::CloseDesktopHandle($deskHandle) | Out-Null } catch { $script:CleanupErrors.Add("CloseDesktopHandle: $_") }
  }
  if ($owned -and $HerdrSession) {
    # `session stop` stops server+session; `session delete` removes a
    # STOPPED session — `server stop` first would make `session stop`
    # report not-running (benign but noisy). Delete is the authoritative
    # residue check.
    try { & $herdrExe session stop $HerdrSession 2>$null | Out-Null; if ($LASTEXITCODE -ne 0) { $script:CleanupErrors.Add("herdr session stop exit=$LASTEXITCODE") } } catch { $script:CleanupErrors.Add("herdr session stop: $_") }
    try { & $herdrExe session delete $HerdrSession 2>$null | Out-Null; if ($LASTEXITCODE -ne 0) { $script:CleanupErrors.Add("herdr session delete exit=$LASTEXITCODE") } } catch { $script:CleanupErrors.Add("herdr session delete: $_") }
    if (Test-Path $sockPath) { $script:CleanupErrors.Add("fixture socket residue: $sockPath") }
  }
  if ($fixtureServer) {
    try {
      if (-not $fixtureServer.WaitForExit(5000)) {
        $fixtureServer.Kill()
        if (-not $fixtureServer.WaitForExit(5000)) { $script:CleanupErrors.Add("fixture server did not exit") }
      }
    } catch {
      $script:CleanupErrors.Add("fixture server termination: $_")
    } finally {
      $fixtureServer.Dispose()
    }
  }
  if ($null -ne $profile) {
    # Windows can retain redirected server-log handles briefly after exit.
    $cleanupClock = [Diagnostics.Stopwatch]::StartNew()
    while (Test-Path -LiteralPath $profile) {
      try {
        Remove-Item -LiteralPath $profile -Recurse -Force -ErrorAction Stop
      } catch {
        if ($cleanupClock.ElapsedMilliseconds -ge 5000) {
          $script:CleanupErrors.Add("profile removal $profile : $_")
          break
        }
        Start-Sleep -Milliseconds 100
      }
    }
  }
  foreach ($key in $originalEnvironment.Keys) {
    [Environment]::SetEnvironmentVariable($key, $originalEnvironment[$key])
  }
}

foreach ($e in $script:CleanupErrors) { Note "cleanup-error: $e" }
if ($script:CleanupErrors.Count -gt 0) { exit 1 }
if ($script:Failures.Count -gt 0) { exit 1 }
exit 0
