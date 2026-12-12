param([string]$OutFile = "C:\cpui-verify\capture-pw.png")
Add-Type -AssemblyName System.Drawing
Add-Type @"
using System;
using System.Runtime.InteropServices;
public class PW {
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int c);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr h);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  public struct RECT { public int Left, Top, Right, Bottom; }
}
"@
$proc = Get-Process hoxay-cpui -ErrorAction SilentlyContinue | Select-Object -First 1
if (-not $proc) { "no process" | Set-Content C:\cpui-verify\pw-state.txt; exit 1 }
$hwnd = $proc.MainWindowHandle
[PW]::ShowWindow($hwnd, 9) | Out-Null
[PW]::SetForegroundWindow($hwnd) | Out-Null
Start-Sleep -Milliseconds 800
$fg = [PW]::GetForegroundWindow()
$fgpid = 0; [PW]::GetWindowThreadProcessId($fg, [ref]$fgpid) | Out-Null
$state = "hwnd=$hwnd fg=$fg fgpid=$fgpid iconicl=$([PW]::IsIconic($hwnd))"
$r = New-Object PW+RECT
[PW]::GetWindowRect($hwnd, [ref]$r) | Out-Null
$w = $r.Right - $r.Left; $h = $r.Bottom - $r.Top
$bmp = New-Object System.Drawing.Bitmap $w, $h
$g = [System.Drawing.Graphics]::FromImage($bmp)
$hdc = $g.GetHdc()
# PW_RENDERFULLCONTENT = 2 (DWM-composed capture, works for hardware-accelerated windows)
$ok = [PW]::PrintWindow($hwnd, $hdc, 2)
$g.ReleaseHdc($hdc)
$bmp.Save($OutFile, [System.Drawing.Imaging.ImageFormat]::Png)
($state + " printwindow=$ok ${w}x${h} -> $OutFile") | Set-Content C:\cpui-verify\pw-state.txt
Write-Host $state "printwindow=$ok"
