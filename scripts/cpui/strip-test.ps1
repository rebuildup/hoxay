$p = Get-Process hoxay-cpui -ErrorAction SilentlyContinue | Select-Object -First 1
if (-not $p) { "no process" | Set-Content C:\cpui-verify\strip-test.txt; exit 1 }
$h = $p.MainWindowHandle
Add-Type @"
using System;
using System.Runtime.InteropServices;
public class S {
  [DllImport("user32.dll", SetLastError=true)] public static extern IntPtr SetWindowLongPtr(IntPtr h, int i, IntPtr v);
  [DllImport("user32.dll", SetLastError=true)] public static extern IntPtr GetWindowLongPtr(IntPtr h, int i);
  [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr a, int x, int y, int cx, int cy, uint f);
  [DllImport("user32.dll")] public static extern int GetWindowLong(IntPtr h, int i);
  [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h, out R r);
  [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr h, ref P p);
  public struct R { public int Left, Top, Right, Bottom; }
  public struct P { public int X, Y; }
}
"@
$out = @()
$style = [S]::GetWindowLong($h, -16)
$out += ("before style=0x{0:X8}" -f $style)
# WS_CAPTION = 0x00C00000
$newStyle = $style -band (-bnot 0x00C00000)
$prev = [S]::SetWindowLongPtr($h, -16, [IntPtr]$newStyle)
$err = [Runtime.InteropServices.Marshal]::GetLastWin32Error()
$out += ("SetWindowLongPtr prev=0x{0:X} new=0x{1:X8} err={2}" -f $prev.ToInt64(), $newStyle, $err)
[S]::SetWindowPos($h, [IntPtr]::Zero, 0,0,0,0, 0x0001 -bor 0x0002 -bor 0x0004 -bor 0x0010 -bor 0x0200) | Out-Null  # NOMOVE|NOSIZE|NOZORDER|NOACTIVATE|FRAMECHANGED
Start-Sleep -Milliseconds 500
$style2 = [S]::GetWindowLong($h, -16)
$out += ("after style=0x{0:X8}" -f $style2)
$cr = New-Object S+R; $pt = New-Object S+P
[S]::GetClientRect($h, [ref]$cr) | Out-Null
[S]::ClientToScreen($h, [ref]$pt) | Out-Null
$wr = New-Object S+R
# reuse GetWindowRect via reflection? just report client origin
$out += ("clientOrigin={0},{1} clientSize={2}x{3}" -f $pt.X,$pt.Y,($cr.Right-$cr.Left),($cr.Bottom-$cr.Top))
$out | Set-Content C:\cpui-verify\strip-test.txt
$out | ForEach-Object { Write-Host $_ }
