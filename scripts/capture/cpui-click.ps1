param([int]$X=700, [int]$Y=500, [string]$OutFile="C:\cpui-verify\after-click.png")
Add-Type -AssemblyName System.Drawing
Add-Type @"
using System;
using System.Runtime.InteropServices;
public class CK {
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, uint dx, uint dy, uint d, IntPtr e);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int c);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
  public struct RECT { public int Left, Top, Right, Bottom; }
}
"@
$proc = Get-Process hoxay-cpui -ErrorAction SilentlyContinue | Select-Object -First 1
if (-not $proc) { "no process" | Set-Content C:\cpui-verify\click-state.txt; exit 1 }
$h = $proc.MainWindowHandle
[CK]::ShowWindow($h, 9) | Out-Null
[CK]::SetForegroundWindow($h) | Out-Null
Start-Sleep -Milliseconds 500
$r = New-Object CK+RECT; [CK]::GetWindowRect($h, [ref]$r) | Out-Null
# X,Y are window-relative -> screen
$sx = $r.Left + $X; $sy = $r.Top + $Y
[CK]::SetCursorPos($sx, $sy) | Out-Null
Start-Sleep -Milliseconds 150
[CK]::mouse_event(0x0002,0,0,0,[IntPtr]::Zero)
Start-Sleep -Milliseconds 60
[CK]::mouse_event(0x0004,0,0,0,[IntPtr]::Zero)
Start-Sleep -Milliseconds 2500
$w = $r.Right-$r.Left; $hh = $r.Bottom-$r.Top
$bmp = New-Object System.Drawing.Bitmap $w, $hh
$g = [System.Drawing.Graphics]::FromImage($bmp)
$hdc = $g.GetHdc()
[CK]::PrintWindow($h, $hdc, 2) | Out-Null
$g.ReleaseHdc($hdc)
$bmp.Save($OutFile, [System.Drawing.Imaging.ImageFormat]::Png)
("clicked $sx,$sy winrect=$($r.Left),$($r.Top) ${w}x${hh}") | Set-Content C:\cpui-verify\click-state.txt
