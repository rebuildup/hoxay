# cpui-fontprobe.ps1 — Windows font-fallback evidence probe (#1202 W2, #1341).
#
# Sends a deterministic glyph corpus to a fixture herdr pane through the
# product's own data path (`herdr pane send-text` + `send-keys Enter` —
# the same PTY bytes a keyboard would produce, NOT OS-level input which
# cannot reach a private-desktop window), lets the CPUI app render it,
# and captures the window. The PNG is the evidence artifact: an
# independent reviewer reads it to confirm Japanese / full-width /
# combining / emoji / PUA / non-BMP glyphs actually rasterize instead of
# collapsing to .notdef boxes.
#
# Input-integrity gate (#1341): every probe's expected payload is compared
# against the pane content at Unicode-scalar level, read back over the
# herdr socket API (`pane.read`, UTF-8 JSON). `herdr pane read` CLI
# stdout is NOT used for gating — PS5.1 decodes native stdout through the
# ANSI codepage, which mojibakes non-ASCII output and would both hide
# real corruption and invent fake corruption. There is no warmup: the
# first non-ASCII send to a fresh pane IS the cold-input verdict. (The
# earlier "first send mojibake" observation was this read-side decode
# artifact — cold/warm scalar dumps of CLI argv and RPC send paths both
# showed byte-exact payloads; see issue #1341.)
#
# Fail-closed contract identical to cpui-scrolldiff.ps1: fixture gates
# (pane received every probe payload scalar-exact), startup gates (marks
# present, firstFrame <= 5s SLA), capture gate (valid PNG, expected
# dims), owned teardown in finally, cleanup errors fail the run.
#
#   powershell -File cpui-fontprobe.ps1 -ExePath <hoxay.exe> -OutDir <dir>
#   powershell -File cpui-fontprobe.ps1 -SelfTest        # no fixture/app
#
# Requires a dist-layout exe (ghostty-vt.dll beside it). Non-interference:
# private desktop, throwaway LOCALAPPDATA/profile, fixture session fully
# torn down, no foreground/clipboard/input on the user desktop.
param(
  [string]$ExePath,
  [string]$OutDir,
  [int]$SettleSec = 8,
  [int]$RenderWaitMs = 3000,
  [int]$BridgeDeadlineSec = 60,
  [int]$OverallDeadlineSec = 600,
  [int]$RpcTimeoutMs = 8000,
  [switch]$PerProbe,
  [switch]$SelfTest
)
$ErrorActionPreference = 'Stop'

. (Join-Path $PSScriptRoot "cpui-iso.ps1")

$script:Failures = New-Object System.Collections.Generic.List[string]
$script:CleanupErrors = New-Object System.Collections.Generic.List[string]
$script:RunStart = Get-Date
function Note([string]$m) { Write-Host "[fontprobe] $m" }
function Fail([string]$m) { $script:Failures.Add($m); Note "FAIL: $m" }
function Check([bool]$cond, [string]$m) { if (-not $cond) { Fail $m } else { Note "ok: $m" } }
function Test-OverallDeadline {
  if (((Get-Date) - $script:RunStart).TotalSeconds -gt $script:OverallDeadlineSec) {
    throw "overall deadline ${script:OverallDeadlineSec}s exceeded"
  }
}

# ---------------------------------------------------------------------------
# Unicode helpers — the script file stays pure ASCII (PS5.1 reads BOM-less
# .ps1 as ANSI; literals would mojibake), so all non-ASCII payloads are
# built from codepoints.
# ---------------------------------------------------------------------------
function Utf32Text([int[]]$codes) { return (-join ($codes | ForEach-Object { [char]::ConvertFromUtf32($_) })) }

# Scalar-level payload comparison. UTF-16 code units are compared as-is:
# surrogate pairs must match exactly, so a lone surrogate or a substituted
# U+FFFD fails. Returns $true on exact equality; $Detail gets a readable
# first-difference description otherwise.
function Compare-Payload([string]$Expected, [string]$Actual, [ref]$Detail) {
  $e = $Expected.ToCharArray(); $a = $Actual.ToCharArray()
  if ($e.Count -ne $a.Count) { $Detail.Value = "length $($a.Count) != expected $($e.Count)"; return $false }
  for ($i = 0; $i -lt $e.Count; $i++) {
    if ([int]$e[$i] -ne [int]$a[$i]) {
      $Detail.Value = ("code unit U+{0:X4} != expected U+{1:X4} at index {2}" -f [int]$a[$i], [int]$e[$i], $i)
      return $false
    }
  }
  return $true
}

