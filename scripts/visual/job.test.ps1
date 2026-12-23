# Contract test for the Win32 job helper. Only bounded, task-owned console
# processes run on the Windows runner. No app, desktop, or input APIs are used.
param([string]$ControllerFixture)

$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot '../verify/probes/cpui-iso.ps1')

function Read-FixtureChildId([string]$Directory) {
  $parentMarker = Join-Path $Directory 'parent-ready'
  $childMarker = Join-Path $Directory 'child-ready'
  $clock = [Diagnostics.Stopwatch]::StartNew()
  do {
    if ((Test-Path -LiteralPath $parentMarker) -and (Test-Path -LiteralPath $childMarker)) {
      $fromParent = Get-Content -LiteralPath $parentMarker -Raw
      $fromChild = Get-Content -LiteralPath $childMarker -Raw
      if ($fromParent -match '\A[1-9][0-9]*\z' -and $fromParent -eq $fromChild) { return [int]$fromChild }
    }
    Start-Sleep -Milliseconds 50
  } while ($clock.Elapsed.TotalSeconds -lt 8 -and -not [Iso]::DeadlineFired)
  throw 'The fixture parent and child did not both execute before the admission deadline.'
}

if ($ControllerFixture) {
  # The outer test owns a fallback Job. Only this controller holds the
  # inner Job handle. The observer will terminate this exact process.
  $innerJob = [Iso]::CreateKillJob()
  $innerLaunch = $null
  $innerChild = $null
  try {
    [Iso]::ArmDeadline($innerJob, 20)
    $directory = Join-Path $ControllerFixture 'loss'
    $fixtureExe = Join-Path $ControllerFixture 'fixture.exe'
    $childEnv = @{ HOXAY_JOB_FIXTURE_DIR = $directory }
    $innerLaunch = [Iso]::LaunchConsoleInJob($fixtureExe, $childEnv, (Join-Path $directory 'parent.out'), (Join-Path $directory 'parent.err'), $innerJob)
    if (-not $innerLaunch -or $innerLaunch.Error) { throw "Inner Job fixture launch failed: $($innerLaunch.Error)" }
    $innerChild = [Diagnostics.Process]::GetProcessById((Read-FixtureChildId $directory))
    if (-not [Iso]::IsJobMember($innerJob, $innerLaunch.Process) -or -not [Iso]::IsJobMember($innerJob, $innerChild.Handle)) {
      throw 'The inner Job does not own both fixture processes.'
    }
    [IO.File]::WriteAllText((Join-Path $directory 'controller-ready'), "$($innerLaunch.Pid),$($innerChild.Id)")
    # This never returns on the successful fault-injection path.
    [Iso]::WaitForExitCode($innerLaunch.Process, 22000) | Out-Null
    throw 'The fixture ended before the observer injected controller loss.'
  } finally {
    [Iso]::DisarmDeadline()
    if ($innerChild) { $innerChild.Dispose() }
    if ($innerLaunch -and -not $innerLaunch.Error) {
      [Iso]::CloseNativeHandle($innerLaunch.Thread) | Out-Null
      [Iso]::CloseNativeHandle($innerLaunch.Process) | Out-Null
    }
    [Iso]::CloseNativeHandle($innerJob) | Out-Null
  }
}

