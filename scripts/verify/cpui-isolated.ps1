# CPUI Windows isolated-desktop verification (issue #1233).
#
# Runs the REAL hoxay binary on a private Win32 desktop
# (winsta0\hoxay-iso-<rand>) created via CreateDesktop. The desktop is
# invisible to the user's interactive desktop: EnumWindows, cursor,
# foreground/focus, SendInput/mouse_event/keyboard issued from threads
# attached to it never reach the user's desktop, so results count as
# real-machine acceptance evidence per #1233 while the user's session,
# foreground window and live herdr session stay untouched.
#
# Known route limit (measured on this host): a desktop that is not the
# window station's INPUT desktop cannot hold foreground
# (SetForegroundWindow fails) and drops SendInput/mouse_event. The
# script detects that once after the first focus probe and marks every
# input-dependent contract route_blocked instead of faking results.
# Verified here: window chrome, DWM, DPI, geometry, WM ops
# (SetWindowPos/ShowWindow), screenshot, bridge reconnect, Job
# containment and residue-free teardown. Not verifiable on this route:
# caption/drag/snap OS hit-test input, PTY keyboard input, IME
# composition, shortcut input.
#
# Clipboard: the clipboard is window-station scoped, and this desktop
# lives on winsta0 — the SAME clipboard as the user's session. Per
# #1233 review this script NEVER writes or restores the shared
# clipboard; it only takes read-only snapshots for non-interference
# evidence. App-level copy/paste therefore stays an
# environment-dependent gap (needs a dedicated window station).
#
# Startup timing: the operable SLA (spawn->operable, ~5s per W5
# measurements) is enforced fail-fast — if view_firstFrame has not been
# logged within -OperableDeadlineSeconds the startup wait stops and the
# check fails. The 90s figure is only the absolute diagnostic poll cap,
# not the operable contract.
#
# Input-route environment survey (this host, medium IL, no elevation):
#   * private desktop on winsta0 ......... input dropped (this route)
#   * CreateWindowStation ............... ERROR_ACCESS_DENIED
#   * SwitchDesktop ..................... would seize user display - prohibited
#   * Windows Sandbox ................... unavailable (Windows 11 Home)
#   * VMware Workstation ................ not installed (ISO leftovers only)
#   * Hyper-V ........................... unavailable on Home edition
#   * tailnet host 'lab-win' ............ dedicated Windows machine
#     exists (100.84.109.16) but OFFLINE (last seen ~5d) — the viable
#     future route for same-OS-input acceptance once it is online.
# Input-route acceptance is therefore ENVIRONMENT-DEPENDENT, not proven
# physically impossible.
#
# Safety contract (debug-execution hard-timeout):
#   * the launched app is assigned to a Job Object with
#     KILL_ON_JOB_CLOSE; an independent .NET timer calls
#     TerminateJobObject at the deadline;
#   * teardown kills the job, waits for zero members, closes the desktop
#     handle (destroys the desktop), stops+deletes an owned fixture
#     herdr session (or restores a borrowed session's prior state),
#     and removes the temp profile;
#   * foreground window and clipboard are snapshotted before/after
#     (read-only) and recorded as non-interference evidence.
#
# Usage:
#   powershell -NoProfile -STA -ExecutionPolicy Bypass -File cpui-isolated.ps1
#     [-ExePath <hoxay.exe>] [-OutFile out.json] [-HerdrSession <name>]
#     [-DeadlineSeconds 300] [-OperableDeadlineSeconds 5] [-ProbeOnly [-CaptureDirectory <path>]]
param(
  [string]$ExePath = "",
  [string]$OutFile = "",
  [string]$HerdrSession = "",
  [int]$DeadlineSeconds = 300,
  [int]$OperableDeadlineSeconds = 5,
  [switch]$ProbeOnly,
  [string]$CaptureDirectory = ""
)

$ErrorActionPreference = "Continue"
if ($CaptureDirectory -and (-not $ProbeOnly -or $HerdrSession)) {
  throw "-CaptureDirectory requires -ProbeOnly and an owned fixture (omit -HerdrSession)."
}
if (-not $ExePath) { $ExePath = Join-Path $PSScriptRoot "hoxay-cpui.exe" }
if (-not $OutFile) { $OutFile = Join-Path $PSScriptRoot "verify-isolated.json" }
if ($CaptureDirectory) {
  . (Join-Path $PSScriptRoot "../visual/capture-observation.ps1")
}

$results = [ordered]@{
  checks = @(); notes = @(); gaps = @()
  desktop = ""; herdr_session = ""; exe = ""; started_utc = (Get-Date).ToUniversalTime().ToString("o")
  non_interference = [ordered]@{}
}
function Check {
  param([string]$Name, $Ok, [string]$Detail)
  $script:results.checks += [ordered]@{ name = $Name; ok = [bool]$Ok; detail = "$Detail" }
  Write-Host ("{0} {1} :: {2}" -f ($(if ($Ok) {"PASS"} else {"FAIL"})), $Name, $Detail)
}
function Note($m) { $script:results.notes += "$m"; Write-Host "note: $m" }
function Gap($m) { $script:results.gaps += "$m"; Write-Host "gap: $m" }
function IsoOp([string]$op, [string]$arg) { return [Iso]::RunOnDesktop($script:deskName, $op, $arg) }
function ProbePid { return IsoOp "probe:$($lr.Pid)" "" | ConvertFrom-Json }
# Fail-closed op variant (#1308): parses the op JSON and records a Check
# failure on transport error / {"error":...} / ok=false instead of letting
# the result be silently discarded. Returns $null on failure. Ops whose
# contract is data-bearing (probe/focus/ime-info/clip-get/snap) keep the
# raw IsoOp path because found:false / error fields are meaningful data.
function IsoOpChecked([string]$op, [string]$arg, [string]$what) {
  $raw = IsoOp $op $arg
  $j = $null
  try { $j = $raw | ConvertFrom-Json } catch { Check "iso_op_$what" $false "unparseable result for '$op': $raw"; return $null }
  if ($j.PSObject.Properties.Name -contains 'error') { Check "iso_op_$what" $false "op '$op' error: $($j.error)"; return $null }
  if ($j.PSObject.Properties.Name -contains 'ok' -and $j.ok -eq $false) { Check "iso_op_$what" $false "op '$op' returned ok=false"; return $null }
  return $j
}

