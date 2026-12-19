$ErrorActionPreference = 'Continue'
Set-Location C:\Users\rebui\work\hoxay-1081w
$session = 'ht3r5win'
$sock = "$env:APPDATA\herdr\sessions\$session\herdr.sock"
$iso = 'C:\Users\rebui\work\hoxay-1081w\.tmp\r5-state'
New-Item -ItemType Directory -Force $iso | Out-Null
$logDir = 'C:\Users\rebui\work\hoxay-1081w\.tmp\r5-logs'
New-Item -ItemType Directory -Force $logDir | Out-Null

# 1. herdr session server
$running = herdr --session $session status server 2>$null | Select-String 'status: running'
if (-not $running) {
  if (Test-Path $sock) { Remove-Item $sock -Force }
  Start-Process -FilePath 'herdr' -ArgumentList '--session', $session, 'server' -RedirectStandardOutput "$logDir\herdr.out" -RedirectStandardError "$logDir\herdr.err" -WindowStyle Hidden
}
$ok = $false
for ($i=0; $i -lt 60; $i++) { if (Test-Path $sock) { $ok=$true; break }; Start-Sleep -Milliseconds 500 }
if (-not $ok) { Write-Output "FAIL: session socket never appeared"; exit 1 }
Write-Output "session up: $sock"

# 2. seed standard fixture
bun quality/terminal-parity/run.ts seed --session $session --fixture-out .tmp\r5-fixture.json | Out-Null
if ($LASTEXITCODE -ne 0) { Write-Output "FAIL: seed"; exit 1 }
Write-Output "seed done"

# 3. launch packaged app
$env:HERDR_SOCKET = $sock
$env:HERDR_T3_PROFILE = 'dev'
$env:XDG_STATE_HOME = $iso
$env:CDP_PORT = '39200'
$app = Start-Process -FilePath 'C:\Users\rebui\work\hoxay-1081w\release\win-unpacked\hoxay.exe' -ArgumentList '--remote-debugging-port=39200' -RedirectStandardOutput "$logDir\app.out" -RedirectStandardError "$logDir\app.err" -PassThru -WindowStyle Hidden
$cdpUp = $false
for ($i=0; $i -lt 120; $i++) {
  try { $r = Invoke-WebRequest -Uri 'http://127.0.0.1:39200/json/version' -UseBasicParsing -TimeoutSec 2; if ($r.StatusCode -eq 200) { $cdpUp=$true; break } } catch {}
  Start-Sleep -Milliseconds 500
}
if (-not $cdpUp) { Write-Output "FAIL: CDP never came up"; Stop-Process -Id $app.Id -Force; exit 1 }
Write-Output "app up pid=$($app.Id)"

# 4. gui leg
$env:HERDR_T3_FIXTURE = 'C:\Users\rebui\work\hoxay-1081w\.tmp\r5-fixture.json'
bun quality/terminal-parity/run.ts gui --session $session --cdp-port 39200 --out docs/design/evidence/rc-1081/r5-7c677fcf/gui 2>&1 | Select-Object -Last 8
$guiRc = $LASTEXITCODE

# 5. workflow fixture + leg
bun quality/terminal-parity/run.ts seed-workflow --session $session --fixture-out .tmp\r5-wf-fixture.json | Out-Null
$env:HERDR_T3_WORKFLOW_FIXTURE = 'C:\Users\rebui\work\hoxay-1081w\.tmp\r5-wf-fixture.json'
bun quality/terminal-parity/run.ts workflow --side gui --session $session --cdp-port 39200 --out docs/design/evidence/rc-1081/r5-7c677fcf/workflow-gui 2>&1 | Select-Object -Last 10
$wfRc = $LASTEXITCODE

# 6. teardown
Stop-Process -Id $app.Id -Force -ErrorAction SilentlyContinue
herdr --session $session server stop 2>$null | Out-Null
Write-Output "DONE gui=$guiRc workflow=$wfRc"

