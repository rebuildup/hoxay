# cpui-scrolldiff.ps1 — scroll-transition visual A/B for two CPUI builds.
#
# Launches two dist-layout CPUI exes SEQUENTIALLY (hoxay enforces
# single-instance, so concurrent launches exit) on private Win32 desktops
# against ONE fixture herdr session whose pane shows a deterministic
# scrollable screen (`cls; 1..3000`). Each run resets the
# server-authoritative scroll offset to 0, then applies an identical
# pane.scroll sequence — driven through the product's own data path
# (pane.scroll RPC -> pane.scroll_changed -> client repaint, the same
# path a wheel gesture takes) — capturing mid/settled frames.
#
# OS-level wheel/key input cannot reach a private-desktop window
# (no foreground window exists there; verified: GetForegroundWindow()=0),
# so scroll is injected at the herdr socket API instead. The named-pipe
# client below speaks the socket API directly: one JSON request per
# connection, {"id","method","params"}.
#
#   powershell -File cpui-scrolldiff.ps1 -ExeA <hoxay.exe> -ExeB <hoxay.exe> `
#       -OutDir <dir>
#
# Requires the dist-layout exes (ghostty-vt.dll beside each) — same
# caveat as cpui-perf.ps1. Non-interference contract identical to
# cpui-stall.ps1: no foreground change on the user desktop, throwaway
# LOCALAPPDATA/profile, fixture session fully torn down.
param(
  [Parameter(Mandatory=$true)][string]$ExeA,
  [Parameter(Mandatory=$true)][string]$ExeB,
  [Parameter(Mandatory=$true)][string]$OutDir,
  [int]$SettleSec = 15
)
$ErrorActionPreference = 'Stop'

. (Join-Path $PSScriptRoot "cpui-iso.ps1")
function Note([string]$m) { Write-Host "[scrolldiff] $m" }

New-Item -ItemType Directory -Path $OutDir -Force | Out-Null
$exeA = (Resolve-Path $ExeA).Path
$exeB = (Resolve-Path $ExeB).Path

# ---------------------------------------------------------------------------
# herdr socket API client — one JSON request per named-pipe connection.
# On Windows herdr.sock is a marker; the server listens on
# \\.\pipe\<same path> (crates/herdr-bridge/src/lib.rs socket_address).
# ---------------------------------------------------------------------------
function Send-HerdrApi([string]$Session, [string]$Method, [hashtable]$Params) {
  $sock = Join-Path $env:APPDATA "herdr\sessions\$Session\herdr.sock"
  $pipeName = '\\.\pipe\' + $sock
  $paramsJson = ($Params.GetEnumerator() | ForEach-Object {
    $v = $_.Value
    if ($v -is [string]) { '"' + $_.Key + '":"' + $v + '"' } else { '"' + $_.Key + '":' + $v }
  }) -join ','
  $json = '{"id":"scrolldiff","method":"' + $Method + '","params":{' + $paramsJson + '}}'
  $pipeName = $pipeName -replace '^\\\\\.\\pipe\\', ''
  $c = New-Object System.IO.Pipes.NamedPipeClientStream('.', $pipeName, [System.IO.Pipes.PipeDirection]::InOut)
  $c.Connect(5000)
  try {
    $w = New-Object System.IO.StreamWriter($c); $w.AutoFlush = $true
    $w.WriteLine($json)
    $r = New-Object System.IO.StreamReader($c)
    return $r.ReadLine()
  } finally { $c.Close() }
}

function Invoke-PaneScroll([string]$Session, [string]$PaneId, [long]$Offset) {
  $resp = Send-HerdrApi $Session 'pane.scroll' @{ pane_id = $PaneId; offset_from_bottom = $Offset }
  if ($resp -match '"error"') { Note "pane.scroll offset=$Offset error: $resp" }
  return $resp
}

