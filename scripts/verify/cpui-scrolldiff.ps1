# cpui-scrolldiff.ps1 — scroll-transition visual A/B for two CPUI builds.
#
# Fail-closed rewrite of the #1295/#1296 harness (#1302). Launches two
# dist-layout CPUI exes SEQUENTIALLY (hoxay enforces single-instance) on
# private Win32 desktops against ONE fixture herdr session whose pane
# shows a deterministic scrollable screen (`cls; 1..3000`). Each run
# resets the server-authoritative scroll offset to 0, applies an
# identical pane.scroll sequence, and captures frames.
#
# Scroll is driven through the product's own data path — pane.scroll RPC
# on the herdr socket API -> pane.scroll_changed -> client repaint, the
# same path a wheel gesture takes — NOT by OS-level wheel input, which
# cannot reach a private-desktop window (no foreground window exists
# there). The driver is recorded in the manifest as "pane.scroll rpc".
#
# Verification is split into two independent gates:
#   1. STATE gate — the scroll actually happened: fixture scrollback
#      exists with the expected content, every pane.scroll RPC returns
#      id/result without error, the pane offset reaches each target,
#      and distinct offsets produce distinct captures while a repeated
#      offset reproduces the same capture (return-to-0 must equal base).
#      A static or error screen cannot satisfy this gate.
#   2. EQUIVALENCE gate — for each capture name, build A and build B
#      produce byte-identical PNGs.
#
# Every phase has a deadline; timeouts, missing marks, RPC errors,
# unchecked op failures, empty/missing/stale captures and cleanup
# residue are all failures (nonzero exit). All resources are owned from
# creation and reclaimed in finally blocks; cleanup errors fail the run.
#
#   powershell -File cpui-scrolldiff.ps1 -ExeA <hoxay.exe> -ExeB <hoxay.exe> `
#       -OutDir <dir>
#   powershell -File cpui-scrolldiff.ps1 -SelfTest        # no app launch
#
# Requires dist-layout exes (ghostty-vt.dll beside each). Non-interference
# contract identical to cpui-stall.ps1: no foreground change on the user
# desktop, throwaway LOCALAPPDATA/profile, fixture session fully torn down.
param(
  [string]$ExeA,
  [string]$ExeB,
  [string]$OutDir,
  [int]$SettleSec = 15,
  [string]$ScrollOffsets = '60,240,0,120',
  [int]$RpcTimeoutMs = 8000,
  [int]$OffsetDeadlineMs = 10000,
  [int]$BridgeDeadlineSec = 60,
  [int]$OverallDeadlineSec = 900,
  [switch]$SelfTest
)
$ErrorActionPreference = 'Stop'

. (Join-Path $PSScriptRoot "cpui-iso.ps1")

$script:Failures = New-Object System.Collections.Generic.List[string]
$script:CleanupErrors = New-Object System.Collections.Generic.List[string]
$script:RunStart = Get-Date
function Note([string]$m) { Write-Host "[scrolldiff] $m" }
function Fail([string]$m) { $script:Failures.Add($m); Note "FAIL: $m" }
function Check([bool]$cond, [string]$m) { if (-not $cond) { Fail $m } else { Note "ok: $m" } }
function Test-OverallDeadline {
  if (((Get-Date) - $script:RunStart).TotalSeconds -gt $script:OverallDeadlineSec) {
    throw "overall deadline ${script:OverallDeadlineSec}s exceeded"
  }
}

# ---------------------------------------------------------------------------
# herdr socket API client — one JSON request per named-pipe connection.
# On Windows herdr.sock is a marker; the server listens on \\.\pipe\<same
# path> (crates/herdr-bridge/src/lib.rs socket_address). Response read has
# an explicit deadline — a silent server must not hang the harness.
# ---------------------------------------------------------------------------
function Send-HerdrApiCore([string]$PipeName, [string]$Json, [int]$TimeoutMs) {
  $short = $PipeName -replace '^\\\\\.\\pipe\\', ''
  $c = New-Object System.IO.Pipes.NamedPipeClientStream('.', $short, [System.IO.Pipes.PipeDirection]::InOut)
  try {
    $c.Connect(5000)
    $bytes = [Text.Encoding]::UTF8.GetBytes($Json + "`n")
    $writeTask = $c.WriteAsync($bytes, 0, $bytes.Length)
    if (-not $writeTask.Wait($TimeoutMs)) { throw "RPC write deadline ${TimeoutMs}ms exceeded" }
    $sr = $null
    try {
      $sr = New-Object System.IO.StreamReader($c)
      $readTask = $sr.ReadLineAsync()
      if (-not $readTask.Wait($TimeoutMs)) { throw "RPC response deadline ${TimeoutMs}ms exceeded" }
      return $readTask.Result
    } finally {
      if ($null -ne $sr) { $sr.Dispose() }
    }
  } finally { $c.Close() }
}

