# Fault injection for the capture controller on Windows. No desktop or GUI APIs run.
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot '../verify/probes/cpui-iso.ps1')

$root = (New-Item -ItemType Directory -Path (Join-Path ([IO.Path]::GetTempPath()) ("hoxay capture " + [guid]::NewGuid().ToString('N')))).FullName
$job = [IntPtr]::Zero
try {
  $fixture = Join-Path $root 'capture fixture.ps1'
  Set-Content -LiteralPath $fixture -Encoding UTF8 -Value @'
param([string]$Marker, [switch]$Stall)
$ErrorActionPreference = 'Stop'
if ($Stall) {
  [IO.File]::WriteAllText($Marker, [string]$PID)
  Start-Sleep -Seconds 30
  exit 99
}
Write-Output '{"ok":true}'
'@
  $job = [Iso]::CreateKillJob()
  [Iso]::ArmDeadline($job, 25)
  $marker = Join-Path $root 'worker started'
  $normal = Invoke-IsoWorker -ScriptPath $fixture -Arguments @('-Marker', $marker) -Profile $root -Job $job | ConvertFrom-Json
  if ($normal.ok -ne $true) { throw 'The controller rejected a successful worker.' }

  $captureWorker = Join-Path $PSScriptRoot 'capture-worker.ps1'
  try {
    Invoke-IsoWorker -ScriptPath $captureWorker -Arguments @('-Desktop', 'default', '-Operation', 'shot', '-AppPid', '1', '-Image', $marker) -Profile $root -Job $job | Out-Null
    throw 'The worker accepted an out-of-scope desktop.'
  } catch {
    if ($_.Exception.Message -notmatch '(?s)Contained capture worker exited with \d+:.*ParameterArgumentValidationError') { throw }
  }

  $clock = [Diagnostics.Stopwatch]::StartNew()
  try {
    Invoke-IsoWorker -ScriptPath $fixture -Arguments @('-Marker', $marker, '-Stall') -Profile $root -Job $job -TimeoutMilliseconds 8000 | Out-Null
    throw 'The stalled worker returned without a timeout.'
  } catch [TimeoutException] {
    if (-not (Test-Path -LiteralPath $marker)) { throw 'Timeout occurred before the worker began its simulated stall.' }
  }
  do {
    $members = [Iso]::JobMemberCount($job)
    if ($members -eq 0) { break }
    Start-Sleep -Milliseconds 50
  } while ($clock.Elapsed.TotalSeconds -lt 13)
  if ($members -ne 0 -or [Iso]::DeadlineFired -or $clock.Elapsed.TotalSeconds -ge 13) {
    throw "Per-capture timeout did not independently reap the worker: members=$members."
  }
  Write-Host "Per-capture timeout reaped the stalled worker Job in $([math]::Round($clock.Elapsed.TotalSeconds, 2)) seconds."
} finally {
  if ($job -ne [IntPtr]::Zero) {
    [Iso]::TerminateJob($job)
    $cleanup = [Diagnostics.Stopwatch]::StartNew()
    while ([Iso]::JobMemberCount($job) -ne 0 -and $cleanup.Elapsed.TotalSeconds -lt 5) { Start-Sleep -Milliseconds 50 }
    $remaining = [Iso]::JobMemberCount($job)
    [Iso]::DisarmDeadline()
    [Iso]::CloseNativeHandle($job) | Out-Null
    if ($remaining -ne 0) { throw "Could not verify zero Job members: members=$remaining." }
  }
  Remove-Item -LiteralPath $root -Recurse -Force
}
