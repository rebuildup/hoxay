$proc = Get-Process hoxay-cpui -ErrorAction SilentlyContinue | Select-Object -First 1
if (-not $proc) { "no process" | Set-Content C:\cpui-verify\a11y-rects.txt; exit 1 }
Add-Type -AssemblyName UIAutomationClient
$root = [System.Windows.Automation.AutomationElement]::RootElement
$cond = New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::ProcessIdProperty, $proc.Id)
$wins = $root.FindAll([System.Windows.Automation.TreeScope]::Children, $cond)
$out = @()
foreach ($w in $wins) {
  function Walk($el, $depth) {
    if ($depth -gt 7) { return }
    $c = $el.Current
    $r = $c.BoundingRectangle
    $script:buf += ("  " * $depth) + ("[{0}] '{1}' rect=({2:N0},{3:N0},{4:N0}x{5:N0})" -f $c.ControlType.ProgrammaticName, $c.Name, $r.X, $r.Y, $r.Width, $r.Height)
    $kids = $el.FindAll([System.Windows.Automation.TreeScope]::Children, [System.Windows.Automation.Condition]::TrueCondition)
    foreach ($k in $kids) { Walk $k ($depth+1) }
  }
  $script:buf = @()
  Walk $w 0
  $out += $script:buf
}
$out | Set-Content C:\cpui-verify\a11y-rects.txt
$out | Select-Object -First 80 | ForEach-Object { Write-Host $_ }