function Send-HerdrApi([string]$Session, [string]$Method, [hashtable]$Params, [int]$TimeoutMs = 8000) {
  $sock = Join-Path $env:APPDATA "herdr\sessions\$Session\herdr.sock"
  $pipeName = '\\.\pipe\' + $sock
  $paramsJson = ($Params.GetEnumerator() | ForEach-Object {
    $v = $_.Value
    if ($v -is [string]) { '"' + $_.Key + '":"' + $v + '"' } else { '"' + $_.Key + '":' + $v }
  }) -join ','
  $json = '{"id":"scrolldiff","method":"' + $Method + '","params":{' + $paramsJson + '}}'
  return Send-HerdrApiCore $pipeName $json $TimeoutMs
}

# pane.scroll with full response verification: id echoed, no error field.
function Invoke-PaneScroll([string]$Session, [string]$PaneId, [long]$Offset) {
  $resp = Send-HerdrApi $Session 'pane.scroll' @{ pane_id = $PaneId; offset_from_bottom = $Offset } $script:RpcTimeoutMs
  if ($null -eq $resp) { Fail "pane.scroll offset=${Offset}: empty response"; return $false }
  try { $j = $resp | ConvertFrom-Json } catch { Fail "pane.scroll offset=${Offset}: unparseable response: $resp"; return $false }
  if ($j.id -ne 'scrolldiff') { Fail "pane.scroll offset=${Offset}: response id='$($j.id)'"; return $false }
  if ($j.PSObject.Properties.Name -contains 'error') { Fail "pane.scroll offset=${Offset}: RPC error $($j.error | ConvertTo-Json -Compress)"; return $false }
  return $true
}

# Current scroll state of THE target pane via `pane list` (parsed JSON,
# not regex — tied to the specific pane_id).
function Get-PaneScrollInfo([string]$Session, [string]$PaneId) {
  $raw = & herdr --session $Session pane list 2>$null
  if ($LASTEXITCODE -ne 0 -or -not $raw) { return $null }
  try { $j = ($raw -join "`n") | ConvertFrom-Json } catch { return $null }
  $pane = @($j.result.panes) | Where-Object { $_.pane_id -eq $PaneId } | Select-Object -First 1
  if (-not $pane) { return $null }
  return $pane.scroll
}

function Wait-PaneOffset([string]$Session, [string]$PaneId, [long]$Target) {
  $deadline = (Get-Date).AddMilliseconds($script:OffsetDeadlineMs)
  while ((Get-Date) -lt $deadline) {
    $s = Get-PaneScrollInfo $Session $PaneId
    if ($null -ne $s -and [long]$s.offset_from_bottom -eq $Target) { return $true }
    Test-OverallDeadline
    Start-Sleep -Milliseconds 250
  }
  $s = Get-PaneScrollInfo $Session $PaneId
  $got = if ($s) { $s.offset_from_bottom } else { 'unreachable' }
  Fail "pane offset did not reach $Target within ${OffsetDeadlineMs}ms (got $got)"
  return $false
}

function Read-PaneTail([string]$Session, [string]$PaneId, [int]$Lines) {
  $raw = & herdr --session $Session pane read $PaneId --lines $Lines 2>$null
  if ($LASTEXITCODE -ne 0) { return $null }
  return ($raw -join "`n")
}

# ---------------------------------------------------------------------------
# Iso op wrapper — every op's JSON result is verified, never discarded.
# ---------------------------------------------------------------------------
function Invoke-IsoOp([string]$DeskName, [string]$Op, [string]$Arg, [string]$Ctx) {
  $raw = [Iso]::RunOnDesktop($DeskName, $Op, $Arg)
  if ($null -eq $raw) { Fail "$Ctx : RunOnDesktop returned null for '$Op'"; return $null }
  try { $j = $raw | ConvertFrom-Json } catch { Fail "$Ctx : unparseable op result for '$Op': $raw"; return $null }
  if ($j.PSObject.Properties.Name -contains 'error') { Fail "$Ctx : op '$Op' error: $($j.error)"; return $null }
  if ($j.PSObject.Properties.Name -contains 'ok' -and -not $j.ok) { Fail "$Ctx : op '$Op' ok=false"; return $null }
  return $j
}

# ---------------------------------------------------------------------------
# PNG validation — existence, non-trivial size, decodable, exact dimensions.
# ---------------------------------------------------------------------------
function Read-PngInfo([string]$Path) {
  if (-not (Test-Path $Path)) { return @{ ok = $false; err = 'missing' } }
  $len = (Get-Item $Path).Length
  if ($len -lt 1024) { return @{ ok = $false; err = "too small ($len bytes)" } }
  try {
    Add-Type -AssemblyName System.Drawing -ErrorAction Stop
    $bmp = [System.Drawing.Bitmap]::FromFile($Path)
    $w = $bmp.Width; $h = $bmp.Height
    $bmp.Dispose()
    return @{ ok = $true; w = $w; h = $h; bytes = $len }
  } catch { return @{ ok = $false; err = "undecodable: $_" } }
}