# Finds the pane output line equal to the echoed probe payload. `echo
# '...'` emits the payload verbatim on its own line; trailing cell padding
# is trimmed, leading content must match from column 0.
function Find-PayloadLine([string]$PaneText, [string]$Expected) {
  foreach ($line in ($PaneText -split "`n")) {
    $trimmed = $line.TrimEnd("`r", ' ')
    $d = $null
    if (Compare-Payload $Expected $trimmed ([ref]$d)) { return $trimmed }
  }
  return $null
}

# ---------------------------------------------------------------------------
# herdr socket API client — one JSON request per named-pipe connection.
# On Windows herdr.sock is a marker; the server listens on \\.\pipe\<same
# path> (crates/herdr-bridge/src/lib.rs socket_address). Response read has
# an explicit deadline — a silent server must not hang the harness.
# Strings are JSON-escaped via ConvertTo-Json so Unicode payloads survive.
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
      $sr = New-Object System.IO.StreamReader($c, [Text.Encoding]::UTF8)
      $readTask = $sr.ReadLineAsync()
      if (-not $readTask.Wait($TimeoutMs)) { throw "RPC response deadline ${TimeoutMs}ms exceeded" }
      return $readTask.Result
    } finally {
      if ($null -ne $sr) { $sr.Dispose() }
    }
  } finally { $c.Close() }
}

function ConvertTo-HerdrApiJson([string]$Method, [hashtable]$Params, [string]$Id = 'fontprobe') {
  $paramsJson = ($Params.GetEnumerator() | ForEach-Object {
    $v = $_.Value
    if ($v -is [string]) { '"' + $_.Key + '":' + (ConvertTo-Json $v -Compress) } else { '"' + $_.Key + '":' + $v }
  }) -join ','
  return '{"id":"' + $Id + '","method":"' + $Method + '","params":{' + $paramsJson + '}}'
}

function Send-HerdrApi([string]$Session, [string]$Method, [hashtable]$Params, [int]$TimeoutMs = 8000) {
  $sock = Join-Path $env:APPDATA "herdr\sessions\$Session\herdr.sock"
  $pipeName = '\\.\pipe\' + $sock
  return Send-HerdrApiCore $pipeName (ConvertTo-HerdrApiJson $Method $Params) $TimeoutMs
}

# pane.read over the socket API — UTF-8 JSON end to end, unlike the CLI
# whose stdout decode is ANSI-dependent in PS5.1.
function Read-PaneText([string]$Session, [string]$PaneId, [int]$Lines) {
  $resp = Send-HerdrApi $Session 'pane.read' @{ pane_id = $PaneId; source = 'recent'; lines = $Lines } $script:RpcTimeoutMs
  if ($null -eq $resp) { return $null }
  try { $j = $resp | ConvertFrom-Json } catch { return $null }
  if ($j.PSObject.Properties.Name -contains 'error') { return $null }
  return $j.result.read.text
}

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

# Probe corpus — every probe echoes as `echo '<payload>'` so the pane
# output line equals the payload verbatim and can be scalar-compared.
# Missing-glyph expectations are separated: `pua` probes Private Use
# (expected .notdef render — PNG evidence only), `repchar` probes U+FFFD
# (a real, renderable character), `cjkext` probes CJK Ext-B (fixed by the
# #1341 windows.rs patch — simsunb/mingliub). All payloads still get the
# scalar-exact input gate.
$probes = @(
  @{ tag = 'ascii';  text = "FP-ASCII The quick brown fox 0123456789" }
  @{ tag = 'jp';     text = "FP-JP " + (Utf32Text @(0x3042,0x3044,0x3046,0x3048,0x304A,0x6F22,0x5B57,0x4EA4,0x3058,0x308A,0x6587)) }
  @{ tag = 'fw';     text = "FP-FW " + (Utf32Text @(0xFF21,0xFF22,0xFF23,0xFF11,0xFF12,0xFF13,0xFF08,0xFF09,0x30FC)) }
  @{ tag = 'cmb';    text = "FP-CMB e" + (Utf32Text @(0x0301)) + " " + (Utf32Text @(0x30AB,0x3099)) }
  @{ tag = 'emoji';  text = "FP-EMOJI " + (Utf32Text @(0x1F600,0x1F389,0x1F44D,0x1F3FD)) + " " + (Utf32Text @(0x1F680)) }
  @{ tag = 'pua';    text = "FP-PUA " + (Utf32Text @(0xE000,0xF8FF)) }
  @{ tag = 'repchar'; text = "FP-REP " + (Utf32Text @(0xFFFD)) }
  @{ tag = 'cjkext'; text = "FP-CJKEXT " + (Utf32Text @(0x20000,0x20001)) }
)

