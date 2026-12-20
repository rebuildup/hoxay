# CPUI Windows L1a interactive verification (issue #938).
# Runs INSIDE the interactive session (scheduled task /it or console).
# Launches hoxay-cpui.exe with an isolated profile, asserts the window
# chrome contract (HiddenOverlay: no WS_CAPTION, thick frame kept, DWM
# colors, app-drawn caption buttons), then exercises caption ops, drag
# regions and zoom, writing a JSON evidence record.
#
# Usage: powershell -NoProfile -ExecutionPolicy Bypass -File cpui-windows-verify.ps1
#        [-ExePath C:\path\hoxay-cpui.exe] [-OutFile out.json] [-SkipInteractive]
param(
  [string]$ExePath = "",
  [string]$OutFile = "",
  [switch]$SkipInteractive
)

$ErrorActionPreference = "Continue"
if (-not $ExePath) { $ExePath = Join-Path $PSScriptRoot "hoxay-cpui.exe" }
if (-not $OutFile) { $OutFile = Join-Path $PSScriptRoot "verify.json" }

$results = [ordered]@{ checks = @(); notes = @() }
function Check {
  param([string]$Name, $Ok, [string]$Detail)
  $script:results.checks += [ordered]@{ name = $Name; ok = [bool]$Ok; detail = "$Detail" }
  Write-Host ("{0} {1} :: {2}" -f ($(if ($Ok) {"PASS"} else {"FAIL"})), $Name, $Detail)
}
function Note($m) { $script:results.notes += "$m"; Write-Host "note: $m" }

Add-Type -AssemblyName System.Drawing
Add-Type @"
using System;
using System.Text;
using System.Runtime.InteropServices;
using System.Collections.Generic;
public class Win32 {
  public delegate bool EnumWindowsProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumWindowsProc cb, IntPtr l);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern int GetWindowLong(IntPtr h, int i);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int c);
  [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr h);
  [DllImport("user32.dll")] public static extern bool IsZoomed(IntPtr h);
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, uint dx, uint dy, uint d, IntPtr e);
  [DllImport("dwmapi.dll")] public static extern int DwmGetWindowAttribute(IntPtr h, int a, out int v, int s);
  [DllImport("dwmapi.dll")] public static extern int DwmGetWindowAttribute(IntPtr h, int a, out uint c, int s);
  [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr h, ref POINT p);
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
}
"@