function Save-Capture([string]$DeskName, [string]$Path, [int]$ExpectW, [int]$ExpectH, [string]$Ctx) {
  $j = Invoke-IsoOp $DeskName "shot:$Path" $script:CurPid "$Ctx shot"
  if ($null -eq $j) { return $null }
  if ($j.w -ne $ExpectW -or $j.h -ne $ExpectH) { Fail "$Ctx : shot reports ${($j.w)}x${($j.h)}, expected ${ExpectW}x${ExpectH}"; return $null }
  $info = Read-PngInfo $Path
  if (-not $info.ok) { Fail "$Ctx : PNG invalid ($($info.err))"; return $null }
  if ($info.w -ne $ExpectW -or $info.h -ne $ExpectH) { Fail "$Ctx : PNG dims $($info.w)x$($info.h), expected ${ExpectW}x${ExpectH}"; return $null }
  return @{ path = $Path; sha256 = (Get-FileHash $Path -Algorithm SHA256).Hash; bytes = $info.bytes; w = $info.w; h = $info.h }
}

# ---------------------------------------------------------------------------
# Comparison helpers (pure — exercised by -SelfTest).
# ---------------------------------------------------------------------------
function Compare-CaptureSets([string]$DirA, [string]$DirB, [string[]]$ExpectedNames) {
  $diffs = New-Object System.Collections.Generic.List[string]
  $missing = New-Object System.Collections.Generic.List[string]
  foreach ($n in $ExpectedNames) {
    $pa = Join-Path $DirA $n; $pb = Join-Path $DirB $n
    if (-not (Test-Path $pa)) { $missing.Add("A/$n"); continue }
    if (-not (Test-Path $pb)) { $missing.Add("B/$n"); continue }
    $ha = (Get-FileHash $pa -Algorithm SHA256).Hash
    $hb = (Get-FileHash $pb -Algorithm SHA256).Hash
    if ($ha -ne $hb) { $diffs.Add($n) }
  }
  return @{ missing = $missing; diffs = $diffs }
}

# stateMap: offset -> sha256 (one build). Every capture of the same offset
# must share one hash; distinct offsets must produce distinct hashes.
function Test-ScrollStates([hashtable]$StateMap, [hashtable]$OffsetToNames) {
  $problems = New-Object System.Collections.Generic.List[string]
  # same offset, different captures -> must be identical
  foreach ($off in $OffsetToNames.Keys) {
    $names = $OffsetToNames[$off]
    $hashes = @{}
    foreach ($n in $names) { if ($StateMap.ContainsKey($n)) { $hashes[$StateMap[$n]] = $true } }
    if ($hashes.Count -gt 1) { $problems.Add("offset $off produced $($hashes.Count) distinct captures") }
  }
  # distinct offsets -> distinct hashes (a static/error screen collapses all)
  $offHashes = @{}
  foreach ($off in $OffsetToNames.Keys) {
    $names = $OffsetToNames[$off]
    foreach ($n in $names) {
      if ($StateMap.ContainsKey($n)) { $offHashes[$off] = $StateMap[$n]; break }
    }
  }
  $seen = @{}
  foreach ($off in $offHashes.Keys) {
    $h = $offHashes[$off]
    if ($seen.ContainsKey($h)) { $problems.Add("offsets sharing identical capture (static screen?): hash of offset $off equals another offset") }
    $seen[$h] = $off
  }
  return $problems
}

