# cpui-fontprobe.ps1 — Windows font-fallback evidence probe (#1202 W2).
#
# Sends a deterministic glyph corpus to a fixture herdr pane through the
# product's own data path (`herdr pane send-text` + `send-keys Enter` —
# the same PTY bytes a keyboard would produce, NOT OS-level input which
# cannot reach a private-desktop window), lets the CPUI app render it,
# and captures the window. The PNG is the evidence artifact: an
# independent reviewer reads it to confirm Japanese / full-width /
# combining / emoji / PUA / non-BMP glyphs actually rasterize instead of
# collapsing to .notdef boxes.
#
# Fail-closed contract identical to cpui-scrolldiff.ps1: fixture gates
# (pane received every probe line), startup gates (marks present,
# firstFrame <= 5s SLA), capture gate (valid PNG, expected dims), owned
# teardown in finally, cleanup errors fail the run.
#
#   powershell -File cpui-fontprobe.ps1 -ExePath <hoxay.exe> -OutDir <dir>
#
# Requires a dist-layout exe (ghostty-vt.dll beside it). Non-interference:
# private desktop, throwaway LOCALAPPDATA/profile, fixture session fully
# torn down, no foreground/clipboard/input on the user desktop.
param(
  [string]$ExePath,
  [string]$OutDir,
  [int]$SettleSec = 8,
  [int]$RenderWaitMs = 3000,
  [int]$BridgeDeadlineSec = 60,
  [int]$OverallDeadlineSec = 600,
  [switch]$PerProbe
)
$ErrorActionPreference = 'Stop'

. (Join-Path $PSScriptRoot "cpui-iso.ps1")

$script:Failures = New-Object System.Collections.Generic.List[string]
$script:CleanupErrors = New-Object System.Collections.Generic.List[string]
$script:RunStart = Get-Date
function Note([string]$m) { Write-Host "[fontprobe] $m" }
function Fail([string]$m) { $script:Failures.Add($m); Note "FAIL: $m" }
function Check([bool]$cond, [string]$m) { if (-not $cond) { Fail $m } else { Note "ok: $m" } }
function Test-OverallDeadline {
  if (((Get-Date) - $script:RunStart).TotalSeconds -gt $script:OverallDeadlineSec) {
    throw "overall deadline ${script:OverallDeadlineSec}s exceeded"
  }
}

if (-not $ExePath -or -not $OutDir) { throw "-ExePath -OutDir are required" }
$exe = (Resolve-Path $ExePath).Path
New-Item -ItemType Directory -Path $OutDir -Force | Out-Null
$runId = (Get-Date).ToString('yyyyMMdd-HHmmss') + '-' + [guid]::NewGuid().ToString('N').Substring(0, 6)
$runDir = Join-Path $OutDir $runId
New-Item -ItemType Directory -Path $runDir -Force | Out-Null

# Probe corpus — built from codepoints so the script file stays pure ASCII
# (PS5.1 reads BOM-less .ps1 as ANSI; literals would mojibake).
function Utf32Text([int[]]$codes) { return (-join ($codes | ForEach-Object { [char]::ConvertFromUtf32($_) })) }
$probes = @(
  @{ tag = 'ascii';  text = "FP-ASCII The quick brown fox 0123456789" }
  @{ tag = 'jp';     text = "FP-JP " + (Utf32Text @(0x3042,0x3044,0x3046,0x3048,0x304A,0x6F22,0x5B57,0x4EA4,0x3058,0x308A,0x6587)) }
  @{ tag = 'fw';     text = "FP-FW " + (Utf32Text @(0xFF21,0xFF22,0xFF23,0xFF11,0xFF12,0xFF13,0xFF08,0xFF09,0x30FC)) }
  @{ tag = 'cmb';    text = "FP-CMB e" + (Utf32Text @(0x0301)) + " " + (Utf32Text @(0x30AB,0x3099)) }
  @{ tag = 'emoji';  text = "FP-EMOJI " + (Utf32Text @(0x1F600,0x1F389,0x1F44D,0x1F3FD)) + " " + (Utf32Text @(0x1F680)) }
  @{ tag = 'pua';    text = "FP-PUA " + (Utf32Text @(0xE000,0xF8FF,0xFFFD)) }
  @{ tag = 'cjkext'; text = "FP-CJKEXT " + (Utf32Text @(0x20000,0x20001)) }
)

