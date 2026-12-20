param([int]$X=700, [int]$Y=500)
Add-Type @"
using System;
using System.Runtime.InteropServices;
public class TI {
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, uint dx, uint dy, uint d, IntPtr e);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int c);
  [DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte scan, uint flags, IntPtr e);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  public struct RECT { public int Left, Top, Right, Bottom; }
}
"@
$proc = Get-Process hoxay-cpui -ErrorAction SilentlyContinue | Select-Object -First 1
if (-not $proc) { exit 1 }
$h = $proc.MainWindowHandle
[TI]::ShowWindow($h, 9) | Out-Null
[TI]::SetForegroundWindow($h) | Out-Null
Start-Sleep -Milliseconds 400
$r = New-Object TI+RECT; [TI]::GetWindowRect($h, [ref]$r) | Out-Null
[TI]::SetCursorPos($r.Left+$X, $r.Top+$Y) | Out-Null
Start-Sleep -Milliseconds 200
[TI]::mouse_event(0x0002,0,0,0,[IntPtr]::Zero)
Start-Sleep -Milliseconds 80
[TI]::mouse_event(0x0004,0,0,0,[IntPtr]::Zero)
Start-Sleep -Milliseconds 800
# type "echo CPUIWIN_$([guid]::NewGuid().ToString('N').Substring(0,6))`n" via keybd_event VK codes
$text = "echo CPUIWIN_MARKER`n"
foreach ($ch in $text.ToCharArray()) {
  $vk = 0
  if ($ch -eq "`n") { $vk = 0x0D }
  elseif ($ch -eq " ") { $vk = 0x20 }
  elseif ($ch -match '[a-zA-Z]') { $vk = [int][char]([string]$ch).ToUpper()[0] }
  else { continue }
  [TI]::keybd_event([byte]$vk, 0, 0, [IntPtr]::Zero)
  Start-Sleep -Milliseconds 30
  [TI]::keybd_event([byte]$vk, 0, 2, [IntPtr]::Zero)  # KEYUP
  Start-Sleep -Milliseconds 30
}
Start-Sleep -Seconds 3
"typed into $($r.Left+$X),$($r.Top+$Y)" | Set-Content C:\cpui-verify\type-state.txt
