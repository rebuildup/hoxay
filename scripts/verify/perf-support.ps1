# Helper functions for the perf probe. No app or desktop is launched here.

function New-CpuiPerfFixtureDirectory {
  param([string]$SessionsDirectory, [string]$Session)

  if ($Session -notmatch '^[A-Za-z0-9][A-Za-z0-9_.-]*$' -or $Session -eq 'default') {
    throw "Expected a named herdr performance fixture, got '$Session'"
  }
  # An existing directory can be a live or stopped session. Create the
  # leaf without -Force so the existence check and reservation are one step.
  [IO.Directory]::CreateDirectory($SessionsDirectory) | Out-Null
  (New-Item -ItemType Directory -Path (Join-Path $SessionsDirectory $Session) -ErrorAction Stop).FullName
}

function Read-CpuiProcessSample {
  param([Diagnostics.Process]$Process)

  $Process.Refresh()
  if ($Process.HasExited) { return }
  try {
    [pscustomobject]@{
      cpuSeconds = $Process.TotalProcessorTime.TotalSeconds
      workingSetBytes = $Process.WorkingSet64
      privateBytes = $Process.PrivateMemorySize64
    }
  } catch [InvalidOperationException] {
    if (-not $Process.HasExited) { throw }
  }
}

function Measure-CpuiProcess {
  param(
    [Diagnostics.Process]$Process,
    [ValidateRange(1, 2147483647)][int]$MeasureSec,
    [ValidateRange(1, 2147483647)][int]$IntervalMs = 5000
  )

  $samples = [Collections.Generic.List[object]]::new()
  $baseline = Read-CpuiProcessSample $Process
  $last = $baseline
  $durationMs = $MeasureSec * 1000L
  $clock = [Diagnostics.Stopwatch]::StartNew()
  $elapsed = 0.0
  $completed = $false
  $peakWorkingSet = if ($baseline) { $baseline.workingSetBytes } else { $null }
  $peakPrivate = if ($baseline) { $baseline.privateBytes } else { $null }

  for ($due = [Math]::Min($IntervalMs, $durationMs); $last; $due = [Math]::Min($due + $IntervalMs, $durationMs)) {
    $remaining = [Math]::Max(0, [Math]::Ceiling($due - $clock.Elapsed.TotalMilliseconds))
    if ($Process.WaitForExit([int]$remaining)) { break }
    $sample = Read-CpuiProcessSample $Process
    if (-not $sample) { break }
    $time = $clock.Elapsed.TotalSeconds
    $deltaCpu = $sample.cpuSeconds - $last.cpuSeconds
    $samples.Add([pscustomobject]@{
      t = [Math]::Round($time, 3)
      intervalSeconds = [Math]::Round($time - $elapsed, 3)
      cpuDeltaSeconds = [Math]::Round($deltaCpu, 3)
      # Historical name kept for consumers of the original JSON.
      cpuDelta5s = [Math]::Round($deltaCpu, 2)
      workingSetBytes = $sample.workingSetBytes
      privateBytes = $sample.privateBytes
    })
    $last = $sample
    $elapsed = $time
    $peakWorkingSet = [Math]::Max($peakWorkingSet, $sample.workingSetBytes)
    $peakPrivate = [Math]::Max($peakPrivate, $sample.privateBytes)
    if ($time -ge $MeasureSec) {
      $completed = $true
      break
    }
  }

  $cpu = if ($completed) { $last.cpuSeconds - $baseline.cpuSeconds } else { $null }
  [pscustomobject]@{
    completed = $completed
    wallSec = [Math]::Round($(if ($completed) { $elapsed } else { $clock.Elapsed.TotalSeconds }), 3)
    cpuSeconds = if ($completed) { [Math]::Round($cpu, 3) } else { $null }
    cpuPctOneCore = if ($completed) { [Math]::Round($cpu / $elapsed * 100, 1) } else { $null }
    cpuSamples = $samples.ToArray()
    workingSetPeakSampleBytes = $peakWorkingSet
    privatePeakSampleBytes = $peakPrivate
  }
}
