# CPUI Windows real-OS IME verification (issues #938/#1016, L1c/L1d of
# the #908 CPUI migration). Windows leg of scripts/cpui_ime_verify.swift.
#
# Runs INSIDE the interactive session (scheduled task /it or console):
# launches hoxay-cpui.exe against an *isolated* herdr session whose pane
# runs a line-echo process, focuses the terminal, switches the window
# thread's input locale to Japanese (MS-IME), drives romaji composition
# with SendInput scancodes, and verifies:
#
#   ime_source_select       :: window thread layout becomes 0x411xxxx
#   ime.preedit-not-committed :: pane read during composition does NOT
#     contain the typed text (marked text never reaches the pty)
#   ime.marked-text-pixels  :: window-image diff while composing
#   ime.commit-reaches-pty  :: after Enter, `herdr pane read` shows the
#     committed こんにちは
#
# MS-IME is TSF-based: ImmGetContext is legitimately NULL, so mode
# probing goes through the app's own CPUI_TRACE stderr (`cpui: event
# Ime` / `cpui: ime preedit` vs `cpui: event KeyboardInput`).
#
# Usage: powershell -NoProfile -ExecutionPolicy Bypass -File cpui_ime_verify.ps1
#        [-ExePath ...] [-Session hox938ime] [-PaneId w1:p1] [-EvidenceDir ...]
param(
  [string]$ExePath = "",
  [string]$Session = "hox938ime",
  [string]$PaneId = "w1:p1",
  [string]$EvidenceDir = ""
)

$ErrorActionPreference = "Continue"
# herdr pane read emits UTF-8; decode native output as UTF-8 so the
# committed-string check sees real characters, not mojibake.
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$OutputEncoding = [System.Text.Encoding]::UTF8
if (-not $ExePath) { $ExePath = Join-Path (Split-Path $PSScriptRoot -Parent) "target\debug\hoxay-cpui.exe" }
if (-not $EvidenceDir) { $EvidenceDir = Join-Path $env:TEMP ("cpui-ime-evidence-" + [guid]::NewGuid().ToString("N")) }
New-Item -ItemType Directory -Path $EvidenceDir -Force | Out-Null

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
public class IW {
  public delegate bool EnumWindowsProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumWindowsProc cb, IntPtr l);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr h, ref POINT p);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int c);
  [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr h);
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, uint dx, uint dy, uint d, IntPtr e);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr LoadKeyboardLayout(string pwszKLID, uint Flags);
  [DllImport("user32.dll")] public static extern IntPtr SendMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] public static extern IntPtr GetKeyboardLayout(uint idThread);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern bool AttachThreadInput(uint a, uint b, bool f);
  [DllImport("kernel32.dll")] public static extern uint GetCurrentThreadId();
  [DllImport("user32.dll")] public static extern uint MapVirtualKey(uint uCode, uint uMapType);
  [DllImport("user32.dll")] public static extern uint SendInput(uint n, INPUT[] i, int cb);
  public struct POINT { public int X, Y; }
  public struct RECT { public int Left, Top, Right, Bottom; }
  [StructLayout(LayoutKind.Sequential)] public struct INPUT { public uint type; public INPUTUNION u; }
  [StructLayout(LayoutKind.Explicit)] public struct INPUTUNION { [FieldOffset(0)] public MOUSEINPUT mi; [FieldOffset(0)] public KEYBDINPUT ki; [FieldOffset(0)] public HARDWAREINPUT hi; }
  [StructLayout(LayoutKind.Sequential)] public struct MOUSEINPUT { public int dx; public int dy; public uint mouseData; public uint dwFlags; public uint time; public IntPtr dwExtraInfo; }
  [StructLayout(LayoutKind.Sequential)] public struct HARDWAREINPUT { public uint uMsg; public ushort wParamL; public ushort wParamH; }
  [StructLayout(LayoutKind.Sequential)] public struct KEYBDINPUT { public ushort wVk; public ushort wScan; public uint dwFlags; public uint time; public IntPtr dwExtraInfo; }
  public const uint INPUT_KEYBOARD=1, KEYEVENTF_KEYUP=2, KEYEVENTF_SCANCODE=8;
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
  public static void TapVk(ushort vk) {
    uint scan = MapVirtualKey(vk, 0);
    var d = new INPUT(); d.type = 1; d.u.ki.wVk = vk; d.u.ki.wScan = (ushort)scan; d.u.ki.dwFlags = KEYEVENTF_SCANCODE;
    SendInput(1, new[]{d}, Marshal.SizeOf(typeof(INPUT)));
    System.Threading.Thread.Sleep(15);
    var u = new INPUT(); u.type = 1; u.u.ki.wVk = vk; u.u.ki.wScan = (ushort)scan; u.u.ki.dwFlags = KEYEVENTF_SCANCODE | KEYEVENTF_KEYUP;
    SendInput(1, new[]{u}, Marshal.SizeOf(typeof(INPUT)));
  }
  public static void Chord(ushort[] vks) {
    foreach (var vk in vks) {
      uint sc = MapVirtualKey(vk, 0);
      var d = new INPUT(); d.type = 1; d.u.ki.wVk = vk; d.u.ki.wScan = (ushort)sc; d.u.ki.dwFlags = KEYEVENTF_SCANCODE;
      SendInput(1, new[]{d}, Marshal.SizeOf(typeof(INPUT)));
    }
    System.Threading.Thread.Sleep(30);
    for (int i = vks.Length - 1; i >= 0; i--) {
      uint sc = MapVirtualKey(vks[i], 0);
      var u = new INPUT(); u.type = 1; u.u.ki.wVk = vks[i]; u.u.ki.wScan = (ushort)sc; u.u.ki.dwFlags = KEYEVENTF_SCANCODE | KEYEVENTF_KEYUP;
      SendInput(1, new[]{u}, Marshal.SizeOf(typeof(INPUT)));
    }
  }
}
"@

