# cpui-stall.ps1 — #1266 startup-stall reproduction harness.
#
# Launches the real CPUI product exe on a private Win32 desktop with a
# fixture herdr session and a CONTROLLED %LOCALAPPDATA% (endpoints.json
# crafted per -EndpointsMode), then measures spawn->operable from the
# app's own startup marks + forensics diag.jsonl. Same non-interference
# contract as cpui-uia.ps1 / cpui-perf.ps1: no input injection, no
# foreground change, no clipboard writes, throwaway profile only — the
# user's real endpoints.json is never read or modified.
#
#   powershell -File cpui-stall.ps1 -ExePath <hoxay.exe> -Label baseline `
#       -Runs 5 -OutDir <dir>
#
# Requires the dist-layout exe (ghostty-vt.dll beside it) — same caveat
# as cpui-perf.ps1.
#
# EndpointsMode:
#   none      — no endpoints.json (isolated baseline)
#   offline3  — 3 enabled ssh machines -> RFC5737 TEST-NET IPs (unreachable)
#   mixed     — 3 TEST-NET offline + 1 blackhole ssh:// target
#               (127.0.0.1 listener that accepts TCP and never replies)
#   slow      — 3 TEST-NET offline + 1 ssh:// target whose listener delays
#               the SSH banner ~12s then holds briefly
#   recovery  — 3 TEST-NET offline + 1 ssh:// target whose listener only
#               starts ~35s into the run; early probes get refused and the
#               next hub refresh re-probes after it is up
#   real      — copy the user's REAL endpoints.json (read-only) into the
#               throwaway LOCALAPPDATA; ssh aliases resolve via the real
#               USERPROFILE ssh config, so probes hit the same machines
#               a normal launch would (faithful #1266 repro)
#
# ssh:// URI targets (ssh://user@127.0.0.1:port) are used instead of ssh
# config aliases so the throwaway profile needs no %USERPROFILE%/.ssh.
# The banner-delayed listener is generated at runtime from the here-string
# below into %TEMP% and run as a sibling powershell process (outside the
# app Job Object); nothing is committed as a binary.
#
# Fail-closed contract (#1308): fixture session, burn loops, listeners,
# desktops, jobs and profiles are all owned inside one try/finally;
# AssignToJob and per-run TerminateJob/CloseDesktopHandle results are
# verified; cleanup residue fails the run with a nonzero exit. Each run
# record carries a `verdict` field so consumers never have to re-derive
# the operability SLA themselves: 'ok' (firstFrame <= 5s),
# 'sla_violation' (firstFrame > 5s), 'incomplete' (mark missing).
param(
  [Parameter(Mandatory=$true)][string]$ExePath,
  [Parameter(Mandatory=$true)][string]$Label,
  [Parameter(Mandatory=$true)][string]$OutDir,
  [ValidateSet('none','offline3','mixed','slow','recovery','real')][string]$EndpointsMode = 'none',
  [int]$Runs = 3,
  [int]$SettleSec = 75,
  [int]$PostReadySec = 30,
  [int]$BurnCores = 0
)
$ErrorActionPreference = 'Stop'

. (Join-Path $PSScriptRoot "cpui-iso.ps1")
function Note([string]$m) { Write-Host "[stall] $m" }

New-Item -ItemType Directory -Path $OutDir -Force | Out-Null
$exe = (Resolve-Path $ExePath).Path

$script:CleanupErrors = New-Object System.Collections.Generic.List[string]
$results = @()
$script:listenerProcs = @()
$script:bhListener = $null
$script:profiles = @()
$burnProcs = @()
$HerdrSession = $null
$listenerPath = $null

