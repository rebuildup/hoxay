# CPUI forensics diag.jsonl reader (issue #1047).
# Locates diag.jsonl under isolated verify profiles (TEMP\cpui-verify-*)
# and the real profile, then prints a compact summary: stall events,
# pendingFrames, and the "terminals" diagnostics section (present in
# instrumented builds only).
#
# Usage: powershell -NoProfile -ExecutionPolicy Bypass -File cpui-diag.ps1
#        [-Lines 20] [-Full]
param(
  [int]$Lines = 10,
  [switch]$Full
)

$ErrorActionPreference = "Continue"
$candidates = @()
# Isolated verify profiles first (newest first), then the real profile.
Get-ChildItem -Path $env:TEMP -Directory -Filter "cpui-verify-*" -ErrorAction SilentlyContinue |
  Sort-Object LastWriteTime -Descending |
  ForEach-Object { $candidates += (Join-Path $_.FullName "config\logs\diag.jsonl") }
$candidates += (Join-Path $env:APPDATA "herdr-t3\logs\diag.jsonl")
$candidates += (Join-Path $env:APPDATA "hoxay\logs\diag.jsonl")

$diag = $candidates | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $diag) { Write-Host "no diag.jsonl found"; exit 1 }
Write-Host "diag: $diag"

$all = Get-Content $diag -ErrorAction SilentlyContinue | Where-Object { $_.Trim() }
Write-Host ("lines: {0}" -f $all.Count)
$tail = $all | Select-Object -Last $Lines

foreach ($line in $tail) {
  try { $d = $line | ConvertFrom-Json } catch { Write-Host "unparsed: $($line.Substring(0, [Math]::Min(120, $line.Length)))"; continue }
  $reason = $d.reason
  $pf = @()
  if ($d.pendingFrames) {
    $d.pendingFrames.PSObject.Properties | ForEach-Object {
      $m = $_.Name
      $_.Value.PSObject.Properties | ForEach-Object { $pf += ("{0}/{1}" -f $m, $_.Name) }
    }
  }
  $term = ""
  if ($d.terminals -and $d.terminals.mounts) {
    $parts = @()
    $d.terminals.mounts.PSObject.Properties | ForEach-Object {
      $mm = $_.Value
      $parts += ("{0}: sub={1} data={2} out={3} ops={4} txt={5} err={6}" -f `
        $_.Name, $mm.subscribed, $mm.dataFrames, $mm.outboxLen, `
        $mm.frameOps, $mm.textOpsPainted, $(if ($mm.surfaceError) {"Y"} else {"-"}))
    }
    $term = (" | terminals[{0}] paint={1} :: {2}" -f $d.terminals.mountCount, $d.terminals.paintCalls, ($parts -join "; "))
  }
  $evts = @()
  if ($d.events) {
    $d.events | Select-Object -Last 5 | ForEach-Object { $evts += ("{0}:{1}" -f $_.kind, $_.paneId) }
  }
  Write-Host ("[{0}] reason={1} pendingFrames={2} attachCount={3} bytes={4}{5}`n   evts: {6}" -f `
    $d.now, $reason, ($pf -join ","), $d.perf.attachCount, $d.perf.deliveryBytesTotal, $term, ($evts -join ", "))
  if ($Full -and $d.terminals) { $d.terminals | ConvertTo-Json -Depth 6 }
}