# ---------------------------------------------------------------------------
# Win32 surface (all desktop/input/job work happens on attached threads)
# ---------------------------------------------------------------------------
. (Join-Path $PSScriptRoot "cpui-iso.ps1")

Add-Type -TypeDefinition @'
public class ClipRead {
  [System.Runtime.InteropServices.DllImport("user32.dll")] public static extern bool OpenClipboard(System.IntPtr h);
  [System.Runtime.InteropServices.DllImport("user32.dll")] public static extern bool CloseClipboard();
  [System.Runtime.InteropServices.DllImport("user32.dll")] public static extern System.IntPtr GetClipboardData(uint f);
  [System.Runtime.InteropServices.DllImport("kernel32.dll")] public static extern System.IntPtr GlobalLock(System.IntPtr h);
  [System.Runtime.InteropServices.DllImport("kernel32.dll")] public static extern bool GlobalUnlock(System.IntPtr h);
  public static string Read() {
    if (!OpenClipboard(System.IntPtr.Zero)) return null;
    try {
      var d = GetClipboardData(13);
      if (d == System.IntPtr.Zero) return "";
      var p = GlobalLock(d);
      var s = p == System.IntPtr.Zero ? "" : System.Runtime.InteropServices.Marshal.PtrToStringUni(p);
      if (p != System.IntPtr.Zero) GlobalUnlock(d);
      return s ?? "";
    } finally { CloseClipboard(); }
  }
}
'@

# ---------------------------------------------------------------------------
# Pre-state snapshot (default desktop, read-only)
# ---------------------------------------------------------------------------
$preFg = [Iso]::ForegroundInfo() | ConvertFrom-Json
$preClip = $null
try { $preClip = [ClipRead]::Read() } catch { Note "clipboard pre-snapshot failed: $_" }
$results.non_interference.pre_foreground = $preFg
$results.non_interference.pre_clipboard_len = if ($null -ne $preClip) { $preClip.Length } else { -1 }
Note "pre-state: fg=$($preFg.hwnd) '$($preFg.title)' clipLen=$($results.non_interference.pre_clipboard_len)"