# ---- launch -------------------------------------------------------------
$profile = Join-Path $env:TEMP ("cpui-verify-" + [guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $profile -Force | Out-Null
$env:HERDR_T3_CONFIG_DIR = "$profile\config"
$errLog = "$profile\stderr.log"
$outLog = "$profile\stdout.log"
$exe = (Resolve-Path $ExePath).Path
$proc = Start-Process -FilePath $exe -RedirectStandardError $errLog -RedirectStandardOutput $outLog -PassThru
Check "launch" ($null -ne $proc) "pid=$($proc.Id) exe=$exe"

# wait for first frame mark (same contract as CI smoke)
$deadline = (Get-Date).AddSeconds(90)
$marks = @()
while ((Get-Date) -lt $deadline) {
  if (Test-Path $errLog) {
    $marks = [regex]::Matches((Get-Content $errLog -Raw), '"stage":"startup\.([^"]+)"') | ForEach-Object { $_.Groups[1].Value }
    if ($marks -contains "view_firstFrame") { break }
  }
  if ($proc.HasExited) { break }
  Start-Sleep -Milliseconds 500
}
$results.stage = $marks
Check "startup_marks" (($marks -contains "app_init") -and ($marks -contains "window_open") -and ($marks -contains "view_firstFrame")) "marks=[$($marks -join ',')]"
$scaleLine = (Get-Content $errLog -ErrorAction SilentlyContinue | Select-String 'window_scale=' | Select-Object -First 1)
$scaleOk = $false
if ($scaleLine -match 'window_scale=([0-9.]+)') { $scaleOk = ([double]$Matches[1] -gt 0) }
Check "window_scale" $scaleOk "$scaleLine"

Start-Sleep -Seconds 3  # let bridge/UI settle
if ($proc.HasExited) { Check "process_alive" $false "exited early rc=$($proc.ExitCode)"; try { Remove-Item -Recurse -Force $profile -ErrorAction Stop } catch {}; $results | ConvertTo-Json -Depth 6 | Set-Content $OutFile; exit 1 }
Check "process_alive" $true "pid=$($proc.Id)"

# ---- window chrome contract --------------------------------------------
$hwnd = $proc.MainWindowHandle
if ($hwnd -eq [IntPtr]::Zero) {
  for ($i = 0; $i -lt 20 -and $hwnd -eq [IntPtr]::Zero; $i++) {
    Start-Sleep -Milliseconds 500
    $hwnd = [Win32]::FindWindowByPid([uint32]$proc.Id)
    if ($hwnd -eq [IntPtr]::Zero) { $hwnd = $proc.MainWindowHandle }
  }
}
Check "window_handle" ($hwnd -ne [IntPtr]::Zero) "hwnd=$hwnd"
if ($hwnd -ne [IntPtr]::Zero) {
  # Read-only contract (issue #1233): -SkipInteractive must not change
  # the foreground window or inject input — every check below this point
  # uses Get*/Enum*/Dwm* queries only.
  if (-not $SkipInteractive) {
    [Win32]::SetForegroundWindow($hwnd) | Out-Null
    Start-Sleep -Milliseconds 500
  }
  $style = [Win32]::GetWindowLong($hwnd, -16)   # GWL_STYLE
  $exStyle = [Win32]::GetWindowLong($hwnd, -20) # GWL_EXSTYLE
  $WS_CAPTION = 0x00C00000; $WS_THICKFRAME = 0x00040000; $WS_MINIMIZEBOX=0x00020000; $WS_MAXIMIZEBOX=0x00010000; $WS_SYSMENU=0x00080000
  # Post-#1046 contract: the WM_NCCALCSIZE subclass returns the window
  # rect as the client rect (zero non-client area), so WS_CAPTION bits
  # legitimately remain set — they only keep the DWM frame/shadow.
  # The real assertion is "no caption inset": client origin == window
  # origin. Style bits are reported for evidence only.
  $cr = New-Object Win32+RECT; [Win32]::GetClientRect($hwnd, [ref]$cr) | Out-Null
  $cp = New-Object Win32+POINT; $cp.X = 0; $cp.Y = 0
  [Win32]::ClientToScreen($hwnd, [ref]$cp) | Out-Null
  $wr = New-Object Win32+RECT; [Win32]::GetWindowRect($hwnd, [ref]$wr) | Out-Null
  $insetX = [Math]::Abs($cp.X - $wr.Left); $insetY = [Math]::Abs($cp.Y - $wr.Top)
  Check "no_caption_inset" (($insetX -le 2) -and ($insetY -le 2)) ("clientOrigin=({0},{1}) windowOrigin=({2},{3}) style=0x{4:X8}" -f $cp.X, $cp.Y, $wr.Left, $wr.Top, $style)
  Check "thick_frame_kept" (($style -band $WS_THICKFRAME) -ne 0) ("style=0x{0:X8}" -f $style)
  Check "minmax_sysmenu" ((($style -band ($WS_MINIMIZEBOX -bor $WS_MAXIMIZEBOX -bor $WS_SYSMENU)) -eq ($WS_MINIMIZEBOX -bor $WS_MAXIMIZEBOX -bor $WS_SYSMENU))) ("style=0x{0:X8}" -f $style)
  $dark = 0; $r1 = [Win32]::DwmGetWindowAttribute($hwnd, 20, [ref]$dark, 4)
  Check "dwm_immersive_dark" ($r1 -eq 0 -and $dark -eq 1) ("attr20=$dark hr=0x{0:X8}" -f $r1)
  $capColor = 0; [Win32]::DwmGetWindowAttribute($hwnd, 35, [ref]$capColor, 4) | Out-Null
  $txtColor = 0; [Win32]::DwmGetWindowAttribute($hwnd, 36, [ref]$txtColor, 4) | Out-Null
  Note ("dwm caption_color=0x{0:X8} text_color=0x{1:X8}" -f $capColor, $txtColor)
  $r0 = New-Object Win32+RECT; [Win32]::GetWindowRect($hwnd, [ref]$r0) | Out-Null
  $script:winRect0 = $r0
  Note ("window rect: {0},{1} {2}x{3}" -f $r0.Left, $r0.Top, ($r0.Right-$r0.Left), ($r0.Bottom-$r0.Top))
}

# ---- interactive ops -----------------------------------------------------
if (-not $SkipInteractive -and $hwnd -ne [IntPtr]::Zero) {
  function CurrentRect { $x = New-Object Win32+RECT; [Win32]::GetWindowRect($hwnd, [ref]$x) | Out-Null; return $x }
  function CurrentClientRect {
    # The caption band lives in CLIENT coordinates — when maximized the
    # NCCALCSIZE clamp makes client origin != window origin, so button
    # hit-points must come from the client rect, not the window rect.
    $cr = New-Object Win32+RECT; [Win32]::GetClientRect($hwnd, [ref]$cr) | Out-Null
    $cp = New-Object Win32+POINT; $cp.X = 0; $cp.Y = 0
    [Win32]::ClientToScreen($hwnd, [ref]$cp) | Out-Null
    return [pscustomobject]@{ Left=$cp.X; Top=$cp.Y; Right=$cp.X + $cr.Right; Bottom=$cp.Y + $cr.Bottom }
  }
  function CaptionPoints($rect) {
    # caption buttons: 44x32 each at the band's right edge inside
    # px(12) padding, order Minimize, ToggleMaximize, Close
    # left-to-right (shell.rs caption_buttons). Band is 52px tall,
    # button vertically centered -> center Y = Top + 26.
    [pscustomobject]@{
      Y = $rect.Top + 26
      CloseX = $rect.Right - 34
      MaxX = $rect.Right - 78
      MinX = $rect.Right - 122
    }
  }
  function ClickAt($x, $y) {
    [Win32]::SetCursorPos($x, $y) | Out-Null; Start-Sleep -Milliseconds 120
    [Win32]::mouse_event(0x0002, 0, 0, 0, [IntPtr]::Zero)  # LEFTDOWN
    Start-Sleep -Milliseconds 60
    [Win32]::mouse_event(0x0004, 0, 0, 0, [IntPtr]::Zero)  # LEFTUP
    Start-Sleep -Milliseconds 300
  }
  function DragFrom($sx, $sy, $dx, $dy) {
    [Win32]::SetCursorPos($sx, $sy) | Out-Null; Start-Sleep -Milliseconds 150
    [Win32]::mouse_event(0x0002, 0, 0, 0, [IntPtr]::Zero)
    for ($i = 0; $i -lt 10; $i++) { [Win32]::SetCursorPos($sx + [int]($dx*($i+1)/10), $sy + [int]($dy*($i+1)/10)) | Out-Null; Start-Sleep -Milliseconds 40 }
    [Win32]::mouse_event(0x0004, 0, 0, 0, [IntPtr]::Zero)
    Start-Sleep -Milliseconds 600
  }
  $r = CurrentClientRect
  $p = CaptionPoints $r
  ClickAt $p.MaxX $p.Y
  Start-Sleep -Milliseconds 800
  $isZoomed = [Win32]::IsZoomed($hwnd)
  Check "caption_maximize" $isZoomed "IsZoomed=$isZoomed after click at $($p.MaxX),$($p.Y)"
  # The band moves with the client rect — recompute points for the
  # now-maximized client area before clicking restore.
  $rz = CurrentClientRect
  $pz = CaptionPoints $rz
  ClickAt $pz.MaxX $pz.Y  # restore
  # Wait for the zoom animation to fully settle AND the window rect to
  # stop changing before sampling button points — a mid-animation
  # client rect yields clicks that land above the restored window.
  $settled = $false
  for ($i = 0; $i -lt 20; $i++) {
    Start-Sleep -Milliseconds 250
    $a = CurrentRect; Start-Sleep -Milliseconds 120; $b = CurrentRect
    if ((-not [Win32]::IsZoomed($hwnd)) -and $a.Left -eq $b.Left -and $a.Top -eq $b.Top -and $a.Right -eq $b.Right -and $a.Bottom -eq $b.Bottom) { $settled = $true; break }
  }
  Check "caption_restore" ((-not [Win32]::IsZoomed($hwnd)) -and $settled) "IsZoomed=$([Win32]::IsZoomed($hwnd)) settled=$settled after click at $($pz.MaxX),$($pz.Y) clientRect=($($rz.Left),$($rz.Top) $($rz.Right-$rz.Left)x$($rz.Bottom-$rz.Top))"
  $rn = CurrentClientRect
  $pn = CaptionPoints $rn
  ClickAt $pn.MinX $pn.Y
  Start-Sleep -Milliseconds 800
  Check "caption_minimize" ([Win32]::IsIconic($hwnd)) "IsIconic=$([Win32]::IsIconic($hwnd))"
  [Win32]::ShowWindow($hwnd, 9) | Out-Null  # SW_RESTORE
  Start-Sleep -Milliseconds 800
  # settle after restore-from-minimize before sampling drag points
  for ($i = 0; $i -lt 10; $i++) {
    $a = CurrentRect; Start-Sleep -Milliseconds 150; $b = CurrentRect
    if ($a.Left -eq $b.Left -and $a.Top -eq $b.Top) { break }
  }
  # drag region: press inside the 52px header band on non-interactive
  # chrome. Candidate points sweep left-to-right; the first that moves
  # the window proves the app-drag path (a press on a tab pill would
  # only focus it). The band starts at the window's top edge now that
  # the caption inset is gone.
  $dragOk = $false; $dragDetail = "no attempt"
  $r0 = CurrentClientRect
  Note ("drag probe rect: {0},{1} {2}x{3}" -f $r0.Left, $r0.Top, ($r0.Right-$r0.Left), ($r0.Bottom-$r0.Top))
  $probeMidX = [int](($r0.Left + $r0.Right) / 2) - 300
  $probePoints = @(
    [int]($r0.Left + 130),   # sidebar brand header ("hoxay" row)
    [int]($r0.Left + 320),   # workspace breadcrumb zone
    $probeMidX
  )
  Note ("drag probe points: $($probePoints -join ',')")
  foreach ($sx in $probePoints) {
    $sy = $r0.Top + 26
    $before = CurrentRect
    DragFrom $sx $sy 120 80
    $after = CurrentRect
    if (([Math]::Abs($after.Left - $before.Left) -gt 40) -or ([Math]::Abs($after.Top - $before.Top) -gt 20)) {
      $dragOk = $true
      $dragDetail = "moved from press ($sx,$sy): {$($before.Left),$($before.Top)} -> {$($after.Left),$($after.Top)}"
      break
    }
    $dragDetail = "press ($sx,$sy) no move: {$($after.Left),$($after.Top)}"
    Note "drag attempt ($sx,$sy): $dragDetail"
  }
  Check "drag_region_move" $dragOk $dragDetail
}

# ---- teardown -------------------------------------------------------------
if (-not $proc.HasExited) { Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue }
Start-Sleep -Milliseconds 500
# temp profile residue check (#1308): the isolated config dir must not
# survive the run.
try { Remove-Item -Recurse -Force $profile -ErrorAction Stop } catch { Note "profile cleanup: $_" }
Check "profile_removed" (-not (Test-Path $profile)) "profile=$profile"
$results | ConvertTo-Json -Depth 6 | Set-Content $OutFile
$failed = @($results.checks | Where-Object { -not $_.ok })
Write-Host ("verify done: {0} checks, {1} failed -> {2}" -f $results.checks.Count, $failed.Count, $OutFile)
exit $(if ($failed.Count -gt 0) { 1 } else { 0 })
