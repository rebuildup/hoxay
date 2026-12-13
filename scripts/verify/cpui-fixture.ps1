# Own the herdr config, session, process and RPC clients for one verifier run.
function New-CpuiFixture([string]$Profile, [string]$Session, [IntPtr]$Job) {
  if (-not $Session) { $Session = 'hoxiso' }
  if ($Session -cnotmatch '\A[A-Za-z0-9][A-Za-z0-9_-]*\z') { throw 'Invalid fixture session label.' }
  $config = Join-Path $Profile 'fixture-config'
  $state = Join-Path $Profile 'fixture-state'
  New-Item -ItemType Directory -Path $config, $state -ErrorAction Stop | Out-Null
  @{
    exe = (Get-Command herdr.exe -CommandType Application -ErrorAction Stop | Select-Object -First 1).Source
    profile = $Profile
    session = $Session
    socket = Join-Path $config "herdr\sessions\$Session\herdr.sock"
    job = $Job
    server = $null
    env = @{
      APPDATA = $config
      LOCALAPPDATA = $state
      XDG_CONFIG_HOME = $config
      XDG_STATE_HOME = $state
      HERDR_CONFIG_PATH = Join-Path $config 'herdr\config.toml'
      HERDR_SOCKET_PATH = ''
      HERDR_CLIENT_SOCKET_PATH = ''
      HERDR_SOCKET = ''
      HERDR_SESSION = $Session
      HERDR_DISABLE_SOUND = '1'
    }
  }
}

function Start-CpuiFixtureProcess($Fixture, [string[]]$Arguments, [string]$LogName) {
  if ([Iso]::DeadlineFired) { throw 'The verification Job reached its deadline.' }
  $stdout = Join-Path $Fixture.profile "$LogName.out"
  $stderr = Join-Path $Fixture.profile "$LogName.err"
  $command = [string[]](@('--session', $Fixture.session) + $Arguments)
  $process = [Iso]::LaunchConsoleInJob($Fixture.exe, $command, $Fixture.env, $stdout, $stderr, $Fixture.job)
  if (-not $process -or $process.Error) { throw "Contained herdr launch failed: $($process.Error)" }
  [Iso]::CloseNativeHandle($process.Thread) | Out-Null
  $process.Process
}

function Invoke-CpuiFixtureCommand($Fixture, [string[]]$Arguments) {
  $process = Start-CpuiFixtureProcess $Fixture $Arguments 'fixture-command'
  try {
    $code = [Iso]::WaitForExitCode($process, 10000)
    if ($code -ne 0) {
      $detail = Get-Content -LiteralPath (Join-Path $Fixture.profile 'fixture-command.err') -Raw
      throw "herdr $($Arguments -join ' ') exited with ${code}: $detail"
    }
    Get-Content -LiteralPath (Join-Path $Fixture.profile 'fixture-command.out') -Raw
  } finally {
    [Iso]::CloseNativeHandle($process) | Out-Null
  }
}

function Start-CpuiFixtureServer($Fixture) {
  $Fixture.server = Start-CpuiFixtureProcess $Fixture @('server') 'fixture-server'
  $clock = [Diagnostics.Stopwatch]::StartNew()
  while (-not (Test-Path -LiteralPath $Fixture.socket)) {
    if ($clock.Elapsed.TotalSeconds -ge 30 -or [Iso]::DeadlineFired -or [Iso]::HasExited($Fixture.server)) {
      throw "The contained fixture did not publish $($Fixture.socket)."
    }
    Start-Sleep -Milliseconds 100
  }
  if (-not [Iso]::IsJobMember($Fixture.job, $Fixture.server)) { throw 'The fixture server is outside the verification Job.' }
}

function Restart-CpuiFixtureServer($Fixture) {
  Invoke-CpuiFixtureCommand $Fixture @('server', 'stop') | Out-Null
  $code = [Iso]::WaitForExitCode($Fixture.server, 10000)
  if ($code -ne 0) { throw "The fixture server failed to stop cleanly (exit $code)." }
  [Iso]::CloseNativeHandle($Fixture.server) | Out-Null
  $Fixture.server = $null
  # Windows uses the file as a pipe marker. Refuse stale startup evidence.
  if (Test-Path -LiteralPath $Fixture.socket) { Remove-Item -LiteralPath $Fixture.socket -ErrorAction Stop }
  Start-CpuiFixtureServer $Fixture
}