function Test-ControllerLoss([string]$Directory, [string]$FixtureExe) {
  Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;

public static class ControllerFault {
  [DllImport("kernel32.dll", SetLastError = true)]
  public static extern bool TerminateProcess(IntPtr process, uint exitCode);
}
'@
  $scope = (New-Item -ItemType Directory -Path (Join-Path $Directory 'loss')).FullName
  $guardJob = [Iso]::CreateKillJob()
  $controller = $null
  $witness = $null
  $ownedProcesses = @()
  try {
    [Iso]::ArmDeadline($guardJob, 25)
    $witness = [Iso]::LaunchConsoleInJob($FixtureExe, [string[]]@('witness'), @{ HOXAY_JOB_FIXTURE_DIR = $scope }, (Join-Path $scope 'witness.out'), (Join-Path $scope 'witness.err'), $guardJob)
    if (-not $witness -or $witness.Error) { throw "Witness launch failed: $($witness.Error)" }
    $powershell = Join-Path ([Environment]::SystemDirectory) 'WindowsPowerShell\v1.0\powershell.exe'
    $arguments = [string[]]@('-NoLogo', '-NoProfile', '-NonInteractive', '-File', $PSCommandPath, '-ControllerFixture', $Directory)
    $stderr = Join-Path $scope 'controller.err'
    $controller = [Iso]::LaunchConsoleInJob($powershell, $arguments, @{}, (Join-Path $scope 'controller.out'), $stderr, $guardJob)
    if (-not $controller -or $controller.Error) { throw "Controller launch failed: $($controller.Error)" }

    $readyPath = Join-Path $scope 'controller-ready'
    $identity = ''
    $setup = [Diagnostics.Stopwatch]::StartNew()
    do {
      if (Test-Path -LiteralPath $readyPath) { $identity = Get-Content -LiteralPath $readyPath -Raw }
      if ($identity -match '\A[1-9][0-9]*,[1-9][0-9]*\z') { break }
      if ([Iso]::HasExited($controller.Process)) { break }
      Start-Sleep -Milliseconds 50
    } while ($setup.Elapsed.TotalSeconds -lt 12)
    if ($identity -notmatch '\A[1-9][0-9]*,[1-9][0-9]*\z') {
      throw "The controller did not identify both inner Job members: $(Get-Content -LiteralPath $stderr -Raw)"
    }
    foreach ($processId in $identity.Split(',')) {
      $process = [Diagnostics.Process]::GetProcessById([int]$processId)
      $ownedProcesses += $process
      if (-not [Iso]::IsJobMember($guardJob, $process.Handle) -or $process.HasExited -or $process.MainModule.FileName -ine $FixtureExe) {
        throw "Unverified fixture process $processId."
      }
    }

    $elapsed = [Diagnostics.Stopwatch]::StartNew()
    if (-not [ControllerFault]::TerminateProcess($controller.Process, 77)) { throw 'Could not inject controller loss.' }
    if ([Iso]::WaitForExitCode($controller.Process, 5000) -ne 77) { throw 'The controller did not exit from the injected fault.' }
    foreach ($process in $ownedProcesses) {
      if (-not $process.WaitForExit([Math]::Max(0, 5000 - [int]$elapsed.ElapsedMilliseconds))) {
        throw "Inner Job member $($process.Id) survived controller loss."
      }
    }
    if ($elapsed.ElapsedMilliseconds -ge 5000 -or [Iso]::DeadlineFired -or [Iso]::HasExited($witness.Process)) {
      throw 'Controller loss exceeded its verification deadline or affected the witness.'
    }
    Write-Host "Controller loss reaped both inner Job members in $($elapsed.ElapsedMilliseconds) ms; the witness remained live."
  } finally {
    [Iso]::TerminateJob($guardJob)
    $cleanup = [Diagnostics.Stopwatch]::StartNew()
    while ([Iso]::JobMemberCount($guardJob) -ne 0 -and $cleanup.Elapsed.TotalSeconds -lt 5) { Start-Sleep -Milliseconds 50 }
    $remaining = [Iso]::JobMemberCount($guardJob)
    [Iso]::DisarmDeadline()
    foreach ($process in $ownedProcesses) { $process.Dispose() }
    foreach ($launchResult in @($controller, $witness)) {
      if ($launchResult -and -not $launchResult.Error) {
        [Iso]::CloseNativeHandle($launchResult.Thread) | Out-Null
        [Iso]::CloseNativeHandle($launchResult.Process) | Out-Null
      }
    }
    [Iso]::CloseNativeHandle($guardJob) | Out-Null
    if ($remaining -ne 0) { throw "The fallback Job retained $remaining members after cleanup." }
  }
}

