# Binds an isolated CPUI client screenshot to its running binary and window.
# This helper only reads the startup log and image. The desktop runner owns
# process/window identity and the paired Win32 measurements.

function New-CpuiIsolatedCaptureObservation {
  param(
    [Parameter(Mandatory)][string]$ConfigDirectory,
    [Parameter(Mandatory)][object]$Shot,
    [Parameter(Mandatory)][int]$ExpectedPid,
    [Parameter(Mandatory)][string]$ExpectedHwnd
  )

  $startupLog = Join-Path $ConfigDirectory 'logs/hoxay-cpui.log'
  $identity = @(Get-Content -LiteralPath $startupLog -ErrorAction Stop |
    Where-Object { $_ -match '"stage"\s*:\s*"app\.identity"' } |
    ForEach-Object { $_ | ConvertFrom-Json -ErrorAction Stop })
  if ($identity.Count -ne 1 -or $identity[0].stage -cne 'app.identity' -or
      $identity[0].host -cne 'cpui' -or $identity[0].commit -cnotmatch '^[a-f0-9]{40}$') {
    throw 'Expected one CPUI startup identity with a full commit SHA.'
  }
  if ($Shot.ok -ne $true -or $ExpectedPid -le 0 -or $Shot.pid -ne $ExpectedPid -or
      $ExpectedHwnd -eq '0' -or $Shot.hwnd -cne $ExpectedHwnd) {
    throw 'Screenshot does not belong to the launched CPUI window.'
  }

  $before = $Shot.before
  $after = $Shot.after
  if ($null -eq $before -or $null -eq $after -or $after.dpi -le 0 -or
      $after.w -le 0 -or $after.h -le 0 -or $Shot.w -ne $after.w -or $Shot.h -ne $after.h -or
      ($before | ConvertTo-Json -Depth 3 -Compress) -cne ($after | ConvertTo-Json -Depth 3 -Compress)) {
    throw 'CPUI client bounds or DPI are missing, unstable, or inconsistent with the bitmap.'
  }

  $inputStream = [IO.File]::OpenRead($Shot.path)
  try {
    $reader = New-Object IO.BinaryReader($inputStream)
    try {
      $header = $reader.ReadBytes(24)
      if ($header.Length -ne 24 -or [BitConverter]::ToString($header, 0, 16) -ne
          '89-50-4E-47-0D-0A-1A-0A-00-00-00-0D-49-48-44-52') {
        throw 'Expected a PNG capture with an IHDR header.'
      }
      $pixelWidth = ([long]$header[16] -shl 24) -bor ([long]$header[17] -shl 16) -bor
        ([long]$header[18] -shl 8) -bor $header[19]
      $pixelHeight = ([long]$header[20] -shl 24) -bor ([long]$header[21] -shl 16) -bor
        ([long]$header[22] -shl 8) -bor $header[23]
      if ($pixelWidth -ne $after.w -or $pixelHeight -ne $after.h) {
        throw 'PNG dimensions do not match the measured client bounds.'
      }
      $inputStream.Position = 0
      $digest = (Get-FileHash -InputStream $inputStream -Algorithm SHA256).Hash.ToLowerInvariant()
    } finally { $reader.Dispose() }
  } finally { $inputStream.Dispose() }

  $dpr = $after.dpi / 96.0
  [ordered]@{
    tool = 'scripts/verify/probes/cpui-isolated.ps1'
    sha = $identity[0].commit
    viewport = [ordered]@{ width = $after.w / $dpr; height = $after.h / $dpr }
    dpr = $dpr
    present = $false
    captureSha256 = $digest
  }
}