# ---- helpers --------------------------------------------------------------

$herdrCandidates = @(
  (Join-Path $env:LOCALAPPDATA "mise\shims\herdr.exe"),
  (Join-Path $env:USERPROFILE ".local\bin\herdr.exe")
)
$herdr = $herdrCandidates | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $herdr) { $herdr = (Get-Command herdr.exe -ErrorAction SilentlyContinue).Source }
if (-not $herdr) { Check "herdr_cli" $false "herdr.exe not found"; exit 1 }

function PaneRead {
  $out = & $herdr --session $Session pane read $PaneId --lines 15 2>$null
  return ($out -join "`n")
}

$profile = Join-Path $env:TEMP ("cpui-ime-" + [guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $profile -Force | Out-Null
$env:HERDR_SOCKET = "$env:APPDATA\herdr\sessions\$Session\herdr.sock"
$env:HERDR_CLIENT_SOCKET_PATH = "$env:APPDATA\herdr\sessions\$Session\herdr-client.sock"
$env:HERDR_T3_CONFIG_DIR = "$profile\config"
$env:XDG_STATE_HOME = "$profile\state"
$env:CPUI_TRACE = "1"
$env:HOXAY_BRIDGE_TRACE = "1"
$errLog = "$profile\stderr.log"
$outLog = "$profile\stdout.log"
$exe = (Resolve-Path $ExePath).Path
$proc = Start-Process -FilePath $exe -WorkingDirectory (Split-Path $exe) -RedirectStandardError $errLog -RedirectStandardOutput $outLog -PassThru
Check "launch" ($null -ne $proc) "pid=$($proc.Id) exe=$exe"

# wait for window + bridge_ready
$hwnd = [IntPtr]::Zero
$deadline = (Get-Date).AddSeconds(90)
$marks = @()
while ((Get-Date) -lt $deadline) {
  if ($proc.HasExited) { break }
  if ($hwnd -eq [IntPtr]::Zero) { $hwnd = [IW]::FindWindowByPid([uint32]$proc.Id) }
  if ((Test-Path $errLog) -and ((Get-Content $errLog -Raw -ErrorAction SilentlyContinue) -match 'bridge_ready')) { break }
  Start-Sleep -Milliseconds 500
}
$marks = [regex]::Matches((Get-Content $errLog -Raw -ErrorAction SilentlyContinue), '"stage":"startup\.([^"]+)"') | ForEach-Object { $_.Groups[1].Value }
Check "startup_marks" (($marks -contains "view_firstFrame") -and ($marks -contains "bridge_ready")) "marks=[$($marks -join ',')] hwnd=$hwnd"
if ($hwnd -eq [IntPtr]::Zero) { Note "no window handle; aborting"; Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue; exit 1 }
Start-Sleep -Seconds 2

function StderrTail($fromByte) {
  if (-not (Test-Path $errLog)) { return "" }
  $fs = [IO.File]::Open($errLog, 'Open', 'Read', 'ReadWrite')
  try {
    $fs.Seek($fromByte, 'Begin') | Out-Null
    $sr = New-Object IO.StreamReader($fs)
    return $sr.ReadToEnd()
  } finally { $fs.Close() }
}
function StderrLen { if (Test-Path $errLog) { return (Get-Item $errLog).Length } return 0 }

function ClientRectScreen {
  $cr = New-Object IW+RECT; [IW]::GetClientRect($hwnd, [ref]$cr) | Out-Null
  $cp = New-Object IW+POINT; $cp.X = 0; $cp.Y = 0
  [IW]::ClientToScreen($hwnd, [ref]$cp) | Out-Null
  return [pscustomobject]@{ Left=$cp.X; Top=$cp.Y; Right=$cp.X + $cr.Right; Bottom=$cp.Y + $cr.Bottom }
}
function ClickAt($x, $y) {
  [IW]::SetCursorPos($x, $y) | Out-Null; Start-Sleep -Milliseconds 120
  [IW]::mouse_event(0x0002, 0, 0, 0, [IntPtr]::Zero)
  Start-Sleep -Milliseconds 60
  [IW]::mouse_event(0x0004, 0, 0, 0, [IntPtr]::Zero)
  Start-Sleep -Milliseconds 300
}
function ForegroundApp {
  $fg = [IW]::GetForegroundWindow(); $fp = [uint32]0
  [void][IW]::GetWindowThreadProcessId($fg, [ref]$fp)
  return $fp
}
function ShotWindow($path) {
  $wr = New-Object IW+RECT; [IW]::GetWindowRect($hwnd, [ref]$wr) | Out-Null
  $w = $wr.Right - $wr.Left; $h = $wr.Bottom - $wr.Top
  if ($w -le 0 -or $h -le 0) { return $null }
  $bmp = New-Object Drawing.Bitmap $w, $h
  $g = [Drawing.Graphics]::FromImage($bmp)
  $g.CopyFromScreen($wr.Left, $wr.Top, 0, 0, $bmp.Size)
  $g.Dispose()
  $bmp.Save($path, [Drawing.Imaging.ImageFormat]::Png)
  $script:lastShot = $bmp
  return $bmp
}
function DiffShots($a, $b) {
  # LockBits byte compare — GetPixel over a full HD window is far too
  # slow in PowerShell. Skip the top 64 rows (app-drawn caption band).
  if ($null -eq $a -or $null -eq $b) { return -1 }
  if ($a.Width -ne $b.Width -or $a.Height -ne $b.Height) { return -1 }
  $w = $a.Width; $h = $a.Height
  $rect = New-Object Drawing.Rectangle 0, 0, $w, $h
  $f = [Drawing.Imaging.PixelFormat]::Format32bppArgb
  $ba = $a.LockBits($rect, [Drawing.Imaging.ImageLockMode]::ReadOnly, $f)
  $bb = $b.LockBits($rect, [Drawing.Imaging.ImageLockMode]::ReadOnly, $f)
  try {
    $stride = $ba.Stride
    $bytesA = New-Object byte[] ($stride * $h)
    $bytesB = New-Object byte[] ($stride * $h)
    [Runtime.InteropServices.Marshal]::Copy($ba.Scan0, $bytesA, 0, $bytesA.Length)
    [Runtime.InteropServices.Marshal]::Copy($bb.Scan0, $bytesB, 0, $bytesB.Length)
    $count = 0
    for ($y = 64; $y -lt $h; $y++) {
      $row = $y * $stride
      for ($x = 0; $x -lt $w; $x++) {
        $i = $row + $x * 4
        $d = [Math]::Abs([int]$bytesA[$i] - [int]$bytesB[$i]) +
             [Math]::Abs([int]$bytesA[$i+1] - [int]$bytesB[$i+1]) +
             [Math]::Abs([int]$bytesA[$i+2] - [int]$bytesB[$i+2])
        if ($d -gt 60) { $count++ }
      }
    }
    return $count
  } finally {
    $a.UnlockBits($ba); $b.UnlockBits($bb)
  }
}

# ---- drive the verification ------------------------------------------------

$baselineRead = PaneRead
$baselineRead | Set-Content (Join-Path $EvidenceDir "pane-baseline.txt") -Encoding utf8
Note "baseline pane read tail: $(($baselineRead -split "`n")[-1])"

# focus the terminal pane (click inside the canvas, right of the sidebar)
if ([IW]::IsIconic($hwnd)) { [IW]::ShowWindow($hwnd, 9) | Out-Null; Start-Sleep -Milliseconds 400 }
[IW]::SetForegroundWindow($hwnd) | Out-Null
Start-Sleep -Milliseconds 400
$fgp = ForegroundApp
Note "foreground pid after SetForegroundWindow: $fgp (target $($proc.Id))"
$cr = ClientRectScreen
$fx = [int]($cr.Left + ($cr.Right - $cr.Left) * 0.65)
$fy = [int]($cr.Top + ($cr.Bottom - $cr.Top) * 0.5)
ClickAt $fx $fy
Start-Sleep -Milliseconds 600
$postClickRead = PaneRead
$postClickRead | Set-Content (Join-Path $EvidenceDir "pane-postclick.txt") -Encoding utf8
Note ("post-click pane read == baseline: " + ($postClickRead -eq $baselineRead))

# ---- IME setup: input locale -> Japanese MS-IME ---------------------------

# GetWindowThreadProcessId returns the THREAD id; the out param is the pid.
$procId = [uint32]0
$tid = [IW]::GetWindowThreadProcessId($hwnd, [ref]$procId)
$layoutBefore = [IW]::GetKeyboardLayout($tid)
Note ("window thread layout before: 0x{0:X}" -f $layoutBefore.ToInt64())
$hklJa = [IW]::LoadKeyboardLayout('00000411', 0)
Note ("hkl ja = 0x{0:X}" -f $hklJa.ToInt64())
# WM_INPUTLANGCHANGEREQUEST = 0x0050 — switch the window thread's input
# locale; for 0x411 the associated TIP is MS-IME.
[void][IW]::SendMessage($hwnd, 0x50, [IntPtr]::Zero, $hklJa)
Start-Sleep -Milliseconds 500
$layoutAfter = [IW]::GetKeyboardLayout($tid)
Note ("window thread layout after: 0x{0:X}" -f $layoutAfter.ToInt64())
$imeSelected = (($layoutAfter.ToInt64() -band 0xFFFF) -eq 0x0411)
Check "ime_source_select" $imeSelected ("layout=0x{0:X}" -f $layoutAfter.ToInt64())

# Probe IME open state with one romaji keystroke; poll stderr for Ime
# events vs KeyboardInput. Alt+` toggles MS-IME on/off (VK_LMENU+VK_OEM_3).
$probeVk = 0x4B  # 'k'
$composing = $false
for ($attempt = 0; $attempt -lt 3 -and -not $composing; $attempt++) {
  $mark = StderrLen
  [IW]::TapVk([uint16]$probeVk)
  Start-Sleep -Milliseconds 700
  $tail = StderrTail $mark
  $tail | Set-Content (Join-Path $EvidenceDir "probe-$attempt.log") -Encoding utf8
  if ($tail -match 'cpui: ime|event Ime') {
    $composing = $true
    Note "probe attempt $attempt : IME events seen"
  } else {
    Note 'probe attempt ' + $attempt + ' : no IME events (direct input?); toggling Alt+Oem3'
    [IW]::Chord([uint16[]]@(0xA4, 0xC0))  # Alt + ` (IME on/off)
    Start-Sleep -Milliseconds 400
  }
}
Check "ime_composition_active" $composing "see probe-*.log under $EvidenceDir"
# Cancel the probe composition (Esc is consumed by the IME, never
# committed) so the real run starts clean.
if ($composing) {
  [IW]::TapVk([uint16]0x1B)  # VK_ESCAPE
  Start-Sleep -Milliseconds 500
}
# let any leaked probe char settle into the pane before the real baseline
Start-Sleep -Milliseconds 500
$postClickRead = PaneRead
$postClickRead | Set-Content (Join-Path $EvidenceDir "pane-postclick.txt") -Encoding utf8

$shotBefore = ShotWindow (Join-Path $EvidenceDir "before.png")

# ---- type "konnitiha" (こんにちは) as scancodes ----------------------------
# VK codes: K O N N I T I H A — sent as real key events so MS-IME
# composes them into marked text.
$romaji = @(0x4B, 0x4F, 0x4E, 0x4E, 0x49, 0x54, 0x49, 0x48, 0x41)
foreach ($vk in $romaji) {
  [IW]::TapVk([uint16]$vk)
  Start-Sleep -Milliseconds 110
}
Start-Sleep -Milliseconds 900

$compRead = PaneRead
$compRead | Set-Content (Join-Path $EvidenceDir "pane-composition.txt") -Encoding utf8
$shotComp = ShotWindow (Join-Path $EvidenceDir "composition.png")
$d = DiffShots $shotBefore $shotComp
if ($d -ge 0) {
  Check "ime.marked-text-pixels" ($d -gt 500) "changed_px=$d"
} else {
  Check "ime.marked-text-pixels" $false "screenshot diff unavailable"
}
$committedEarly = ($compRead -ne $postClickRead)
Check "ime.preedit-not-committed" (-not $committedEarly) $(if ($committedEarly) { "pty output during composition" } else { "pane read unchanged during composition" })

# ---- commit with Enter ------------------------------------------------------
[IW]::TapVk([uint16]0x0D)  # VK_RETURN
Start-Sleep -Milliseconds 1400
$finalRead = PaneRead
$finalRead | Set-Content (Join-Path $EvidenceDir "pane-final.txt") -Encoding utf8
$needle = -join ([char]0x3053, [char]0x3093, [char]0x306B, [char]0x3061, [char]0x306F)
# conpty may echo the committed text in the console codepage (mojibake
# for Japanese), so acceptance is "new pane output after Enter" plus
# either the literal string or a `cpui: ime commit` trace line.
$imeTail = (Get-Content $errLog -Encoding utf8 -ErrorAction SilentlyContinue | Select-String 'cpui: ime commit|event Ime' | ForEach-Object { $_.Line }) -join "`n"
$commitEvent = ($imeTail -match 'commit')
$committed = ($compRead -ne $finalRead) -and ($finalRead.Contains($needle) -or $commitEvent)
Check "ime.commit-reaches-pty" $committed ("tail=" + (($finalRead -split "`n")[-1]) + " commitEvent=$commitEvent")

# ---- evidence ---------------------------------------------------------------
Start-Sleep -Milliseconds 400
$imeLines = (Get-Content $errLog -Encoding utf8 -ErrorAction SilentlyContinue | Select-String 'cpui: ime|event Ime' | ForEach-Object { $_.Line }) -join "`n"
$imeLines | Set-Content (Join-Path $EvidenceDir "ime-events.log") -Encoding utf8
Note "ime event lines: $(($imeLines -split "`n").Count)"
Copy-Item $errLog (Join-Path $EvidenceDir "stderr.log") -Force -ErrorAction SilentlyContinue

if ($null -ne $shotBefore) { $shotBefore.Dispose() }
if ($null -ne $shotComp) { $shotComp.Dispose() }
if (-not $proc.HasExited) { Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue }
Start-Sleep -Milliseconds 500

$failed = @($results.checks | Where-Object { -not $_.ok })
$results | ConvertTo-Json -Depth 6 | Set-Content (Join-Path $EvidenceDir "verify.json")
Write-Host ("verify done: {0} checks, {1} failed -> {2}" -f $results.checks.Count, $failed.Count, $EvidenceDir)
exit $(if ($failed.Count -gt 0) { 1 } else { 0 })
