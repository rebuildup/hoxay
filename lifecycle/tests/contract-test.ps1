# Contract test for the hoxay-owned Windows lifecycle (rebuildup/hoxay#1682).
#
# Runs under pwsh on any host — including macOS — against isolated
# HOXAY_STATE_DIR / HOXAY_INSTALL_DIR fixtures. Covers the
# rebuildup/pc-setup#584/#589 contracts ported into state.ps1 /
# update.ps1 / install.ps1:
#
#   - stable-tag gate
#   - exe --version commit probe
#   - exe-path-scoped process detection (managed roots only)
#   - fail-closed Stop-HoxayProcesses (identity re-verify, survivors
#     reported, unknown identity never treated as stopped)
#   - pending commit <-> releases/<name>/commit marker agreement
#   - staged exe --version commit identity
#   - stage refusal over the currently selected release
#   - Install-HoxayReleaseArtifact idempotent re-stage + refusal of an
#     unrecorded payload (local HTTP feed, real zip + sha256)
#   - update.ps1 -Apply end-to-end with a running managed fixture:
#     pointer flip -> scoped stop -> verified relaunch -> apply-result
#
# Process fixtures are real binaries: a tiny compiled sleeper on Unix
# (skipped when no C compiler exists) or a copy of pwsh itself on
# Windows. Nothing outside the fixture roots is ever signalled — the
# suite refuses to run if a fixture process's path escapes $work.
#
# Usage: pwsh lifecycle/tests/contract-test.ps1

$ErrorActionPreference = "Stop"
# This suite lives in lifecycle/tests/; the scripts under test are its
# parent directory.
$Here = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)
. (Join-Path $Here "state.ps1")

# Interpreter used for every lifecycle subprocess. On Windows prefer the
# `pwsh` command on PATH: for MSIX/Store installs the running process
# image lives under WindowsApps and cannot be re-launched by path
# (0xc0070005), while the App Execution Alias resolves correctly in the
# interactive session the lifecycle targets.
$script:PwshExe = (Get-Process -Id $PID).Path
if ($IsWindows) {
    $pwshCmd = Get-Command pwsh -ErrorAction SilentlyContinue
    if ($pwshCmd) { $script:PwshExe = $pwshCmd.Source }
}

# Contract isolation: lifecycle subprocesses must never converge the
# user's real herdr plugin set (rebuildup/hoxay#1606). Dedicated
# converge checks below unset this and point HOXAY_PLUGIN_SET at a
# stub instead.
$env:HOXAY_LIFECYCLE_ISOLATED = "1"

$script:Failures = 0
function pass($msg) { Write-Host "[contract-test] ok: $msg" }
function fail($msg) { Write-Host "[contract-test] FAIL: $msg" -ForegroundColor Red; $script:Failures++ }
function check($cond, $msg) { if ($cond) { pass $msg } else { fail $msg } }

$work = Join-Path ([IO.Path]::GetTempPath()) ("hoxay-ps1-contract-" + [guid]::NewGuid().ToString("N"))
# Process.Path reports the kernel-resolved path; canonicalize the work
# dir the same way so root-prefix matching sees identical strings
# (macOS /tmp -> /private/tmp).
if (-not $IsWindows) {
    New-Item -ItemType Directory -Force -Path $work | Out-Null
    $realpath = Get-Command realpath -ErrorAction SilentlyContinue
    if ($realpath) { $work = (& $realpath.Source $work | Select-Object -First 1).Trim() }
}
New-Item -ItemType Directory -Force -Path $work | Out-Null

$script:FixtureProcs = @()
function Stop-FixtureProcs {
    foreach ($p in $script:FixtureProcs) {
        if (Get-Process -Id $p.Id -ErrorAction SilentlyContinue) {
            # Last-resort cleanup only; every pid here was launched by
            # this suite and path-verified under $work.
            Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue
        }
    }
    $script:FixtureProcs = @()
}
trap {
    Write-Host "[contract-test] FAIL: unexpected error: $_" -ForegroundColor Red
    Stop-FixtureProcs
    Remove-Item $work -Recurse -Force -ErrorAction SilentlyContinue
    exit 1
}

