# cpui-uia.ps1 — read-only UI Automation probe for the real CPUI product.
#
# Launches the target exe on a private Win32 desktop with an isolated
# fixture herdr session, then runs a small UIA dumper process ON THE SAME
# desktop and records the accessibility tree. Pure observation: no input
# injection, no foreground change, no clipboard writes. Same isolation
# contract as cpui-perf.ps1 / cpui-isolated.ps1 (#1254, #1259, #1261).
#
#   powershell -File cpui-uia.ps1 -ExePath <hoxay.exe|hoxay-cpui.exe> \
#       [-HerdrSession NAME] [-SettleSec 20] [-OutFile path]
#
# Requires the dist-layout exe (ghostty-vt.dll beside it) — same caveat
# as cpui-perf.ps1. The UIA dumper is compiled at runtime with Add-Type;
# nothing is committed as a binary.
#
# Fail-closed contract (#1308): fixture session, desktop, profile and both
# job objects are owned inside one try/finally; AssignToJob results are
# verified; cleanup residue fails the run with a nonzero exit. A missing
# or empty UIA dump is a failure, not a silent pass.
param(
  [Parameter(Mandatory=$true)][string]$ExePath,
  [string]$HerdrSession = "",
  [int]$SettleSec = 20,
  [int]$MaxDepth = 8,
  [string]$OutFile = ""
)
$ErrorActionPreference = 'Stop'

. (Join-Path $PSScriptRoot "cpui-iso.ps1")
function Note([string]$m) { Write-Host "[uia] $m" }

$script:CleanupErrors = New-Object System.Collections.Generic.List[string]
$script:Failures = New-Object System.Collections.Generic.List[string]
function Fail([string]$m) { $script:Failures.Add($m); Note "FAIL: $m" }

$owned = $false
$wasRunning = $false
$serverStartedByUs = $false
$deskHandle = [IntPtr]::Zero
$job = $null
$jobProbe = $null
$profile = $null
$lr = $null
$pr = $null