# Resource ownership — everything registered here is reclaimed in finally.
$script:FixtureSession = $null
$script:OwnedProfiles = New-Object System.Collections.Generic.List[string]
$script:OwnedDesktops = New-Object System.Collections.Generic.List[object]
$script:OwnedJobs = New-Object System.Collections.Generic.List[IntPtr]

function Register-Desktop($handle, $name) { $script:OwnedDesktops.Add(@{ h = $handle; n = $name }) }
function Register-Job($job) { if ($job -ne [IntPtr]::Zero) { $script:OwnedJobs.Add($job) } }
function Register-Profile($path) { $script:OwnedProfiles.Add($path) }

function Read-PaneTail([string]$Session, [string]$PaneId, [int]$Lines) {
  $raw = & herdr --session $Session pane read $PaneId --lines $Lines 2>$null
  if ($LASTEXITCODE -ne 0) { return $null }
  return ($raw -join "`n")
}

function Read-PngInfo([string]$Path) {
  if (-not (Test-Path $Path)) { return @{ ok = $false; err = 'missing' } }
  $len = (Get-Item $Path).Length
  if ($len -lt 1024) { return @{ ok = $false; err = "too small ($len bytes)" } }
  try {
    Add-Type -AssemblyName System.Drawing -ErrorAction Stop
    $bmp = [System.Drawing.Bitmap]::FromFile($Path)
    $w = $bmp.Width; $h = $bmp.Height
    $bmp.Dispose()
    return @{ ok = $true; w = $w; h = $h; bytes = $len }
  } catch { return @{ ok = $false; err = "undecodable: $_" } }
}

$manifest = [ordered]@{
  runId      = $runId
  startedUtc = $script:RunStart.ToUniversalTime().ToString('o')
  driver     = 'herdr pane send-text/send-keys -> PTY -> terminal render (not OS input)'
  exe        = @{ path = $exe; sha256 = (Get-FileHash $exe -Algorithm SHA256).Hash }
  probes     = @($probes | ForEach-Object { $_.tag })
  marks      = @{}
  paneMarkers = @{}
  capture    = $null
  failures   = $script:Failures
  cleanupErrors = $script:CleanupErrors
}

$deskName = $null; $deskHandle = [IntPtr]::Zero; $job = [IntPtr]::Zero
$lr = $null; $profile = $null