# --- fixture executable ---------------------------------------------------
# A real binary that sleeps forever and answers `--version` with a JSON
# commit: compiled from C on Unix, from C or Rust on Windows when a
# toolchain exists; a copy of pwsh is the last resort there (process-
# name + path identity only — commit probes are skipped).
$script:FixtureCommitA = "a" * 40
$script:FixtureCommitB = "b" * 40
$script:FixtureHasVersion = $false
$script:FixtureTool = $null
$script:FixtureToolPath = $null
$fixtureSrc = $null

$fixtureC = @'
#include <unistd.h>
#include <string.h>
#include <stdio.h>
int main(int c, char **v) {
    if (c > 1 && !strcmp(v[1], "--version")) {
        printf("{\"product\":\"hoxay\",\"commit\":\"COMMIT_PLACEHOLDER\"}\n");
        return 0;
    }
    for (;;) pause();
    return 0;
}
'@

$fixtureCWin = @'
#include <windows.h>
#include <string.h>
#include <stdio.h>
int main(int c, char **v) {
    if (c > 1 && !strcmp(v[1], "--version")) {
        printf("{\"product\":\"hoxay\",\"commit\":\"COMMIT_PLACEHOLDER\"}\n");
        return 0;
    }
    for (;;) Sleep(3600000);
    return 0;
}
'@

$fixtureRs = @'
use std::time::Duration;
fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() > 1 && a[1] == "--version" {
        println!("{{\"product\":\"hoxay\",\"commit\":\"COMMIT_PLACEHOLDER\"}}");
        return;
    }
    loop { std::thread::sleep(Duration::from_secs(3600)); }
}
'@

function New-FixtureExe {
    param([Parameter(Mandatory = $true)][string]$Dir, [string]$Commit = "")
    New-Item -ItemType Directory -Force -Path $Dir | Out-Null
    $exe = Join-Path $Dir "hoxay.exe"
    if ($Commit -and $script:FixtureHasVersion) {
        $tag = [guid]::NewGuid().ToString("N")
        if ($script:FixtureTool -eq "rustc") {
            $rsrc = Join-Path $work "fixture-$tag.rs"
            $rbin = Join-Path $work "fixture-$tag.exe"
            ($fixtureRs -replace 'COMMIT_PLACEHOLDER', $Commit) | Set-Content $rsrc
            & $script:FixtureToolPath -O -o $rbin $rsrc 2>$null
            if ($LASTEXITCODE -ne 0) { throw "fixture compile failed for commit $Commit" }
            Move-Item -LiteralPath $rbin -Destination $exe -Force
        } else {
            $csrc = Join-Path $work "fixture-$tag.c"
            $cbin = Join-Path $work "fixture-$tag"
            $src = if ($IsWindows) { $fixtureCWin } else { $fixtureC }
            ($src -replace 'COMMIT_PLACEHOLDER', $Commit) | Set-Content $csrc
            & $script:FixtureToolPath -O2 -o $cbin $csrc 2>$null
            if ($LASTEXITCODE -ne 0) { throw "fixture compile failed for commit $Commit" }
            Move-Item -LiteralPath $cbin -Destination $exe -Force
        }
    } else {
        Copy-Item -LiteralPath $fixtureSrc -Destination $exe -Force
    }
    if (-not $IsWindows) { & chmod "+x" $exe }
    return $exe
}