$root = New-Item -ItemType Directory -Path (Join-Path ([IO.Path]::GetTempPath()) ("hoxay-job-test-" + [guid]::NewGuid().ToString("N")))
$job = [IntPtr]::Zero
$launch = $null
$child = $null
try {
  $exe = Join-Path $root.FullName 'fixture.exe'
  Add-Type -OutputAssembly $exe -OutputType ConsoleApplication -TypeDefinition @'
using System;
using System.Diagnostics;
using System.IO;
using System.Threading;

public static class JobFixture {
  public static void Main(string[] args) {
    string directory = Environment.GetEnvironmentVariable("HOXAY_JOB_FIXTURE_DIR");
    if (args.Length == 0) {
      var info = new ProcessStartInfo(Process.GetCurrentProcess().MainModule.FileName, "child");
      info.UseShellExecute = false;
      info.CreateNoWindow = true;
      using (var child = Process.Start(info)) {
        File.WriteAllText(Path.Combine(directory, "parent-ready"), child.Id.ToString());
      }
    } else if (args[0] == "child") {
      File.WriteAllText(Path.Combine(directory, "child-ready"), Process.GetCurrentProcess().Id.ToString());
    }
    // Independent upper bound for the test fixture, including a failure
    // of job admission or enforcement.
    Thread.Sleep(TimeSpan.FromSeconds(30));
  }
}
'@
  $envOverrides = @{ HOXAY_JOB_FIXTURE_DIR = $root.FullName }
  $stdout = Join-Path $root.FullName 'stdout.log'
  $stderr = Join-Path $root.FullName 'stderr.log'
  $job = [Iso]::CreateKillJob()
  $clock = [Diagnostics.Stopwatch]::StartNew()
  [Iso]::ArmDeadline($job, 12)
  $launch = [Iso]::LaunchConsoleInJob($exe, $envOverrides, $stdout, $stderr, $job)
  if (-not $launch -or $launch.Error) { throw "Contained fixture launch failed: $($launch.Error)" }

  $child = [Diagnostics.Process]::GetProcessById((Read-FixtureChildId $root.FullName))
  $childHandle = $child.Handle
  if (-not [Iso]::IsJobMember($job, $launch.Process) -or -not [Iso]::IsJobMember($job, $childHandle) -or
      [Iso]::HasExited($launch.Process) -or [Iso]::HasExited($childHandle)) {
    throw "The fixture parent and child must both be live members of the job."
  }
  Write-Host "Verified parent $($launch.Pid) and child $($child.Id) in the job ($([Iso]::JobMemberCount($job)) total members)."

  do {
    $members = [Iso]::JobMemberCount($job)
    $reaped = [Iso]::DeadlineFired -and $members -eq 0 -and
      [Iso]::HasExited($launch.Process) -and [Iso]::HasExited($childHandle)
    if ($reaped) { break }
    Start-Sleep -Milliseconds 50
  } while ($clock.Elapsed.TotalSeconds -lt 20)
  if (-not $reaped -or $clock.Elapsed.TotalSeconds -ge 20) {
    throw "Deadline did not reap the console process tree: members=$members."
  }
  Write-Host "Job deadline reaped parent and child in $([math]::Round($clock.Elapsed.TotalSeconds, 2)) seconds."
  [Iso]::DisarmDeadline()
  Test-ControllerLoss $root.FullName $exe
} finally {
  if ($job -ne [IntPtr]::Zero) {
    [Iso]::TerminateJob($job)
    $cleanupClock = [Diagnostics.Stopwatch]::StartNew()
    while ([Iso]::JobMemberCount($job) -ne 0 -and $cleanupClock.Elapsed.TotalSeconds -lt 5) {
      Start-Sleep -Milliseconds 50
    }
    $remaining = [Iso]::JobMemberCount($job)
    [Iso]::DisarmDeadline()
    [Iso]::CloseNativeHandle($job) | Out-Null
  }
  if ($launch) {
    if ($launch.Thread -ne [IntPtr]::Zero) { [Iso]::CloseNativeHandle($launch.Thread) | Out-Null }
    if ($launch.Process -ne [IntPtr]::Zero) { [Iso]::CloseNativeHandle($launch.Process) | Out-Null }
  }
  if ($child) { $child.Dispose() }
  Remove-Item -LiteralPath $root.FullName -Recurse -Force
  if ($job -ne [IntPtr]::Zero -and $remaining -ne 0) {
    throw "Could not verify zero job members after cleanup: members=$remaining."
  }
}
