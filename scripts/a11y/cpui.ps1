$proc = Get-Process hoxay-cpui -ErrorAction SilentlyContinue | Select-Object -First 1
if (-not $proc) { "no process" | Set-Content C:\cpui-verify\a11y.txt; exit 1 }
Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes
$root = [System.Windows.Automation.AutomationElement]::RootElement
$cond = New-Object System.Windows.Automation.PropertyCondition([System.Windows.Automation.AutomationElement]::ProcessIdProperty, $proc.Id)
$wins = $root.FindAll([System.Windows.Automation.TreeScope]::Children, $cond)
$out = @()
foreach ($w in $wins) {
  $out += ("window: name='$($w.Current.Name)' class='$($w.Current.ClassName)' rect=$($w.Current.BoundingRectangle)")
  function Walk($el, $depth) {
    if ($depth -gt 6) { return }
    $c = $el.Current
    $script:buf += ("  " * $depth) + ("[{0}] '{1}' ({2})" -f $c.ControlType.ProgrammaticName, $c.Name, $c.ClassName)
    $kids = $el.FindAll([System.Windows.Automation.TreeScope]::Children, [System.Windows.Automation.Condition]::TrueCondition)
    foreach ($k in $kids) { Walk $k ($depth+1) }
  }
  $script:buf = @()
  Walk $w 0
  $out += $script:buf
}
$out | Set-Content C:\cpui-verify\a11y.txt
$out | Select-Object -First 60 | ForEach-Object { Write-Host $_ }