if (-not $IsWindows) {
    if (Get-Command cc -ErrorAction SilentlyContinue) {
        $bootDir = Join-Path $work "fixture-build"
        New-Item -ItemType Directory -Force -Path $bootDir | Out-Null
        $csrc = Join-Path $work "fixture-boot.c"
        $cbin = Join-Path $bootDir "hoxay.exe"
        ($fixtureC -replace 'COMMIT_PLACEHOLDER', $script:FixtureCommitA) | Set-Content $csrc
        & cc -O2 -o $cbin $csrc 2>$null
        if ($LASTEXITCODE -eq 0 -and (Test-Path $cbin)) {
            & chmod "+x" $cbin
            $fixtureSrc = $cbin
            $script:FixtureHasVersion = $true
            $script:FixtureTool = "cc"
            $script:FixtureToolPath = (Get-Command cc).Source
        }
    }
} else {
    # A pwsh copy is not a viable fixture under an MSIX/Store install —
    # the binary cannot execute outside its package context (0xc0070005).
    # Prefer a compiled --version-capable binary when a toolchain exists
    # so the exe commit probes run on Windows too; a C compiler is tried
    # first for parity with Unix, rustc covers dev machines.
    $bootDir = Join-Path $work "fixture-build"
    New-Item -ItemType Directory -Force -Path $bootDir | Out-Null
    $cc = Get-Command cc,gcc,clang,clang-cl -ErrorAction SilentlyContinue | Select-Object -First 1
    $rustcCandidates = @()
    $rustc = Get-Command rustc -ErrorAction SilentlyContinue
    if ($rustc) { $rustcCandidates += $rustc.Source }
    $cargoBin = Join-Path $env:USERPROFILE ".cargo\bin\rustc.exe"
    if (Test-Path $cargoBin) { $rustcCandidates += $cargoBin }
    $miseRust = Get-ChildItem (Join-Path $env:LOCALAPPDATA "mise\installs\rust\*\bin\rustc.exe") -ErrorAction SilentlyContinue |
        Sort-Object Name -Descending | ForEach-Object { $_.FullName }
    $rustcCandidates += $miseRust
    if ($cc) {
        $csrc = Join-Path $work "fixture-win.c"
        $cbin = Join-Path $bootDir "hoxay.exe"
        ($fixtureCWin -replace 'COMMIT_PLACEHOLDER', $script:FixtureCommitA) | Set-Content $csrc
        & $cc.Source -O2 -o $cbin $csrc 2>$null
        if ($LASTEXITCODE -eq 0 -and (Test-Path $cbin)) {
            $fixtureSrc = $cbin
            $script:FixtureTool = "cc"
            $script:FixtureToolPath = $cc.Source
        }
    }
    foreach ($candidate in $rustcCandidates) {
        if ($fixtureSrc) { break }
        $rs = Join-Path $work "fixture-win.rs"
        $rbin = Join-Path $bootDir "hoxay.exe"
        ($fixtureRs -replace 'COMMIT_PLACEHOLDER', $script:FixtureCommitA) | Set-Content $rs
        & $candidate -O -o $rbin $rs 2>$null
        if ($LASTEXITCODE -eq 0 -and (Test-Path $rbin)) {
            $fixtureSrc = $rbin
            $script:FixtureTool = "rustc"
            $script:FixtureToolPath = $candidate
        }
    }
    if (-not $fixtureSrc) {
        $fixtureSrc = Join-Path $PSHOME "pwsh.exe"
        if (-not (Test-Path $fixtureSrc)) { $fixtureSrc = Join-Path $PSHOME "pwsh" }
    }
    if (Test-Path $fixtureSrc) {
        # The pwsh-copy fallback cannot answer --version; only a
        # compiled fixture enables the commit probes.
        $script:FixtureHasVersion = ($null -ne $script:FixtureTool)
    }
}

if (-not $fixtureSrc -or -not (Test-Path $fixtureSrc)) {
    Write-Host "[contract-test] SKIP: no fixture executable available (need cc on Unix or pwsh on Windows)" -ForegroundColor Yellow
    exit 0
}

function Start-FixtureApp {
    param([Parameter(Mandatory = $true)][string]$ExePath)
    if ($IsWindows) {
        Start-Process -FilePath $ExePath -ArgumentList @("-NoProfile", "-Command", "Start-Sleep -Seconds 300") | Out-Null
    } else {
        Start-Process -FilePath $ExePath | Out-Null
    }
    # Start-Process can report a wrapper pid; resolve the real process
    # by its executable path.
    $real = $null
    for ($i = 0; $i -lt 25; $i++) {
        $real = @(Get-Process -ErrorAction SilentlyContinue | Where-Object {
            try { [string]::Equals($_.Path, $ExePath, [StringComparison]::OrdinalIgnoreCase) } catch { $false }
        }) | Select-Object -First 1
        if ($real) { break }
        Start-Sleep -Milliseconds 200
    }
    if (-not $real) { throw "fixture app did not start: $ExePath" }
    # Hard isolation guard: never signal a process outside $work.
    if (-not $real.Path.StartsWith($work, [StringComparison]::OrdinalIgnoreCase)) {
        throw "fixture process escaped work dir: $($real.Path)"
    }
    $script:FixtureProcs += $real
    return $real
}

# --- 1. stable-tag gate ----------------------------------------------------
check (Test-HoxayStableTag "v1.2.3") "stable-tag gate accepts vX.Y.Z"
check (-not (Test-HoxayStableTag "v1.2.3-rc.1")) "stable-tag gate rejects prerelease"
check (-not (Test-HoxayStableTag "latest")) "stable-tag gate rejects non-tag"

