# CPUI Windows presented-window capture producer (#1630, #1474 C3).
#
# Captures real presented-window PNGs of hoxay-cpui.exe on the interactive
# Windows desktop — the producer `scripts/visual/verdict.ts` accepts for
# the Windows window-mode Pen frames (B1BIYI windowed, IvaOi maximized,
# Po1RF fullscreen). Unlike scripts/verify/probes/cpui-isolated.ps1 this never
# creates a private desktop or Job: the app runs on the real window
# station so `present` reflects actual presentation.
#
# The script self-schedules into the interactive session when invoked
# from a service/SSH session (session 0 cannot own desktop windows).
# Run it from an interactive console or via SSH/scheduled task; it
# re-launches itself with Register-ScheduledTask (LogonType Interactive)
# when needed and propagates the exit code.
#
# Usage:
#   powershell -NoProfile -ExecutionPolicy Bypass -File windows.ps1 `
#     -ExePath C:\path\to\hoxay-cpui.exe -OutDir C:\captures\run1 `
#     [-RepoDir C:\hoxay] [-Session ht3penw] [-UiStateJson state.json] `
#     [-Modes windowed,maximized] [-SeedScript seed.ts] [-KeepFixture]
#
# Outputs per mode: <mode>.png + <mode>.png.json (observation sidecar via
# scripts/visual/capture/observation.ts) + run artifacts under
# <OutDir>\diag\. result.json summarizes the run.
#
# Window samples report the client rect in physical pixels; the capture
# is exactly those pixels so the observation derives dpr=1 on a 100%
# display and the true ratio otherwise — same contract as cpui.sh.

param(
  [Parameter(Mandatory = $true)] [string]$ExePath,
  [Parameter(Mandatory = $true)] [string]$OutDir,
  [string]$RepoDir = "",
  [string]$HerdrExe = "",
  [string]$Session = "ht3penw",
  [string]$UiStateJson = "",
  [string]$Modes = "windowed,maximized",
  [string]$ClientWidth = "1440",
  [string]$ClientHeight = "900",
  [string]$SeedScript = "",
  [string]$FocusWorkspace = "",
  [string]$BunExe = "",
  [int]$SettleSeconds = 5,
  [int]$StartupDeadlineSeconds = 90,
  [switch]$KeepFixture,
  [switch]$Inner
)

$ErrorActionPreference = "Stop"
$script:Notes = New-Object System.Collections.Generic.List[string]
function Note([string]$m) { $script:Notes.Add($m); Write-Host "note: $m" }
function Fail([string]$m) { throw "capture-windows: $m" }

# ---------------------------------------------------------------------------
# Interactive-session guard: session 0 / non-interactive callers cannot own
# desktop windows. Re-launch through a scheduled task in the session that
# owns explorer.exe and propagate its exit code.
# ---------------------------------------------------------------------------
function Get-InteractiveSessionId {
  $exp = Get-Process explorer -ErrorAction SilentlyContinue | Select-Object -First 1
  if ($exp) { return $exp.SessionId }
  return -1
}

