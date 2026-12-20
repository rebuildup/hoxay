$p = Get-Process hoxay-cpui -ErrorAction SilentlyContinue | Select-Object -First 1
if (-not $p) { Write-Host "no process"; exit 1 }
$h = $p.MainWindowHandle
Add-Type @"
using System;
using System.Runtime.InteropServices;
public class W {
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out R r);
  [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h, out R r);
  [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr h, ref P p);
  [DllImport("user32.dll")] public static extern int GetWindowLong(IntPtr h, int i);
  [DllImport("dwmapi.dll")] public static extern int DwmGetWindowAttribute(IntPtr h, int a, out R r, int s);
  public struct R { public int Left, Top, Right, Bottom; }
  public struct P { public int X, Y; }
}
"@
$wr = New-Object W+R; $cr = New-Object W+R; $pt = New-Object W+P
[W]::GetWindowRect($h, [ref]$wr) | Out-Null
[W]::GetClientRect($h, [ref]$cr) | Out-Null
[W]::ClientToScreen($h, [ref]$pt) | Out-Null
$style = [W]::GetWindowLong($h, -16)
$efb = New-Object W+R
$hr = [W]::DwmGetWindowAttribute($h, 9, [ref]$efb, 16)  # DWMWA_EXTENDED_FRAME_BOUNDS
$out = @()
$out += ("style=0x{0:X8}" -f $style)
$out += ("windowRect={0},{1} {2}x{3}" -f $wr.Left,$wr.Top,($wr.Right-$wr.Left),($wr.Bottom-$wr.Top))
$out += ("clientOrigin={0},{1} clientSize={2}x{3}" -f $pt.X,$pt.Y,($cr.Right-$cr.Left),($cr.Bottom-$cr.Top))
$out += ("captionInsetTop={0} captionInsetLeft={1}" -f ($pt.Y-$wr.Top), ($pt.X-$wr.Left))
$out += ("extFrameBounds={0},{1} {2}x{3} hr=0x{4:X8}" -f $efb.Left,$efb.Top,($efb.Right-$efb.Left),($efb.Bottom-$efb.Top),$hr)
$out | Set-Content C:\cpui-verify\metrics.txt
$out | ForEach-Object { Write-Host $_ }
