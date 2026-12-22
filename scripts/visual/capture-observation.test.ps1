# Offline contract tests. No CPUI process, Windows desktop, or Win32 calls.
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'capture-observation.ps1')

function Assert-Rejected([scriptblock]$Run, [string]$ExpectedMessage) {
  try {
    & $Run | Out-Null
  } catch {
    if ($_.Exception.Message -like "*$ExpectedMessage*") { return }
    throw
  }
  throw "Expected rejection: $ExpectedMessage"
}

$dir = New-Item -ItemType Directory -Path (Join-Path ([IO.Path]::GetTempPath()) ("cpui-capture-test-" + [guid]::NewGuid().ToString("N")))
try {
  $sha = 'a' * 40
  $config = Join-Path $dir.FullName 'config'
  New-Item -ItemType Directory -Path (Join-Path $config 'logs') | Out-Null
  $log = Join-Path $config 'logs/hoxay-cpui.log'
  $png = Join-Path $dir.FullName 'client.png'
  $record = @{ stage = 'app.identity'; host = 'cpui'; commit = $sha } | ConvertTo-Json -Compress
  Set-Content -LiteralPath $log -Value @('startup text', $record)
  $decoy = @{ stage = 'app.identity'; host = 'cpui'; commit = 'b' * 40 } | ConvertTo-Json -Compress
  Set-Content -LiteralPath (Join-Path $dir.FullName 'stderr.log') -Value $decoy
  $bytes = [Convert]::FromBase64String('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+/uNsAAAAASUVORK5CYII=')
  [IO.File]::WriteAllBytes($png, $bytes)
  $before = [ordered]@{ w = 1; h = 1; dpi = 120 }
  $after = [ordered]@{ w = 1; h = 1; dpi = 120 }
  $shot = [pscustomobject]@{ ok = $true; path = $png; pid = 42; hwnd = '242'; w = 1; h = 1; before = $before; after = $after }

  $observed = New-CpuiIsolatedCaptureObservation $config $shot 42 '242'
  $digest = (Get-FileHash -LiteralPath $png -Algorithm SHA256).Hash.ToLowerInvariant()
  if ($observed.tool -ne 'scripts/verify/probes/cpui-isolated.ps1' -or $observed.sha -ne $sha -or
      $observed.viewport.width -ne 0.8 -or $observed.viewport.height -ne 0.8 -or
      $observed.dpr -ne 1.25 -or $observed.present -ne $false -or $observed.captureSha256 -ne $digest) {
    throw 'Observation did not bind the diagnostic to the correct build, pixels and DPI.'
  }

  Assert-Rejected { New-CpuiIsolatedCaptureObservation $config $shot 43 '242' } 'launched CPUI window'
  Assert-Rejected { New-CpuiIsolatedCaptureObservation $config $shot 42 '243' } 'launched CPUI window'
  $after.dpi = 144
  Assert-Rejected { New-CpuiIsolatedCaptureObservation $config $shot 42 '242' } 'missing, unstable'
  $after.dpi = 120
  $after.w = 2; $before.w = 2; $shot.w = 2
  Assert-Rejected { New-CpuiIsolatedCaptureObservation $config $shot 42 '242' } 'PNG dimensions'
  $after.w = 1; $before.w = 1; $shot.w = 1

  Set-Content -LiteralPath $log -Value @($record, $record)
  Assert-Rejected { New-CpuiIsolatedCaptureObservation $config $shot 42 '242' } 'one CPUI startup identity'
  Set-Content -LiteralPath $log -Value $record
  [IO.File]::WriteAllBytes($png, [byte[]]@(0, 1, 2))
  Assert-Rejected { New-CpuiIsolatedCaptureObservation $config $shot 42 '242' } 'PNG capture'
  Remove-Item -LiteralPath $log
  Assert-Rejected { New-CpuiIsolatedCaptureObservation $config $shot 42 '242' } 'hoxay-cpui.log'
  Write-Host 'CPUI isolated capture observation: all offline cases passed'
} finally {
  Remove-Item -LiteralPath $dir.FullName -Recurse -Force
}