# --- 2. exe commit probe ---------------------------------------------------
if ($script:FixtureHasVersion) {
    $exeA = New-FixtureExe -Dir (Join-Path $work "probe-a") -Commit $script:FixtureCommitA
    check ((Get-HoxayExeCommit -ExePath $exeA) -eq $script:FixtureCommitA) "Get-HoxayExeCommit reads JSON commit"
    $exeB = New-FixtureExe -Dir (Join-Path $work "probe-b") -Commit $script:FixtureCommitB
    check ((Get-HoxayExeCommit -ExePath $exeB) -eq $script:FixtureCommitB) "Get-HoxayExeCommit distinguishes commits"
    check ($null -eq (Get-HoxayExeCommit -ExePath (Join-Path $work "missing.exe"))) "Get-HoxayExeCommit returns null for missing exe"
} else {
    Write-Host "[contract-test] skip: exe --version probe (no --version-capable fixture)" -ForegroundColor Yellow
}

# --- 2b. process owner resolution (rebuildup/hoxay#1714) --------------------
if ($IsWindows) {
    $owner = Get-HoxayProcessOwner -ProcessId $PID
    check ($owner -and $owner -match [regex]::Escape($env:USERNAME)) "Get-HoxayProcessOwner resolves current user ($owner)"
    check ($null -eq (Get-HoxayProcessOwner -ProcessId 999999)) "Get-HoxayProcessOwner returns null for dead pid"
} else {
    check ($null -eq (Get-HoxayProcessOwner -ProcessId 1)) "Get-HoxayProcessOwner is a no-op off Windows"
}

# --- 3. managed-roots process scoping ---------------------------------------
$installDir = Join-Path $work "install"
$stateDir = Join-Path $work "state"
New-Item -ItemType Directory -Force -Path $installDir, $stateDir | Out-Null

$managedExe = New-FixtureExe -Dir (Join-Path $installDir "v9.9.8")
$foreignExe = New-FixtureExe -Dir (Join-Path $work "foreign\v9.9.8")

$managedProc = Start-FixtureApp -ExePath $managedExe
$foreignProc = Start-FixtureApp -ExePath $foreignExe
Start-Sleep -Milliseconds 300

$scoped = @(Get-HoxayProcessesInManagedRoots -StateDir $stateDir -InstallDir $installDir)
$scopedIds = @($scoped | ForEach-Object { $_.Id })
check ($scopedIds -contains $managedProc.Id) "managed-roots scope includes install-dir exe"
check (-not ($scopedIds -contains $foreignProc.Id)) "managed-roots scope excludes same-named exe outside roots"

$both = @(Get-HoxayManagedProcesses | Where-Object { $_.Id -in @($managedProc.Id, $foreignProc.Id) })
check ($both.Count -eq 2) "name-only enumeration sees both (scope must filter)"

# --- 4. Stop-HoxayProcesses fail-closed --------------------------------------
$left = @(Stop-HoxayProcesses -Processes @($managedProc))
check ($left.Count -eq 0) "Stop-HoxayProcesses reports no survivors after kill"
Start-Sleep -Milliseconds 300
check (-not (Get-Process -Id $managedProc.Id -ErrorAction SilentlyContinue)) "stopped process is gone"

# A process object whose identity cannot be confirmed is a survivor —
# never silently treated as stopped (pc-setup#584 'unknown' state).
$fakeProc = [pscustomobject]@{ Id = $PID; ProcessName = "hoxay" }
$leftUnknown = @(Stop-HoxayProcesses -Processes @($fakeProc))
check ($leftUnknown.Count -eq 1) "Stop-HoxayProcesses reports unknown-identity survivor"
check ([bool](Get-Process -Id $PID -ErrorAction SilentlyContinue)) "unknown-identity survivor was not signalled"

# --- 5. local HTTP release feed ----------------------------------------------
$feed = Join-Path $work "feed"
$relTag = "v9.9.9"
$relDir = Join-Path $feed $relTag
New-Item -ItemType Directory -Force -Path $relDir | Out-Null

