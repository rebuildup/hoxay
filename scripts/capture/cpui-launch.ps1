$dir = "C:\cpui-verify"
Get-Process hoxay-cpui -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 500
$p = Start-Process -FilePath "$dir\hoxay-cpui.exe" -WorkingDirectory $dir `
  -RedirectStandardError "$dir\app-stderr.log" -RedirectStandardOutput "$dir\app-stdout.log" -PassThru
Start-Sleep -Seconds 2
"launched pid=$($p.Id)" | Set-Content "$dir\launch-state.txt"