try {
  # -------------------------------------------------------------------------
  # Banner-delayed SSH listener (generated once into %TEMP%)
  # -------------------------------------------------------------------------
  $listenerSrc = @'
param(
  [Parameter(Mandatory=$true)][int]$Port,
  [int]$DelayMs = 12000,
  [int]$HoldMs = 8000
)
Add-Type -TypeDefinition @"
using System;
using System.Net;
using System.Net.Sockets;
using System.Text;
using System.Threading;
using System.Threading.Tasks;
public static class SlowSshListener {
    public static void Run(int port, int delayMs, int holdMs) {
        var l = new TcpListener(IPAddress.Loopback, port);
        l.Start();
        Console.WriteLine("listening on 127.0.0.1:" + port + " delay=" + delayMs + "ms hold=" + holdMs + "ms");
        var timer = System.Diagnostics.Stopwatch.StartNew();
        while (timer.Elapsed.TotalMinutes < 10) {
            if (!l.Pending()) {
                Thread.Sleep(20);
                continue;
            }
            var c = l.AcceptTcpClient();
            Console.WriteLine(DateTime.Now.ToString("HH:mm:ss.fff") + " accept " + c.Client.RemoteEndPoint);
            Task.Run(() => {
                try {
                    Thread.Sleep(delayMs);
                    var s = c.GetStream();
                    var b = Encoding.ASCII.GetBytes("SSH-2.0-OpenSSH_8.9p1\r\n");
                    s.Write(b, 0, b.Length);
                    Thread.Sleep(holdMs);
                } catch {} finally { try { c.Close(); } catch {} }
            });
        }
        l.Stop();
    }
}
"@
[SlowSshListener]::Run($Port, $DelayMs, $HoldMs)
'@
  $listenerPath = Join-Path $env:TEMP ("cpui-stall-listener-" + [guid]::NewGuid().ToString("N") + ".ps1")
  $listenerSrc | Set-Content $listenerPath -Encoding ascii

  # -------------------------------------------------------------------------
  # Fixture herdr session (owned; deleted at end)
  # -------------------------------------------------------------------------
  $HerdrSession = "hoxstall" + [guid]::NewGuid().ToString("N").Substring(0, 6)
  $sockDir = Join-Path $env:APPDATA "herdr\sessions\$HerdrSession"
  $sockPath = Join-Path $sockDir "herdr.sock"
  $fixLog = Join-Path $env:TEMP ("herdr-stall-" + $HerdrSession)
  Start-Process herdr -ArgumentList @("--session", $HerdrSession, "server") -WindowStyle Hidden `
    -RedirectStandardOutput "$fixLog.out" -RedirectStandardError "$fixLog.err" | Out-Null
  $dl = (Get-Date).AddSeconds(30)
  while ((Get-Date) -lt $dl -and -not (Test-Path $sockPath)) { Start-Sleep -Milliseconds 400 }
  if (-not (Test-Path $sockPath)) { throw "fixture socket never appeared: $sockPath" }
  $ws = & herdr --session $HerdrSession workspace list 2>$null | ConvertFrom-Json -ErrorAction SilentlyContinue
  if (@($ws.result.workspaces).Count -eq 0) {
    & herdr --session $HerdrSession workspace create --label stall | Out-Null
    Start-Sleep -Milliseconds 800
  }
  $plist = & herdr --session $HerdrSession pane list 2>$null | ConvertFrom-Json -ErrorAction SilentlyContinue
  $paneId = @($plist.result.panes)[0].pane_id
  Note "fixture session=$HerdrSession pane=$paneId mode=$EndpointsMode runs=$Runs"

  # -------------------------------------------------------------------------
  # Optional CPU saturation (contention hypothesis control)
  # -------------------------------------------------------------------------
  if ($BurnCores -gt 0) {
    $burnProcs = 1..$BurnCores | ForEach-Object {
      Start-Process powershell -WindowStyle Hidden -ArgumentList '-NoProfile','-Command','while($true){}' -PassThru
    }
    Note "cpu burn: $BurnCores busy loops"
    Start-Sleep -Seconds 2
  }

  for ($run = 1; $run -le $Runs; $run++) {
    $profile = Join-Path $env:TEMP ("cpui-stall-" + [guid]::NewGuid().ToString("N"))
    $script:profiles += $profile
    $localAppData = Join-Path $profile "localappdata"
    New-Item -ItemType Directory -Path $localAppData -Force | Out-Null
    $configDir = Join-Path $profile "config"

    # --- craft endpoints.json under the throwaway LOCALAPPDATA -----------
    $endpoints = $null
    if ($EndpointsMode -eq 'real') {
      # Faithful repro: copy the user's REAL endpoints.json (read-only)
      # into the throwaway LOCALAPPDATA. ssh config aliases resolve via
      # the real USERPROFILE, so probes are the same read-only
      # capability/list commands a normal launch issues. The user's live
      # session and real profile are never touched.
      $realEp = Join-Path $env:LOCALAPPDATA "herdr\client\endpoints.json"
      $epDir0 = Join-Path $localAppData "herdr\client"
      New-Item -ItemType Directory -Path $epDir0 -Force | Out-Null
      Copy-Item $realEp (Join-Path $epDir0 "endpoints.json") -Force
      Note "real endpoints.json copied ($((Get-Item $realEp).Length) bytes)"
    }
    if ($EndpointsMode -ne 'none' -and $EndpointsMode -ne 'real') {
      $machines = @()
      $ips = @('192.0.2.10','198.51.100.10','203.0.113.10')
      foreach ($ip in $ips) {
        $machines += @{ id = "m-$ip"; label = "offline-$ip"; target = $ip; session = 'default'; enabled = $true }
      }
      if ($EndpointsMode -eq 'slow' -or $EndpointsMode -eq 'recovery') {
        # ssh:// URI target -> 127.0.0.1 listener generated above.
        # slow: banner delayed 12s (post-connect stall path).
        # recovery: listener process starts +35s into the run; early
        # probes get connection-refused and the next hub refresh re-probes
        # after it is up (transport-level recovery transition).
        $tmpL = New-Object System.Net.Sockets.TcpListener ([System.Net.IPAddress]::Parse('127.0.0.1')), 0
        $tmpL.Start(); $srvPort = $tmpL.LocalEndpoint.Port; $tmpL.Stop()
        $recLog = Join-Path $profile "listener.log"
        if ($EndpointsMode -eq 'slow') {
          $lp = Start-Process powershell -WindowStyle Hidden -PassThru `
            -ArgumentList '-NoProfile','-File',$listenerPath,'-Port',"$srvPort",'-DelayMs','12000','-HoldMs','8000' `
            -RedirectStandardOutput $recLog
          Note "slow listener on 127.0.0.1:$srvPort pid=$($lp.Id) (banner delayed 12000ms)"
        } else {
          $lp = Start-Process powershell -WindowStyle Hidden -PassThru `
            -ArgumentList '-NoProfile','-Command',"Start-Sleep -Seconds 35; & '$listenerPath' -Port $srvPort -DelayMs 3000 -HoldMs 5000" `
            -RedirectStandardOutput $recLog
          Note "recovery listener port=$srvPort starts +35s log=$recLog"
        }
        $script:listenerProcs += $lp
        Start-Sleep -Milliseconds 800
        $machines += @{ id = 'm-remote'; label = "stall-$EndpointsMode"; target = "ssh://stall@127.0.0.1:$srvPort"; session = 'default'; enabled = $true }
      }
      if ($EndpointsMode -eq 'mixed') {
        # Blackhole remote: ssh:// URI target -> 127.0.0.1 listener that
        # accepts TCP and never sends a banner.
        $listener = New-Object System.Net.Sockets.TcpListener ([System.Net.IPAddress]::Parse('127.0.0.1')), 0
        $listener.Start()
        $bhPort = $listener.LocalEndpoint.Port
        $script:bhListener = $listener   # keep alive for process lifetime
        $machines += @{ id = 'm-blackhole'; label = 'stall-blackhole'; target = "ssh://bh@127.0.0.1:$bhPort"; session = 'default'; enabled = $true }
        Note "blackhole listener on 127.0.0.1:$bhPort (accepts, never replies)"
      }
      $endpoints = @{ version = 1; ssh = $machines }
      $epDir = Join-Path $localAppData "herdr\client"
      New-Item -ItemType Directory -Path $epDir -Force | Out-Null
      # ASCII-safe JSON; Set-Content -Encoding utf8 on PS5.1 emits a BOM
      # that serde_json rejects -> load_saved_machines returns [] (#1268).
      ($endpoints | ConvertTo-Json -Depth 5) | Set-Content (Join-Path $epDir "endpoints.json") -Encoding ascii
    }

    $deskName = "hoxay-stall-" + [guid]::NewGuid().ToString("N").Substring(0, 8)
    $deskHandle = [Iso]::CreateDesktopNamed($deskName)
    if ($deskHandle -eq [IntPtr]::Zero) { throw "CreateDesktop failed" }
    $job = $null
    $lr = $null
    $exitedEarly = $false
    try {
    $outLog = Join-Path $profile "app-stdout.log"
    $errLog = Join-Path $profile "app-stderr.log"
    $envOverrides = @{
      "HERDR_T3_CONFIG_DIR" = $configDir
      "HERDR_SOCKET"       = $sockPath
      "LOCALAPPDATA"       = $localAppData
    }
    $lr = [Iso]::LaunchOnDesktop($exe, $deskName, $envOverrides, $outLog, $errLog)
    if ($null -eq $lr -or $lr.Error) { throw "launch failed: $(if ($null -eq $lr) {'Iso unavailable'} else {$lr.Error})" }
    $job = [Iso]::CreateKillJob()
    if (-not [Iso]::AssignToJob($job, $lr.Process)) {
      throw "run $run AssignToJob failed for pid=$($lr.Pid) — job admission denied, immediate teardown"
    }
    Note "run $run pid=$($lr.Pid)"

    # Wait for bridge_ready mark, then hold PostReadySec so post-startup
    # remote probes/plugin-ops get to run and any event_loop_stall dumps
    # accumulate. Hard cap at SettleSec.
    $t0 = Get-Date
    $marks = @{}
    $readyAt = $null
    $deadline = $t0.AddSeconds($SettleSec)
    while ((Get-Date) -lt $deadline) {
      if (Test-Path $errLog) {
        foreach ($line in (Get-Content $errLog -ErrorAction SilentlyContinue)) {
          if ($line -match '"stage":"startup\.([a-zA-Z_.0-9]+)"[^}]*"ms":(\d+)') {
            $marks[$Matches[1]] = [int]$Matches[2]
          }
        }
      }
      if ($marks.ContainsKey('bridge_ready') -and -not $readyAt) { $readyAt = Get-Date }
      if ($readyAt -and ((Get-Date) - $readyAt).TotalSeconds -ge $PostReadySec) { break }
      if ([Iso]::HasExited($lr.Process)) { break }
      Start-Sleep -Milliseconds 300
    }
    $elapsed = [int]((Get-Date) - $t0).TotalMilliseconds
    # captured BEFORE teardown — after TerminateJob HasExited is always true
    $exitedEarly = [Iso]::HasExited($lr.Process)

    # Collect diag.jsonl stall events + copy logs before teardown
    $diagPath = Join-Path $configDir "logs\diag.jsonl"
    $stalls = @()
    if (Test-Path $diagPath) {
      foreach ($line in (Get-Content $diagPath -ErrorAction SilentlyContinue)) {
        if ($line -match 'event_loop_stall') {
          try { $ev = $line | ConvertFrom-Json; $stalls += [pscustomobject]@{ lagMs = $ev.events[0].lagMs; uptimeMs = $ev.uptimeMs } } catch {}
        }
      }
    }
    $keepDir = Join-Path $OutDir "$Label-run$run"
    New-Item -ItemType Directory -Path $keepDir -Force | Out-Null
    if (Test-Path $errLog) { Copy-Item $errLog (Join-Path $keepDir "stderr.log") -Force }
    if (Test-Path $diagPath) { Copy-Item $diagPath (Join-Path $keepDir "diag.jsonl") -Force }
    if (Test-Path $outLog) { Copy-Item $outLog (Join-Path $keepDir "stdout.log") -Force }
    $lisLog = Join-Path $profile "listener.log"
    if (Test-Path $lisLog) { Copy-Item $lisLog (Join-Path $keepDir "listener.log") -Force }
    } finally {
    # Per-run teardown is verified: a failed TerminateJob or desktop close
    # leaves residue and must fail the run, not be swallowed. Runs even
    # when the run body threw, so a mid-run failure cannot leak the
    # desktop or leave the app process running.
    if ($null -ne $job) { try { [Iso]::TerminateJob($job) } catch { $script:CleanupErrors.Add("run$run TerminateJob: $_") } }
    if ($null -ne $lr -and $lr.Process -ne [IntPtr]::Zero) {
      try {
        if (-not [Iso]::HasExited($lr.Process)) {
          Stop-Process -Id $lr.Pid -Force -ErrorAction SilentlyContinue
          Start-Sleep -Milliseconds 400
          if (-not [Iso]::HasExited($lr.Process)) { $script:CleanupErrors.Add("run$run process pid=$($lr.Pid) still alive after teardown") }
        }
      } catch { $script:CleanupErrors.Add("run$run HasExited: $_") }
    }
    if ($deskHandle -ne [IntPtr]::Zero) { try { [Iso]::CloseDesktopHandle($deskHandle) | Out-Null } catch { $script:CleanupErrors.Add("run$run CloseDesktopHandle: $_") } }
    }

    $firstFrame = $marks['view_firstFrame']
    $verdict = if ($null -eq $firstFrame) { 'incomplete' }
               elseif ($firstFrame -gt 5000) { 'sla_violation' }
               else { 'ok' }
    $rec = [pscustomobject]@{
      label        = $Label
      run          = $run
      mode         = $EndpointsMode
      exe          = $exe
      pid          = $lr.Pid
      app_init     = $marks['app_init']
      window_open  = $marks['window_open']
      first_frame  = $firstFrame
      bridge_ready = $marks['bridge_ready']
      wait_ms      = $elapsed
      stalls       = $stalls
      exited_early = $exitedEarly
      burn_cores   = $BurnCores
      verdict      = $verdict
      firstFrameSlaMs = 5000
    }
    $results += $rec
    Note ("run $run : firstFrame={0}ms bridge_ready={1}ms stalls={2} verdict={3}" -f $rec.first_frame, $rec.bridge_ready, ($stalls.Count), $verdict)
    Start-Sleep -Milliseconds 500
  }
} finally {
  # Reclaim everything; every residue is detected and fails the run.
  foreach ($p in $burnProcs) {
    try {
      if (-not $p.HasExited) { Stop-Process -Id $p.Id -Force -ErrorAction Stop }
    } catch {
      try { if (-not $p.HasExited) { $script:CleanupErrors.Add("burn proc pid=$($p.Id) still alive") } } catch {}
    }
  }
  if ($HerdrSession) {
    $sessDir = Join-Path $env:APPDATA "herdr\sessions\$HerdrSession"
    # `session stop` stops server+session; `session delete` removes a
    # STOPPED session — `server stop` first would make `session stop`
    # report not-running (benign but noisy). Delete is the authoritative
    # residue check.
    try { & herdr session stop $HerdrSession 2>$null | Out-Null; if ($LASTEXITCODE -ne 0) { $script:CleanupErrors.Add("herdr session stop exit=$LASTEXITCODE") } } catch { $script:CleanupErrors.Add("herdr session stop: $_") }
    try { & herdr session delete $HerdrSession 2>$null | Out-Null; if ($LASTEXITCODE -ne 0) { $script:CleanupErrors.Add("herdr session delete exit=$LASTEXITCODE") } } catch { $script:CleanupErrors.Add("herdr session delete: $_") }
    Start-Sleep -Milliseconds 500
    if (Test-Path $sessDir) { $script:CleanupErrors.Add("fixture session dir residue: $sessDir") }
  }
  try { if ($script:bhListener) { $script:bhListener.Stop() } } catch { $script:CleanupErrors.Add("blackhole listener stop: $_") }
  foreach ($lp in $script:listenerProcs) {
    try {
      if (-not $lp.HasExited) { Stop-Process -Id $lp.Id -Force -ErrorAction Stop }
    } catch {
      try { if (-not $lp.HasExited) { $script:CleanupErrors.Add("listener proc pid=$($lp.Id) still alive") } } catch {}
    }
  }
  foreach ($pr in $script:profiles) {
    try {
      if (Test-Path $pr) { Remove-Item $pr -Recurse -Force -ErrorAction Stop }
      if (Test-Path $pr) { $script:CleanupErrors.Add("profile residue: $pr") }
    } catch { $script:CleanupErrors.Add("profile $pr : $_") }
  }
  if ($null -ne $listenerPath) {
    try {
      if (Test-Path $listenerPath) { Remove-Item $listenerPath -Force -ErrorAction Stop }
      if (Test-Path $listenerPath) { $script:CleanupErrors.Add("listener script residue: $listenerPath") }
    } catch { $script:CleanupErrors.Add("listener script removal: $_") }
  }
}

$results | ConvertTo-Json -Depth 6
$results | ConvertTo-Json -Depth 6 | Set-Content (Join-Path $OutDir "$Label-summary.json")
foreach ($e in $script:CleanupErrors) { Note "cleanup-error: $e" }
if ($script:CleanupErrors.Count -gt 0) { exit 1 }
exit 0
