param(
  [Parameter(Mandatory=$true)][ValidatePattern('\Ahoxay-iso-[a-f0-9]{8}\z')][string]$Desktop,
  [Parameter(Mandatory=$true)][ValidateSet('shot', 'client-shot')][string]$Operation,
  [Parameter(Mandatory=$true)][ValidateRange(1, 2147483647)][int]$AppPid,
  [Parameter(Mandatory=$true)][string]$Image
)

$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
. (Join-Path $PSScriptRoot '../../verify/probes/cpui-iso.ps1')

$result = Invoke-IsoChecked -DeskName $Desktop -Op "${Operation}:$Image" -Arg ([string]$AppPid)
if ($result.ok -ne $true) { throw 'Capture worker returned no image.' }
$result | ConvertTo-Json -Depth 8 -Compress