# Payload zip: hoxay-windows-x64/ top-level dir with hoxay.exe + dll.
$zipParent = Join-Path $work "zip-src"
$zipSrc = Join-Path $zipParent "hoxay-windows-x64"
New-Item -ItemType Directory -Force -Path $zipSrc | Out-Null
Copy-Item -LiteralPath $fixtureSrc -Destination (Join-Path $zipSrc "hoxay.exe") -Force
if (-not $IsWindows) { & chmod "+x" (Join-Path $zipSrc "hoxay.exe") }
Set-Content (Join-Path $zipSrc "ghostty-vt.dll") "fixture"
$zipPath = Join-Path $work "hoxay-windows-x64.zip"
Compress-Archive -Path (Join-Path $zipParent "*") -DestinationPath $zipPath -Force
$zipHash = (Get-FileHash -Algorithm SHA256 -Path $zipPath).Hash.ToLowerInvariant()
$zipBytes = (Get-Item $zipPath).Length

$manifestCommit = $script:FixtureCommitA
$manifest = @{
    schema = 1; product = "hoxay"; flavor = "cpui"; version = "9.9.9"
    tag = $relTag; commit = $manifestCommit
    published_at = "2026-01-01T00:00:00Z"
    assets = @(@{ file = "hoxay-windows-x64.zip"; os = "windows"; arch = "x64"; sha256 = $zipHash; bytes = $zipBytes })
} | ConvertTo-Json -Depth 5
Set-Content (Join-Path $relDir "hoxay-release-manifest.json") $manifest
Copy-Item $zipPath (Join-Path $relDir "hoxay-windows-x64.zip")

# A second release whose payload dir already exists WITHOUT a commit
# record — Install-HoxayReleaseArtifact must refuse, not delete.
$badTag = "v9.9.10"
$badRelDir = Join-Path $feed $badTag
New-Item -ItemType Directory -Force -Path $badRelDir | Out-Null
$badManifest = ($manifest | ConvertFrom-Json)
$badManifest.tag = $badTag
$badManifest.commit = $script:FixtureCommitB
Set-Content (Join-Path $badRelDir "hoxay-release-manifest.json") ($badManifest | ConvertTo-Json -Depth 5)
Copy-Item $zipPath (Join-Path $badRelDir "hoxay-windows-x64.zip")

$http = $null
$python = Get-Command python3 -ErrorAction SilentlyContinue
if ($python) {
    # Reserve a free port, then hand it to http.server.
    $probe = [System.Net.Sockets.TcpListener]::new([System.Net.IPAddress]::Parse("127.0.0.1"), 0)
    $probe.Start()
    $feedPort = $probe.LocalEndpoint.Port
    $probe.Stop()
    $httpArgs = @("-m", "http.server", "$feedPort", "--bind", "127.0.0.1", "--directory", $feed)
    if ($IsWindows) { $http = Start-Process -FilePath $python.Source -ArgumentList $httpArgs -PassThru -WindowStyle Hidden -ErrorAction SilentlyContinue }
    else { $http = Start-Process -FilePath $python.Source -ArgumentList $httpArgs -PassThru -ErrorAction SilentlyContinue }
    $up = $false
    for ($i = 0; $i -lt 50; $i++) {
        try {
            $null = Invoke-WebRequest -Uri "http://127.0.0.1:$feedPort/$relTag/hoxay-release-manifest.json" -UseBasicParsing -TimeoutSec 1
            $up = $true; break
        } catch { Start-Sleep -Milliseconds 200 }
    }
    if (-not $up) {
        if ($http) { Stop-Process -Id $http.Id -Force -ErrorAction SilentlyContinue }
        fail "local http feed did not come up"
        $http = $null
    }
}

