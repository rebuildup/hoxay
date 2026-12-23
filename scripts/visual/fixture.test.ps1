# Real herdr fixture on a disposable Windows runner. No native app or GUI runs.
param([switch]$StatusOnly)

$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot '../verify/probes/cpui-fixture.ps1')

$statusRoot = (New-Item -ItemType Directory -Path (Join-Path ([IO.Path]::GetTempPath()) ("hoxay bridge status " + [guid]::NewGuid().ToString('N')))).FullName
try {
  $statusPath = Join-Path $statusRoot 'bridge-status.json'
  $socket = Join-Path $statusRoot 'herdr.sock'
  $threshold = [DateTimeOffset]::Parse('2026-01-01T00:00:05.123Z')
  $counts = @{ panes = 2; workspaces = 2 }
  $matching = @{ ok = $true; herdr = $socket; detail = '2 panes, 2 workspaces'; at = '2026-01-01T00:00:05.124Z' }
  $matching | ConvertTo-Json | Set-Content -LiteralPath $statusPath
  if (-not (Read-CpuiFixtureBridgeStatus $statusPath $socket $counts $threshold)) { throw 'Rejected fresh matching bridge data.' }
  foreach ($different in @(
    @{ detail = '1 panes, 1 workspaces' },
    @{ at = '2026-01-01T00:00:05.122Z' },
    @{ ok = $false },
    @{ ok = 'true' },
    @{ herdr = 'other.sock' }
  )) {
    $status = $matching.Clone()
    foreach ($key in $different.Keys) { $status[$key] = $different[$key] }
    $status | ConvertTo-Json | Set-Content -LiteralPath $statusPath
    if (Read-CpuiFixtureBridgeStatus $statusPath $socket $counts $threshold) { throw "Accepted invalid bridge data: $($status | ConvertTo-Json -Compress)" }
  }
  Set-Content -LiteralPath $statusPath -Value 'old bridge_ready marker'
  if (Read-CpuiFixtureBridgeStatus $statusPath $socket $counts $threshold) { throw 'Accepted an unstructured startup marker.' }
  Write-Host 'Bridge recovery observation: rejected stale, mismatched and malformed status.'
} finally {
  Remove-Item -LiteralPath $statusRoot -Recurse -Force
}
if ($StatusOnly) { return }

. (Join-Path $PSScriptRoot '../verify/probes/cpui-iso.ps1')
$root = (New-Item -ItemType Directory -Path (Join-Path ([IO.Path]::GetTempPath()) ("hoxay fixture " + [guid]::NewGuid().ToString('N')))).FullName
$job = [IntPtr]::Zero
$fixture = $null
try {
  # Poison ambient routing with a path owned by this test. The fixture must
  # choose its private named session even when started from another pane.
  $env:HERDR_SOCKET_PATH = Join-Path $root 'wrong.sock'
  $env:HERDR_SESSION = 'wrong-session'
  $job = [Iso]::CreateKillJob()
  $clock = [Diagnostics.Stopwatch]::StartNew()
  [Iso]::ArmDeadline($job, 25)
  $fixture = New-CpuiFixture $root 'fixture-test' $job
  Start-CpuiFixtureServer $fixture
  $created = Invoke-CpuiFixtureCommand $fixture @('workspace', 'create', '--label', 'owned fixture', '--cwd', $root) | ConvertFrom-Json
  if ($created.result.workspace.label -ne 'owned fixture') { throw 'Fixture creation with spaced arguments failed.' }
  $baselineCounts = Get-CpuiFixtureCounts $fixture
  Restart-CpuiFixtureServer $fixture
  $listed = Invoke-CpuiFixtureCommand $fixture @('workspace', 'list') | ConvertFrom-Json
  if (-not ($listed.result.workspaces | Where-Object { $_.label -eq 'owned fixture' })) {
    throw 'Restarted fixture did not serve the same workspace.'
  }
  Invoke-CpuiFixtureCommand $fixture @('workspace', 'create', '--label', 'reconnect check', '--cwd', $root) | Out-Null
  $counts = Get-CpuiFixtureCounts $fixture
  if ($counts.workspaces -ne ($baselineCounts.workspaces + 1)) { throw 'Restarted fixture did not publish the added workspace count.' }
  if (Test-Path -LiteralPath $env:HERDR_SOCKET_PATH) { throw 'Fixture used the ambient socket path.' }
  do {
    $members = [Iso]::JobMemberCount($job)
    if ([Iso]::DeadlineFired -and $members -eq 0 -and [Iso]::HasExited($fixture.server)) { break }
    Start-Sleep -Milliseconds 50
  } while ($clock.Elapsed.TotalSeconds -lt 33)
  if (-not [Iso]::DeadlineFired -or $members -ne 0 -or -not [Iso]::HasExited($fixture.server)) {
    throw "Deadline did not reap the herdr fixture: members=$members."
  }
  Write-Host "Restarted herdr served its owned workspace. Deadline reaped the fixture Job in $([math]::Round($clock.Elapsed.TotalSeconds, 2)) seconds."
} finally {
  if ($job -ne [IntPtr]::Zero) {
    [Iso]::TerminateJob($job)
    $cleanupClock = [Diagnostics.Stopwatch]::StartNew()
    while ([Iso]::JobMemberCount($job) -ne 0 -and $cleanupClock.Elapsed.TotalSeconds -lt 5) { Start-Sleep -Milliseconds 50 }
    $remaining = [Iso]::JobMemberCount($job)
    [Iso]::DisarmDeadline()
    [Iso]::CloseNativeHandle($job) | Out-Null
  }
  if ($fixture -and $fixture.server) { [Iso]::CloseNativeHandle($fixture.server) | Out-Null }
  if ($job -ne [IntPtr]::Zero -and $remaining -ne 0) { throw "Could not verify zero Job members: members=$remaining." }
  Remove-Item -LiteralPath $root -Recurse -Force
}