if (-not $Inner) {
  $interactive = Get-InteractiveSessionId
  $mine = [System.Diagnostics.Process]::GetCurrentProcess().SessionId
  if ($interactive -lt 0 -or $mine -ne $interactive) {
    # -File passes the remaining tokens to the script's param block
    # natively — no & "..." -Command quoting to get wrong.
    $argList = @(
      "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", "`"$PSCommandPath`"",
      "-ExePath", "`"$ExePath`"", "-OutDir", "`"$OutDir`"", "-Inner",
      "-RepoDir", "`"$RepoDir`"",
      "-HerdrExe", "`"$HerdrExe`"",
      "-Session", "`"$Session`"",
      "-Modes", "`"$Modes`"",
      "-ClientWidth", "`"$ClientWidth`"",
      "-ClientHeight", "`"$ClientHeight`"",
      "-SettleSeconds", "$SettleSeconds",
      "-StartupDeadlineSeconds", "$StartupDeadlineSeconds"
    )
    if ($UiStateJson) { $argList += @("-UiStateJson", "`"$UiStateJson`"") }
    if ($SeedScript) { $argList += @("-SeedScript", "`"$SeedScript`"") }
    if ($FocusWorkspace) { $argList += @("-FocusWorkspace", "`"$FocusWorkspace`"") }
    if ($BunExe) { $argList += @("-BunExe", "`"$BunExe`"") }
    if ($KeepFixture) { $argList += "-KeepFixture" }
    $taskName = "hoxay-capture-" + [guid]::NewGuid().ToString("N").Substring(0, 8)
    New-Item -ItemType Directory -Path $OutDir -Force | Out-Null
    $action = New-ScheduledTaskAction -Execute "powershell.exe" -Argument ($argList -join " ")
    $principal = New-ScheduledTaskPrincipal -UserId $env:USERNAME `
      -LogonType Interactive -RunLevel Limited
    Register-ScheduledTask -TaskName $taskName -Action $action -Principal $principal -Force | Out-Null
    try {
      Start-ScheduledTask -TaskName $taskName
      $deadline = (Get-Date).AddHours(2)
      do {
        Start-Sleep -Seconds 5
        $info = Get-ScheduledTaskInfo -TaskName $taskName
        $task = Get-ScheduledTask -TaskName $taskName
        if ($task.State -eq "Ready" -or $task.State -eq "Disabled") { break }
      } while ((Get-Date) -lt $deadline)
      $code = $info.LastTaskResult
      Write-Host "scheduled run finished: LastTaskResult=$code (transcript: $OutDir\inner-transcript.log)"
      exit ([int]$code)
    } finally {
      Unregister-ScheduledTask -TaskName $taskName -Confirm:$false -ErrorAction SilentlyContinue
    }
  }
}

# Inner (scheduled-task) runs record a transcript so SSH callers keep the log.
if ($Inner) {
  New-Item -ItemType Directory -Path $OutDir -Force | Out-Null
  Start-Transcript -Path (Join-Path $OutDir 'inner-transcript.log') -Force | Out-Null
}

# ---------------------------------------------------------------------------
# Win32 interop (window queries + presentation capture only — no input).
# ---------------------------------------------------------------------------
Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName System.Windows.Forms
Add-Type @"
using System;
using System.Text;
using System.Runtime.InteropServices;
public class Cap32 {
  public delegate bool EnumWindowsProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumWindowsProc cb, IntPtr l);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr h);
  [DllImport("user32.dll")] public static extern bool IsWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr h, ref POINT p);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern bool BringWindowToTop(IntPtr h);
  [DllImport("user32.dll")] public static extern void SwitchToThisWindow(IntPtr h, bool fAltTab);
  [DllImport("user32.dll")] public static extern bool AttachThreadInput(uint idAttach, uint idAttachTo, bool fAttach);
  [DllImport("kernel32.dll")] public static extern uint GetCurrentThreadId();
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int c);
  [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int cx, int cy, uint flags);
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr hdcBlt, uint flags);
  [DllImport("user32.dll")] public static extern IntPtr GetWindowDC(IntPtr h);
  [DllImport("user32.dll")] public static extern int ReleaseDC(IntPtr h, IntPtr hdc);
  [DllImport("gdi32.dll")] public static extern IntPtr CreateCompatibleDC(IntPtr hdc);
  [DllImport("gdi32.dll")] public static extern IntPtr CreateCompatibleBitmap(IntPtr hdc, int w, int h);
  [DllImport("gdi32.dll")] public static extern IntPtr SelectObject(IntPtr hdc, IntPtr obj);
  [DllImport("gdi32.dll")] public static extern bool DeleteObject(IntPtr obj);
  [DllImport("gdi32.dll")] public static extern bool DeleteDC(IntPtr hdc);
  public struct POINT { public int X, Y; }
  public struct RECT { public int Left, Top, Right, Bottom; }
  public static IntPtr FindWindowByPid(uint targetPid) {
    IntPtr found = IntPtr.Zero;
    EnumWindows(delegate(IntPtr h, IntPtr l) {
      uint pid; GetWindowThreadProcessId(h, out pid);
      if (pid == targetPid && IsWindowVisible(h)) {
        var sb = new StringBuilder(256); GetWindowText(h, sb, 256);
        if (sb.Length > 0) { found = h; return false; }
      }
      return true;
    }, IntPtr.Zero);
    return found;
  }
  [DllImport("user32.dll", CharSet = CharSet.Unicode)]
  public static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
}
"@

function Get-ClientRectInfo([IntPtr]$hwnd) {
  $cr = New-Object Cap32+RECT; [Cap32]::GetClientRect($hwnd, [ref]$cr) | Out-Null
  $cp = New-Object Cap32+POINT; $cp.X = 0; $cp.Y = 0
  [Cap32]::ClientToScreen($hwnd, [ref]$cp) | Out-Null
  [pscustomobject]@{
    x = $cp.X; y = $cp.Y
    w = $cr.Right - $cr.Left; h = $cr.Bottom - $cr.Top
  }
}

# SetForegroundWindow is refused while another process owns the foreground
# (scheduled-task runspace has no last-input credit). AttachThreadInput to
# the foreground thread's queue grants the right for the duration of the
# call — the standard workaround — then restore.
function Set-AppForeground([IntPtr]$hwnd) {
  if ([Cap32]::SetForegroundWindow($hwnd)) { return $true }
  $fg = [Cap32]::GetForegroundWindow()
  $fgPid = [uint32]0
  $fgThread = [Cap32]::GetWindowThreadProcessId($fg, [ref]$fgPid)
  $cur = [Cap32]::GetCurrentThreadId()
  if ($fgThread -ne 0 -and $fgThread -ne $cur) {
    [Cap32]::AttachThreadInput($cur, $fgThread, $true) | Out-Null
    try {
      [Cap32]::BringWindowToTop($hwnd) | Out-Null
      [Cap32]::SetForegroundWindow($hwnd) | Out-Null
      [Cap32]::SwitchToThisWindow($hwnd, $false)
    } finally {
      [Cap32]::AttachThreadInput($cur, $fgThread, $false) | Out-Null
    }
  }
  return ([Cap32]::GetForegroundWindow() -eq $hwnd)
}

function Get-WindowSample([IntPtr]$hwnd, [uint32]$pidNum) {
  $ci = Get-ClientRectInfo $hwnd
  $wr = New-Object Cap32+RECT; [Cap32]::GetWindowRect($hwnd, [ref]$wr) | Out-Null
  $onscreen = [Cap32]::IsWindowVisible($hwnd) -and -not [Cap32]::IsIconic($hwnd) -and [Cap32]::IsWindow($hwnd)
  # Intersect with the virtual screen so a fully off-screen window is not "presented".
  $vx = [System.Windows.Forms.SystemInformation]::VirtualScreen
  $inter = ($wr.Right -gt $vx.Left) -and ($wr.Bottom -gt $vx.Top) -and
           ($wr.Left -lt ($vx.Left + $vx.Width)) -and ($wr.Top -lt ($vx.Top + $vx.Height))
  $onscreen = $onscreen -and $inter
  $active = ([Cap32]::GetForegroundWindow() -eq $hwnd)
  [pscustomobject]@{
    width = $ci.w; height = $ci.h
    onscreen = [bool]$onscreen
    active = [bool]$active
    windowRect = @{ left = $wr.Left; top = $wr.Top; right = $wr.Right; bottom = $wr.Bottom }
    clientRect = @{ x = $ci.x; y = $ci.y; w = $ci.w; h = $ci.h }
  }
}

function Save-ClientCapture([IntPtr]$hwnd, [string]$Path) {
  $ci = Get-ClientRectInfo $hwnd
  $w = $ci.w; $h = $ci.h
  if ($w -le 0 -or $h -le 0) { Fail "client rect is empty ($w x $h)" }
  # Primary route: real screen pixels of the presented client area.
  # The window is raised first; on a dedicated verification desktop it
  # is the foreground window, so the blit is the app's own frame.
  Set-AppForeground $hwnd | Out-Null
  Start-Sleep -Milliseconds 400
  $bmp = New-Object System.Drawing.Bitmap $w, $h
  $g = [System.Drawing.Graphics]::FromImage($bmp)
  try {
    $g.CopyFromScreen($ci.x, $ci.y, 0, 0, (New-Object System.Drawing.Size $w, $h))
  } finally { $g.Dispose() }
  # Guard against capturing the secure desktop (locked session) or a
  # fully occluding foreign window: a real hoxay frame has many colors.
  $distinct = @{}
  for ($sx = 0; $sx -lt $w; $sx += 16) {
    for ($sy = 0; $sy -lt $h; $sy += 16) { $distinct[$bmp.GetPixel($sx, $sy).ToArgb()] = 1 }
  }
  if ($distinct.Count -gt 30) {
    $bmp.Save($Path, [System.Drawing.Imaging.ImageFormat]::Png)
    return "screen"
  }
  $bmp.Dispose()
  Note "screen blit looked blank ($($distinct.Count) colors) — falling back to PrintWindow"
  # Fallback: PrintWindow renders the window's own content. Still a
  # real window observation, though weaker than on-screen pixels.
  $hwdc = [Cap32]::GetWindowDC([IntPtr]::Zero)
  $memdc = [Cap32]::CreateCompatibleDC($hwdc)
  $hbmp = [Cap32]::CreateCompatibleBitmap($hwdc, $w, $h)
  $old = [Cap32]::SelectObject($memdc, $hbmp)
  try {
    # PW_RENDERFULLCONTENT (0x2) for DWM-composed content.
    if (-not [Cap32]::PrintWindow($hwnd, $memdc, 2)) { Fail "PrintWindow failed for hwnd $hwnd" }
    $bmp2 = [System.Drawing.Bitmap]::FromHbitmap($hbmp)
    try { $bmp2.Save($Path, [System.Drawing.Imaging.ImageFormat]::Png) }
    finally { $bmp2.Dispose() }
  } finally {
    [Cap32]::SelectObject($memdc, $old) | Out-Null
    [Cap32]::DeleteObject($hbmp) | Out-Null
    [Cap32]::DeleteDC($memdc) | Out-Null
    [Cap32]::ReleaseDC([IntPtr]::Zero, $hwdc) | Out-Null
  }
  return "printwindow"
}

# ---------------------------------------------------------------------------
# Fixture: isolated herdr session (mirrors New-CpuiFixture env contract).
# ---------------------------------------------------------------------------
# The mise shim re-resolves the tool version inside the fixture env, where
# the redirected LOCALAPPDATA has an empty mise data dir: it starts a fresh
# `mise install` (incomplete-installs) instead of exec'ing the binary, so
# the fixture server never publishes its socket. Resolve the real install
# binary instead, like Resolve-BunExe does for bun.
function Resolve-HerdrExe {
  $candidates = New-Object System.Collections.Generic.List[string]
  $herdrCmd = Get-Command herdr.exe -CommandType Application -ErrorAction SilentlyContinue |
    Select-Object -First 1
  if ($herdrCmd) { $candidates.Add($herdrCmd.Source) }
  if (Get-Command mise.exe -CommandType Application -ErrorAction SilentlyContinue) {
    try { $cand = (& mise which herdr 2>$null | Select-Object -First 1) } catch { $cand = $null }
    if ($cand) { $candidates.Add($cand) }
  }
  Get-ChildItem (Join-Path $env:LOCALAPPDATA 'mise\installs') -Recurse -Filter herdr.exe -ErrorAction SilentlyContinue |
    ForEach-Object { $candidates.Add($_.FullName) }
  foreach ($c in $candidates) {
    if ($c -and $c -notmatch '\\shims\\' -and (Test-Path -LiteralPath $c)) { return $c }
  }
  return $null
}
# bun via a mise shim tries to provision tools into the fixture env and
# writes progress to stderr (fatal under EAP=Stop). Resolve the real
# install binary instead. `mise which` can name a version whose files are
# still being installed or were just garbage-collected, so every candidate
# is verified with Test-Path and the scan falls back to the newest bun.exe
# that actually exists under the mise installs tree.
function Resolve-BunExe {
  param([string]$Preferred = "")
  if ($Preferred -and (Test-Path -LiteralPath $Preferred)) { return $Preferred }
  $candidates = New-Object System.Collections.Generic.List[string]
  $bunCmd = Get-Command bun.exe -CommandType Application -ErrorAction SilentlyContinue |
    Select-Object -First 1
  if ($bunCmd) { $candidates.Add($bunCmd.Source) }
  if (Get-Command mise.exe -CommandType Application -ErrorAction SilentlyContinue) {
    try { $cand = (& mise which bun 2>$null | Select-Object -First 1) } catch { $cand = $null }
    if ($cand) { $candidates.Add($cand) }
  }
  $installsRoot = Join-Path $env:LOCALAPPDATA 'mise\installs\bun'
  Get-ChildItem $installsRoot -Recurse -Filter bun.exe -ErrorAction SilentlyContinue |
    Sort-Object { if ($_.FullName -match '\\(\d+\.\d+\.\d+)\\') { [version]$Matches[1] } else { [version]'0.0.0' } } -Descending |
    ForEach-Object { $candidates.Add($_.FullName) }
  foreach ($c in $candidates) {
    if ($c -and $c -notmatch '\\shims\\' -and (Test-Path -LiteralPath $c)) { return $c }
  }
  return $null
}
if (-not $BunExe) {
  $BunExe = Resolve-BunExe
  if (-not $BunExe) { Fail "bun.exe not on PATH and no mise bun install found; pass -BunExe" }
}
if (-not $HerdrExe) {
  $HerdrExe = Resolve-HerdrExe
  if (-not $HerdrExe) { Fail "herdr.exe not on PATH and no mise herdr install found; pass -HerdrExe" }
}
Note "bun: $BunExe"
Note "herdr: $HerdrExe"
$ExePath = (Resolve-Path $ExePath).Path
$OutDir = [IO.Path]::GetFullPath($OutDir)
$Diag = Join-Path $OutDir "diag"
New-Item -ItemType Directory -Path $OutDir, $Diag -Force -ErrorAction Stop | Out-Null

$runId = [guid]::NewGuid().ToString("N").Substring(0, 8)
$Profile = Join-Path $Diag "profile-$runId"
$FixtureConfig = Join-Path $Profile "fixture-config"
$FixtureState = Join-Path $Profile "fixture-state"
$AppConfig = Join-Path $Profile "config"
$AppLocalAppData = Join-Path $Profile "localappdata"
foreach ($d in @($FixtureConfig, $FixtureState, $AppConfig, $AppLocalAppData)) {
  New-Item -ItemType Directory -Path $d -Force | Out-Null
}
$SockPath = Join-Path $FixtureConfig "herdr\sessions\$Session\herdr.sock"

$fixtureEnv = @{
  APPDATA = $FixtureConfig
  LOCALAPPDATA = $FixtureState
  XDG_CONFIG_HOME = $FixtureConfig
  XDG_STATE_HOME = $FixtureState
  HERDR_CONFIG_PATH = (Join-Path $FixtureConfig 'herdr\config.toml')
  HERDR_SESSION = $Session
  HERDR_DISABLE_SOUND = '1'
  # The app-local ConPTY bundle shipped next to herdr.exe kills the server
  # on pane spawn on lab-win (workspace.create -> server_unavailable); the
  # inbox system ConPTY works. Keep the fixture on the system implementation.
  HERDR_WINDOWS_CONPTY = 'system'
}
# Session/socket overrides must be absent, not empty — an empty
# HERDR_SOCKET_PATH is an invalid filename to the Rust client.
$fixtureEnvRemove = @('HERDR_SOCKET_PATH', 'HERDR_CLIENT_SOCKET_PATH', 'HERDR_SOCKET')

# Mirror the user's installed herdr plugins into the fixture config so
# plugin-backed surfaces (inbox settled shelf) resolve inside the isolated
# session. Plugin checkouts are content-addressed and read-only to herdr.
$RealPlugins = Join-Path $env:APPDATA 'herdr\plugins'
if (Test-Path -LiteralPath $RealPlugins) {
  Copy-Item -LiteralPath $RealPlugins -Destination (Join-Path $FixtureConfig 'herdr\plugins') -Recurse -Force
  Note "fixture plugins mirrored from $RealPlugins"
}

function Start-HerdrProcess([string[]]$HerdrArgs, [string]$LogBase) {
  $psi = New-Object System.Diagnostics.ProcessStartInfo
  $psi.FileName = $HerdrExe
  $psi.Arguments = (($HerdrArgs | ForEach-Object { if ($_ -match '\s') { "`"$_`"" } else { $_ } }) -join ' ')
  $psi.UseShellExecute = $false
  $psi.RedirectStandardOutput = $true
  $psi.RedirectStandardError = $true
  foreach ($k in $fixtureEnv.Keys) { $psi.EnvironmentVariables[$k] = $fixtureEnv[$k] }
  foreach ($k in $fixtureEnvRemove) { $psi.EnvironmentVariables.Remove($k) | Out-Null }
  # Inherit the rest of the environment.
  foreach ($k in @('PATH', 'SYSTEMROOT', 'TEMP', 'TMP', 'USERPROFILE', 'HOMEDRIVE', 'HOMEPATH')) {
    if ($psi.EnvironmentVariables[$k] -eq $null -and [Environment]::GetEnvironmentVariable($k)) {
      $psi.EnvironmentVariables[$k] = [Environment]::GetEnvironmentVariable($k)
    }
  }
  $p = New-Object System.Diagnostics.Process
  $p.StartInfo = $psi
  $stdout = Join-Path $Diag "$LogBase.out"; $stderr = Join-Path $Diag "$LogBase.err"
  $p.Start() | Out-Null
  # ReadToEndAsync drains both pipes without deadlock; callers flush to
  # disk once the process exits. (OutputDataReceived events proved
  # unreliable under the scheduled-task runspace on lab-win.)
  $tOut = $p.StandardOutput.ReadToEndAsync()
  $tErr = $p.StandardError.ReadToEndAsync()
  return @{ Process = $p; Out = $stdout; Err = $stderr;
            TaskOut = $tOut; TaskErr = $tErr }
}

function Flush-HerdrLogs($r) {
  try {
    if ($r.TaskOut.IsCompleted) { [IO.File]::WriteAllText($r.Out, $r.TaskOut.Result) } catch {}
    if ($r.TaskErr.IsCompleted) { [IO.File]::WriteAllText($r.Err, $r.TaskErr.Result) } catch {}
  } catch {}
}

function Invoke-Herdr([string[]]$HerdrArgs, [int]$TimeoutMs = 30000) {
  $r = Start-HerdrProcess (@('--session', $Session) + $HerdrArgs) 'fixture-command'
  $done = $r.Process.WaitForExit($TimeoutMs)
  if (-not $done) {
    try { $r.Process.Kill() } catch {}
    Flush-HerdrLogs $r
    Fail "herdr $($HerdrArgs -join ' ') timed out"
  }
  [Threading.Tasks.Task]::WaitAll(@($r.TaskOut, $r.TaskErr), 5000) | Out-Null
  Flush-HerdrLogs $r
  $code = $r.Process.ExitCode
  $out = $r.TaskOut.Result
  $err = $r.TaskErr.Result
  if ($code -ne 0) { Fail "herdr $($HerdrArgs -join ' ') exited $code`: $out$err" }
  return $out
}

# Fixture server (marker file = named pipe endpoint on Windows).
$server = Start-HerdrProcess @('server') 'fixture-server'
$clock = [Diagnostics.Stopwatch]::StartNew()
while (-not (Test-Path -LiteralPath $SockPath)) {
  if ($clock.Elapsed.TotalSeconds -ge 30 -or $server.Process.HasExited) {
    Flush-HerdrLogs $server
    Fail "fixture server did not publish $SockPath (see $($server.Err))"
  }
  Start-Sleep -Milliseconds 200
}
Note "fixture server up: session=$Session sock=$SockPath"

# The marker file appears before bootstrap finishes (pane spawn, client
# socket); a workspace.create issued in that window errors server-side.
# Probe until the API answers a snapshot.
$readyClock = [Diagnostics.Stopwatch]::StartNew()
$apiReady = $false
while ($readyClock.Elapsed.TotalSeconds -lt 30) {
  try {
    $probe = Invoke-Herdr @('api', 'snapshot')
    if ($probe -match '"session_snapshot"') { $apiReady = $true; break }
  } catch { Start-Sleep -Milliseconds 500 }
}
if (-not $apiReady) { Fail "fixture server API never became ready" }
Note "fixture API ready"

# Everything past this point runs inside try/finally: a seed or app-launch
# failure must still tear down the fixture server, or its pane shells keep
# cwd locks inside the fixture profile and the next run cannot rebuild it.
$app = $null
$appOutTask = $null
$appStdoutPath = $null
$script:appErrRead = $null
$results = [ordered]@{ session = $Session; captureId = $CaptureId; modes = @{} }
try {

# Minimal deterministic seed: two labeled workspaces; ui-a gets a right
# split so the canvas shows the multi-pane composition the Pen frames use.
$wsA = (Invoke-Herdr @('workspace', 'create', '--label', 'ui-a', '--no-focus', '--cwd', $Profile) | ConvertFrom-Json).result
$wsB = (Invoke-Herdr @('workspace', 'create', '--label', 'ui-b', '--no-focus', '--cwd', $Profile) | ConvertFrom-Json).result
$paneA = $wsA.root_pane.pane_id
Invoke-Herdr @('pane', 'split', $paneA, '--direction', 'right') | Out-Null
# Focus ui-a so the canvas lands on the split workspace.
Invoke-Herdr @('workspace', 'focus', $wsA.workspace.workspace_id) | Out-Null
Note "fixture seeded: ui-a=$($wsA.workspace.workspace_id) ui-b=$($wsB.workspace.workspace_id)"

if ($SeedScript) {
  $seedEnv = @{
    HERDR_SOCKET = $SockPath
    # config_dir() resolves via XDG_CONFIG_HOME first — HERDR_CONFIG_PATH
    # only names the file. Without this the seed's `herdr` calls look for
    # the session under the real %APPDATA%\herdr and find nothing.
    XDG_CONFIG_HOME = $FixtureConfig
    XDG_STATE_HOME = $FixtureState
    HERDR_CONFIG_PATH = $fixtureEnv.HERDR_CONFIG_PATH
    HERDR_SESSION = $Session
    # Real binaries, not PATH shims: a mise shim re-resolves tools inside
    # whatever env it inherits and can lose HERDR_CONFIG_PATH context.
    HERDR_BIN_PATH = $HerdrExe
    BUN_BIN_PATH = $BunExe
    # Same shim problem as herdr/bun: PATH `git` may be a mise shim that
    # dies on untrusted config inside this env. Prefer the real install.
    GIT_BIN_PATH = @(
      "$env:ProgramFiles\Git\cmd\git.exe",
      "${env:ProgramFiles(x86)}\Git\cmd\git.exe",
      (Get-Command git.exe -ErrorAction SilentlyContinue).Source
    ) | Where-Object { $_ -and (Test-Path $_) } | Select-Object -First 1
    # Plugin state (inbox settle marks) must land where the captured app
    # reads it: the app's XDG_STATE_HOME is $FixtureState.
    PEN_FIXTURE_STATE_DIR = $FixtureState
  }
  if ($FocusWorkspace) { $seedEnv.PEN_FOCUS_WS = $FocusWorkspace }
  if (-not $seedEnv.GIT_BIN_PATH) { $seedEnv.Remove('GIT_BIN_PATH') }
  $psi = New-Object System.Diagnostics.ProcessStartInfo
  $psi.FileName = $BunExe
  $psi.Arguments = "`"$SeedScript`" $Session"
  $psi.UseShellExecute = $false
  $psi.RedirectStandardOutput = $true
  $psi.RedirectStandardError = $true
  foreach ($k in $seedEnv.Keys) { $psi.EnvironmentVariables[$k] = $seedEnv[$k] }
  foreach ($k in @('PATH', 'SYSTEMROOT', 'TEMP', 'TMP', 'USERPROFILE', 'APPDATA', 'LOCALAPPDATA')) {
    if ($psi.EnvironmentVariables[$k] -eq $null -and [Environment]::GetEnvironmentVariable($k)) {
      $psi.EnvironmentVariables[$k] = [Environment]::GetEnvironmentVariable($k)
    }
  }
  $sp = [System.Diagnostics.Process]::Start($psi)
  $spOutTask = $sp.StandardOutput.ReadToEndAsync()
  $spErrTask = $sp.StandardError.ReadToEndAsync()
  $sp.WaitForExit(120000) | Out-Null
  $spOut = $spOutTask.Result; $spErr = $spErrTask.Result
  [IO.File]::WriteAllText((Join-Path $Diag 'seed.out'), $spOut)
  [IO.File]::WriteAllText((Join-Path $Diag 'seed.err'), $spErr)
  if ($sp.ExitCode -ne 0) { Fail "seed script exited $($sp.ExitCode): $spErr" }
  Note "seed script completed: $SeedScript"
}

# App identity (--diagnose is the read-only identity route, same as cpui.sh).
# Native stderr under $ErrorActionPreference=Stop becomes a terminating
# NativeCommandError in PS5.1 — run it through ProcessStartInfo instead.
$appDiag = Join-Path $Diag 'app-identity.json'
$dgPsi = New-Object System.Diagnostics.ProcessStartInfo
$dgPsi.FileName = $ExePath
$dgPsi.Arguments = '--diagnose'
$dgPsi.UseShellExecute = $false
$dgPsi.RedirectStandardOutput = $true
$dgPsi.RedirectStandardError = $true
$dg = [System.Diagnostics.Process]::Start($dgPsi)
$dgOutTask = $dg.StandardOutput.ReadToEndAsync()
$dgErrTask = $dg.StandardError.ReadToEndAsync()
$dg.WaitForExit(30000) | Out-Null
$dgOut = $dgOutTask.Result
$dgErr = $dgErrTask.Result
[IO.File]::WriteAllText($appDiag, $dgOut)
[IO.File]::WriteAllText((Join-Path $Diag 'identity.err'), $dgErr)
$identityRaw = $dgOut
if (-not $identityRaw) { Fail "could not read app identity (--diagnose produced no output)" }
$identity = $identityRaw | ConvertFrom-Json
# Annotate OS build the same way cpui.sh does (osBuild is evidence metadata).
$build = (Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion' -ErrorAction SilentlyContinue)
$osBuild = if ($build) { "$($build.CurrentBuild).$($build.UBR)" } else { [System.Environment]::OSVersion.Version.ToString() }
$identity | Add-Member -NotePropertyName osBuild -NotePropertyValue $osBuild -Force
$identity | ConvertTo-Json -Depth 6 | Set-Content $appDiag -Encoding UTF8
Note "app identity: commit=$($identity.commit) osBuild=$osBuild"

# ---------------------------------------------------------------------------
# Launch the real product on the interactive desktop.
# ---------------------------------------------------------------------------
$CaptureId = [guid]::NewGuid().ToString('N')
$AppLog = Join-Path $Diag 'hoxay-cpui.log'
$ReadyFile = Join-Path $Diag 'cpui-terminal-painted'
$SurfaceReadyFile = Join-Path $Diag 'cpui-surface-settled'
$SurfaceStateFile = Join-Path $Diag 'cpui-surface-state.jsonl'

$appEnv = @{
  HERDR_T3_CONFIG_DIR = $AppConfig
  HERDR_T3_STARTUP_DIAG = '1'
  HERDR_SOCKET = $SockPath
  LOCALAPPDATA = $AppLocalAppData
  HOXAY_CPUI_CAPTURE_ID = $CaptureId
  HOXAY_CPUI_READY_FILE = $ReadyFile
  HOXAY_CPUI_SURFACE_READY_FILE = $SurfaceReadyFile
  HOXAY_CPUI_SURFACE_STATE_FILE = $SurfaceStateFile
  HOXAY_CPUI_WINDOW_SIZE = "$ClientWidth`x$ClientHeight"
}
if ($UiStateJson) {
  Copy-Item -LiteralPath $UiStateJson -Destination (Join-Path $AppConfig 'hoxay-cpui-ui-state.json') -Force
  Note "ui-state seeded from $UiStateJson"
}

$psi = New-Object System.Diagnostics.ProcessStartInfo
$psi.FileName = $ExePath
$psi.UseShellExecute = $false
$psi.RedirectStandardOutput = $true
$psi.RedirectStandardError = $true
foreach ($k in $appEnv.Keys) { $psi.EnvironmentVariables[$k] = $appEnv[$k] }
foreach ($k in @('PATH', 'SYSTEMROOT', 'TEMP', 'TMP', 'USERPROFILE', 'APPDATA', 'HOMEDRIVE', 'HOMEPATH', 'COMSPEC')) {
  if ($psi.EnvironmentVariables[$k] -eq $null -and [Environment]::GetEnvironmentVariable($k)) {
    $psi.EnvironmentVariables[$k] = [Environment]::GetEnvironmentVariable($k)
  }
}
$app = [System.Diagnostics.Process]::Start($psi)
$appStdoutPath = Join-Path $Diag 'app.stdout.log'
# stdout drains to memory (flushed at exit); stderr is drained line-by-line
# into $AppLog so the mark-wait loop and frame-event greps see live output.
$appOutTask = $app.StandardOutput.ReadToEndAsync()
$script:appErrRead = $app.StandardError.ReadLineAsync()
function Sync-AppLog {
  if (-not $app -or -not $script:appErrRead) { return }
  while ($script:appErrRead.IsCompleted -and -not $script:appErrRead.IsFaulted) {
    $line = $script:appErrRead.Result
    if ($null -eq $line) { break }
    [IO.File]::AppendAllText($AppLog, $line + "`n")
    $script:appErrRead = $app.StandardError.ReadLineAsync()
  }
}
Note "app launched pid=$($app.Id) captureId=$CaptureId"
$results.pid = $app.Id

# Wait for first frame (same ordered-mark contract as the CI smoke).
$deadline = (Get-Date).AddSeconds($StartupDeadlineSeconds)
$marks = @()
$firstFrame = $false
while ((Get-Date) -lt $deadline) {
  Sync-AppLog
  $rawLog = Get-Content $AppLog -Raw -ErrorAction SilentlyContinue
  if ($rawLog) {
    $marks = [regex]::Matches($rawLog, '"stage":"startup\.([^"]+)"') |
      ForEach-Object { $_.Groups[1].Value }
    if ($marks -contains 'view_firstFrame') { $firstFrame = $true; break }
  }
  if ($app.HasExited) { break }
  Start-Sleep -Milliseconds 500
}
if (-not $firstFrame) { Fail "app did not reach view_firstFrame; marks=[$($marks -join ',')] log=$AppLog" }
Note "startup marks: $($marks -join ',')"

# Wait for paint/surface readiness markers (bounded).
$readyDeadline = (Get-Date).AddSeconds(30)
while ((Get-Date) -lt $readyDeadline -and
       (-not (Test-Path $ReadyFile) -or -not (Test-Path $SurfaceReadyFile))) {
  Sync-AppLog
  if ($app.HasExited) { break }
  Start-Sleep -Milliseconds 300
}
Start-Sleep -Seconds $SettleSeconds
if ($app.HasExited) { Fail "app exited during settle (rc=$($app.ExitCode))" }

# Locate the window.
$hwnd = [IntPtr]::Zero
for ($i = 0; $i -lt 40 -and $hwnd -eq [IntPtr]::Zero; $i++) {
  $hwnd = [Cap32]::FindWindowByPid([uint32]$app.Id)
  if ($hwnd -eq [IntPtr]::Zero) { $hwnd = $app.MainWindowHandle }
  if ($hwnd -eq [IntPtr]::Zero) { Start-Sleep -Milliseconds 500 }
}
if ($hwnd -eq [IntPtr]::Zero) { Fail "no visible window for pid $($app.Id)" }
Note "window hwnd=$hwnd"

function Set-ClientSize([IntPtr]$h, [int]$w, [int]$hgt) {
  # Resize so the CLIENT area matches w x h exactly: measure the current
  # client, then adjust the window rect by the delta.
  $ci = Get-ClientRectInfo $h
  $wr = New-Object Cap32+RECT; [Cap32]::GetWindowRect($h, [ref]$wr) | Out-Null
  $dw = $w - $ci.w; $dh = $hgt - $ci.h
  $newW = ($wr.Right - $wr.Left) + $dw
  $newH = ($wr.Bottom - $wr.Top) + $dh
  # SWP_NOZORDER|SWP_NOACTIVATE — size only, keep z-order and focus.
  [Cap32]::SetWindowPos($h, [IntPtr]::Zero, $wr.Left, $wr.Top, $newW, $newH, 0x0012) | Out-Null
  Start-Sleep -Milliseconds 400
}

function Invoke-ObservationTool([string[]]$AllArgs) {
  # Process-based invocation: native stderr must never become a
  # terminating NativeCommandError under $ErrorActionPreference=Stop.
  $psi = New-Object System.Diagnostics.ProcessStartInfo
  $psi.FileName = $BunExe
  $psi.Arguments = (($AllArgs | ForEach-Object {
    if ($_ -match '[\s"]') { '"' + ($_ -replace '"', '\"') + '"' } else { $_ }
  }) -join ' ')
  $psi.UseShellExecute = $false
  $psi.RedirectStandardOutput = $true
  $psi.RedirectStandardError = $true
  foreach ($k in @('PATH', 'SYSTEMROOT', 'TEMP', 'TMP', 'USERPROFILE', 'APPDATA',
                  'LOCALAPPDATA', 'SYSTEMDRIVE', 'COMSPEC', 'PATHEXT', 'OS', 'NUMBER_OF_PROCESSORS')) {
    $v = [Environment]::GetEnvironmentVariable($k)
    if ($v) { $psi.EnvironmentVariables[$k] = $v }
  }
  # Fixture env so `herdr --session <name>` resolves the isolated session
  # dirs instead of the user's real herdr config.
  foreach ($k in $fixtureEnv.Keys) { $psi.EnvironmentVariables[$k] = $fixtureEnv[$k] }
  $psi.EnvironmentVariables['HERDR_SOCKET'] = $SockPath
  if (-not (Test-Path -LiteralPath $BunExe)) {
    # mise can garbage-collect an install between resolution and use.
    $BunExe = Resolve-BunExe
    if (-not $BunExe) { Fail "bun.exe vanished and no mise bun install found" }
    $psi.FileName = $BunExe
  }
  try {
    $p = [System.Diagnostics.Process]::Start($psi)
  } catch {
    Fail "observation tool spawn failed for '$($psi.FileName)' args='$($psi.Arguments)': $_"
  }
  $o = $p.StandardOutput.ReadToEndAsync()
  $e = $p.StandardError.ReadToEndAsync()
  $p.WaitForExit(120000) | Out-Null
  if (-not $p.HasExited) {
    try { $p.Kill() } catch {}
    return @{ Out = ''; Err = 'timeout'; Code = -1 }
  }
  [Threading.Tasks.Task]::WaitAll(@($o, $e), 5000) | Out-Null
  return @{ Out = $o.Result; Err = $e.Result; Code = $p.ExitCode }
}

function Invoke-ModeCapture([string]$Mode) {
  switch ($Mode) {
    'windowed' {
      [Cap32]::ShowWindow($hwnd, 9) | Out-Null  # SW_RESTORE
      Start-Sleep -Milliseconds 400
      Set-ClientSize $hwnd ([int]$ClientWidth) ([int]$ClientHeight)
      # Park at a deterministic position (top-left area of the desktop).
      $wr = New-Object Cap32+RECT; [Cap32]::GetWindowRect($hwnd, [ref]$wr) | Out-Null
      [Cap32]::SetWindowPos($hwnd, [IntPtr]::Zero, 80, 60, 0, 0, 0x0001 -bor 0x0002 -bor 0x0010) | Out-Null
      Start-Sleep -Milliseconds 400
    }
    'maximized' {
      [Cap32]::ShowWindow($hwnd, 3) | Out-Null  # SW_MAXIMIZE
      Start-Sleep -Milliseconds 800
    }
    'fullscreen' {
      Fail "fullscreen mode requires a product fullscreen trigger; none exists on Windows yet (see #1630)"
    }
    default { Fail "unknown mode: $Mode" }
  }
  Start-Sleep -Seconds $SettleSeconds
  if ($app.HasExited) { Fail "app exited while preparing mode $Mode" }
  # Raise before sampling so `active` reflects a best-effort foreground.
  Set-AppForeground $hwnd | Out-Null
  Start-Sleep -Milliseconds 400
  $fg = [Cap32]::GetForegroundWindow()
  if ($fg -ne $hwnd) { Note "mode=$Mode window did not take foreground (fg=$fg)" }

  $modeDir = Join-Path $OutDir $Mode
  New-Item -ItemType Directory -Path $modeDir -Force | Out-Null
  $png = Join-Path $modeDir 'window.png'

  # Frame-event window: capture_frame events bookending this mode's shot.
  # The app writes them to <config>/logs/hoxay-cpui.log (log_record), not stderr.
  $frameBefore = Join-Path $modeDir 'frame-before.jsonl'
  $frameAfter = Join-Path $modeDir 'frame-after.jsonl'
  $appFrameLog = Join-Path $AppConfig 'logs\hoxay-cpui.log'
  Select-String -Path $appFrameLog -Pattern $CaptureId -ErrorAction SilentlyContinue |
    ForEach-Object { $_.Line } | Set-Content $frameBefore
  if (-not (Test-Path $frameBefore)) { '' | Set-Content $frameBefore }

  $fixtureBefore = Join-Path $modeDir 'fixture-before.json'
  $fixtureAfter = Join-Path $modeDir 'fixture-after.json'

  # Fixture snapshot before (through the same observation CLI the verdict uses).
  $obsTool = if ($RepoDir) { Join-Path $RepoDir 'scripts\visual\capture\observation.ts' } else { $null }
  $fixtureDigest = $null
  if ($obsTool -and (Test-Path $obsTool)) {
    $fb = Invoke-ObservationTool (@($obsTool, 'fixture', $SockPath, $Session, $HerdrExe))
    if ($fb.Code -eq 0) { $fb.Out | Set-Content $fixtureBefore -Encoding UTF8; $fixtureDigest = $true }
    else { Note "fixture snapshot before failed for $Mode (exit $($fb.Code))" }
  } else {
    Note "RepoDir/capture/observation.ts unavailable — fixture digest skipped for $Mode"
    Invoke-Herdr @('api', 'snapshot') | Set-Content $fixtureBefore -Encoding UTF8
  }

  $sampleBefore = Get-WindowSample $hwnd ([uint32]$app.Id)
  $route = Save-ClientCapture $hwnd $png
  $sampleAfter = Get-WindowSample $hwnd ([uint32]$app.Id)
  Note "mode=$Mode route=$route client=$($sampleAfter.width)x$($sampleAfter.height) present=$($sampleAfter.onscreen) active=$($sampleAfter.active)"

  Select-String -Path $appFrameLog -Pattern $CaptureId -ErrorAction SilentlyContinue |
    ForEach-Object { $_.Line } | Set-Content $frameAfter
  if (-not (Test-Path $frameAfter)) { '' | Set-Content $frameAfter }

  if ($obsTool -and (Test-Path $obsTool)) {
    $fa = Invoke-ObservationTool (@($obsTool, 'fixture', $SockPath, $Session, $HerdrExe))
    if ($fa.Code -eq 0) { $fa.Out | Set-Content $fixtureAfter -Encoding UTF8 }
    else { Note "fixture snapshot after failed for $Mode (exit $($fa.Code))" }
  } else {
    Invoke-Herdr @('api', 'snapshot') | Set-Content $fixtureAfter -Encoding UTF8
  }

  # Window samples in the shape observeCapture consumes.
  $samples = @{
    before = @{ width = $sampleBefore.width; height = $sampleBefore.height;
                onscreen = $sampleBefore.onscreen; active = $sampleBefore.active }
    after  = @{ width = $sampleAfter.width;  height = $sampleAfter.height;
                onscreen = $sampleAfter.onscreen;  active = $sampleAfter.active }
  }
  $samplesPath = Join-Path $modeDir 'window-samples.json'
  $samples | ConvertTo-Json -Depth 5 | Set-Content $samplesPath -Encoding UTF8

  if ($obsTool -and (Test-Path $obsTool) -and (Test-Path $fixtureBefore) -and (Test-Path $fixtureAfter)) {
    $side = Invoke-ObservationTool (@($obsTool, $png, $appDiag, $samplesPath, $Session,
      $fixtureBefore, $fixtureAfter, $CaptureId, "$($app.Id)",
      $frameBefore, $frameAfter, 'scripts/visual/capture/windows.ps1'))
    if ($side.Code -ne 0) { Fail "observation.ts failed for $Mode (exit $($side.Code)): $($side.Err)" }
    Note "sidecar written: $png.json"
  } else {
    Note "observation sidecar skipped for $Mode (missing repo tool or fixture snapshots)"
  }
  return $png
}

  foreach ($m in ($Modes -split ',')) {
    $m = $m.Trim()
    if (-not $m) { continue }
    $results.modes[$m] = Invoke-ModeCapture $m
    Note "captured mode=$m -> $($results.modes[$m])"
  }
} finally {
  # Teardown: close the app, stop the fixture server, keep profile on failure.
  try {
    Sync-AppLog
    if ($app -and -not $app.HasExited) {
      $app.CloseMainWindow() | Out-Null
      if (-not $app.WaitForExit(10000)) { $app.Kill() }
    }
    Sync-AppLog
    if ($appOutTask -and $appOutTask.IsCompleted) {
      [IO.File]::WriteAllText($appStdoutPath, $appOutTask.Result)
    }
  } catch { Note "app teardown: $_" }
  try {
    if (-not $KeepFixture) {
      Invoke-Herdr @('server', 'stop') 2>$null | Out-Null
      if (-not $server.Process.WaitForExit(10000)) { try { $server.Process.Kill() } catch {} }
    } else {
      Note "fixture kept running: session=$Session sock=$SockPath"
    }
    Flush-HerdrLogs $server
  } catch { Note "fixture teardown: $_" }
  $resultPath = Join-Path $OutDir 'result.json'
  $results.notes = $script:Notes
  $results | ConvertTo-Json -Depth 6 | Set-Content $resultPath -Encoding UTF8
  Write-Host "result: $resultPath"
}