if ($http) {
    $base = "http://127.0.0.1:$feedPort"
    $env:HOXAY_RELEASE_DOWNLOAD_BASE = $base
    $script:HoxayReleaseDlBase = $base  # state.ps1 captured env at source time

    $dest = Install-HoxayReleaseArtifact -Tag $relTag -InstallDir $installDir -StateDir $stateDir
    check (Test-Path (Join-Path $dest "hoxay.exe")) "artifact install extracts hoxay.exe"
    Save-HoxayReleaseCommit -StateDir $stateDir -Tag $relTag
    $commitFile = Join-Path $stateDir "releases\$relTag\commit"
    check ((Get-Content $commitFile -Raw).Trim() -eq $manifestCommit) "release commit recorded under state dir"

    # Idempotent re-stage: remove the zip from the feed — the second
    # call must succeed without re-downloading and must keep the
    # payload (sentinel proves non-destructive).
    Set-Content (Join-Path $dest "SENTINEL") "keep"
    Remove-Item (Join-Path $relDir "hoxay-windows-x64.zip") -Force
    $dest2 = Install-HoxayReleaseArtifact -Tag $relTag -InstallDir $installDir -StateDir $stateDir
    check ((Get-Content (Join-Path $dest2 "SENTINEL") -Raw).Trim() -eq "keep") "same-commit re-stage is non-destructive"
    check (Test-Path (Join-Path $dest2 "hoxay.exe")) "same-commit re-stage returns existing payload"

    # Unrecorded payload is refused, never silently deleted.
    $badDest = Join-Path $installDir $badTag
    New-Item -ItemType Directory -Force -Path $badDest | Out-Null
    Set-Content (Join-Path $badDest "hoxay.exe") "x"
    $out = & $script:PwshExe -NoProfile -Command @"
`$env:HOXAY_RELEASE_DOWNLOAD_BASE = '$base'
. '$Here/state.ps1'
Install-HoxayReleaseArtifact -Tag $badTag -InstallDir '$installDir' -StateDir '$stateDir'
"@ 2>&1
    check ($LASTEXITCODE -ne 0 -and ($out -match "already exists")) "unrecorded payload dest is refused"
    check (Test-Path (Join-Path $badDest "hoxay.exe")) "refused payload left untouched"

    Stop-Process -Id $http.Id -Force -ErrorAction SilentlyContinue
    Remove-Item Env:HOXAY_RELEASE_DOWNLOAD_BASE -ErrorAction SilentlyContinue
} else {
    Write-Host "[contract-test] skip: artifact feed tests (no python3)" -ForegroundColor Yellow
}

# --- 6. update.ps1 -Apply validation gates (subprocess) ----------------------
function Invoke-UpdateApply {
    param([string]$StateDirArg, [string]$InstallDirArg, [string[]]$ExtraArgs = @())
    $env:HOXAY_STATE_DIR = $StateDirArg
    $env:HOXAY_INSTALL_DIR = $InstallDirArg
    $env:APPDATA = Join-Path $work "appdata"
    $env:LOCALAPPDATA = Join-Path $work "localappdata"
    New-Item -ItemType Directory -Force -Path $env:APPDATA, $env:LOCALAPPDATA | Out-Null
    $out = & $script:PwshExe -NoProfile -File (Join-Path $Here "update.ps1") @ExtraArgs 2>&1
    $code = $LASTEXITCODE
    Remove-Item Env:HOXAY_STATE_DIR -ErrorAction SilentlyContinue
    Remove-Item Env:HOXAY_INSTALL_DIR -ErrorAction SilentlyContinue
    return @{ Code = $code; Out = ($out -join "`n") }
}

$applyState = Join-Path $work "apply-state"
$applyInstall = Join-Path $work "apply-install"
New-Item -ItemType Directory -Force -Path $applyState, $applyInstall | Out-Null

# pending commit mismatch: marker vs releases/<name>/commit.
$pendName = "v9.9.7"
Set-Content (Join-Path $applyState "pending") "name=$pendName`ncommit=$($script:FixtureCommitA)`nflavor=cpui`n" -NoNewline
New-Item -ItemType Directory -Force -Path (Join-Path $applyState "releases\$pendName") | Out-Null
Set-Content (Join-Path $applyState "releases\$pendName\commit") $script:FixtureCommitB
$r = Invoke-UpdateApply -StateDirArg $applyState -InstallDirArg $applyInstall -ExtraArgs @("-Apply")
check ($r.Code -ne 0 -and $r.Out -match "pending commit mismatch") "apply refuses pending commit mismatch"
check (-not (Test-Path (Join-Path $applyState "current"))) "commit mismatch left pointers untouched"

# staged exe reports a different commit than pending recorded.
if ($script:FixtureHasVersion) {
    Set-Content (Join-Path $applyState "releases\$pendName\commit") $script:FixtureCommitA
    $null = New-FixtureExe -Dir (Join-Path $applyInstall $pendName) -Commit $script:FixtureCommitB
    $r = Invoke-UpdateApply -StateDirArg $applyState -InstallDirArg $applyInstall -ExtraArgs @("-Apply")
    check ($r.Code -ne 0 -and $r.Out -match "staged exe reports commit") "apply refuses staged exe commit mismatch"
    check (-not (Test-Path (Join-Path $applyState "current"))) "exe commit mismatch left pointers untouched"
} else {
    Write-Host "[contract-test] skip: staged exe commit check (no --version-capable fixture)" -ForegroundColor Yellow
}