try {
  # -------------------------------------------------------------------------
  # Fixture herdr session (same isolation contract as cpui-perf.ps1)
  # -------------------------------------------------------------------------
  if (-not $HerdrSession) {
    $HerdrSession = "hoxuia" + [guid]::NewGuid().ToString("N").Substring(0, 6)
    $owned = $true
  }
  $sockDir = Join-Path $env:APPDATA "herdr\sessions\$HerdrSession"
  $sockPath = Join-Path $sockDir "herdr.sock"
  $wasRunning = Test-Path $sockPath
  if (-not $wasRunning) {
    Note "starting fixture herdr session '$HerdrSession'"
    $fixLog = Join-Path $env:TEMP ("herdr-uia-" + $HerdrSession)
    Start-Process herdr -ArgumentList @("--session", $HerdrSession, "server") -WindowStyle Hidden `
      -RedirectStandardOutput "$fixLog.out" -RedirectStandardError "$fixLog.err" | Out-Null
    $serverStartedByUs = $true
    $dl = (Get-Date).AddSeconds(30)
    while ((Get-Date) -lt $dl -and -not (Test-Path $sockPath)) { Start-Sleep -Milliseconds 400 }
  }
  if (-not (Test-Path $sockPath)) { throw "fixture socket never appeared: $sockPath" }

  $ws = & herdr --session $HerdrSession workspace list 2>$null | ConvertFrom-Json -ErrorAction SilentlyContinue
  if (@($ws.result.workspaces).Count -eq 0) {
    & herdr --session $HerdrSession workspace create --label uia | Out-Null
    Start-Sleep -Milliseconds 800
  }
  $paneId = $null
  $dl = (Get-Date).AddSeconds(15)
  while ((Get-Date) -lt $dl -and -not $paneId) {
    $plist = & herdr --session $HerdrSession pane list 2>$null | ConvertFrom-Json -ErrorAction SilentlyContinue
    $paneId = @($plist.result.panes)[0].pane_id
    if (-not $paneId) { Start-Sleep -Milliseconds 700 }
  }
  if (-not $paneId) { throw "no fixture pane in session $HerdrSession" }
  Note "fixture session=$HerdrSession pane=$paneId owned=$owned"

  # -------------------------------------------------------------------------
  # Isolated desktop + launch (identical env isolation to cpui-perf.ps1)
  # -------------------------------------------------------------------------
  $deskName = "hoxay-uia-" + [guid]::NewGuid().ToString("N").Substring(0, 8)
  $deskHandle = [Iso]::CreateDesktopNamed($deskName)
  if ($deskHandle -eq [IntPtr]::Zero) { throw "CreateDesktop failed" }
  Note "desktop winsta0\$deskName"

  $profile = Join-Path $env:TEMP ("cpui-uia-" + [guid]::NewGuid().ToString("N"))
  New-Item -ItemType Directory -Path $profile -Force | Out-Null
  $outLog = Join-Path $profile "app-stdout.log"
  $errLog = Join-Path $profile "app-stderr.log"
  $envOverrides = @{
    "HERDR_T3_CONFIG_DIR" = "$profile\config"
    "HERDR_SOCKET"       = $sockPath
    # machines::state_dir resolves <state>/herdr via LOCALAPPDATA on Windows;
    # without this override the app probes the user's real endpoints.json
    # machines (SSH capability/list) during startup (#1259).
    "LOCALAPPDATA"       = "$profile\localappdata"
  }
  $exe = (Resolve-Path $ExePath).Path
  $lr = [Iso]::LaunchOnDesktop($exe, $deskName, $envOverrides, $outLog, $errLog)
  if ($null -eq $lr -or $lr.Error) { throw "launch failed: $(if ($null -eq $lr) {'Iso type unavailable'} else {$lr.Error})" }
  $job = [Iso]::CreateKillJob()
  if (-not [Iso]::AssignToJob($job, $lr.Process)) {
    throw "AssignToJob failed for app pid=$($lr.Pid) — job admission denied, immediate teardown"
  }
  Note "app launched pid=$($lr.Pid)"

  Start-Sleep -Seconds $SettleSec
  $alive = -not [Iso]::HasExited($lr.Process)
  Note "app alive after ${SettleSec}s: $alive"

  # Compile the UIA dumper into the throwaway profile (no committed binary).
  $dumpExe = Join-Path $profile "UiaDump.exe"
  $dumpSrc = @'
using System;
using System.Windows.Automation;
class UiaDump {
    static int _maxDepth;
    static void Dump(AutomationElement el, int depth) {
        if (depth > _maxDepth) return;
        try {
            var ct = el.Current.ControlType.ProgrammaticName;
            var name = (el.Current.Name ?? "").Replace("\n", " ").Replace("\r", " ");
            var r = el.Current.BoundingRectangle;
            Console.WriteLine(new string(' ', depth * 2) + ct + " | name=\"" + name + "\" | en=" + el.Current.IsEnabled + " off=" + el.Current.IsOffscreen + " | rect=" + r.X + "," + r.Y + " " + r.Width + "x" + r.Height);
            foreach (AutomationElement c in el.FindAll(TreeScope.Children, Condition.TrueCondition)) Dump(c, depth + 1);
        } catch (Exception ex) { Console.WriteLine(new string(' ', depth * 2) + "<err " + ex.GetType().Name + ">"); }
    }
    static int Main() {
        var md = Environment.GetEnvironmentVariable("UIA_MAX_DEPTH");
        _maxDepth = md == null ? 8 : int.Parse(md);
        try {
            var root = AutomationElement.RootElement;
            Console.WriteLine("ROOT: " + root.Current.ControlType.ProgrammaticName + " name=\"" + (root.Current.Name ?? "") + "\"");
            var wins = root.FindAll(TreeScope.Children, Condition.TrueCondition);
            Console.WriteLine("top-level children: " + wins.Count);
            foreach (AutomationElement w in wins) Dump(w, 0);
            return 0;
        } catch (Exception ex) { Console.WriteLine("FATAL " + ex); return 2; }
    }
}
'@
  # LaunchOnDesktop cannot pass argv; MaxDepth reaches the dumper via env.
  Add-Type -TypeDefinition $dumpSrc -OutputAssembly $dumpExe -OutputType ConsoleApplication `
    -ReferencedAssemblies 'UIAutomationClient','UIAutomationTypes','WindowsBase','System.Xaml' -ErrorAction Stop
  Note "uia dumper compiled -> $dumpExe"

  $dumpOut = Join-Path $profile "uia-dump.txt"
  $dumpErr = Join-Path $profile "uia-dump.err"
  $probeEnv = @{ "UIA_MAX_DEPTH" = "$MaxDepth" }
  $pr = [Iso]::LaunchOnDesktop($dumpExe, $deskName, $probeEnv, $dumpOut, $dumpErr)
  if ($null -eq $pr -or $pr.Error) {
    Fail "uia probe launch failed: $(if ($null -eq $pr) {'Iso type unavailable'} else {$pr.Error})"
  } else {
    $jobProbe = [Iso]::CreateKillJob()
    if (-not [Iso]::AssignToJob($jobProbe, $pr.Process)) {
      # Uncontained probe would outlive its observation window — stop it
      # directly and record the failure instead of leaking the process.
      try { Stop-Process -Id $pr.Pid -Force -ErrorAction SilentlyContinue } catch {}
      Fail "AssignToJob failed for uia probe pid=$($pr.Pid) — probe stopped, run continues without containment"
      $jobProbe = $null
    } else {
      Note "uia probe launched pid=$($pr.Pid); waiting"
      $w = 0
      while ($w -lt 40 -and -not [Iso]::HasExited($pr.Process)) { Start-Sleep -Milliseconds 500; $w++ }
      Start-Sleep -Milliseconds 500
    }
  }

  $result = [ordered]@{
    format        = "herdr-t3/uia-probe"
    version       = 1
    exe           = $exe
    herdr_session = $HerdrSession
    desktop       = "winsta0\$deskName"
    app_pid       = $lr.Pid
    app_alive     = $alive
    settleSec     = $SettleSec
    maxDepth      = $MaxDepth
  }
  if (Test-Path $dumpOut) {
    $txt = Get-Content $dumpOut -Raw -ErrorAction SilentlyContinue
    $result['uia_lines'] = if ($txt) { @($txt -split "`n").Count } else { 0 }
    if ($result['uia_lines'] -eq 0) { Fail "uia dump produced no output" }
    if ($OutFile) {
      $keep = Join-Path (Split-Path $OutFile -Parent) "uia-dump.txt"
      Copy-Item $dumpOut $keep -Force
      $result['uia_full_path'] = $keep
    }
  } else {
    Fail "uia dump output missing: $dumpOut"
  }
  if (Test-Path $dumpErr) {
    $derr = Get-Content $dumpErr -Raw -ErrorAction SilentlyContinue
    if ($derr -and $derr.Trim()) { $result['uia_stderr'] = $derr.Trim() }
  }
  $result['failures'] = @($script:Failures)
  if ($OutFile) { $result | ConvertTo-Json -Depth 6 | Set-Content $OutFile }
  $result | ConvertTo-Json -Depth 6
} finally {
  foreach ($j in @($jobProbe, $job)) {
    if ($null -ne $j) { try { [Iso]::TerminateJob($j) } catch { $script:CleanupErrors.Add("TerminateJob: $_") } }
  }
  try { [Iso]::DisarmDeadline() } catch {}
  foreach ($p in @(@{ proc = $lr; tag = 'app' }, @{ proc = $pr; tag = 'probe' })) {
    if ($null -ne $p.proc -and $p.proc.Process -ne [IntPtr]::Zero -and -not [Iso]::HasExited($p.proc.Process)) {
      try { Stop-Process -Id $p.proc.Pid -Force -ErrorAction SilentlyContinue } catch {}
      Start-Sleep -Milliseconds 400
      try {
        if (-not [Iso]::HasExited($p.proc.Process)) { $script:CleanupErrors.Add("$($p.tag) pid=$($p.proc.Pid) still alive after teardown") }
      } catch { $script:CleanupErrors.Add("HasExited $($p.tag): $_") }
    }
  }
  if ($deskHandle -ne [IntPtr]::Zero) {
    try { [Iso]::CloseDesktopHandle($deskHandle) | Out-Null } catch { $script:CleanupErrors.Add("CloseDesktopHandle: $_") }
  }
  if ($null -ne $profile) {
    try {
      if (Test-Path $profile) { Remove-Item -Recurse -Force $profile -ErrorAction Stop }
      if (Test-Path $profile) { $script:CleanupErrors.Add("profile residue: $profile") }
    } catch { $script:CleanupErrors.Add("profile removal $profile : $_") }
  }
  if ($owned -and $HerdrSession) {
    # `session stop` stops server+session; `session delete` removes a
    # STOPPED session — `server stop` first would make `session stop`
    # report not-running (benign but noisy). Delete is the authoritative
    # residue check.
    try { & herdr session stop $HerdrSession 2>$null | Out-Null; if ($LASTEXITCODE -ne 0) { $script:CleanupErrors.Add("herdr session stop exit=$LASTEXITCODE") } } catch { $script:CleanupErrors.Add("herdr session stop: $_") }
    try { & herdr session delete $HerdrSession 2>$null | Out-Null; if ($LASTEXITCODE -ne 0) { $script:CleanupErrors.Add("herdr session delete exit=$LASTEXITCODE") } } catch { $script:CleanupErrors.Add("herdr session delete: $_") }
    Start-Sleep -Milliseconds 500
    if (Test-Path $sockDir) { $script:CleanupErrors.Add("fixture session dir residue: $sockDir") }
  } elseif ($serverStartedByUs) {
    try { & herdr --session $HerdrSession server stop 2>$null | Out-Null; if ($LASTEXITCODE -ne 0) { $script:CleanupErrors.Add("herdr server stop exit=$LASTEXITCODE") } } catch { $script:CleanupErrors.Add("herdr server stop: $_") }
  } elseif ($wasRunning) {
    Note "borrowed session $HerdrSession left running"
  }
}

foreach ($e in $script:CleanupErrors) { Note "cleanup-error: $e" }
if ($script:CleanupErrors.Count -gt 0) { exit 1 }
if ($script:Failures.Count -gt 0) { exit 1 }
exit 0