# ---------------------------------------------------------------------------
# -SelfTest: exercise the fail-closed paths without launching any app.
# ---------------------------------------------------------------------------
function Invoke-SelfTest {
  $stFails = New-Object System.Collections.Generic.List[string]
  function ST([bool]$cond, [string]$m) { if ($cond) { Write-Host "  ok: $m" } else { $stFails.Add($m); Write-Host "  FAIL: $m" } }

  Write-Host "[selftest] RPC response deadline (silent pipe server)"
  # A same-process silent server deadlocks client writes (.NET pipe
  # quirk), so the silent endpoint runs in a separate job process: it
  # accepts the connection and never reads or replies.
  $pipeName = "scrolldiff-selftest-" + [guid]::NewGuid().ToString("N").Substring(0, 8)
  $srvJob = Start-Job -ScriptBlock {
    param($n)
    $s = New-Object System.IO.Pipes.NamedPipeServerStream($n, [System.IO.Pipes.PipeDirection]::InOut, 1)
    $s.WaitForConnection()
    Start-Sleep -Seconds 120
  } -ArgumentList $pipeName
  try {
    Start-Sleep -Milliseconds 800   # let the job's server start listening
    $threw = $false
    try { Send-HerdrApiCore "\\.\pipe\$pipeName" '{"id":"t","method":"ping","params":{}}' 1500 | Out-Null }
    catch { $threw = ($_.Exception.Message -match 'deadline') }
    ST $threw "silent server produced deadline error"
  } finally {
    Stop-Job $srvJob -ErrorAction SilentlyContinue
    Remove-Job $srvJob -Force -ErrorAction SilentlyContinue
  }

  Write-Host "[selftest] Compare-CaptureSets: empty A / missing B / diff"
  $td = Join-Path $env:TEMP ("scrolldiff-st-" + [guid]::NewGuid().ToString("N"))
  New-Item -ItemType Directory -Path "$td\A","$td\B" -Force | Out-Null
  $names = @('base.png','s60.png')
  $r = Compare-CaptureSets "$td\A" "$td\B" $names
  ST ($r.missing.Count -eq 2 -and $r.missing[0] -eq 'A/base.png') "empty dirs report missing A captures"
  Set-Content "$td\A\base.png" 'x'
  $r = Compare-CaptureSets "$td\A" "$td\B" $names
  ST ($r.missing -contains 'B/base.png' -and $r.missing -contains 'A/s60.png') "one-sided missing reported per side"
  Set-Content "$td\B\base.png" 'x'; Set-Content "$td\A\s60.png" 'a'; Set-Content "$td\B\s60.png" 'b'
  $r = Compare-CaptureSets "$td\A" "$td\B" $names
  ST ($r.missing.Count -eq 0 -and $r.diffs.Count -eq 1 -and $r.diffs[0] -eq 's60.png') "one diff detected, identical pair not flagged"
  Remove-Item -Recurse -Force $td

  Write-Host "[selftest] Read-PngInfo: missing / text / wrong dims / valid"
  $td = Join-Path $env:TEMP ("scrolldiff-st-" + [guid]::NewGuid().ToString("N"))
  New-Item -ItemType Directory -Path $td -Force | Out-Null
  ST (-not (Read-PngInfo "$td\none.png").ok) "missing file rejected"
  Set-Content "$td\fake.png" ('x' * 5000)
  ST (-not (Read-PngInfo "$td\fake.png").ok) "non-PNG rejected"
  Add-Type -AssemblyName System.Drawing
  $bmp = New-Object System.Drawing.Bitmap(100, 50)
  $g = [System.Drawing.Graphics]::FromImage($bmp)
  $rand = New-Object Random(42)
  for ($i = 0; $i -lt 400; $i++) { $g.FillRectangle((New-Object System.Drawing.SolidBrush ([System.Drawing.Color]::FromArgb($rand.Next(256),$rand.Next(256),$rand.Next(256)))), ($rand.Next(100)), ($rand.Next(50)), 3, 3) }
  $g.Dispose()
  $bmp.Save("$td\small.png", [System.Drawing.Imaging.ImageFormat]::Png); $bmp.Dispose()
  $info = Read-PngInfo "$td\small.png"
  ST ($info.ok -and $info.w -eq 100 -and $info.h -eq 50) "valid PNG dims read"
  Remove-Item -Recurse -Force $td

  Write-Host "[selftest] Test-ScrollStates: unmoved / mixed / good"
  $offMap = @{ 0 = @('base.png','s0.png'); 60 = @('s60.png'); 240 = @('s240.png'); 120 = @('s120-set.png') }
  $good = @{ 'base.png'='h0'; 's0.png'='h0'; 's60.png'='h60'; 's240.png'='h240'; 's120-set.png'='h120' }
  ST ((Test-ScrollStates $good $offMap).Count -eq 0) "distinct offsets + return accepted"
  $flat = @{ 'base.png'='h0'; 's0.png'='h0'; 's60.png'='h0'; 's240.png'='h0'; 's120-set.png'='h0' }
  ST ((Test-ScrollStates $flat $offMap).Count -gt 0) "all-identical captures rejected (static/error screen)"
  $mixed = @{ 'base.png'='h0'; 's0.png'='h0'; 's60.png'='h60a'; 's240.png'='h240'; 's120-set.png'='h120' }
  # s60 single capture can't be "mixed"; test same-offset divergence instead:
  $offMap2 = @{ 0 = @('base.png','s0.png'); 60 = @('s60a.png','s60b.png') }
  $diverge = @{ 'base.png'='h0'; 's0.png'='h0'; 's60a.png'='h1'; 's60b.png'='h2' }
  ST ((Test-ScrollStates $diverge $offMap2).Count -gt 0) "same offset different capture rejected"

  if ($stFails.Count -gt 0) { Write-Host "[selftest] $($stFails.Count) FAILURES"; exit 1 }
  Write-Host "[selftest] all checks passed"
  exit 0
}

