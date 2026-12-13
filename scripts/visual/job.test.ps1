# Contract test for the Win32 job helper. Only bounded, task-owned console
# processes run on the Windows runner. No app, desktop, or input APIs are used.
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot '../verify/cpui-iso.ps1')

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
    } else {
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

  $parentMarker = Join-Path $root.FullName 'parent-ready'
  $childMarker = Join-Path $root.FullName 'child-ready'
  do {
    if ((Test-Path -LiteralPath $parentMarker) -and (Test-Path -LiteralPath $childMarker)) {
      $childFromParent = Get-Content -LiteralPath $parentMarker -Raw
      $childFromChild = Get-Content -LiteralPath $childMarker -Raw
      if ($childFromParent -and $childFromParent -eq $childFromChild) { break }
    }
    Start-Sleep -Milliseconds 50
  } while ($clock.Elapsed.TotalSeconds -lt 8 -and -not [Iso]::DeadlineFired)
  if (-not $childFromParent -or $childFromParent -ne $childFromChild) {
    throw "The parent and child did not both execute before the deadline: $(Get-Content -LiteralPath $stderr -Raw)"
  }

  $child = [Diagnostics.Process]::GetProcessById([int]$childFromChild)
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