# artifact pending without commit identity: flavor=cpui pendings must
# carry a real commit — `unknown` or a missing commit line used to skip
# both identity checks and reach the swap (rebuildup/hoxay#1703 re-audit).
foreach ($badPending in @("name=$pendName`ncommit=unknown`nflavor=cpui`n", "name=$pendName`nflavor=cpui`n")) {
    Set-Content (Join-Path $applyState "pending") $badPending -NoNewline
    Set-Content (Join-Path $applyState "releases\$pendName\commit") $script:FixtureCommitA
    $r = Invoke-UpdateApply -StateDirArg $applyState -InstallDirArg $applyInstall -ExtraArgs @("-Apply")
    check ($r.Code -ne 0 -and $r.Out -match "no commit identity") "apply refuses cpui pending without commit identity"
    check (-not (Test-Path (Join-Path $applyState "current"))) "commit-identity refusal left pointers untouched"
    check (-not (Test-Path (Join-Path $applyState "apply-result"))) "commit-identity refusal wrote no apply-result"
}

# --- 7. stage refusal over the selected release ------------------------------
Set-Content (Join-Path $applyState "current") $pendName
$r = Invoke-UpdateApply -StateDirArg $applyState -InstallDirArg $applyInstall -ExtraArgs @("-Ref", $pendName)
check ($r.Code -ne 0 -and $r.Out -match "already installed") "stage over current release is refused"

# --- 8. apply E2E with a running managed app -----------------------------------
if ($script:FixtureHasVersion -or $IsWindows) {
    $e2eState = Join-Path $work "e2e-state"
    $e2eInstall = Join-Path $work "e2e-install"
    New-Item -ItemType Directory -Force -Path $e2eState, $e2eInstall | Out-Null

    $oldExe = New-FixtureExe -Dir (Join-Path $e2eInstall "v9.9.8")
    # With a --version-capable fixture the full commit contract runs on
    # Windows too; the pwsh fallback keeps commit=unknown so the
    # process/restart contract alone is exercised — under the electron
    # legacy exemption, since cpui pendings without a commit identity
    # are refused before the swap (rebuildup/hoxay#1703).
    $e2eHasCommit = [bool]$script:FixtureHasVersion
    $e2eCommit = if ($e2eHasCommit) { $script:FixtureCommitB } else { "unknown" }
    $e2eFlavor = if ($e2eHasCommit) { "cpui" } else { "electron" }
    $newExe = New-FixtureExe -Dir (Join-Path $e2eInstall "v9.9.9") -Commit $e2eCommit
    Set-Content (Join-Path $e2eState "pending") "name=v9.9.9`ncommit=$e2eCommit`nflavor=$e2eFlavor`n" -NoNewline
    New-Item -ItemType Directory -Force -Path (Join-Path $e2eState "releases\v9.9.9") | Out-Null
    Set-Content (Join-Path $e2eState "releases\v9.9.9\commit") $e2eCommit
    Set-Content (Join-Path $e2eState "current") "v9.9.8"
    Set-Content (Join-Path $e2eState "current_app") $oldExe
    Set-Content (Join-Path $e2eState "flavor") "cpui"

    $oldProc = Start-FixtureApp -ExePath $oldExe
    Start-Sleep -Milliseconds 300

    # Run update.ps1 in a child pwsh whose stdout/stderr go to files:
    # the relaunched fixture inherits those handles, so capturing the
    # child's output through a pipe would wait on the fixture forever.
    $applyLog = Join-Path $work "apply-e2e.log"
    $applyErr = Join-Path $work "apply-e2e.err.log"
    $pwshExe = $script:PwshExe
    $env:HOXAY_STATE_DIR = $e2eState
    $env:HOXAY_INSTALL_DIR = $e2eInstall
    $env:APPDATA = Join-Path $work "appdata"
    $env:LOCALAPPDATA = Join-Path $work "localappdata"
    $applyProc = Start-Process -FilePath $pwshExe `
        -ArgumentList @("-NoProfile", "-File", (Join-Path $Here "update.ps1"), "-Apply") `
        -RedirectStandardOutput $applyLog -RedirectStandardError $applyErr -PassThru
    if (-not $applyProc.WaitForExit(120000)) {
        Stop-Process -Id $applyProc.Id -Force -ErrorAction SilentlyContinue
        fail "apply E2E timed out"
        $applyCode = -1
        $applyOut = @()
    } else {
        $applyCode = $applyProc.ExitCode
        $applyOut = @(Get-Content $applyLog -ErrorAction SilentlyContinue) + @(Get-Content $applyErr -ErrorAction SilentlyContinue)
    }
    Remove-Item Env:HOXAY_STATE_DIR -ErrorAction SilentlyContinue
    Remove-Item Env:HOXAY_INSTALL_DIR -ErrorAction SilentlyContinue

    check ($applyCode -eq 0) "apply E2E exits 0 (last output: $(($applyOut | Select-Object -Last 1) -join ' '))"
    check ((Get-Content (Join-Path $e2eState "current") -Raw).Trim() -eq "v9.9.9") "apply flipped current pointer"
    check ((Get-Content (Join-Path $e2eState "current_app") -Raw).Trim() -eq $newExe) "apply flipped current_app"
    $result = Get-Content (Join-Path $e2eState "apply-result") -Raw
    check ($result -match "status=ok") "apply-result=ok recorded"
    check (-not (Get-Process -Id $oldProc.Id -ErrorAction SilentlyContinue)) "old managed process stopped"
    $newProc = @(Get-Process -ErrorAction SilentlyContinue | Where-Object {
        try { [string]::Equals($_.Path, $newExe, [StringComparison]::OrdinalIgnoreCase) } catch { $false }
    })
    check ($newProc.Count -gt 0) "new managed process running selected exe"
    if ($newProc) { $script:FixtureProcs += $newProc[0] }
} else {
    Write-Host "[contract-test] skip: apply E2E (no fixture executable)" -ForegroundColor Yellow
}