# ---------------------------------------------------------------------------
# -SelfTest: exercise the payload gate and JSON builder without a fixture.
# Negative cases MUST be rejected — a gate that accepts corruption is the
# defect this script exists to prevent.
# ---------------------------------------------------------------------------
if ($SelfTest) {
  $st = New-Object System.Collections.Generic.List[string]
  function St-Expect([bool]$cond, [string]$name) {
    if ($cond) { Write-Host "[selftest] ok: $name" } else { $script:Failures.Add("selftest: $name"); Write-Host "[selftest] FAIL: $name" }
  }
  $jp = "FP-JP " + (Utf32Text @(0x3042,0x3044,0x6F22))
  $emoji = "FP-EMOJI " + (Utf32Text @(0x1F600))
  $d = $null
  # $jp = "FP-JP " + 3 scalars at indices 6..8; build negatives from
  # codepoints too — this file must stay pure ASCII for PS5.1.
  St-Expect ((Compare-Payload $jp $jp ([ref]$d)) -eq $true) "exact payload accepted"
  St-Expect ((Compare-Payload $jp ($jp.Substring(0, 8)) ([ref]$d)) -eq $false) "missing char rejected"
  $jpSub = $jp.Substring(0, 6) + (Utf32Text @(0xFFFD)) + $jp.Substring(7)
  St-Expect ((Compare-Payload $jp $jpSub ([ref]$d)) -eq $false) "U+FFFD substitution rejected"
  St-Expect ((Compare-Payload $jp (Utf32Text @(0x3042,0x3044,0x0068,0x0061,0x006E,0x0067)) ([ref]$d)) -eq $false) "mojibake rejected"
  St-Expect ((Compare-Payload $emoji ($emoji + 'x') ([ref]$d)) -eq $false) "trailing junk rejected"
  $lone = $emoji.Substring(0, $emoji.Length - 2) + [char]0xDE00  # unpaired low surrogate tail
  St-Expect ((Compare-Payload $emoji $lone ([ref]$d)) -eq $false) "lone surrogate rejected"
  $paneText = "PS C:\>`r`n$jp`r`n$emoji`r`nPS C:\>`r`n"
  St-Expect ((Find-PayloadLine $paneText $jp) -eq $jp) "payload line found in pane text"
  St-Expect ($null -eq (Find-PayloadLine $paneText ("FP-JP " + (Utf32Text @(0x3042))))) "absent payload not found"
  $json = ConvertTo-HerdrApiJson 'pane.send_text' @{ pane_id = 'w1:p1'; text = "echo '" + $jp + "'" }
  St-Expect ($json -like '*"text":"echo*') "json carries text param"
  try { $null = $json | ConvertFrom-Json; St-Expect $true "json parses" } catch { St-Expect $false "json parses" }
  $rt = (ConvertTo-HerdrApiJson 'x' @{ t = 'a"b\c' } | ConvertFrom-Json).params.t
  St-Expect ($rt -eq 'a"b\c') "json string escaping roundtrips"
  foreach ($f in $script:Failures) { Note "FAILURE: $f" }
  if ($script:Failures.Count -gt 0) { exit 1 }
  Note "selftest PASS"
  exit 0
}

if (-not $ExePath -or -not $OutDir) { throw "-ExePath -OutDir are required (or -SelfTest)" }
$exe = (Resolve-Path $ExePath).Path
New-Item -ItemType Directory -Path $OutDir -Force | Out-Null
$runId = (Get-Date).ToString('yyyyMMdd-HHmmss') + '-' + [guid]::NewGuid().ToString('N').Substring(0, 6)
$runDir = Join-Path $OutDir $runId
New-Item -ItemType Directory -Path $runDir -Force | Out-Null

# Resource ownership — everything registered here is reclaimed in finally.
$script:FixtureSession = $null
$script:OwnedProfiles = New-Object System.Collections.Generic.List[string]
$script:OwnedDesktops = New-Object System.Collections.Generic.List[object]
$script:OwnedJobs = New-Object System.Collections.Generic.List[IntPtr]

function Register-Desktop($handle, $name) { $script:OwnedDesktops.Add(@{ h = $handle; n = $name }) }
function Register-Job($job) { if ($job -ne [IntPtr]::Zero) { $script:OwnedJobs.Add($job) } }
function Register-Profile($path) { $script:OwnedProfiles.Add($path) }