# ---------------------------------------------------------------------------
# Fixture herdr session — deterministic scrollable screen
# ---------------------------------------------------------------------------
$HerdrSession = "hoxscr" + [guid]::NewGuid().ToString("N").Substring(0, 6)
$sockPath = Join-Path $env:APPDATA "herdr\sessions\$HerdrSession\herdr.sock"
$fixLog = Join-Path $env:TEMP ("herdr-scr-" + $HerdrSession)
Start-Process herdr -ArgumentList @("--session", $HerdrSession, "server") -WindowStyle Hidden `
  -RedirectStandardOutput "$fixLog.out" -RedirectStandardError "$fixLog.err" | Out-Null
$dl = (Get-Date).AddSeconds(30)
while ((Get-Date) -lt $dl -and -not (Test-Path $sockPath)) { Start-Sleep -Milliseconds 400 }
if (-not (Test-Path $sockPath)) { throw "fixture socket never appeared: $sockPath" }
$ws = & herdr --session $HerdrSession workspace list 2>$null | ConvertFrom-Json -ErrorAction SilentlyContinue
if (@($ws.result.workspaces).Count -eq 0) {
  & herdr --session $HerdrSession workspace create --label scr | Out-Null
  Start-Sleep -Milliseconds 800
}
$plist = & herdr --session $HerdrSession pane list 2>$null | ConvertFrom-Json -ErrorAction SilentlyContinue
$paneId = @($plist.result.panes)[0].pane_id
Note "fixture session=$HerdrSession pane=$paneId"

# Deterministic scrollable screen: ~3000 lines. `pane run` strips embedded
# double quotes (PS5.1 native arg passing), so the command must be
# quote-free — bare `1..3000` prints one number per line.
& herdr --session $HerdrSession pane send-keys $paneId C-c 2>$null | Out-Null
Start-Sleep -Milliseconds 500
& herdr --session $HerdrSession pane run $paneId 'cls; 1..3000; echo DONE-MARKER' 2>$null | Out-Null
Note "scrollable screen queued"

# Wait until scrollback is actually recorded (max_offset_from_bottom > 0)
$sbDeadline = (Get-Date).AddSeconds(60)
do {
  Start-Sleep -Milliseconds 800
  $snap = & herdr --session $HerdrSession api snapshot 2>$null | Out-String
  $maxOff = 0
  $m = [regex]::Match($snap, '"max_offset_from_bottom":(\d+)')
  if ($m.Success) { $maxOff = [long]$m.Groups[1].Value }
} while ($maxOff -lt 500 -and (Get-Date) -lt $sbDeadline)
if ($maxOff -lt 500) { throw "fixture scrollback never materialized (max_offset=$maxOff)" }
Note "scrollback ready max_offset=$maxOff"

# ---------------------------------------------------------------------------
# One build: launch on private desktop, run scroll sequence, capture
# ---------------------------------------------------------------------------
function Invoke-Build([string]$exe, [string]$tag) {
  $capDir = Join-Path $OutDir $tag
  New-Item -ItemType Directory -Path $capDir -Force | Out-Null
  $deskName = "hoxay-scr-$tag-" + [guid]::NewGuid().ToString("N").Substring(0, 6)
  $deskHandle = [Iso]::CreateDesktopNamed($deskName)
  if ($deskHandle -eq [IntPtr]::Zero) { throw "CreateDesktop $tag failed" }
  $profile = Join-Path $env:TEMP ("cpui-scr-$tag-" + [guid]::NewGuid().ToString("N"))
  New-Item -ItemType Directory -Path $profile -Force | Out-Null
  $outLog = "$profile\out.log"; $errLog = "$profile\err.log"
  $lr = [Iso]::LaunchOnDesktop($exe, $deskName, @{
    "HERDR_T3_CONFIG_DIR" = "$profile\config"
    "HERDR_SOCKET"       = $sockPath
    "LOCALAPPDATA"       = "$profile\localappdata"
  }, $outLog, $errLog)
  if ($null -eq $lr -or $lr.Error) { throw "launch $tag failed: $(if ($null -eq $lr) {'Iso unavailable'} else {$lr.Error})" }
  $job = [Iso]::CreateKillJob()
  [Iso]::AssignToJob($job, $lr.Process) | Out-Null
  Note "launched $tag pid=$($lr.Pid)"
  $pidStr = "$($lr.Pid)"
  try {
    $t0 = Get-Date
    $ready = $false
    while ((Get-Date) -lt $t0.AddSeconds(90)) {
      if ((Test-Path $errLog) -and ((Get-Content $errLog -Raw -ErrorAction SilentlyContinue) -match 'bridge_ready')) { $ready = $true; break }
      if ([Iso]::HasExited($lr.Process)) { break }
      Start-Sleep -Milliseconds 400
    }
    if (-not $ready) { Note "$tag bridge_ready mark not seen; continuing anyway" }
    Start-Sleep -Seconds $SettleSec
    if ([Iso]::HasExited($lr.Process)) { throw "app $tag exited during settle" }

    # Reset server-authoritative scroll offset so both builds start from
    # the identical viewport (offset persists across launches).
    Invoke-PaneScroll $HerdrSession $paneId 0 | Out-Null
    Start-Sleep -Milliseconds 800

    [Iso]::RunOnDesktop($deskName, "setpos:40,40,1280,800", $pidStr) | Out-Null
    Start-Sleep -Milliseconds 1200
    [Iso]::RunOnDesktop($deskName, "shot:$capDir\base.png", $pidStr) | Out-Null
    Note "$tag base captured"

    # Identical scroll sequence (timings matched across builds)
    $scrolls = @(
      @{off=60;  wait=150; name='s60'},
      @{off=240; wait=150; name='s240'},
      @{off=0;   wait=150; name='s0'},
      @{off=120; wait=900; name='s120-set'}
    )
    foreach ($step in $scrolls) {
      Invoke-PaneScroll $HerdrSession $paneId $step.off | Out-Null
      Start-Sleep -Milliseconds $step.wait
      [Iso]::RunOnDesktop($deskName, "shot:$($capDir)\$($step.name).png", $pidStr) | Out-Null
      Note "$tag step $($step.name) captured"
    }
    [Iso]::RunOnDesktop($deskName, "shot:$capDir\final.png", $pidStr) | Out-Null
    Note "$tag final captured"
  } finally {
    try { [Iso]::TerminateJob($job) } catch {}
    try { [Iso]::CloseDesktopHandle($deskHandle) | Out-Null } catch {}
    try { Remove-Item -Recurse -Force $profile -ErrorAction SilentlyContinue } catch {}
    Start-Sleep -Milliseconds 800   # let single-instance lock release
  }
}

Invoke-Build $exeA "A"
Invoke-Build $exeB "B"

try { & herdr session stop $HerdrSession 2>$null | Out-Null } catch {}
try { & herdr session delete $HerdrSession 2>$null | Out-Null } catch {}

# ---------------------------------------------------------------------------
# Byte comparison — identical scroll offsets must repaint identically.
# ---------------------------------------------------------------------------
$names = Get-ChildItem (Join-Path $OutDir 'A') -Filter '*.png' | ForEach-Object { $_.Name }
$allSame = $true
foreach ($n in $names) {
  $pa = Join-Path $OutDir "A\$n"; $pb = Join-Path $OutDir "B\$n"
  if (-not (Test-Path $pb)) { Note "MISSING B/$n"; $allSame = $false; continue }
  $ha = (Get-FileHash $pa -Algorithm SHA256).Hash
  $hb = (Get-FileHash $pb -Algorithm SHA256).Hash
  if ($ha -eq $hb) { Note "IDENTICAL $n" } else { Note "DIFF      $n"; $allSame = $false }
}
Note ($(if ($allSame) { 'ALL PAIRS IDENTICAL' } else { 'DIFFERENCES FOUND' }))
if (-not $allSame) { exit 1 }
