Set-Location C:\Users\rebui\work\hoxay-1081w
$session = 'ht3r5boot'
$sock = "$env:APPDATA\herdr\sessions\$session\herdr.sock"
$iso = 'C:\Users\rebui\work\hoxay-1081w\.tmp\r5-boot-state'
New-Item -ItemType Directory -Force $iso | Out-Null
$running = herdr --session $session status server 2>$null | Select-String 'status: running'
if (-not $running) {
  if (Test-Path $sock) { Remove-Item $sock -Force }
  Start-Process -FilePath 'herdr' -ArgumentList '--session', $session, 'server' -WindowStyle Hidden
  for ($i=0; $i -lt 60; $i++) { if (Test-Path $sock) { break }; Start-Sleep -Milliseconds 500 }
}
$env:HOXAY_EXE = 'C:\Users\rebui\work\hoxay-1081w\release\win-unpacked\hoxay.exe'
$env:CDP_PORT = '39201'
$env:HERDR_SOCKET = $sock
$env:XDG_STATE_HOME = $iso
$env:BOOTPROBE_OUT = 'C:\Users\rebui\work\hoxay-1081w\.tmp\r5-bootprobe.jsonl'
bun scripts/evidence/bootprobe.ts 2>&1 | Select-Object -Last 15
herdr --session $session server stop 2>$null | Out-Null