$manifest = [ordered]@{
  runId      = $runId
  startedUtc = $script:RunStart.ToUniversalTime().ToString('o')
  driver     = 'herdr pane send-text/send-keys -> PTY -> terminal render (not OS input); payload gate via pane.read RPC (UTF-8)'
  exe        = @{ path = $exe; sha256 = (Get-FileHash $exe -Algorithm SHA256).Hash }
  probes     = @($probes | ForEach-Object { $_.tag })
  marks      = @{}
  panePayloads = @{}
  probeCaptures = @()
  capture    = $null
  failures   = $script:Failures
  cleanupErrors = $script:CleanupErrors
}

$deskName = $null; $deskHandle = [IntPtr]::Zero; $job = [IntPtr]::Zero
$lr = $null; $profile = $null

try {
  # -------------------------------------------------------------------------
  # Fixture herdr session
  # -------------------------------------------------------------------------
  $HerdrSession = "hoxfnt" + [guid]::NewGuid().ToString("N").Substring(0, 6)
  $script:FixtureSession = $HerdrSession
  $sockPath = Join-Path $env:APPDATA "herdr\sessions\$HerdrSession\herdr.sock"
  $fixLog = Join-Path $env:TEMP ("herdr-fnt-" + $HerdrSession)
  Start-Process herdr -ArgumentList @("--session", $HerdrSession, "server") -WindowStyle Hidden `
    -RedirectStandardOutput "$fixLog.out" -RedirectStandardError "$fixLog.err" | Out-Null
  $dl = (Get-Date).AddSeconds(30)
  while ((Get-Date) -lt $dl -and -not (Test-Path $sockPath)) { Test-OverallDeadline; Start-Sleep -Milliseconds 400 }
  if (-not (Test-Path $sockPath)) { throw "fixture socket never appeared: $sockPath" }
  $ws = & herdr --session $HerdrSession workspace list 2>$null | ConvertFrom-Json -ErrorAction SilentlyContinue
  if (@($ws.result.workspaces).Count -eq 0) {
    & herdr --session $HerdrSession workspace create --label fnt | Out-Null
    Start-Sleep -Milliseconds 800
  }
  $plist = & herdr --session $HerdrSession pane list 2>$null | ConvertFrom-Json -ErrorAction SilentlyContinue
  $paneId = @($plist.result.panes)[0].pane_id
  if (-not $paneId) { throw "no fixture pane in session $HerdrSession" }
  Note "fixture session=$HerdrSession pane=$paneId"

  # Clear the pane, then gate on shell readiness: the first probe must not
  # race the `cls` Enter still being processed (its text would be eaten by
  # the shell line editor). `pane run` sends text+Enter; polling the pane
  # tail for the sentinel proves the shell consumed it and sits at a prompt.
  & herdr --session $HerdrSession pane run $paneId 'cls' 2>$null | Out-Null
  Start-Sleep -Milliseconds 800
  & herdr --session $HerdrSession pane run $paneId 'echo __FNT_READY__' 2>$null | Out-Null
  $readyDeadline = (Get-Date).AddSeconds(20)
  $shellReady = $false
  do {
    $rtail = Read-PaneText $HerdrSession $paneId 10
    if ($rtail -and $rtail -match '__FNT_READY__') { $shellReady = $true; break }
    Test-OverallDeadline
    Start-Sleep -Milliseconds 500
  } while ((Get-Date) -lt $readyDeadline)
  Check $shellReady "fixture shell at prompt (sentinel echoed)"

  # -------------------------------------------------------------------------
  # Launch on private desktop
  # -------------------------------------------------------------------------
  $deskName = "hoxay-fnt-" + [guid]::NewGuid().ToString("N").Substring(0, 6)
  $deskHandle = [Iso]::CreateDesktopNamed($deskName)
  if ($deskHandle -eq [IntPtr]::Zero) { throw "CreateDesktop failed" }
  Register-Desktop $deskHandle $deskName
  $profile = Join-Path $env:TEMP ("cpui-fnt-" + [guid]::NewGuid().ToString("N"))
  New-Item -ItemType Directory -Path $profile -Force | Out-Null
  Register-Profile $profile
  $outLog = "$profile\out.log"; $errLog = "$profile\err.log"
  $lr = [Iso]::LaunchOnDesktop($exe, $deskName, @{
    "HERDR_T3_CONFIG_DIR" = "$profile\config"
    "HERDR_SOCKET"       = $sockPath
    "LOCALAPPDATA"       = "$profile\localappdata"
  }, $outLog, $errLog)
  if ($null -eq $lr -or $lr.Error) { throw "launch failed: $(if ($null -eq $lr) {'Iso unavailable'} else {$lr.Error})" }
  $job = [Iso]::CreateKillJob()
  Register-Job $job
  if (-not [Iso]::AssignToJob($job, $lr.Process)) { throw "AssignToJob failed for pid=$($lr.Pid)" }
  [Iso]::ArmDeadline($job, 300)
  $script:CurPid = "$($lr.Pid)"
  Note "launched pid=$($lr.Pid)"

  # Startup gates: marks present, firstFrame within SLA, process alive.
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
  $manifest.marks = $marks
  Check ($marks['view_firstFrame'] -ne $null) "startup mark view_firstFrame present"
  Check ($marks['bridge_ready'] -ne $null) "startup mark bridge_ready present"
  if ($marks['view_firstFrame']) { Check ($marks['view_firstFrame'] -le 5000) "firstFrame $($marks['view_firstFrame'])ms <= 5000ms SLA" }
  Check (-not [Iso]::HasExited($lr.Process)) "process alive after startup"
  Start-Sleep -Seconds $SettleSec
  Check (-not [Iso]::HasExited($lr.Process)) "process alive after settle"

  # Position + settle, then drive the glyph corpus through the PTY.
  $j = [Iso]::RunOnDesktop($deskName, "setpos:40,40,1280,800", $script:CurPid) | ConvertFrom-Json
  if ($j.error) { throw "setpos error: $($j.error)" }
  Check ($j.ok -eq $true) "setpos accepted"
  Start-Sleep -Milliseconds 1200

  # `echo '<payload>'` (single-quoted) makes each probe emit its payload
  # verbatim on one output line — the scalar gate compares that line to
  # the expected payload exactly. No warmup: probe order puts `jp` early
  # so the first non-ASCII send is itself gated (cold-input verdict).
  # -PerProbe captures each probe on a cleared screen so every PNG holds
  # exactly one glyph line — trivially analyzable evidence per class.
  $payloadSeen = @{}
  $probeCaptures = @()
  foreach ($p in $probes) {
    Test-OverallDeadline
    if ($PerProbe) {
      & herdr --session $HerdrSession pane run $paneId 'cls' 2>$null | Out-Null
      Start-Sleep -Milliseconds 600
    }
    & herdr --session $HerdrSession pane send-text $paneId ("echo '" + $p.text + "'") 2>$null | Out-Null
    if ($LASTEXITCODE -ne 0) { Fail "send-text $($p.tag) exit=$LASTEXITCODE"; continue }
    & herdr --session $HerdrSession pane send-keys $paneId Enter 2>$null | Out-Null
    Start-Sleep -Milliseconds 250
    if ($PerProbe) {
      Start-Sleep -Milliseconds $RenderWaitMs
      $pp = Join-Path $runDir ("probe-" + $p.tag + ".png")
      $raw = [Iso]::RunOnDesktop($deskName, "shot:$pp", $script:CurPid)
      $pshot = $null
      try { $pshot = $raw | ConvertFrom-Json } catch {}
      $pinfo = Read-PngInfo $pp
      if ($pinfo.ok -and $pinfo.w -eq 1280 -and $pinfo.h -eq 800) {
        $probeCaptures += @{ tag = $p.tag; path = $pp; sha256 = (Get-FileHash $pp -Algorithm SHA256).Hash; bytes = $pinfo.bytes }
        Note "probe capture $($p.tag): $pp"
      } else {
        Fail "probe-$($p.tag) capture invalid ($($pinfo.err)) shot=$($pshot | ConvertTo-Json -Compress)"
      }
    }
    # Scalar-exact payload gate, immediately after each probe — in
    # PerProbe mode cls wipes scrollback, so evidence cannot wait.
    $ptail = Read-PaneText $HerdrSession $paneId 60
    $found = $null
    if ($null -ne $ptail) { $found = Find-PayloadLine $ptail $p.text }
    $payloadSeen[$p.tag] = ($null -ne $found)
    if ($null -eq $found) {
      $sample = if ($null -ne $ptail) { ($ptail -split "`n" | Select-Object -Last 4) -join ' | ' } else { 'pane.read empty' }
      Fail "pane payload $($p.tag) not scalar-exact (tail: $sample)"
    } else {
      Note "ok: pane payload $($p.tag) scalar-exact"
    }
  }
  $manifest.probeCaptures = $probeCaptures
  if (-not $PerProbe) { Start-Sleep -Milliseconds $RenderWaitMs }
  $manifest.panePayloads = $payloadSeen

  # Capture — shot op result verified, PNG validated.
  $capPath = Join-Path $runDir "fontprobe.png"
  $raw = [Iso]::RunOnDesktop($deskName, "shot:$capPath", $script:CurPid)
  $shot = $null
  try { $shot = $raw | ConvertFrom-Json } catch { Fail "shot unparseable: $raw" }
  if ($shot) {
    if ($shot.error) { Fail "shot error: $($shot.error)" }
    elseif ($shot.w -ne 1280 -or $shot.h -ne 800) { Fail "shot dims $($shot.w)x$($shot.h) expected 1280x800" }
  }
  $info = Read-PngInfo $capPath
  Check $info.ok "capture PNG valid ($($info.err))"
  if ($info.ok -and $info.w -eq 1280 -and $info.h -eq 800) {
    $manifest.capture = @{ path = $capPath; sha256 = (Get-FileHash $capPath -Algorithm SHA256).Hash; bytes = $info.bytes; w = $info.w; h = $info.h }
    Note "capture: $capPath ($($info.bytes) bytes)"
  }

  # Preserve app logs before profile teardown.
  foreach ($lg in @(@('stdout', $outLog), @('stderr', $errLog))) {
    if (Test-Path $lg[1]) { Copy-Item $lg[1] (Join-Path $runDir "$($lg[0]).log") -Force }
  }
  $diag = Join-Path $profile "config\logs\diag.jsonl"
  if (Test-Path $diag) { Copy-Item $diag (Join-Path $runDir "diag.jsonl") -Force }
} catch {
  Fail "harness exception: $_"
  Note $_.ScriptStackTrace
} finally {
  # Per-resource teardown with verified results, then outer sweep.
  if ($null -ne $job -and $job -ne [IntPtr]::Zero) { try { [Iso]::TerminateJob($job) } catch { $script:CleanupErrors.Add("TerminateJob: $_") } }
  try { [Iso]::DisarmDeadline() } catch {}
  if ($null -ne $deskHandle -and $deskHandle -ne [IntPtr]::Zero) { try { [Iso]::CloseDesktopHandle($deskHandle) | Out-Null } catch { $script:CleanupErrors.Add("CloseDesktopHandle: $_") } }
  Start-Sleep -Milliseconds 500
  if ($null -ne $profile) {
    try {
      if (Test-Path $profile) { Remove-Item -Recurse -Force $profile -ErrorAction Stop }
      if (Test-Path $profile) { $script:CleanupErrors.Add("profile residue: $profile") }
    } catch { $script:CleanupErrors.Add("profile removal: $_") }
  }
  if ($script:FixtureSession) {
    try { & herdr session stop $script:FixtureSession 2>$null | Out-Null; if ($LASTEXITCODE -ne 0) { $script:CleanupErrors.Add("session stop exit=$LASTEXITCODE") } } catch { $script:CleanupErrors.Add("session stop: $_") }
    try { & herdr session delete $script:FixtureSession 2>$null | Out-Null; if ($LASTEXITCODE -ne 0) { $script:CleanupErrors.Add("session delete exit=$LASTEXITCODE") } } catch { $script:CleanupErrors.Add("session delete: $_") }
    $sessDir = Join-Path $env:APPDATA "herdr\sessions\$($script:FixtureSession)"
    if (Test-Path $sessDir) { $script:CleanupErrors.Add("fixture session dir residue: $sessDir") }
  }
  try { [GC]::Collect(); [GC]::WaitForPendingFinalizers() } catch {}
}

$manifest.finishedUtc = (Get-Date).ToUniversalTime().ToString('o')
$manifest.failures = @($script:Failures)
$manifest.cleanupErrors = @($script:CleanupErrors)
try { $manifest | ConvertTo-Json -Depth 8 | Set-Content (Join-Path $runDir 'manifest.json') -Encoding utf8 } catch { Note "manifest write failed: $_" }

foreach ($f in $script:Failures) { Note "FAILURE: $f" }
foreach ($e in $script:CleanupErrors) { Note "CLEANUP-ERROR: $e" }
if ($script:Failures.Count -gt 0 -or $script:CleanupErrors.Count -gt 0) { exit 1 }
Note "PASS: run $runId — payloads scalar-exact, capture valid, teardown clean"
exit 0