if ($SelfTest) { Invoke-SelfTest }

if (-not $ExeA -or -not $ExeB -or -not $OutDir) { throw "-ExeA -ExeB -OutDir are required (or -SelfTest)" }

New-Item -ItemType Directory -Path $OutDir -Force | Out-Null
$runId = (Get-Date).ToString('yyyyMMdd-HHmmss') + '-' + [guid]::NewGuid().ToString('N').Substring(0, 6)
$runDir = Join-Path $OutDir $runId
if (Test-Path $runDir) {
  if (@(Get-ChildItem $runDir -Force -ErrorAction SilentlyContinue).Count -gt 0) { throw "run dir $runDir exists and is not empty (stale artifact)" }
}
New-Item -ItemType Directory -Path $runDir -Force | Out-Null
$exeA = (Resolve-Path $ExeA).Path
$exeB = (Resolve-Path $ExeB).Path
# NOTE: offsets must stay [int] — mixing [int]0 and [long]0 as hashtable
# keys creates duplicate entries (Int32.Equals(Int64) is false), which
# silently broke the state gate on the first live run (#1302 follow-up).
$offsets = @($ScrollOffsets -split ',' | ForEach-Object { [int]$_.Trim() } | Where-Object { $null -ne $_ })
if ($offsets.Count -eq 0) { throw "-ScrollOffsets produced no offsets" }

# Resource ownership — everything registered here is reclaimed in finally.
$script:FixtureSession = $null
$script:OwnedProfiles = New-Object System.Collections.Generic.List[string]
$script:OwnedDesktops = New-Object System.Collections.Generic.List[object]
$script:OwnedJobs = New-Object System.Collections.Generic.List[IntPtr]

function Register-Desktop($handle, $name) { $script:OwnedDesktops.Add(@{ h = $handle; n = $name }) }
function Register-Job($job) { if ($job -ne [IntPtr]::Zero) { $script:OwnedJobs.Add($job) } }
function Register-Profile($path) { $script:OwnedProfiles.Add($path) }

$manifest = [ordered]@{
  runId        = $runId
  startedUtc   = $script:RunStart.ToUniversalTime().ToString('o')
  driver       = 'pane.scroll rpc -> pane.scroll_changed -> client repaint (not OS wheel)'
  exeA         = @{ path = $exeA; sha256 = (Get-FileHash $exeA -Algorithm SHA256).Hash }
  exeB         = @{ path = $exeB; sha256 = (Get-FileHash $exeB -Algorithm SHA256).Hash }
  scrollOffsets = $offsets
  builds       = @{}
  comparisons  = @()
  stateCheck   = @()
  failures     = $script:Failures
  cleanupErrors = $script:CleanupErrors
}