# --- 9. plugin converge contract (rebuildup/hoxay#1675) ----------------------
# Mirrors the POSIX converge_plugins checks: isolated runs skip, apply
# runs the set best-effort, failures never propagate, a missing script
# is a warning. HOXAY_PLUGIN_SET points at a stub so the real
# pluginSet.ps1 — and the user's real herdr plugin state — is never
# touched.
$pluginStub = Join-Path $work "plugin-set-stub.ps1"
$pluginLog = Join-Path $work "plugin-set.log"
@'
param()
Add-Content -Path $env:HOXAY_STUB_LOG "$($MyInvocation.MyCommand.Name) args=$args"
if ($env:HOXAY_STUB_RC) { exit [int]$env:HOXAY_STUB_RC }
exit 0
'@ | Set-Content $pluginStub

$env:HOXAY_PLUGIN_SET = $pluginStub
$env:HOXAY_STUB_LOG = $pluginLog

# Isolated run must not invoke the plugin set at all.
Invoke-HoxayPluginConverge
check (-not (Test-Path $pluginLog)) "isolated converge skips pluginSet.ps1"

# Non-isolated run invokes the stub.
Remove-Item Env:HOXAY_LIFECYCLE_ISOLATED -ErrorAction SilentlyContinue
Invoke-HoxayPluginConverge
check ((Test-Path $pluginLog) -and ((Get-Content $pluginLog -Raw) -match "plugin-set-stub")) "converge runs pluginSet.ps1"

# Plugin failure is best-effort: the stub runs, exits 1, and converge
# still returns without throwing (reaching the check is the assertion —
# a propagated failure would hit the suite trap).
Remove-Item $pluginLog -Force -ErrorAction SilentlyContinue
$env:HOXAY_STUB_RC = "1"
Invoke-HoxayPluginConverge
check ((Test-Path $pluginLog) -and ($script:Failures -eq 0)) "plugin converge failure is best-effort"
$env:HOXAY_STUB_RC = $null

# Missing plugin set is a warning, not a failure.
$env:HOXAY_PLUGIN_SET = (Join-Path $work "no-such-plugin-set.ps1")
Invoke-HoxayPluginConverge
check ($true) "missing pluginSet.ps1 tolerated"

Remove-Item Env:HOXAY_PLUGIN_SET -ErrorAction SilentlyContinue
Remove-Item Env:HOXAY_STUB_LOG -ErrorAction SilentlyContinue
$env:HOXAY_LIFECYCLE_ISOLATED = "1"

Stop-FixtureProcs
Remove-Item $work -Recurse -Force -ErrorAction SilentlyContinue

if ($script:Failures -gt 0) {
    Write-Host "[contract-test] $($script:Failures) check(s) FAILED" -ForegroundColor Red
    exit 1
}
Write-Host "[contract-test] all checks passed"
exit 0