try {
  # -------------------------------------------------------------------------
  # Fixture herdr session
  # -------------------------------------------------------------------------
  $HerdrSession = "hoxfnt" + [guid]::NewGuid().ToString("N").Substring(0, 6)
  $script:FixtureSession = $HerdrSession
  $sockPath = Join-Path $env:APPDATA "herdr\sessions\$HerdrSession\herdr.sock"
  $fixLog = Join-Path $env:TEMP ("herdr-fnt-" + $HerdrSession)
  Start-Process herdr -ArgumentList @("--session", $HerdrSession, "server") -WindowStyle Hidden `
    -RedirectStandardOutput "$fixLog.out" -RedirectStandardError "$fixLog.err" | Out-Null
  $dl = (Get-Date).AddSeconds(30)
  while ((Get-Date) -lt $dl -and -not (Test-Path $sockPath)) { Test-OverallDeadline; Start-Sleep -Milliseconds 400 }
  if (-not (Test-Path $sockPath)) { throw "fixture socket never appeared: $sockPath" }
  $ws = & herdr --session $HerdrSession workspace list 2>$null | ConvertFrom-Json -ErrorAction SilentlyContinue
  if (@($ws.result.workspaces).Count -eq 0) {
    & herdr --session $HerdrSession workspace create --label fnt | Out-Null
    Start-Sleep -Milliseconds 800
  }
  $plist = & herdr --session $HerdrSession pane list 2>$null | ConvertFrom-Json -ErrorAction SilentlyContinue
  $paneId = @($plist.result.panes)[0].pane_id
  if (-not $paneId) { throw "no fixture pane in session $HerdrSession" }
  Note "fixture session=$HerdrSession pane=$paneId"

  # Clear the pane, then gate on shell readiness: the first probe must not
  # race the `cls` Enter still being processed (its text would be eaten by
  # the shell line editor). `pane run` sends text+Enter; polling the pane
  # tail for the sentinel proves the shell consumed it and sits at a prompt.
  & herdr --session $HerdrSession pane run $paneId 'cls' 2>$null | Out-Null
  Start-Sleep -Milliseconds 800
  & herdr --session $HerdrSession pane run $paneId 'echo __FNT_READY__' 2>$null | Out-Null
  $readyDeadline = (Get-Date).AddSeconds(20)
  $shellReady = $false
  do {
    $rtail = Read-PaneTail $HerdrSession $paneId 10
    if ($rtail -and $rtail -match '__FNT_READY__') { $shellReady = $true; break }
    Test-OverallDeadline
    Start-Sleep -Milliseconds 500
  } while ((Get-Date) -lt $readyDeadline)
  Check $shellReady "fixture shell at prompt (sentinel echoed)"

  # Unicode warmup: the FIRST non-ASCII send-text to a fresh pane can be
  # mojibake'd while the console's UTF-8 path lazily initializes (observed
  # live: first JP probe corrupted, later emoji probe clean). Absorb the
  # one-time race here; the gated probes below run seconds later.
  & herdr --session $HerdrSession pane send-text $paneId 'echo __FNT_WARM__ ' 2>$null | Out-Null
  & herdr --session $HerdrSession pane send-text $paneId (Utf32Text @(0x3042,0x3044)) 2>$null | Out-Null
  & herdr --session $HerdrSession pane send-keys $paneId Enter 2>$null | Out-Null
  Start-Sleep -Milliseconds 800

  # -------------------------------------------------------------------------
  # Launch on private desktop
  # -------------------------------------------------------------------------
  $deskName = "hoxay-fnt-" + [guid]::NewGuid().ToString("N").Substring(0, 6)
  $deskHandle = [Iso]::CreateDesktopNamed($deskName)
  if ($deskHandle -eq [IntPtr]::Zero) { throw "CreateDesktop failed" }
  Register-Desktop $deskHandle $deskName
  $profile = Join-Path $env:TEMP ("cpui-fnt-" + [guid]::NewGuid().ToString("N"))
  New-Item -ItemType Directory -Path $profile -Force | Out-Null
  Register-Profile $profile
  $outLog = "$profile\out.log"; $errLog = "$profile\err.log"
  $lr = [Iso]::LaunchOnDesktop($exe, $deskName, @{
    "HERDR_T3_CONFIG_DIR" = "$profile\config"
    "HERDR_SOCKET"       = $sockPath
    "LOCALAPPDATA"       = "$profile\localappdata"
  }, $outLog, $errLog)
  if ($null -eq $lr -or $lr.Error) { throw "launch failed: $(if ($null -eq $lr) {'Iso unavailable'} else {$lr.Error})" }
  $job = [Iso]::CreateKillJob()
  Register-Job $job
  if (-not [Iso]::AssignToJob($job, $lr.Process)) { throw "AssignToJob failed for pid=$($lr.Pid)" }
  [Iso]::ArmDeadline($job, 300)
  $script:CurPid = "$($lr.Pid)"
  Note "launched pid=$($lr.Pid)"

  # Startup gates: marks present, firstFrame within SLA, process alive.
  $t0 = Get-Date
  $marks = @{}
  $deadline = $t0.AddSeconds($BridgeDeadlineSec)
  while ((Get-Date) -lt $deadline) {
    if ((Test-Path $errLog) -and -not $marks['bridge_ready']) {
      foreach ($line in (Get-Content $errLog -ErrorAction SilentlyContinue)) {
        if ($line -match '"stage":"startup\.([a-zA-Z_.0-9]+)"[^}]*"ms":(\d+)') { $marks[$Matches[1]] = [int]$Matches[2] }
      }
    }
    if ($marks['bridge_ready'] -and $marks['view_firstFrame']) { break }
    if ([Iso]::HasExited($lr.Process)) { break }
    Test-OverallDeadline
    Start-Sleep -Milliseconds 300
  }
  $manifest.marks = $marks
  Check ($marks['view_firstFrame'] -ne $null) "startup mark view_firstFrame present"
  Check ($marks['bridge_ready'] -ne $null) "startup mark bridge_ready present"
  if ($marks['view_firstFrame']) { Check ($marks['view_firstFrame'] -le 5000) "firstFrame $($marks['view_firstFrame'])ms <= 5000ms SLA" }
  Check (-not [Iso]::HasExited($lr.Process)) "process alive after startup"
  Start-Sleep -Seconds $SettleSec
  Check (-not [Iso]::HasExited($lr.Process)) "process alive after settle"

  # Position + settle, then drive the glyph corpus through the PTY.
  $j = [Iso]::RunOnDesktop($deskName, "setpos:40,40,1280,800", $script:CurPid) | ConvertFrom-Json
  if ($j.error) { throw "setpos error: $($j.error)" }
  Check ($j.ok -eq $true) "setpos accepted"
  Start-Sleep -Milliseconds 1200

  # `echo ` prefix makes each probe a valid command: the glyphs print on
  # their own clean output line instead of a PowerShell error block, and
  # the pane stays readable for the scrollback marker gate.
  # -PerProbe captures each probe on a cleared screen so every PNG holds
  # exactly one glyph line — trivially analyzable evidence per class.
  $markersSeen = @{}
  $probeCaptures = @()
  foreach ($p in $probes) {
    Test-OverallDeadline
    if ($PerProbe) {
      & herdr --session $HerdrSession pane run $paneId 'cls' 2>$null | Out-Null
      Start-Sleep -Milliseconds 600
    }
    & herdr --session $HerdrSession pane send-text $paneId ("echo " + $p.text) 2>$null | Out-Null
    if ($LASTEXITCODE -ne 0) { Fail "send-text $($p.tag) exit=$LASTEXITCODE"; continue }
    & herdr --session $HerdrSession pane send-keys $paneId Enter 2>$null | Out-Null
    Start-Sleep -Milliseconds 250
    if ($PerProbe) {
      Start-Sleep -Milliseconds $RenderWaitMs
      $pp = Join-Path $runDir ("probe-" + $p.tag + ".png")
      $raw = [Iso]::RunOnDesktop($deskName, "shot:$pp", $script:CurPid)
      $pshot = $null
      try { $pshot = $raw | ConvertFrom-Json } catch {}
      $pinfo = Read-PngInfo $pp
      if ($pinfo.ok -and $pinfo.w -eq 1280 -and $pinfo.h -eq 800) {
        $probeCaptures += @{ tag = $p.tag; path = $pp; sha256 = (Get-FileHash $pp -Algorithm SHA256).Hash; bytes = $pinfo.bytes }
        Note "probe capture $($p.tag): $pp"
      } else {
        Fail "probe-$($p.tag) capture invalid ($($pinfo.err)) shot=$($pshot | ConvertTo-Json -Compress)"
      }
      # cls wipes scrollback, so each marker is gated immediately after
      # its own probe — a later cls cannot erase earlier evidence.
      $mtail = Read-PaneTail $HerdrSession $paneId 30
      $mtag = "FP-" + $p.tag.ToUpper()
      $mseen = ($null -ne $mtail -and $mtail -match [regex]::Escape($mtag))
      $markersSeen[$p.tag] = $mseen
      Check $mseen "pane received marker $mtag (per-probe gate)"
    }
  }
  $manifest.probeCaptures = $probeCaptures
  if (-not $PerProbe) { Start-Sleep -Milliseconds $RenderWaitMs }

  # Fixture gate (combined mode): the pane's scrollback must contain every
  # probe marker — proves the bytes reached the terminal the app renders.
  # PerProbe mode already gated each marker immediately after its probe
  # (cls wipes scrollback, so a final sweep would see only the last one).
  if (-not $PerProbe) {
    $tail = Read-PaneTail $HerdrSession $paneId 400
    Check ($null -ne $tail) "pane read returned content"
    if ($null -ne $tail) {
      foreach ($p in $probes) {
        $tag = "FP-" + $p.tag.ToUpper()
        $seen = ($tail -match [regex]::Escape($tag))
        $markersSeen[$p.tag] = $seen
        Check $seen "pane received marker $tag"
      }
    }
  }
  $manifest.paneMarkers = $markersSeen

  # Capture — shot op result verified, PNG validated.
  $capPath = Join-Path $runDir "fontprobe.png"
  $raw = [Iso]::RunOnDesktop($deskName, "shot:$capPath", $script:CurPid)
  $shot = $null
  try { $shot = $raw | ConvertFrom-Json } catch { Fail "shot unparseable: $raw" }
  if ($shot) {
    if ($shot.error) { Fail "shot error: $($shot.error)" }
    elseif ($shot.w -ne 1280 -or $shot.h -ne 800) { Fail "shot dims $($shot.w)x$($shot.h) expected 1280x800" }
  }
  $info = Read-PngInfo $capPath
  Check $info.ok "capture PNG valid ($($info.err))"
  if ($info.ok -and $info.w -eq 1280 -and $info.h -eq 800) {
    $manifest.capture = @{ path = $capPath; sha256 = (Get-FileHash $capPath -Algorithm SHA256).Hash; bytes = $info.bytes; w = $info.w; h = $info.h }
    Note "capture: $capPath ($($info.bytes) bytes)"
  }

  # Preserve app logs before profile teardown.
  foreach ($lg in @(@('stdout', $outLog), @('stderr', $errLog))) {
    if (Test-Path $lg[1]) { Copy-Item $lg[1] (Join-Path $runDir "$($lg[0]).log") -Force }
  }
  $diag = Join-Path $profile "config\logs\diag.jsonl"
  if (Test-Path $diag) { Copy-Item $diag (Join-Path $runDir "diag.jsonl") -Force }
} catch {
  Fail "harness exception: $_"
  Note $_.ScriptStackTrace
} finally {
  # Per-resource teardown with verified results, then outer sweep.
  if ($null -ne $job -and $job -ne [IntPtr]::Zero) { try { [Iso]::TerminateJob($job) } catch { $script:CleanupErrors.Add("TerminateJob: $_") } }
  try { [Iso]::DisarmDeadline() } catch {}
  if ($null -ne $deskHandle -and $deskHandle -ne [IntPtr]::Zero) { try { [Iso]::CloseDesktopHandle($deskHandle) | Out-Null } catch { $script:CleanupErrors.Add("CloseDesktopHandle: $_") } }
  Start-Sleep -Milliseconds 500
  if ($null -ne $profile) {
    try {
      if (Test-Path $profile) { Remove-Item -Recurse -Force $profile -ErrorAction Stop }
      if (Test-Path $profile) { $script:CleanupErrors.Add("profile residue: $profile") }
    } catch { $script:CleanupErrors.Add("profile removal: $_") }
  }
  if ($script:FixtureSession) {
    try { & herdr session stop $script:FixtureSession 2>$null | Out-Null; if ($LASTEXITCODE -ne 0) { $script:CleanupErrors.Add("session stop exit=$LASTEXITCODE") } } catch { $script:CleanupErrors.Add("session stop: $_") }
    try { & herdr session delete $script:FixtureSession 2>$null | Out-Null; if ($LASTEXITCODE -ne 0) { $script:CleanupErrors.Add("session delete exit=$LASTEXITCODE") } } catch { $script:CleanupErrors.Add("session delete: $_") }
    $sessDir = Join-Path $env:APPDATA "herdr\sessions\$($script:FixtureSession)"
    if (Test-Path $sessDir) { $script:CleanupErrors.Add("fixture session dir residue: $sessDir") }
  }
  try { [GC]::Collect(); [GC]::WaitForPendingFinalizers() } catch {}
}

$manifest.finishedUtc = (Get-Date).ToUniversalTime().ToString('o')
$manifest.failures = @($script:Failures)
$manifest.cleanupErrors = @($script:CleanupErrors)
try { $manifest | ConvertTo-Json -Depth 8 | Set-Content (Join-Path $runDir 'manifest.json') -Encoding utf8 } catch { Note "manifest write failed: $_" }

foreach ($f in $script:Failures) { Note "FAILURE: $f" }
foreach ($e in $script:CleanupErrors) { Note "CLEANUP-ERROR: $e" }
if ($script:Failures.Count -gt 0 -or $script:CleanupErrors.Count -gt 0) { exit 1 }
Note "PASS: run $runId — probes delivered, capture valid, teardown clean"
exit 0