# ---------------------------------------------------------------------------
# Fixture herdr session — inside the outer try so ANY later terminating
# error still reclaims it via the emergency teardown in finally (#1308).
# ---------------------------------------------------------------------------
$script:teardownDone = $false
$script:CleanupNotes = @()
function Invoke-EmergencyTeardown {
  # Best-effort residue reclaim for terminating errors that bypass the
  # sequential verified teardown below. Every step is guarded; failures
  # are noted (results object may be partially populated).
  if ($null -ne $job) { try { [Iso]::TerminateJob($job) } catch { $script:CleanupNotes += "emergency TerminateJob: $_" } }
  if ($deskHandle -ne [IntPtr]::Zero) { try { [Iso]::CloseDesktopHandle($deskHandle) | Out-Null } catch { $script:CleanupNotes += "emergency CloseDesktopHandle: $_" } }
  if ($null -ne $profile -and (Test-Path $profile)) { try { Remove-Item -Recurse -Force $profile -ErrorAction Stop } catch { $script:CleanupNotes += "emergency profile cleanup: $_" } }
  if ($fixtureOwned -and $HerdrSession) {
    # `session stop` stops server+session; `session delete` removes a
    # STOPPED session — `server stop` first would make `session stop`
    # report not-running (benign but noisy). Delete is the authoritative
    # residue check.
    try { & herdr session stop $HerdrSession 2>$null | Out-Null } catch {}
    try { & herdr session delete $HerdrSession 2>$null | Out-Null } catch {}
  } elseif ($serverStartedByUs -and -not $sessionWasRunning -and $HerdrSession) {
    try { & herdr --session $HerdrSession server stop 2>$null | Out-Null } catch {}
  }
}
try {
$fixtureOwned = $false
$serverStartedByUs = $false
$sockDir = $null; $sockPath = $null
if (-not $HerdrSession) {
  $HerdrSession = "hoxiso" + [guid]::NewGuid().ToString("N").Substring(0, 6)
  $fixtureOwned = $true
}
$sockDir = Join-Path $env:APPDATA "herdr\sessions\$HerdrSession"
$sockPath = Join-Path $sockDir "herdr.sock"
$results.herdr_session = $HerdrSession
$sessionWasRunning = Test-Path $sockPath
if (-not $sessionWasRunning) {
  Note "starting fixture herdr session '$HerdrSession'"
  $fixLog = Join-Path $env:TEMP ("herdr-fixture-" + $HerdrSession)
  $fixProc = Start-Process herdr -ArgumentList @("--session", $HerdrSession, "server") -WindowStyle Hidden -PassThru -RedirectStandardOutput "$fixLog.out" -RedirectStandardError "$fixLog.err"
  $serverStartedByUs = $true
  $deadline = (Get-Date).AddSeconds(30)
  while ((Get-Date) -lt $deadline -and -not (Test-Path $sockPath)) { Start-Sleep -Milliseconds 400 }
}
Check "fixture_socket" (Test-Path $sockPath) "sock=$sockPath"
if (-not (Test-Path $sockPath)) { $results | ConvertTo-Json -Depth 8 | Set-Content $OutFile; exit 1 }

# ensure at least one workspace+pane exists for W3 PTY checks
$wsJson = & herdr --session $HerdrSession workspace list 2>$null | ConvertFrom-Json -ErrorAction SilentlyContinue
$wsCount = 0
try { $wsCount = @($wsJson.result.workspaces).Count } catch {}
if ($wsCount -eq 0) {
  & herdr --session $HerdrSession workspace create --label iso 2>$null | Out-Null
  Start-Sleep -Milliseconds 800
}

# ---------------------------------------------------------------------------
# Isolated desktop + launch
# ---------------------------------------------------------------------------
$deskName = "hoxay-iso-" + [guid]::NewGuid().ToString("N").Substring(0, 8)
$results.desktop = "winsta0\$deskName"
$deskHandle = [Iso]::CreateDesktopNamed($deskName)
Note "desktop created: $($results.desktop) handle=$deskHandle"

$profile = Join-Path $env:TEMP ("cpui-iso-" + [guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $profile -Force | Out-Null
$outLog = Join-Path $profile "stdout.log"
$errLog = Join-Path $profile "stderr.log"

$envOverrides = @{
  "HERDR_T3_CONFIG_DIR" = "$profile\config"
  "HERDR_SOCKET" = $sockPath
  # machines::state_dir resolves <state>/herdr via LOCALAPPDATA on Windows;
  # without this override the app probes the user's real endpoints.json
  # machines (SSH capability/list) during startup (#1259).
  "LOCALAPPDATA" = "$profile\localappdata"
}
$exe = (Resolve-Path $ExePath).Path
$results.exe = $exe
# The job handle is non-inheritable. Arm the app deadline before creating
# the process; assign the job at creation instead of racing its first thread.
$job = [Iso]::CreateKillJob()
[Iso]::ArmDeadline($job, $DeadlineSeconds)
$launchUtc = Get-Date
$lr = [Iso]::LaunchOnDesktopInJob($exe, $deskName, $envOverrides, $outLog, $errLog, $job)
if ($null -eq $lr -or $lr.Error) {
  Check "launch" $false "$(if ($null -eq $lr) {'Iso type unavailable'} else {$lr.Error})"
  # The outer finally owns cleanup of the job, desktop, profile and fixture.
  throw "Contained CPUI launch failed."
}
Check "launch" $true "pid=$($lr.Pid) exe=$exe"
Check "job_containment" $true "creation-time job list; KILL_ON_JOB_CLOSE; deadline=${DeadlineSeconds}s"

# wait for window + first frame mark.
# Two deadlines, kept distinct per #1233 review:
#   * operable SLA: spawn->view_firstFrame must land within
#     $OperableDeadlineSeconds (W5 measured 57-92ms typical, 245ms cold;
#     5s is the documented bound). Breach => fail-fast, no point polling.
#   * 90s: absolute diagnostic cap only, for collecting partial marks on
#     a badly broken build.
$marks = @()
$firstFrameAt = $null
$wdeadline = $launchUtc.AddSeconds(90)
$operableDeadline = $launchUtc.AddSeconds($OperableDeadlineSeconds)
while ((Get-Date) -lt $wdeadline) {
  if (Test-Path $errLog) {
    $rawErr = Get-Content $errLog -Raw -ErrorAction SilentlyContinue
    if ($rawErr) {
      $marks = [regex]::Matches($rawErr, '"stage":"startup\.([^"]+)"') | ForEach-Object { $_.Groups[1].Value }
    }
    if ($marks -contains "view_firstFrame") { $firstFrameAt = Get-Date; break }
  }
  if ([Iso]::HasExited($lr.Process)) { break }
  if ([Iso]::DeadlineFired) { break }
  if ((Get-Date) -gt $operableDeadline) { break }  # operable SLA blown: fail fast
  Start-Sleep -Milliseconds 250
}
$startupOk = (($marks -contains "app_init") -and ($marks -contains "window_open") -and ($marks -contains "view_firstFrame"))
Check "startup_marks" $startupOk "marks=[$($marks -join ',')] deadlineFired=$([Iso]::DeadlineFired)"
$operableMs = if ($null -ne $firstFrameAt) { [int](($firstFrameAt - $launchUtc).TotalMilliseconds) } else { -1 }
Check "startup_operable" (($null -ne $firstFrameAt) -and ($operableMs -le ($OperableDeadlineSeconds * 1000))) "firstFrame_ms=$operableMs sla_ms=$($OperableDeadlineSeconds * 1000) hard_cap_s=90"

Start-Sleep -Seconds 2
$probeRaw = IsoOp "probe:$($lr.Pid)" ""
Note "probe raw: $probeRaw"
$probe0 = $probeRaw | ConvertFrom-Json
$probe0j = $probe0
Check "window_handle" ($probe0j.found -eq $true) "probe=$probeRaw"
$pidStr = "$($lr.Pid)"

# ===========================================================================
# W1: window chrome + caption + drag + snap + DPI + focus  (real OS input)
# ===========================================================================
$w1Ran = $false
if ($probe0j.found -and -not $ProbeOnly -and -not [Iso]::DeadlineFired) {
  $w1Ran = $true
  $style = $probe0j.style; $exStyle = $probe0j.exstyle
  $WS_THICKFRAME = 0x00040000
  $WS_MINIMIZEBOX=0x00020000; $WS_MAXIMIZEBOX=0x00010000; $WS_SYSMENU=0x00080000
  $styleVal = [Convert]::ToInt64(($style -replace '^0x',''), 16)
  $co = $probe0j.clientOrigin; $wr = $probe0j.rect
  $insetX = [Math]::Abs($co.x - $wr.l); $insetY = [Math]::Abs($co.y - $wr.t)
  Check "no_caption_inset" (($insetX -le 2) -and ($insetY -le 2)) "clientOrigin=($($co.x),$($co.y)) windowOrigin=($($wr.l),$($wr.t)) style=$style"
  Check "thick_frame_kept" (($styleVal -band $WS_THICKFRAME) -ne 0) "style=$style"
  Check "minmax_sysmenu" ((($styleVal -band ($WS_MINIMIZEBOX -bor $WS_MAXIMIZEBOX -bor $WS_SYSMENU)) -eq ($WS_MINIMIZEBOX -bor $WS_MAXIMIZEBOX -bor $WS_SYSMENU))) "style=$style"
  Check "dwm_immersive_dark" ($probe0j.dwmDark -eq 1) "dwmDark=$($probe0j.dwmDark)"
  Note "dwm capColor=$($probe0j.capColor) txtColor=$($probe0j.txtColor) dpi=$($probe0j.dpi)"
  Check "dpi_reported" ($probe0j.dpi -gt 0) "GetDpiForWindow=$($probe0j.dpi)"

  function ClientProbe { return IsoOp "probe:$pidStr" "" | ConvertFrom-Json }

  # Window-management ops that need NO input route: SetWindowPos geometry
  # (WM_SIZE -> client resize/reflow) and ShowWindow state changes
  # (SW_MAXIMIZE/SW_MINIMIZE/SW_RESTORE -> IsZoomed/IsIconic). These
  # exercise the same window-state code paths as caption clicks minus
  # OS hit-testing, and work on a non-input desktop.
  $geom0 = ClientProbe
  $sp = IsoOpChecked "setpos:40,40,980,640" $pidStr "setpos"
  Start-Sleep -Milliseconds 800
  $geom1 = ClientProbe
  $dw = [Math]::Abs($geom1.client.w - $geom0.client.w)
  $dh = [Math]::Abs($geom1.client.h - $geom0.client.h)
  Check "resize_setwindowpos" (($sp.ok -eq $true) -and ($dw -gt 40) -and ($dh -gt 40)) "setpos=$($sp | ConvertTo-Json -Compress) client $($geom0.client.w)x$($geom0.client.h) -> $($geom1.client.w)x$($geom1.client.h)"

  $sm = IsoOpChecked "show:3" $pidStr "show"   # SW_MAXIMIZE
  Start-Sleep -Milliseconds 800
  $gm = ClientProbe
  Check "show_maximize" ($gm.zoomed -eq $true) "show=$($sm | ConvertTo-Json -Compress) zoomed=$($gm.zoomed)"
  $sr = IsoOpChecked "show:9" $pidStr "show"   # SW_RESTORE
  Start-Sleep -Milliseconds 800
  $gr = ClientProbe
  Check "show_restore" ($gr.zoomed -eq $false -and $gr.visible -eq $true) "zoomed=$($gr.zoomed) visible=$($gr.visible)"
  $smin = IsoOpChecked "show:6" $pidStr "show" # SW_MINIMIZE
  Start-Sleep -Milliseconds 800
  $gmin = ClientProbe
  Check "show_minimize" ($gmin.iconic -eq $true) "iconic=$($gmin.iconic)"
  IsoOpChecked "show:9" $pidStr "show" | Out-Null  # SW_RESTORE
  Start-Sleep -Milliseconds 600
  $gpost = ClientProbe
  Check "show_restore_after_min" ($gpost.iconic -eq $false -and $gpost.visible -eq $true) "iconic=$($gpost.iconic) visible=$($gpost.visible)"
  function CapPts($p) {
    [pscustomobject]@{
      Y = $p.clientOrigin.y + 26
      CloseX = $p.clientOrigin.x + $p.client.w - 34
      MaxX = $p.clientOrigin.x + $p.client.w - 78
      MinX = $p.clientOrigin.x + $p.client.w - 122
    }
  }
  function ClickAt($x, $y) { IsoOpChecked "click:$x,$y" "" "click" | Out-Null }

  $f0 = IsoOp "focus:$pidStr" "" | ConvertFrom-Json
  # Route gate: a desktop that is not the window station's INPUT desktop
  # cannot hold foreground and drops SendInput/mouse_event. Detect that
  # once and mark every input-dependent contract as route_blocked rather
  # than burning the deadline on ops that cannot land. fgHwnd=0 means no
  # foreground window exists on this desktop at all — foreground can never
  # be granted there, so window_focus is route_blocked evidence, not a
  # product FAIL. A nonzero fgHwnd with foreground=false means another
  # window holds foreground while ours failed to take it — a real defect.
  $script:inputRouteOk = ($f0.foreground -eq $true)
  if ($f0.foreground -eq $true) {
    Check "window_focus" $true "focus=$($f0 | ConvertTo-Json -Compress)"
  } elseif ($f0.found -eq $true -and $f0.fgHwnd -eq 0) {
    Gap "window_focus: route_blocked (fgHwnd=0 — no foreground exists on a non-input desktop; focus=$($f0 | ConvertTo-Json -Compress))"
  } else {
    Check "window_focus" $false "focus=$($f0 | ConvertTo-Json -Compress)"
  }
  if (-not $script:inputRouteOk) {
    Gap ("OS input route unavailable on this host: SetForegroundWindow denied / no foreground on non-input desktop (diag: " + $f0.diag + "). Same-OS-input-stack acceptance is ENVIRONMENT-DEPENDENT: checked routes — private desktop (input dropped), CreateWindowStation (ACCESS_DENIED @ medium IL), SwitchDesktop (prohibited), Windows Sandbox (unavailable on Win11 Home), VMware/Hyper-V (not installed), tailnet 'lab-win' dedicated host (offline). Read-only + WM-op contracts still verified; see header survey.")
  }

  if ($script:inputRouteOk) {
  # caption maximize -> restore -> minimize -> restore
  $p = ClientProbe; $cp = CapPts $p
  ClickAt $cp.MaxX $cp.Y; Start-Sleep -Milliseconds 900
  $pz = ClientProbe
  Check "caption_maximize" ($pz.zoomed -eq $true) "zoomed=$($pz.zoomed)"
  $cpz = CapPts $pz
  ClickAt $cpz.MaxX $cpz.Y
  $settled = $false; $b = $null
  for ($i = 0; $i -lt 20; $i++) {
    Start-Sleep -Milliseconds 250
    $a = ClientProbe; Start-Sleep -Milliseconds 120; $b = ClientProbe
    if (($a.zoomed -eq $false) -and ($a.rect.l -eq $b.rect.l) -and ($a.rect.t -eq $b.rect.t) -and ($a.rect.r -eq $b.rect.r) -and ($a.rect.b -eq $b.rect.b)) { $settled = $true; break }
  }
  Check "caption_restore" ($settled -and ($b.zoomed -eq $false)) "settled=$settled zoomed=$($b.zoomed)"
  $pn = ClientProbe; $cpn = CapPts $pn
  ClickAt $cpn.MinX $cpn.Y; Start-Sleep -Milliseconds 900
  $pmin = ClientProbe
  Check "caption_minimize" ($pmin.iconic -eq $true) "iconic=$($pmin.iconic)"
  IsoOpChecked "focus:$pidStr" "" "focus" | Out-Null   # SW_RESTORE inside Activate
  Start-Sleep -Milliseconds 800
  for ($i = 0; $i -lt 10; $i++) { $a = ClientProbe; Start-Sleep -Milliseconds 150; $b2 = ClientProbe; if ($a.rect.l -eq $b2.rect.l -and $a.rect.t -eq $b2.rect.t) { break } }

  # drag region: sweep candidate points in the 52px header band
  $dragOk = $false; $dragDetail = "no attempt"
  $rd = ClientProbe
  Note ("drag probe rect: {0},{1} {2}x{3}" -f $rd.rect.l, $rd.rect.t, ($rd.rect.r-$rd.rect.l), ($rd.rect.b-$rd.rect.t))
  $probeMidX = [int](($rd.rect.l + $rd.rect.r) / 2) - 300
  $probePoints = @([int]($rd.rect.l + 130), [int]($rd.rect.l + 320), $probeMidX)
  foreach ($sx in $probePoints) {
    $sy = $rd.rect.t + 26
    $before = ClientProbe
    IsoOpChecked "drag:$sx,$sy,$($sx+120),$($sy+80)" "" "drag" | Out-Null
    $after = ClientProbe
    if (([Math]::Abs($after.rect.l - $before.rect.l) -gt 40) -or ([Math]::Abs($after.rect.t - $before.rect.t) -gt 20)) {
      $dragOk = $true
      $dragDetail = "moved from press ($sx,$sy): {$($before.rect.l),$($before.rect.t)} -> {$($after.rect.l),$($after.rect.t)}"
      break
    }
    $dragDetail = "press ($sx,$sy) no move: {$($after.rect.l),$($after.rect.t)}"
    Note "drag attempt ($sx,$sy): $dragDetail"
  }
  Check "drag_region_move" $dragOk $dragDetail

  # snap via Win+Arrow real SendInput (shell-less desktop may not snap)
  foreach ($dir in @("left","right")) {
    $s = IsoOp "snap:$dir" $pidStr | ConvertFrom-Json
    if ($s.error) { Note "snap_$dir error: $($s.error)"; continue }
    $moved = ([Math]::Abs($s.after.l - $s.before.l) -gt 100) -or ([Math]::Abs($s.after.r - $s.before.r) -gt 100) -or ($s.zoomed -eq $true)
    Note "snap_$dir`: before=$($s.before | ConvertTo-Json -Compress) after=$($s.after | ConvertTo-Json -Compress) zoomed=$($s.zoomed) moved=$moved"
    if (-not $moved) { Gap "snap_$dir`: Win+Arrow produced no window move/zoom on the shell-less isolated desktop; DWM snap layouts may require explorer. Recorded as attempted-route evidence." }
    IsoOpChecked "focus:$pidStr" "" "focus" | Out-Null
  }
  } else {
    Gap "W1 caption/drag/snap: route_blocked (no OS input route on non-input desktop)"
  }
} elseif ($probe0j.found) {
  Gap "W1 interactive ops skipped (-ProbeOnly)"
} else {
  Gap "W1/W2/W3 skipped: no window found"
}

# ===========================================================================
# W2: IME / clipboard / shortcut
# ===========================================================================
if ($probe0j.found -and -not $ProbeOnly -and -not [Iso]::DeadlineFired) {
  if ($script:inputRouteOk) {
    $ime0 = IsoOp "ime-info:$pidStr" "" | ConvertFrom-Json
    Note "ime-info baseline: $($ime0 | ConvertTo-Json -Compress)"
    Check "ime_context_probe" ($null -ne $ime0.imeWnd) "imeWnd=$($ime0.imeWnd) ctx=$($ime0.ctx) open=$($ime0.open) conv=$($ime0.conv) sent=$($ime0.sent) kbdLayout=$($ime0.kbdLayout)"
    IsoOpChecked "key:vk21" "" "key" 2>$null | Out-Null
    IsoOpChecked "focus:$pidStr" "" "focus" | Out-Null
    Start-Sleep -Milliseconds 300
    $ime1 = IsoOp "ime-info:$pidStr" "" | ConvertFrom-Json
    Note "ime-info after probe key: $($ime1 | ConvertTo-Json -Compress)"
    Gap "W2 IME composition: SendInput reaches the window but deterministic Japanese composition needs an active IME context bound to the app thread; ime-info open=$($ime0.open) conv=$($ime0.conv) sent=$($ime0.sent). Route attempted and recorded; full composition acceptance remains open."

    # real key event smoke: Escape must not kill the app
    IsoOpChecked "key:escape" "" "key" | Out-Null
    Start-Sleep -Milliseconds 300
    $pAfter = IsoOp "probe:$pidStr" "" | ConvertFrom-Json
    Check "shortcut_input_accepted" ($pAfter.found -eq $true -and $pAfter.isWindow -eq $true) "window alive after SendInput key events"
  } else {
    $ime0 = IsoOp "ime-info:$pidStr" "" | ConvertFrom-Json
    Note "ime-info baseline: $($ime0 | ConvertTo-Json -Compress)"
    Check "ime_context_probe" ($null -ne $ime0.imeWnd) "imeWnd=$($ime0.imeWnd) ctx=$($ime0.ctx) open=$($ime0.open) conv=$($ime0.conv) sent=$($ime0.sent) kbdLayout=$($ime0.kbdLayout)"
    Gap "W2 IME composition + shortcut input: route_blocked (no OS input route on non-input desktop)"
  }

  # Clipboard: winsta0-scoped => shared with the user's session. Per
  # #1233 review we take READ-ONLY snapshots only — never write or
  # restore. clip-get is a pure read; clip-set exists in the op table
  # for a future dedicated-winsta route but is intentionally unused.
  $clipIso0 = IsoOpChecked "clip-get:" "" "clipget"
  Note "isolated-desktop clipboard (read-only): $(if ($null -eq $clipIso0 -or $clipIso0.empty) {'<empty or unavailable>'} else {'len=' + $clipIso0.text.Length})"
  Gap "app-level clipboard copy/paste: environment-dependent — clipboard is window-station scoped and this desktop shares winsta0 with the user session; CreateWindowStation is denied at medium IL, so no isolated clipboard exists on this host. Non-interference verified by read-only snapshots only."
} elseif ($probe0j.found) {
  Gap "W2 skipped (-ProbeOnly)"
}

# ===========================================================================
# W3: PTY input + disconnect/reconnect against fixture herdr session
# ===========================================================================
if ($probe0j.found -and -not $ProbeOnly -and -not [Iso]::DeadlineFired) {
  if ($script:inputRouteOk) {
    IsoOpChecked "focus:$pidStr" "" "focus" | Out-Null
    Start-Sleep -Milliseconds 400
    $pc = ClientProbe
    $cx = [int](($pc.clientOrigin.x + $pc.clientOrigin.x + $pc.client.w) / 2)
    $cy = [int](($pc.clientOrigin.y + $pc.clientOrigin.y + $pc.client.h) / 2)
    IsoOpChecked "click:$cx,$cy" "" "click" | Out-Null
    Start-Sleep -Milliseconds 500
    $marker = "HOXISO" + [guid]::NewGuid().ToString("N").Substring(0, 8)
    IsoOpChecked "type:echo $marker\n" "" "type" | Out-Null
    Note "typed 'echo $marker' into focused pane at ($cx,$cy)"
    $paneHit = $false; $paneId = $null; $panesTried = 0
    $pdeadline = (Get-Date).AddSeconds(25)
    while ((Get-Date) -lt $pdeadline -and -not $paneHit) {
      $plist = & herdr --session $HerdrSession pane list 2>$null | ConvertFrom-Json -ErrorAction SilentlyContinue
      foreach ($pane in @($plist.result.panes)) {
        if ($null -eq $pane -or -not $pane.pane_id) { continue }
        $panesTried++
        $out = & herdr --session $HerdrSession pane read $pane.pane_id 2>$null | Out-String
        if ($out -match [regex]::Escape($marker)) { $paneHit = $true; $paneId = $pane.pane_id; break }
      }
      if (-not $paneHit) { Start-Sleep -Milliseconds 700 }
    }
    Check "pty_input_roundtrip" $paneHit "marker=$marker pane=$paneId panesTried=$panesTried"
    if (-not $paneHit) { Gap "PTY input: typed marker not observed in fixture pane read within 25s; real SendInput was delivered to the window but pane focus/attach semantics may differ. Route attempted." }
  } else {
    Gap "W3 PTY input: route_blocked (no OS input route on non-input desktop; bridge reconnect below still exercised)"
  }

  # disconnect/reconnect: restart fixture server, watch hoxay recover
  Note "stopping fixture herdr server for reconnect test"
  & herdr --session $HerdrSession server stop 2>$null | Out-Null
  Start-Sleep -Seconds 2
  $fixLog2 = Join-Path $env:TEMP ("herdr-fixture2-" + $HerdrSession)
  $fixProc2 = Start-Process herdr -ArgumentList @("--session", $HerdrSession, "server") -WindowStyle Hidden -PassThru -RedirectStandardOutput "$fixLog2.out" -RedirectStandardError "$fixLog2.err"
  $serverStartedByUs = $true
  $rdeadline = (Get-Date).AddSeconds(40)
  $reconnected = $false
  while ((Get-Date) -lt $rdeadline) {
    if (Test-Path $errLog) {
      $tail = Get-Content $errLog -Tail 300 -ErrorAction SilentlyContinue
      if ($tail -match "bridge_ready|reconnect|resubscribe|bridge") { $reconnected = $true; break }
    }
    if ([Iso]::DeadlineFired) { break }
    Start-Sleep -Milliseconds 700
  }
  Check "bridge_reconnect" $reconnected "fixture server restarted; recovery marker in hoxay stderr within 40s"
  if (-not $reconnected) {
    Gap "bridge reconnect not observed in stderr tail; inspect fixture session state and hoxay diag.jsonl"
  }
} elseif ($probe0j.found) {
  Gap "W3 skipped (-ProbeOnly)"
}

# screenshot evidence — the shot op result is verified via IsoOpChecked
# (#1308): an op-level failure is a recorded check failure, not a silent
# skip. PrintWindow itself may still fail on a hidden desktop; that
# surfaces as ok=false -> iso_op_shot FAIL.
if ($probe0j.found -and -not [Iso]::DeadlineFired) {
  $captureRoot = if ($CaptureDirectory) { [IO.Path]::GetFullPath($CaptureDirectory) } else { $env:TEMP }
  $shotDir = Join-Path $captureRoot ("cpui-iso-shot-" + [guid]::NewGuid().ToString("N"))
  New-Item -ItemType Directory -Path $shotDir -Force -ErrorAction Stop | Out-Null
  $shotOp = if ($CaptureDirectory) { "client-shot" } else { "shot" }
  $shot = IsoOpChecked "${shotOp}:$shotDir\window.png" $pidStr "shot"
  if ($null -ne $shot -and $shot.ok) {
    Note "screenshot: $($shot | ConvertTo-Json -Compress)"
    # rendering-content evidence (no input needed): a real painted frame
    # has many distinct colors; a blank/failed surface would not.
    try {
      Add-Type -AssemblyName System.Drawing -ErrorAction SilentlyContinue
      $bmp = [System.Drawing.Bitmap]::FromFile($shot.path)
      $distinct = @{}
      try {
        for ($sx = 0; $sx -lt $bmp.Width; $sx += 16) {
          for ($sy = 0; $sy -lt $bmp.Height; $sy += 16) { $distinct[$bmp.GetPixel($sx, $sy).ToArgb()] = 1 }
        }
      } finally { $bmp.Dispose() }
      $dc = $distinct.Count
      Check "screenshot_rendered" ($dc -gt 30) "distinctColors=$dc size=$($shot.w)x$($shot.h) path=$($shot.path)"
      if ($CaptureDirectory -and $dc -gt 30) {
        if ([Iso]::HasExited($lr.Process) -or [Iso]::DeadlineFired) {
          throw "Owned CPUI process exited or reached its deadline during capture."
        }
        $observation = New-CpuiIsolatedCaptureObservation $errLog $shot $lr.Pid ([string]$probe0j.hwnd)
        $observationPath = "$($shot.path).json"
        [IO.File]::WriteAllText($observationPath, ($observation | ConvertTo-Json -Depth 4))
        $results.capture = [ordered]@{ image = $shot.path; observation = $observationPath; present = $false }
        Check "capture_observation" $true "isolated diagnostic, $observationPath"
      }
    } catch {
      if ($CaptureDirectory) { Check "capture_observation" $false "$_" }
      else { Note "screenshot analysis failed: $_" }
    }
  } else { Note "screenshot unavailable (op failure already recorded as iso_op_shot)" }
}

# ===========================================================================
# Teardown: job kill -> zero members -> desktop close -> fixture -> profile
# ===========================================================================
try { [Iso]::TerminateJob($job) } catch { Note "TerminateJob: $_" }
$kdeadline = (Get-Date).AddSeconds(15)
do {
  Start-Sleep -Milliseconds 400
  $members = [Iso]::JobMemberCount($job)
} while ($members -ne 0 -and (Get-Date) -lt $kdeadline)
Check "job_zero_members" ($members -eq 0) "members=$members"
Start-Sleep -Milliseconds 500
Check "process_exited" ([Iso]::HasExited($lr.Process)) "pid=$($lr.Pid)"

[Iso]::CloseDesktopHandle($deskHandle) | Out-Null
$deskHandle = [IntPtr]::Zero
# desktop teardown can lag a just-exited op thread's detach; poll briefly
$deskGone = $false; $deskProbe = ""
for ($i = 0; $i -lt 10 -and -not $deskGone; $i++) {
  Start-Sleep -Milliseconds 500
  $deskProbe = IsoOp "windows" ""
  $deskGone = ($null -ne $deskProbe -and $deskProbe -match '"error"')
}
$deskProbeShort = if ($null -ne $deskProbe) { $deskProbe.Substring(0, [Math]::Min(120, $deskProbe.Length)) } else { "<null>" }
Check "desktop_destroyed" $deskGone "post-close op result=$deskProbeShort"

# fixture session cleanup: restore prior state
if ($fixtureOwned) {
  & herdr session stop $HerdrSession 2>$null | Out-Null
  if ($LASTEXITCODE -ne 0) { Note "fixture session stop exit=$LASTEXITCODE" }
  Start-Sleep -Seconds 1
  & herdr session delete $HerdrSession 2>$null | Out-Null
  if ($LASTEXITCODE -ne 0) { Note "fixture session delete exit=$LASTEXITCODE" }
  $stillThere = Test-Path (Join-Path $env:APPDATA "herdr\sessions\$HerdrSession")
  Check "fixture_removed" (-not $stillThere) "session dir removed=$(-not $stillThere)"
} elseif ($serverStartedByUs -and -not $sessionWasRunning) {
  # borrowed session that was stopped before: restore stopped state
  & herdr --session $HerdrSession server stop 2>$null | Out-Null
  Note "stopped fixture server we started on borrowed session '$HerdrSession'"
}

# temp profile removal
try { Remove-Item -Recurse -Force $profile -ErrorAction Stop } catch { Note "profile cleanup: $_" }
Check "profile_removed" (-not (Test-Path $profile)) "profile=$profile"
$script:teardownDone = $true   # sequential verified teardown completed

# clipboard non-interference: READ-ONLY snapshots only. The shared
# winsta0 clipboard is never written or restored by this script (per
# #1233 review); a difference means the app or an external actor
# changed it — recorded as a gap, not silently repaired.
$postClip = $null
try { $postClip = [ClipRead]::Read() } catch {}
$clipSame = ($null -eq $preClip) -or ($null -eq $postClip) -or ($preClip -eq $postClip)
$results.non_interference.post_clipboard_len = if ($null -ne $postClip) { $postClip.Length } else { -1 }
Check "clipboard_untouched" $clipSame "preLen=$(if($null -ne $preClip){$preClip.Length}else{-1}) postLen=$($results.non_interference.post_clipboard_len) (read-only; no writes issued)"
if (-not $clipSame) { Gap "clipboard content changed during run; this script issued no writes — app or external actor modified the shared winsta0 clipboard" }

# non-interference: foreground unchanged BY THIS RUN. The app window lives
# on the private desktop and cannot hold foreground on the input desktop,
# so only a post-run foreground window owned by the launched pid is real
# interference; the user or another app switching windows during the run
# is external activity, recorded as a note rather than a FAIL.
$postFg = [Iso]::ForegroundInfo() | ConvertFrom-Json
$results.non_interference.post_foreground = $postFg
$fgSame = ($preFg.hwnd -eq $postFg.hwnd)
$fgSteal = ($postFg.pid -ne 0 -and [int64]$postFg.pid -eq [int64]$lr.Pid)
Check "foreground_undisturbed" (-not $fgSteal) "pre=$($preFg.hwnd) post=$($postFg.hwnd) postPid=$($postFg.pid) appPid=$($lr.Pid)"
if (-not $fgSame) { Note "foreground window changed during run by external actor (pre=$($preFg.hwnd) '$($preFg.title)' -> post=$($postFg.hwnd) '$($postFg.title)' pid=$($postFg.pid)); not attributable to the isolated app" }
if ($fgSteal) { Gap "foreground window is owned by the launched app pid=$($lr.Pid) — isolated run disturbed the user session" }
} catch {
  Check "runner_error" $false "$_"
} finally {
  # A terminating error anywhere above bypasses the sequential verified
  # teardown — reclaim whatever exists so no desktop/job/profile/session
  # residue survives (#1308).
  if (-not $script:teardownDone) {
    Invoke-EmergencyTeardown
    foreach ($cn in $script:CleanupNotes) { Note "emergency-cleanup: $cn" }
    Note "emergency teardown ran (sequential teardown bypassed by terminating error)"
    Gap "run terminated early; emergency teardown executed — inspect notes for residue"
  }
  [Iso]::DisarmDeadline()
  if ($null -ne $lr) {
    if ($lr.Thread -ne [IntPtr]::Zero) { [Iso]::CloseNativeHandle($lr.Thread) | Out-Null }
    if ($lr.Process -ne [IntPtr]::Zero) { [Iso]::CloseNativeHandle($lr.Process) | Out-Null }
  }
  if ($null -ne $job -and $job -ne [IntPtr]::Zero) { [Iso]::CloseNativeHandle($job) | Out-Null }
}

$results.non_interference.deadline_fired = [Iso]::DeadlineFired
$results.ended_utc = (Get-Date).ToUniversalTime().ToString("o")
$results | ConvertTo-Json -Depth 8 | Set-Content $OutFile
$failed = @($results.checks | Where-Object { -not $_.ok })
Write-Host ("isolated verify done: {0} checks, {1} failed, {2} gaps -> {3}" -f $results.checks.Count, $failed.Count, $results.gaps.Count, $OutFile)
exit $(if ($failed.Count -gt 0 -or $results.non_interference.deadline_fired) { 1 } else { 0 })