try {
  # -------------------------------------------------------------------------
  # Fixture herdr session — deterministic scrollable screen
  # -------------------------------------------------------------------------
  $HerdrSession = "hoxscr" + [guid]::NewGuid().ToString("N").Substring(0, 6)
  $script:FixtureSession = $HerdrSession
  $sockPath = Join-Path $env:APPDATA "herdr\sessions\$HerdrSession\herdr.sock"
  $fixLog = Join-Path $env:TEMP ("herdr-scr-" + $HerdrSession)
  Start-Process herdr -ArgumentList @("--session", $HerdrSession, "server") -WindowStyle Hidden `
    -RedirectStandardOutput "$fixLog.out" -RedirectStandardError "$fixLog.err" | Out-Null
  $dl = (Get-Date).AddSeconds(30)
  while ((Get-Date) -lt $dl -and -not (Test-Path $sockPath)) { Test-OverallDeadline; Start-Sleep -Milliseconds 400 }
  if (-not (Test-Path $sockPath)) { throw "fixture socket never appeared: $sockPath" }
  $ws = & herdr --session $HerdrSession workspace list 2>$null | ConvertFrom-Json -ErrorAction SilentlyContinue
  if (@($ws.result.workspaces).Count -eq 0) {
    & herdr --session $HerdrSession workspace create --label scr | Out-Null
    Start-Sleep -Milliseconds 800
  }
  $plist = & herdr --session $HerdrSession pane list 2>$null | ConvertFrom-Json -ErrorAction SilentlyContinue
  $paneId = @($plist.result.panes)[0].pane_id
  if (-not $paneId) { throw "no fixture pane in session $HerdrSession" }
  Note "fixture session=$HerdrSession pane=$paneId"

  # Deterministic scrollable screen. `pane run` strips embedded double
  # quotes (PS5.1 native argv transport), so the command must be
  # quote-free — bare `1..3000` prints one number per line.
  & herdr --session $HerdrSession pane send-keys $paneId C-c 2>$null | Out-Null
  Start-Sleep -Milliseconds 500
  & herdr --session $HerdrSession pane run $paneId 'cls; 1..3000; echo DONE-MARKER' 2>$null | Out-Null

  # Fixture gate 1: scrollback recorded on THE target pane.
  $sbDeadline = (Get-Date).AddSeconds(60)
  $maxOff = 0
  do {
    Start-Sleep -Milliseconds 800
    $s = Get-PaneScrollInfo $HerdrSession $paneId
    if ($s) { $maxOff = [long]$s.max_offset_from_bottom }
    Test-OverallDeadline
  } while ($maxOff -lt 500 -and (Get-Date) -lt $sbDeadline)
  Check ($maxOff -ge 500) "fixture scrollback materialized (max_offset=$maxOff)"

  # Fixture gate 2: command completed — tail shows DONE-MARKER, and the
  # scrollback content is the numbered stream, not a shell error.
  $tailDeadline = (Get-Date).AddSeconds(30)
  $tailOk = $false
  do {
    $tail = Read-PaneTail $HerdrSession $paneId 5
    if ($tail -and $tail -match 'DONE-MARKER') { $tailOk = $true; break }
    Test-OverallDeadline
    Start-Sleep -Milliseconds 500
  } while ((Get-Date) -lt $tailDeadline)
  Check $tailOk "fixture command completed (DONE-MARKER at pane tail)"
  $full = Read-PaneTail $HerdrSession $paneId 5000
  Check ($null -ne $full -and $full -match '3000' -and $full -match 'DONE-MARKER') "scrollback content contains numbered stream + marker"
  Check ($null -ne $full -and $full -notmatch 'ParserError|CategoryInfo') "fixture screen is not a shell parse-error"

  # -------------------------------------------------------------------------
  # Per-build run
  # -------------------------------------------------------------------------
  function Invoke-Build([string]$exe, [string]$tag) {
    $capDir = Join-Path $runDir $tag
    New-Item -ItemType Directory -Path $capDir -Force | Out-Null
    $build = [ordered]@{ exe = $exe; pid = $null; desktop = $null; marks = @{}; captures = @(); logs = @() }
    $deskName = "hoxay-scr-$tag-" + [guid]::NewGuid().ToString("N").Substring(0, 6)
    $deskHandle = [Iso]::CreateDesktopNamed($deskName)
    if ($deskHandle -eq [IntPtr]::Zero) { throw "CreateDesktop $tag failed" }
    Register-Desktop $deskHandle $deskName
    $build.desktop = "winsta0\$deskName"
    $profile = Join-Path $env:TEMP ("cpui-scr-$tag-" + [guid]::NewGuid().ToString("N"))
    New-Item -ItemType Directory -Path $profile -Force | Out-Null
    Register-Profile $profile
    $outLog = "$profile\out.log"; $errLog = "$profile\err.log"
    $lr = [Iso]::LaunchOnDesktop($exe, $deskName, @{
      "HERDR_T3_CONFIG_DIR" = "$profile\config"
      "HERDR_SOCKET"       = $sockPath
      "LOCALAPPDATA"       = "$profile\localappdata"
    }, $outLog, $errLog)
    if ($null -eq $lr -or $lr.Error) { throw "launch $tag failed: $(if ($null -eq $lr) {'Iso unavailable'} else {$lr.Error})" }
    $build.pid = $lr.Pid
    $job = [Iso]::CreateKillJob()   # throws -> outer finally reclaims
    Register-Job $job
    if (-not [Iso]::AssignToJob($job, $lr.Process)) { throw "AssignToJob failed for $tag pid=$($lr.Pid) — job admission denied, immediate teardown" }
    [Iso]::ArmDeadline($job, 300)
    $script:CurPid = "$($lr.Pid)"
    Note "launched $tag pid=$($lr.Pid)"
    try {
      # Operability gate: startup marks must exist; firstFrame must meet
      # the 5s SLA. Missing marks or a stall is a failure, not data.
      $t0 = Get-Date
      $marks = @{}
      $deadline = $t0.AddSeconds($BridgeDeadlineSec)
      while ((Get-Date) -lt $deadline) {
        if ((Test-Path $errLog) -and -not $marks['bridge_ready']) {
          foreach ($line in (Get-Content $errLog -ErrorAction SilentlyContinue)) {
            if ($line -match '"stage":"startup\.([a-zA-Z_.0-9]+)"[^}]*"ms":(\d+)') { $marks[$Matches[1]] = [int]$Matches[2] }
          }
        }
        if ($marks['bridge_ready'] -and $marks['view_firstFrame']) { break }
        if ([Iso]::HasExited($lr.Process)) { break }
        Test-OverallDeadline
        Start-Sleep -Milliseconds 300
      }
      $build.marks = $marks
      Check ($marks['view_firstFrame'] -ne $null) "$tag startup mark view_firstFrame present"
      Check ($marks['bridge_ready'] -ne $null) "$tag startup mark bridge_ready present"
      if ($marks['view_firstFrame']) {
        Check ($marks['view_firstFrame'] -le 5000) "$tag firstFrame $($marks['view_firstFrame'])ms <= 5000ms SLA"
      }
      Check (-not [Iso]::HasExited($lr.Process)) "$tag process alive after startup"
      Start-Sleep -Seconds $SettleSec
      Check (-not [Iso]::HasExited($lr.Process)) "$tag process alive after settle"

      # Reset scroll offset so both builds start from the identical
      # viewport (offset persists across launches on the fixture pane).
      $null = Invoke-PaneScroll $HerdrSession $paneId 0
      Check (Wait-PaneOffset $HerdrSession $paneId 0) "$tag scroll reset to offset 0"

      $j = Invoke-IsoOp $deskName "setpos:40,40,1280,800" $script:CurPid "$tag setpos"
      Check ($null -ne $j) "$tag setpos accepted"
      Start-Sleep -Milliseconds 1200
      $cap = Save-Capture $deskName "$capDir\base.png" 1280 800 "$tag base"
      Check ($null -ne $cap) "$tag base capture valid"
      if ($cap) { $build.captures += @{ name = 'base.png'; offset = 0; sha256 = $cap.sha256; bytes = $cap.bytes; w = $cap.w; h = $cap.h } }

      # Scroll sequence: RPC -> verify offset reached -> capture -> verify PNG.
      $offsetToNames = @{}
      $offsetToNames[0] = @('base.png')
      foreach ($off in $offsets) {
        Test-OverallDeadline
        $null = Invoke-PaneScroll $HerdrSession $paneId $off
        Check (Wait-PaneOffset $HerdrSession $paneId $off) "$tag scroll offset $off reached"
        Start-Sleep -Milliseconds 150
        $name = "s$off.png"
        $cap = Save-Capture $deskName "$capDir\$name" 1280 800 "$tag $name"
        Check ($null -ne $cap) "$tag $name capture valid"
        if ($cap) {
          $build.captures += @{ name = $name; offset = $off; sha256 = $cap.sha256; bytes = $cap.bytes; w = $cap.w; h = $cap.h }
          if (-not $offsetToNames.ContainsKey($off)) { $offsetToNames[$off] = @() }
          $offsetToNames[$off] += $name
        }
      }
      # Return-to-bottom settle capture (offset already 0 only if plan ends
      # there; always reset explicitly for a deterministic final state).
      $null = Invoke-PaneScroll $HerdrSession $paneId 0
      Check (Wait-PaneOffset $HerdrSession $paneId 0) "$tag scroll returned to offset 0"
      Start-Sleep -Milliseconds 900
      $cap = Save-Capture $deskName "$capDir\final.png" 1280 800 "$tag final"
      Check ($null -ne $cap) "$tag final capture valid"
      if ($cap) {
        $build.captures += @{ name = 'final.png'; offset = 0; sha256 = $cap.sha256; bytes = $cap.bytes; w = $cap.w; h = $cap.h }
        $offsetToNames[0] += 'final.png'
      }

      # State gate: same offset -> same capture; distinct offsets ->
      # distinct captures. A static/error screen cannot pass. Missing
      # expected captures are themselves a state-gate failure — never
      # report ok on an incomplete capture set.
      $expectedNames = @('base.png') + @($offsets | ForEach-Object { "s$_.png" }) + @('final.png')
      $haveNames = @($build.captures | ForEach-Object { $_.name })
      $missingCaps = @($expectedNames | Where-Object { $haveNames -notcontains $_ })
      foreach ($mn in $missingCaps) { Fail "$tag state gate: expected capture missing: $mn" }
      $stateMap = @{}
      foreach ($c in $build.captures) { $stateMap[$c.name] = $c.sha256 }
      $problems = Test-ScrollStates $stateMap $offsetToNames
      foreach ($p in $problems) { Fail "$tag state gate: $p" }
      if ($missingCaps.Count -eq 0 -and $problems.Count -eq 0) { Note "ok: $tag state gate (distinct offsets render distinctly, offset 0 reproduces)" }

      # Preserve app logs before profile teardown.
      foreach ($lg in @(@('stdout', $outLog), @('stderr', $errLog))) {
        if (Test-Path $lg[1]) { $dst = Join-Path $capDir "$($lg[0]).log"; Copy-Item $lg[1] $dst -Force; $build.logs += $dst }
      }
      $diag = Join-Path $profile "config\logs\diag.jsonl"
      if (Test-Path $diag) { $dst = Join-Path $capDir "diag.jsonl"; Copy-Item $diag $dst -Force; $build.logs += $dst }
    } finally {
      try { [Iso]::TerminateJob($job) } catch { $script:CleanupErrors.Add("$tag TerminateJob: $_") }
      try { [Iso]::DisarmDeadline() } catch {}
      try { [Iso]::CloseDesktopHandle($deskHandle) | Out-Null } catch { $script:CleanupErrors.Add("$tag CloseDesktopHandle: $_") }
      Start-Sleep -Milliseconds 500
      try {
        if (Test-Path $profile) { Remove-Item -Recurse -Force $profile -ErrorAction Stop }
        if (Test-Path $profile) { $script:CleanupErrors.Add("$tag profile still present after removal: $profile") }
      } catch { $script:CleanupErrors.Add("$tag profile removal: $_") }
      try { [GC]::Collect(); [GC]::WaitForPendingFinalizers() } catch {}
    }
    $manifest.builds[$tag] = $build
    return $build
  }

  $buildA = Invoke-Build $exeA 'A'
  $buildB = Invoke-Build $exeB 'B'

  # -------------------------------------------------------------------------
  # Equivalence gate — fixed expected manifest, both dirs, fresh hashes.
  # -------------------------------------------------------------------------
  $expected = @('base.png') + @($offsets | ForEach-Object { "s$_.png" }) + @('final.png')
  $cmp = Compare-CaptureSets (Join-Path $runDir 'A') (Join-Path $runDir 'B') $expected
  foreach ($m in $cmp.missing) { Fail "capture missing: $m" }
  foreach ($d in $cmp.diffs) { Fail "capture differs A vs B: $d" }
  if ($cmp.missing.Count -eq 0 -and $cmp.diffs.Count -eq 0) { Note "ok: all $($expected.Count) capture pairs byte-identical" }
  $manifest.comparisons = @($expected | ForEach-Object {
    $pa = Join-Path $runDir "A\$_"; $pb = Join-Path $runDir "B\$_"
    $ha = if (Test-Path $pa) { (Get-FileHash $pa -Algorithm SHA256).Hash } else { $null }
    $hb = if (Test-Path $pb) { (Get-FileHash $pb -Algorithm SHA256).Hash } else { $null }
    @{ name = $_; a = $ha; b = $hb; equal = ($null -ne $ha -and $ha -eq $hb) }
  })
} catch {
  Fail "harness exception: $_"
  Note $_.ScriptStackTrace
} finally {
  # Reclaim everything registered, in reverse order of acquisition.
  foreach ($d in $script:OwnedDesktops) {
    try { [Iso]::CloseDesktopHandle($d.h) | Out-Null } catch { $script:CleanupErrors.Add("desktop $($d.n): $_") }
  }
  foreach ($j in $script:OwnedJobs) { try { [Iso]::TerminateJob($j) } catch { $script:CleanupErrors.Add("job: $_") } }
  foreach ($p in $script:OwnedProfiles) {
    try {
      if (Test-Path $p) { Remove-Item -Recurse -Force $p -ErrorAction Stop }
      if (Test-Path $p) { $script:CleanupErrors.Add("profile residue: $p") }
    } catch { $script:CleanupErrors.Add("profile $p : $_") }
  }
  if ($script:FixtureSession) {
    try { & herdr session stop $script:FixtureSession 2>$null | Out-Null; if ($LASTEXITCODE -ne 0) { $script:CleanupErrors.Add("herdr session stop exit=$LASTEXITCODE") } } catch { $script:CleanupErrors.Add("session stop: $_") }
    try { & herdr session delete $script:FixtureSession 2>$null | Out-Null; if ($LASTEXITCODE -ne 0) { $script:CleanupErrors.Add("herdr session delete exit=$LASTEXITCODE") } } catch { $script:CleanupErrors.Add("session delete: $_") }
  }
}

$manifest.finishedUtc = (Get-Date).ToUniversalTime().ToString('o')
$manifest.failures = @($script:Failures)
$manifest.cleanupErrors = @($script:CleanupErrors)
try { $manifest | ConvertTo-Json -Depth 8 | Set-Content (Join-Path $runDir 'manifest.json') -Encoding utf8 } catch { Note "manifest write failed: $_" }

foreach ($f in $script:Failures) { Note "FAILURE: $f" }
foreach ($e in $script:CleanupErrors) { Note "CLEANUP-ERROR: $e" }
if ($script:Failures.Count -gt 0 -or $script:CleanupErrors.Count -gt 0) { exit 1 }
Note "PASS: run $runId — state gate + equivalence gate + teardown all clean"
exit 0
