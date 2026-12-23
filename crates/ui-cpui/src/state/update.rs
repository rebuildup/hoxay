//! In-app update surface (rebuildup/hoxay#1606, standalone contract
//! rebuildup/hoxay#1664/#1667).
//!
//! The GUI completes the user-driven update flow the lifecycle
//! scripts define: `check` resolves the newest stable release through
//! the GitHub Releases feed (no git required — issue #1667), reads the
//! `$STATE_DIR` markers (`current`/`previous`/`installed`/`pending`),
//! `stage` runs the lifecycle `update` script (stage-only — never
//! touches the running app), `apply` runs it with the apply flag and
//! `rollback` runs the rollback script, each only on an explicit user
//! click. Nothing here ever kills or overwrites the running app on its
//! own.
//!
//! Update checks run for every *installed* hoxay — the managed install
//! (state markers present) and standalone installs (the app running
//! from a product install location) alike. Only development builds
//! (cargo run, native-dist output) stay silent. Stage/apply/rollback
//! additionally require a resolvable lifecycle directory; until the
//! hoxay-owned lifecycle lands (#1666) that is the pc-setup deploy
//! checkout, which keeps working as the external-management adapter.
//!
//! All blocking work (HTTPS feed fetches, multi-minute builds)
//! runs on one worker thread; the UI reads [`UpdateStore::snapshot`]
//! per frame and sends commands through [`UpdateStore::request_*`].
//! Tag checks are TTL-gated — success rechecks hourly, failures back
//! off for six hours — so a dead network never becomes a retry storm.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Per-request budget for feed fetches — a dead remote must not pin
/// the worker. The check runs up to two sequential fetches (release
/// JSON, then manifest), so the worst case is ~2× this.
const FEED_TIMEOUT_SECS: u64 = 30;
/// Recheck cadence after a successful tag fetch.
const CHECK_TTL_OK: Duration = Duration::from_secs(60 * 60);
/// Backoff after a failed tag fetch — long enough that an offline
/// machine never storms the remote.
const CHECK_TTL_ERR: Duration = Duration::from_secs(6 * 60 * 60);
/// Worker wake cadence — pending-file/log polling while a lifecycle
/// script runs.
const TICK: Duration = Duration::from_secs(1);

/// GitHub "latest release" endpoint — already excludes drafts and
/// prereleases, which is exactly the stable-feed contract.
const DEFAULT_FEED_URL: &str =
    "https://api.github.com/repos/rebuildup/hoxay/releases/latest";
/// Manifest asset published by the release workflow (#1665) — carries
/// the full commit SHA and per-platform asset checksums.
const MANIFEST_ASSET: &str = "hoxay-release-manifest.json";

/* ------------------------------ pure model ---------------------------- */

/// One `refs/tags/vX.Y.Z` entry — `commit` is the peeled commit when
/// the ref is an annotated tag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagRef {
    pub name: String,
    pub commit: String,
}

/// `$STATE_DIR/pending` — a fully staged, not-yet-applied release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingUpdate {
    pub name: String,
    pub commit: String,
    pub flavor: String,
}

/// State-dir marker files — the same fields `scripts/update/hoxay.ts
/// status` reports.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InstallStatus {
    pub current: String,
    pub previous: String,
    pub flavor: String,
    pub installed_name: String,
    pub installed_commit: String,
    pub pending: Option<PendingUpdate>,
    pub managed_app: String,
}

/// How this running build is installed — decides whether update
/// checks run at all (issue #1667). `Managed` is the lifecycle-owned
/// install (state markers present, pc-setup or hoxay-owned); 
/// `Standalone` is a product install with no markers yet (e.g. a
/// manually placed `hoxay.app` — checks and notification still work,
/// stage/apply need a lifecycle); `Dev` is a development build
/// (cargo run, native-dist output) that stays silent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InstallKind {
    Managed,
    #[default]
    Standalone,
    Dev,
}

/// Whether the latest release carries a downloadable artifact for
/// this platform (manifest-reported; `Unknown` for releases that
/// predate the manifest contract).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AssetAvailability {
    /// No manifest on the release — asset presence unverified.
    #[default]
    Unknown,
    /// Manifest lists the platform asset.
    Available,
    /// Manifest exists but has no asset for this platform.
    Unsupported,
}

/// Tag-check outcome surfaced to the UI.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum CheckState {
    /// Never attempted (unmanaged install or store just started).
    #[default]
    Idle,
    Checking,
    /// Last fetch succeeded — `latest` is fresh as of `last_checked`.
    Ok,
    /// Last fetch failed; the message is display-safe (no payloads).
    Error(String),
}

/// Lifecycle action currently running, if any.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionKind {
    /// `update.sh <tag>` — build + stage, pending marker on success.
    Stage,
    /// `update.sh --apply` — quits this app, swaps, relaunches.
    Apply,
    /// `rollback.sh --allow-restart` — quits this app, re-stages
    /// `previous`. User-click consent, same as Apply.
    Rollback,
}

impl ActionKind {
    pub fn label(self) -> &'static str {
        match self {
            ActionKind::Stage => {
                if cfg!(windows) { "update.ps1" } else { "update.sh" }
            }
            ActionKind::Apply => {
                if cfg!(windows) {
                    "update.ps1 -Apply"
                } else {
                    "update.sh --apply"
                }
            }
            ActionKind::Rollback => {
                if cfg!(windows) {
                    "rollback.ps1"
                } else {
                    "rollback.sh"
                }
            }
        }
    }
}

/// Point-in-time view for rendering — cloned out of the shared state
/// so the UI never holds the lock across a frame.
#[derive(Debug, Clone, Default)]
pub struct UpdateSnapshot {
    /// How this build is installed — `Dev` builds never check.
    pub install: InstallKind,
    pub state_dir: String,
    /// Build version from `identity` (`HOXAY_VERSION`).
    pub current_version: String,
    pub status: InstallStatus,
    pub latest: Option<TagRef>,
    pub check: CheckState,
    /// Unix seconds of the last completed check attempt.
    pub last_checked_unix: Option<u64>,
    pub action: Option<ActionKind>,
    /// Lifecycle log file the running/last action writes to.
    pub log_path: Option<String>,
    /// Tail of that log for progress display.
    pub log_tail: String,
    /// A staged update is waiting for `apply`.
    pub update_ready: bool,
    /// A newer stable release exists than the installed commit.
    pub update_available: bool,
    /// Whether the latest release ships an artifact this platform
    /// can stage.
    pub asset: AssetAvailability,
}

impl UpdateSnapshot {
    /// `true` when the About badge should show — an update is staged
    /// or a newer stable tag is known. Checking/error states stay
    /// quiet (the badge is an affordance, not a diagnostic).
    pub fn badge(&self) -> bool {
        self.update_ready || self.update_available
    }
}

fn is_stable_tag(name: &str) -> bool {
    let Some(rest) = name.strip_prefix('v') else {
        return false;
    };
    let mut it = rest.split('.');
    matches!(
        (it.next(), it.next(), it.next(), it.next()),
        (Some(a), Some(b), Some(c), None)
            if [a, b, c]
                .iter()
                .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
    )
}

/// Compare `vX.Y.Z` (or bare `X.Y.Z`); -1/0/1 like `hoxay.ts`.
pub fn compare_versions(a: &str, b: &str) -> i8 {
    let pa: Vec<u64> = a
        .trim_start_matches('v')
        .split('.')
        .map(|p| p.parse().unwrap_or(0))
        .collect();
    let pb: Vec<u64> = b
        .trim_start_matches('v')
        .split('.')
        .map(|p| p.parse().unwrap_or(0))
        .collect();
    for i in 0..3 {
        let d = pa.get(i).copied().unwrap_or(0) as i64 - pb.get(i).copied().unwrap_or(0) as i64;
        if d != 0 {
            return if d < 0 { -1 } else { 1 };
        }
    }
    0
}

/* --------------------------- release feed ----------------------------- */

/// The release-feed URL the check fetches — `HOXAY_UPDATE_FEED_URL`
/// wins (contract tests, mirrors, RC feeds); a github.com
/// `HOXAY_REPO_URL` derives its API endpoint; otherwise the canonical
/// repository feed.
pub fn feed_url() -> String {
    if let Some(url) = env_var("HOXAY_UPDATE_FEED_URL") {
        return url;
    }
    if let Some(repo) = env_var("HOXAY_REPO_URL") {
        if let Some(slug) = github_repo_slug(&repo) {
            return format!("https://api.github.com/repos/{slug}/releases/latest");
        }
    }
    DEFAULT_FEED_URL.to_string()
}

/// `https://github.com/owner/repo(.git)` (or ssh form) → `owner/repo`.
fn github_repo_slug(repo: &str) -> Option<String> {
    let path = repo
        .trim_end_matches('/')
        .trim_end_matches(".git")
        .rsplit('/')
        .take(2)
        .collect::<Vec<_>>();
    if path.len() == 2
        && !path[0].is_empty()
        && !path[1].is_empty()
        && (repo.contains("github.com"))
    {
        Some(format!("{}/{}", path[1], path[0]))
    } else {
        None
    }
}

/// Zip asset name this platform consumes, per the #1665 manifest
/// contract. `None` on platforms the release workflow does not ship.
pub fn platform_asset_name() -> Option<&'static str> {
    if cfg!(target_os = "macos") {
        Some(if cfg!(target_arch = "aarch64") {
            "hoxay-macos-arm64.zip"
        } else {
            "hoxay-macos-x64.zip"
        })
    } else if cfg!(windows) {
        Some("hoxay-windows-x64.zip")
    } else {
        None
    }
}

/// Parsed `releases/latest` response — only the fields the check
/// needs; unknown fields are ignored so feed additions never break us.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedRelease {
    /// `tag_name`, e.g. `v0.10.4`.
    pub tag: String,
    /// `browser_download_url` of the manifest asset, when present.
    pub manifest_url: Option<String>,
}

/// Parse the GitHub latest-release JSON. Returns `Err` on malformed
/// JSON, a missing/non-stable tag, or a draft/prerelease body (the
/// endpoint should never return those, but a mirror feed might).
pub fn parse_latest_release(json: &str) -> Result<FeedRelease, String> {
    let v: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("release JSON: {e}"))?;
    if v.get("draft").and_then(|d| d.as_bool()) == Some(true)
        || v.get("prerelease").and_then(|d| d.as_bool()) == Some(true)
    {
        return Err("release is a draft or prerelease".into());
    }
    let tag = v
        .get("tag_name")
        .and_then(|t| t.as_str())
        .ok_or("release JSON has no tag_name")?;
    if !is_stable_tag(tag) {
        return Err(format!("latest release tag {tag} is not a stable vX.Y.Z"));
    }
    let manifest_url = v
        .get("assets")
        .and_then(|a| a.as_array())
        .and_then(|assets| {
            assets.iter().find_map(|a| {
                (a.get("name").and_then(|n| n.as_str()) == Some(MANIFEST_ASSET))
                    .then(|| a.get("browser_download_url").and_then(|u| u.as_str()))
                    .flatten()
                    .map(str::to_string)
            })
        });
    Ok(FeedRelease {
        tag: tag.to_string(),
        manifest_url,
    })
}

/// What the release manifest says about this platform.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestInfo {
    /// Full commit SHA recorded at publish time (may be empty when the
    /// manifest predates the field).
    pub commit: String,
    /// Asset file name for this platform, when listed.
    pub asset: Option<String>,
}

/// Parse `hoxay-release-manifest.json` (schema 1, #1665). Only the
/// fields the updater needs are read; a missing platform asset is
/// reported as `asset: None`, not an error — that is the honest
/// "no build for this platform" state.
pub fn parse_release_manifest(
    json: &str,
    platform_asset: Option<&str>,
) -> Result<ManifestInfo, String> {
    let v: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("manifest JSON: {e}"))?;
    let commit = v
        .get("commit")
        .and_then(|c| c.as_str())
        .unwrap_or("")
        .to_string();
    let asset = match platform_asset {
        Some(want) => v
            .get("assets")
            .and_then(|a| a.as_array())
            .and_then(|assets| {
                assets.iter().find_map(|a| {
                    (a.get("file").and_then(|f| f.as_str()) == Some(want))
                        .then(|| a.get("file").and_then(|f| f.as_str()))
                        .flatten()
                        .map(str::to_string)
                })
            }),
        None => None,
    };
    Ok(ManifestInfo { commit, asset })
}

/// `update_available` decision — commit-aware when the manifest
/// supplied one (a re-tagged same-version release still counts),
/// strictly-greater version compare when it did not (releases that
/// predate the manifest must not flag the same tag as an update).
pub fn compute_update_available(
    latest: &TagRef,
    installed_commit: &str,
    current_version: &str,
) -> bool {
    if latest.commit.is_empty() {
        return compare_versions(&latest.name, current_version) > 0;
    }
    !installed_commit.is_empty()
        && latest.commit != installed_commit
        && compare_versions(&latest.name, current_version) >= 0
}

/// Parse the `$STATE_DIR/pending` key=value marker.
pub fn parse_pending_file(text: &str) -> Option<PendingUpdate> {
    let mut kv = HashMap::new();
    for line in text.lines() {
        if let Some((k, v)) = line.split_once('=') {
            kv.insert(k.trim().to_string(), v.trim().to_string());
        }
    }
    let name = kv.get("name")?.clone();
    let flavor = kv.get("flavor")?.clone();
    Some(PendingUpdate {
        name,
        commit: kv.get("commit").cloned().unwrap_or_default(),
        flavor,
    })
}

/* --------------------------- path resolution -------------------------- */

fn env_var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

fn home_dir() -> PathBuf {
    let key = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    env_var(key)
        .or_else(|| env_var("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// `$STATE_DIR` — `HOXAY_STATE_DIR`, else the platform data dir
/// (`hoxay.ts stateDir` parity).
pub fn state_dir() -> PathBuf {
    if let Some(dir) = env_var("HOXAY_STATE_DIR") {
        return PathBuf::from(dir);
    }
    if cfg!(windows) {
        let base = env_var("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home_dir().join("AppData").join("Local"));
        base.join("hoxay")
    } else {
        let base = env_var("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home_dir().join(".local").join("share"));
        base.join("hoxay")
    }
}

/// pc-setup deploy checkout that owns `hoxay/lifecycle` —
/// `PC_SETUP_DEPLOY_DIR`, else the platform deploy location
/// (`hoxay.ts resolvePcSetupDir` parity). This is the optional
/// external adapter path; the hoxay-owned lifecycle bundled in the
/// app is preferred (issue #1666).
pub fn resolve_pc_setup_dir() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(dir) = env_var("PC_SETUP_DEPLOY_DIR") {
        candidates.push(PathBuf::from(dir));
    }
    if cfg!(windows) {
        let base = env_var("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| home_dir().join("AppData").join("Local"));
        candidates.push(base.join("pc-setup").join("deploy"));
    } else {
        let base = env_var("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home_dir().join(".local").join("share"));
        candidates.push(base.join("pc-setup").join("deploy"));
    }
    let script = if cfg!(windows) {
        "update.ps1"
    } else {
        "update.sh"
    };
    candidates
        .into_iter()
        .find(|dir| dir.join("hoxay").join("lifecycle").join(script).is_file())
        .map(|dir| dir.join("hoxay").join("lifecycle"))
}

/// True when `dir` directly contains the platform lifecycle entry
/// script (the bundled layout and the pc-setup `hoxay/lifecycle`
/// layout are both flat).
fn has_lifecycle_entry(dir: &Path) -> bool {
    let script = if cfg!(windows) { "update.ps1" } else { "update.sh" };
    dir.join(script).is_file()
}

/// Lifecycle copy bundled inside this app: `Contents/Resources/
/// hoxay-lifecycle` on macOS, `./lifecycle` beside the exe on
/// Windows (scripts/build/native.ts stages it before signing).
fn bundled_lifecycle_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = if cfg!(windows) {
        exe.parent()?.join("lifecycle")
    } else {
        // …/hoxay.app/Contents/MacOS/hoxay -> …/Contents/Resources/hoxay-lifecycle
        exe.parent()?.parent()?.join("Resources").join("hoxay-lifecycle")
    };
    has_lifecycle_entry(&dir).then_some(dir)
}

/// Directory containing the lifecycle entry scripts. Resolution
/// order (issue #1666): `HOXAY_LIFECYCLE_DIR` override, the copy
/// bundled inside this app (artifact-based, no toolchain), then the
/// pc-setup deploy checkout as an optional external adapter so
/// existing managed installs keep working until they migrate.
pub fn resolve_lifecycle_dir() -> Option<PathBuf> {
    if let Some(dir) = env_var("HOXAY_LIFECYCLE_DIR") {
        let dir = PathBuf::from(dir);
        if has_lifecycle_entry(&dir) {
            return Some(dir);
        }
    }
    if let Some(dir) = bundled_lifecycle_dir() {
        return Some(dir);
    }
    resolve_pc_setup_dir()
}

/// True when the running executable lives in a product install
/// location rather than a dev tree: any `.app` under an
/// `Applications` directory on macOS, or the hoxay install dir on
/// Windows (`%LOCALAPPDATA%\Programs\hoxay`, `%ProgramFiles%\hoxay`).
/// Injectable for tests.
fn is_product_install_location(exe: &Path) -> bool {
    let s = exe.to_string_lossy().replace('\\', "/");
    if cfg!(target_os = "macos") {
        return s.contains("/Applications/") && s.contains(".app/Contents/MacOS/");
    }
    if cfg!(windows) {
        let lower = s.to_lowercase();
        return lower.contains("/programs/hoxay/") || lower.contains("/program files/hoxay/");
    }
    false
}

/// Classify this running build (issue #1667): lifecycle markers make
/// it `Managed`; a product install location makes it `Standalone`
/// (checks/notifications work, stage needs a lifecycle); anything
/// else is `Dev` and stays silent.
pub fn detect_install_kind(state_dir: &Path, exe: &Path) -> InstallKind {
    if state_dir.join("installed").is_file() || state_dir.join("current").is_file() {
        return InstallKind::Managed;
    }
    if is_product_install_location(exe) {
        return InstallKind::Standalone;
    }
    InstallKind::Dev
}

/// Read the state-dir marker files — cheap, called on the worker
/// tick so the UI never does IO.
fn read_status(state_dir: &Path) -> InstallStatus {
    let read = |name: &str| {
        std::fs::read_to_string(state_dir.join(name))
            .map(|s| s.trim().to_string())
            .unwrap_or_default()
    };
    let pending_text = std::fs::read_to_string(state_dir.join("pending")).unwrap_or_default();
    let installed_lines: Vec<String> = read("installed").lines().map(str::to_string).collect();
    let flavor = read("flavor");
    InstallStatus {
        current: read("current"),
        previous: read("previous"),
        flavor: if flavor.is_empty() {
            "electron".to_string()
        } else {
            flavor
        },
        installed_name: installed_lines.first().cloned().unwrap_or_default(),
        installed_commit: installed_lines.get(1).cloned().unwrap_or_default(),
        pending: parse_pending_file(&pending_text),
        managed_app: read("current_app"),
    }
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/* ------------------------------ worker --------------------------------- */

enum UpdateCommand {
    /// Fetch latest stable tag (TTL-gated unless forced).
    Check { force: bool },
    /// Stage-only build of the latest tag.
    Stage,
    /// Apply the staged update — the explicit "update & restart"
    /// consent.
    Apply,
    /// Roll back to `previous`.
    Rollback,
}

/// Lifecycle operation in logical form — `lifecycle_invocation` maps
/// it to the platform entry point and that script's own argument
/// syntax (issue #1614: POSIX `update.sh`/`rollback.sh` flags are not
/// valid for the Windows `update.ps1`/`rollback.ps1` parameters).
#[derive(Debug, Clone, PartialEq, Eq)]
enum LifecycleOp {
    /// `update.sh <tag>` / `update.ps1 -Ref <tag>` — stage-only;
    /// `None` lets the script pick the newest stable tag.
    Stage(Option<String>),
    /// `update.sh --apply` / `update.ps1 -Apply`.
    Apply,
    /// `rollback.sh --allow-restart` / `rollback.ps1` — the .ps1 has
    /// no parameters; it only flips the pointers and asks the user to
    /// relaunch, so there is no restart consent flag to pass.
    Rollback,
}

/// Resolve an op to `(script file name, args)` for the platform.
/// Pure — unit-tested for both syntaxes on any host.
fn lifecycle_invocation(op: &LifecycleOp, windows: bool) -> (&'static str, Vec<String>) {
    match (op, windows) {
        (LifecycleOp::Stage(tag), false) => (
            "update.sh",
            tag.iter().cloned().collect::<Vec<String>>(),
        ),
        (LifecycleOp::Stage(tag), true) => {
            let mut args = Vec::new();
            if let Some(t) = tag {
                args.push("-Ref".to_string());
                args.push(t.clone());
            }
            ("update.ps1", args)
        }
        (LifecycleOp::Apply, false) => ("update.sh", vec!["--apply".to_string()]),
        (LifecycleOp::Apply, true) => ("update.ps1", vec!["-Apply".to_string()]),
        (LifecycleOp::Rollback, false) => {
            ("rollback.sh", vec!["--allow-restart".to_string()])
        }
        (LifecycleOp::Rollback, true) => ("rollback.ps1", Vec::new()),
    }
}

/// A spawned child plus the file its output lands in. For the tag
/// check that file holds `ls-remote` output; for lifecycle scripts it
/// is the append-only progress log.
struct ChildProc {
    child: Child,
    out: PathBuf,
    started: Instant,
}

/// Which leg of the release check a `check_child` belongs to — the
/// check is two sequential fetches: the latest-release JSON, then the
/// manifest asset it points at (when present).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CheckPhase {
    /// Fetch `releases/latest` JSON.
    Release,
    /// Fetch the manifest asset URL discovered in phase one.
    Manifest,
}

struct Shared {
    /// Static context resolved once at start.
    install: InstallKind,
    state_dir: PathBuf,
    lifecycle_dir: Option<PathBuf>,
    current_version: String,
    /// File-derived markers, refreshed on the worker tick.
    status: InstallStatus,
    latest: Option<TagRef>,
    /// Manifest-reported platform asset availability for `latest`.
    asset: AssetAvailability,
    check: CheckState,
    check_phase: CheckPhase,
    last_check_finished: Option<Instant>,
    last_check_unix: Option<u64>,
    last_check_ok: bool,
    check_child: Option<ChildProc>,
    action: Option<ActionKind>,
    action_child: Option<ChildProc>,
    /// Tail of the running/last lifecycle log.
    log_tail: String,
    /// Log path of the last spawned action (survives child exit for
    /// the "open log" affordance).
    last_log: Option<PathBuf>,
}

impl Shared {
    fn empty() -> Self {
        Shared {
            install: InstallKind::Dev,
            state_dir: PathBuf::new(),
            lifecycle_dir: None,
            current_version: String::new(),
            status: InstallStatus::default(),
            latest: None,
            asset: AssetAvailability::Unknown,
            check: CheckState::Idle,
            check_phase: CheckPhase::Release,
            last_check_finished: None,
            last_check_unix: None,
            last_check_ok: false,
            check_child: None,
            action: None,
            action_child: None,
            log_tail: String::new(),
            last_log: None,
        }
    }
}

/// Shared handle between the UI and the worker thread.
pub struct UpdateStore {
    shared: Arc<Mutex<Shared>>,
    tx: Option<Sender<UpdateCommand>>,
}

impl UpdateStore {
    /// Production store — resolves paths, spawns the worker.
    pub fn start() -> Self {
        let state_dir = state_dir();
        let lifecycle_dir = resolve_lifecycle_dir();
        let exe = std::env::current_exe().unwrap_or_default();
        let install = detect_install_kind(&state_dir, &exe);
        let version = crate::identity::current()
            .get("version")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown")
            .to_string();
        let (tx, rx) = channel::<UpdateCommand>();
        let shared = Arc::new(Mutex::new(Shared {
            install,
            state_dir: state_dir.clone(),
            lifecycle_dir,
            current_version: version,
            status: if install != InstallKind::Dev {
                read_status(&state_dir)
            } else {
                InstallStatus::default()
            },
            ..Shared::empty()
        }));
        let worker_shared = Arc::clone(&shared);
        std::thread::spawn(move || worker_loop(rx, worker_shared));
        UpdateStore {
            shared,
            tx: Some(tx),
        }
    }

    /// In-memory store — no worker, no IO (tests/story runner).
    pub fn detached() -> Self {
        UpdateStore {
            shared: Arc::new(Mutex::new(Shared::empty())),
            tx: None,
        }
    }

    /// Per-frame pump — fires a TTL-gated check when due. Cheap: one
    /// mutex lock and a timestamp compare; the worker does the IO.
    pub fn sync(&self) {
        let Some(tx) = &self.tx else { return };
        let due = {
            let st = self.shared.lock().unwrap();
            st.install != InstallKind::Dev
                && st.check_child.is_none()
                && st.action.is_none()
                && st
                    .last_check_finished
                    .map(|t| {
                        let ttl = if st.last_check_ok {
                            CHECK_TTL_OK
                        } else {
                            CHECK_TTL_ERR
                        };
                        t.elapsed() >= ttl
                    })
                    .unwrap_or(true)
        };
        if due {
            let _ = tx.send(UpdateCommand::Check { force: false });
        }
    }

    /// Explicit "Check for updates" — bypasses the TTL.
    pub fn request_check(&self) {
        self.send(UpdateCommand::Check { force: true });
    }

    /// "Prepare in background" — `update.sh <latest>` stage-only.
    /// Refused while another lifecycle action runs.
    pub fn request_stage(&self) {
        self.send(UpdateCommand::Stage);
    }

    /// "Update & restart" — `update.sh --apply`. Only meaningful once
    /// a stage completed (`pending` marker); the script itself dies
    /// without one, and this app exits with it.
    pub fn request_apply(&self) {
        self.send(UpdateCommand::Apply);
    }

    /// "Roll back" — `rollback.sh --allow-restart`.
    pub fn request_rollback(&self) {
        self.send(UpdateCommand::Rollback);
    }

    fn send(&self, cmd: UpdateCommand) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(cmd);
        }
    }

    /// UI-facing snapshot — cheap clone, safe every frame.
    pub fn snapshot(&self) -> UpdateSnapshot {
        let st = self.shared.lock().unwrap();
        let update_ready = st.status.pending.is_some();
        let update_available = st.latest.as_ref().is_some_and(|l| {
            compute_update_available(l, &st.status.installed_commit, &st.current_version)
        });
        UpdateSnapshot {
            install: st.install,
            state_dir: st.state_dir.to_string_lossy().into_owned(),
            current_version: st.current_version.clone(),
            status: st.status.clone(),
            latest: st.latest.clone(),
            check: st.check.clone(),
            last_checked_unix: st.last_check_unix,
            action: st.action,
            log_path: st
                .last_log
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned()),
            log_tail: st.log_tail.clone(),
            update_ready,
            update_available,
            asset: st.asset,
        }
    }
}

impl Default for UpdateStore {
    fn default() -> Self {
        Self::detached()
    }
}

/* ------------------------------ worker loop --------------------------- */

fn worker_loop(rx: Receiver<UpdateCommand>, shared: Arc<Mutex<Shared>>) {
    let mut queued: Vec<UpdateCommand> = Vec::new();
    loop {
        match rx.recv_timeout(TICK) {
            Ok(cmd) => queued.push(cmd),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
        }
        while let Ok(cmd) = rx.try_recv() {
            queued.push(cmd);
        }

        poll_children(&shared);
        refresh_files(&shared);
        for cmd in queued.drain(..) {
            handle_command(&shared, cmd);
        }
    }
}

fn poll_children(shared: &Arc<Mutex<Shared>>) {
    let mut st = shared.lock().unwrap();
    // Feed check child — output is the fetched JSON, not a log. The
    // release leg can chain into the manifest leg before the check
    // counts as finished.
    let check_done = if let Some(cp) = st.check_child.as_mut() {
        match cp.child.try_wait() {
            Ok(Some(status)) => Some(status.success()),
            Ok(None) if cp.started.elapsed() > Duration::from_secs(FEED_TIMEOUT_SECS) => {
                let _ = cp.child.kill();
                Some(false)
            }
            Ok(None) => None,
            Err(_) => Some(false),
        }
    } else {
        None
    };
    if let Some(ok) = check_done {
        let phase = st.check_phase;
        let cp = st.check_child.take().unwrap();
        let output = std::fs::read_to_string(&cp.out).unwrap_or_default();
        let _ = std::fs::remove_file(&cp.out);
        match phase {
            CheckPhase::Release => {
                if !ok {
                    st.check = CheckState::Error("could not fetch release feed".into());
                    st.finish_check();
                } else {
                    match parse_latest_release(&output) {
                        Ok(feed) => {
                            st.latest = Some(TagRef {
                                name: feed.tag.clone(),
                                commit: String::new(),
                            });
                            st.asset = AssetAvailability::Unknown;
                            match feed.manifest_url {
                                Some(url) => {
                                    st.check_phase = CheckPhase::Manifest;
                                    match spawn_feed_fetch(&st.state_dir, &url) {
                                        Some(next) => st.check_child = Some(next),
                                        None => {
                                            // curl missing — keep the
                                            // release result; the
                                            // manifest leg is best-effort.
                                            st.check = CheckState::Ok;
                                            st.finish_check();
                                        }
                                    }
                                }
                                None => {
                                    st.check = CheckState::Ok;
                                    st.finish_check();
                                }
                            }
                        }
                        Err(e) => {
                            st.check = CheckState::Error(e);
                            st.finish_check();
                        }
                    }
                }
            }
            CheckPhase::Manifest => {
                // The manifest leg is best-effort: a fetch/parse
                // failure leaves AssetAvailability::Unknown rather
                // than failing an otherwise good check.
                if ok {
                    if let Ok(info) =
                        parse_release_manifest(&output, platform_asset_name())
                    {
                        if let Some(latest) = st.latest.as_mut() {
                            latest.commit = info.commit;
                        }
                        st.asset = if platform_asset_name().is_some() {
                            if info.asset.is_some() {
                                AssetAvailability::Available
                            } else {
                                AssetAvailability::Unsupported
                            }
                        } else {
                            AssetAvailability::Unsupported
                        };
                    }
                }
                st.check = CheckState::Ok;
                st.finish_check();
            }
        }
    }
    // Lifecycle child — progress is the appended log.
    let action_done = if let Some(cp) = st.action_child.as_mut() {
        match cp.child.try_wait() {
            Ok(Some(status)) => Some(status.success()),
            Ok(None) => None,
            Err(_) => Some(false),
        }
    } else {
        None
    };
    if let Some(ok) = action_done {
        let cp = st.action_child.take().unwrap();
        let log = std::fs::read_to_string(&cp.out).unwrap_or_default();
        let kind = st.action.unwrap_or(ActionKind::Stage);
        st.action = None;
        st.check = if ok {
            CheckState::Ok
        } else {
            CheckState::Error(format!("{} failed", kind.label()))
        };
        st.log_tail = tail(&log);
    }
    // Live tail while an action runs (and once after it exits, until
    // the next command clears it).
    if let Some(cp) = st.action_child.as_ref() {
        if let Ok(log) = std::fs::read_to_string(&cp.out) {
            st.log_tail = tail(&log);
        }
    }
}

impl Shared {
    /// Mark a check attempt finished — stamps the TTL clock and
    /// records whether it succeeded for backoff selection.
    fn finish_check(&mut self) {
        self.last_check_finished = Some(Instant::now());
        self.last_check_unix = Some(unix_now());
        self.last_check_ok = matches!(self.check, CheckState::Ok);
        self.check_phase = CheckPhase::Release;
    }
}

/// Re-read the state-dir markers — the worker tick keeps the UI's
/// `pending`/`current` fresh while a stage runs. Managed installs
/// always carry markers; a standalone install gains them the moment
/// the bundled lifecycle stages its first update, so refresh for
/// every non-dev install kind (issue #1666 — otherwise a standalone
/// `pending` marker would be invisible and Apply could never fire).
fn refresh_files(shared: &Arc<Mutex<Shared>>) {
    let mut st = shared.lock().unwrap();
    if st.install != InstallKind::Dev {
        st.status = read_status(&st.state_dir.clone());
    }
}

fn handle_command(shared: &Arc<Mutex<Shared>>, cmd: UpdateCommand) {
    let mut st = shared.lock().unwrap();
    if st.install == InstallKind::Dev {
        return;
    }
    match cmd {
        UpdateCommand::Check { force } => {
            if st.check_child.is_some() {
                return;
            }
            let ttl = if st.last_check_ok {
                CHECK_TTL_OK
            } else {
                CHECK_TTL_ERR
            };
            if !force && st.last_check_finished.is_some_and(|t| t.elapsed() < ttl) {
                return;
            }
            st.check_phase = CheckPhase::Release;
            let Some(cp) = spawn_feed_fetch(&st.state_dir, &feed_url()) else {
                st.check = CheckState::Error("curl unavailable".into());
                st.last_check_finished = Some(Instant::now());
                st.last_check_unix = Some(unix_now());
                st.last_check_ok = false;
                return;
            };
            st.check = CheckState::Checking;
            st.check_child = Some(cp);
        }
        UpdateCommand::Stage => {
            if st.action_child.is_some() {
                return;
            }
            let Some(lifecycle_dir) = st.lifecycle_dir.clone() else {
                st.check = CheckState::Error("update lifecycle not found".into());
                return;
            };
            let op = LifecycleOp::Stage(st.latest.as_ref().map(|t| t.name.clone()));
            let Some(cp) = spawn_lifecycle(&st.state_dir, &lifecycle_dir, &op) else {
                st.check = CheckState::Error("update lifecycle not found".into());
                return;
            };
            st.last_log = Some(cp.out.clone());
            st.action = Some(ActionKind::Stage);
            st.action_child = Some(cp);
            st.log_tail.clear();
        }
        UpdateCommand::Apply => {
            if st.action_child.is_some() || st.status.pending.is_none() {
                return;
            }
            let Some(lifecycle_dir) = st.lifecycle_dir.clone() else {
                return;
            };
            let Some(cp) =
                spawn_lifecycle(&st.state_dir, &lifecycle_dir, &LifecycleOp::Apply)
            else {
                return;
            };
            st.last_log = Some(cp.out.clone());
            st.action = Some(ActionKind::Apply);
            st.action_child = Some(cp);
            st.log_tail.clear();
        }
        UpdateCommand::Rollback => {
            if st.action_child.is_some() || st.status.previous.is_empty() {
                return;
            }
            let Some(lifecycle_dir) = st.lifecycle_dir.clone() else {
                return;
            };
            let Some(cp) =
                spawn_lifecycle(&st.state_dir, &lifecycle_dir, &LifecycleOp::Rollback)
            else {
                return;
            };
            st.last_log = Some(cp.out.clone());
            st.action = Some(ActionKind::Rollback);
            st.action_child = Some(cp);
            st.log_tail.clear();
        }
    }
}

/// `curl -fsSL <url>` — output captured to a file so `try_wait`
/// polling stays simple and the per-request budget can kill a wedged
/// fetch. curl ships with macOS and Windows 10+; a missing binary is
/// reported as an honest check error, never a silent skip (issue
/// #1667 — git is not a user-facing dependency).
fn spawn_feed_fetch(state_dir: &Path, url: &str) -> Option<ChildProc> {
    let out = state_dir
        .join("logs")
        .join(format!("ui-check-{}.out", unix_now()));
    if let Some(parent) = out.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let file = std::fs::File::create(&out).ok()?;
    let child = Command::new("curl")
        .args([
            "-fsSL",
            "--max-time",
            &FEED_TIMEOUT_SECS.to_string(),
            "-H",
            "Accept: application/vnd.github+json",
            "-H",
            "User-Agent: hoxay",
            url,
        ])
        .stdout(Stdio::from(file))
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    Some(ChildProc {
        child,
        out,
        started: Instant::now(),
    })
}

/// Spawn a lifecycle script — stdout+stderr append to a fresh log
/// under `$STATE_DIR/logs/`. The child is not killed when this app
/// exits: `--apply`/rollback legitimately outlive the UI process.
/// `lifecycle_invocation` picks the platform entry point and args —
/// the existence check must look at the resolved script, or Windows
/// would probe for a `.sh` that is never shipped (issue #1614).
fn spawn_lifecycle(
    state_dir: &Path,
    lifecycle_dir: &Path,
    op: &LifecycleOp,
) -> Option<ChildProc> {
    let (script_name, args) = lifecycle_invocation(op, cfg!(windows));
    let path = lifecycle_dir.join(script_name);
    if !path.is_file() {
        return None;
    }
    let log = state_dir.join("logs").join(format!(
        "ui-{}-{}.log",
        Path::new(script_name)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(script_name),
        unix_now()
    ));
    if let Some(parent) = log.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log)
        .ok()?;
    let mut cmd = if cfg!(windows) {
        // PowerShell lifecycle entry points — same mapping as
        // scripts/update/hoxay.ts.
        let mut c = Command::new("pwsh");
        c.arg("-NoProfile")
            .arg("-File")
            .arg(&path);
        c
    } else {
        let mut c = Command::new("bash");
        c.arg(&path);
        c
    };
    for a in args {
        cmd.arg(a);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::from(file.try_clone().ok()?))
        .stderr(Stdio::from(file))
        .spawn()
        .ok()
        .map(|child| ChildProc {
            child,
            out: log,
            started: Instant::now(),
        })
}

/// Last lines of a lifecycle log — bounded so a noisy build cannot
/// grow the per-frame snapshot.
fn tail(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len().saturating_sub(12);
    lines[start..].join("\n")
}

/* --------------------------------- tests -------------------------------- */

#[cfg(test)]
mod tests {
    use super::*;

    const RELEASE_JSON: &str = r#"{
        "tag_name": "v0.10.4",
        "draft": false,
        "prerelease": false,
        "assets": [
            {"name": "hoxay-macos-arm64.zip", "browser_download_url": "https://example.invalid/a.zip"},
            {"name": "hoxay-release-manifest.json", "browser_download_url": "https://example.invalid/manifest.json"}
        ]
    }"#;

    const MANIFEST_JSON: &str = r#"{
        "schema": 1,
        "product": "hoxay",
        "flavor": "cpui",
        "version": "0.10.4",
        "tag": "v0.10.4",
        "commit": "bbbb000000000000000000000000000000000002",
        "published_at": "2026-12-24T00:00:00.000Z",
        "assets": [
            {"file": "hoxay-macos-arm64.zip", "os": "macos", "arch": "arm64", "sha256": "c", "bytes": 1}
        ]
    }"#;

    #[test]
    fn parse_latest_release_extracts_tag_and_manifest() {
        let feed = parse_latest_release(RELEASE_JSON).unwrap();
        assert_eq!(feed.tag, "v0.10.4");
        assert_eq!(
            feed.manifest_url.as_deref(),
            Some("https://example.invalid/manifest.json")
        );
    }

    #[test]
    fn parse_latest_release_rejects_non_stable_and_prerelease() {
        assert!(parse_latest_release(r#"{"tag_name":"v0.10.4-rc.1"}"#).is_err());
        assert!(parse_latest_release(r#"{"tag_name":"main"}"#).is_err());
        assert!(parse_latest_release(r#"{"tag_name":"v0.10.4","prerelease":true}"#).is_err());
        assert!(parse_latest_release("not json").is_err());
        assert!(parse_latest_release(r#"{"tag_name":"v0.10.4"}"#).is_ok());
    }

    #[test]
    fn parse_release_manifest_reports_platform_asset() {
        let info = parse_release_manifest(MANIFEST_JSON, Some("hoxay-macos-arm64.zip")).unwrap();
        assert_eq!(info.commit, "bbbb000000000000000000000000000000000002");
        assert_eq!(info.asset.as_deref(), Some("hoxay-macos-arm64.zip"));
        // A platform the release does not ship is Unsupported, not an error.
        let missing = parse_release_manifest(MANIFEST_JSON, Some("hoxay-windows-x64.zip")).unwrap();
        assert_eq!(missing.asset, None);
        assert!(parse_release_manifest("not json", None).is_err());
    }

    #[test]
    fn github_repo_slug_extracts_owner_repo() {
        assert_eq!(
            github_repo_slug("https://github.com/rebuildup/hoxay.git"),
            Some("rebuildup/hoxay".to_string())
        );
        assert_eq!(
            github_repo_slug("https://github.com/rebuildup/hoxay"),
            Some("rebuildup/hoxay".to_string())
        );
        assert_eq!(github_repo_slug("https://example.com/x/y"), None);
        assert_eq!(github_repo_slug("not a url"), None);
    }

    #[test]
    fn detect_install_kind_prefers_markers_then_install_location() {
        let dir = std::env::temp_dir().join(format!(
            "hoxay-install-kind-{}-{}",
            std::process::id(),
            unix_now()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let dev_exe = Path::new("/repo/target/debug/hoxay-cpui");
        // No markers, dev location -> Dev.
        assert_eq!(detect_install_kind(&dir, dev_exe), InstallKind::Dev);
        // Product location without markers -> Standalone (macOS leg;
        // the path check is cfg-gated so this only asserts on macOS).
        if cfg!(target_os = "macos") {
            let app_exe = Path::new("/Applications/hoxay.app/Contents/MacOS/hoxay");
            assert_eq!(detect_install_kind(&dir, app_exe), InstallKind::Standalone);
        }
        // Markers present -> Managed regardless of exe location.
        std::fs::write(dir.join("current"), "v0.10.3\n").unwrap();
        assert_eq!(detect_install_kind(&dir, dev_exe), InstallKind::Managed);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn update_available_compares_commit_when_known() {
        let latest = TagRef {
            name: "v0.10.4".into(),
            commit: "bbb".into(),
        };
        // Same version, different commit -> update (re-tagged release).
        assert!(compute_update_available(&latest, "aaa", "0.10.4"));
        // Same commit -> no update.
        assert!(!compute_update_available(&latest, "bbb", "0.10.4"));
        // Older running version -> update.
        assert!(compute_update_available(&latest, "aaa", "0.10.3"));
        // Newer running version -> no downgrade flag.
        assert!(!compute_update_available(&latest, "aaa", "0.10.5"));
    }

    #[test]
    fn update_available_without_commit_needs_strictly_newer_version() {
        // Releases predating the manifest carry no commit — the same
        // tag must not flag itself as an update.
        let latest = TagRef {
            name: "v0.10.3".into(),
            commit: String::new(),
        };
        assert!(!compute_update_available(&latest, "aaa", "0.10.3"));
        assert!(compute_update_available(&latest, "aaa", "0.10.2"));
        let newer = TagRef {
            name: "v0.10.4".into(),
            commit: String::new(),
        };
        assert!(compute_update_available(&newer, "aaa", "0.10.3"));
    }

    #[test]
    fn version_ordering() {
        assert_eq!(compare_versions("v0.10.0", "v0.9.0"), 1);
        assert_eq!(compare_versions("0.9.0", "v0.10.0"), -1);
        assert_eq!(compare_versions("v1.0.0", "v1.0.0"), 0);
        assert_eq!(compare_versions("v0.10.1", "v0.10.0"), 1);
    }

    #[test]
    fn pending_file_roundtrip() {
        let p = parse_pending_file("name=v0.10.0\ncommit=abc123\nflavor=native\n").unwrap();
        assert_eq!(p.name, "v0.10.0");
        assert_eq!(p.commit, "abc123");
        assert_eq!(p.flavor, "native");
        assert!(parse_pending_file("name=v0.10.0\n").is_none());
        assert!(parse_pending_file("").is_none());
    }

    #[test]
    fn read_status_parses_markers() {
        let dir = std::env::temp_dir().join(format!(
            "hoxay-update-test-{}-{}",
            std::process::id(),
            unix_now()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("current"), "v0.10.0\n").unwrap();
        std::fs::write(dir.join("previous"), "v0.9.0\n").unwrap();
        std::fs::write(dir.join("flavor"), "cpui\n").unwrap();
        std::fs::write(dir.join("installed"), "v0.10.0\nabc123\n").unwrap();
        std::fs::write(
            dir.join("pending"),
            "name=v0.10.1\ncommit=def456\nflavor=cpui\n",
        )
        .unwrap();
        std::fs::write(dir.join("current_app"), "/Applications/hoxay.app\n").unwrap();
        let s = read_status(&dir);
        assert_eq!(s.current, "v0.10.0");
        assert_eq!(s.previous, "v0.9.0");
        assert_eq!(s.flavor, "cpui");
        assert_eq!(s.installed_name, "v0.10.0");
        assert_eq!(s.installed_commit, "abc123");
        assert_eq!(s.managed_app, "/Applications/hoxay.app");
        let p = s.pending.unwrap();
        assert_eq!(p.name, "v0.10.1");
        assert_eq!(p.flavor, "cpui");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn snapshot_flags_update_states() {
        let store = UpdateStore::detached();
        {
            let mut st = store.shared.lock().unwrap();
            st.install = InstallKind::Managed;
            st.status.installed_commit = "aaa".into();
            st.latest = Some(TagRef {
                name: "v0.10.1".into(),
                commit: "bbb".into(),
            });
            st.status.pending = Some(PendingUpdate {
                name: "v0.10.1".into(),
                commit: "bbb".into(),
                flavor: "cpui".into(),
            });
        }
        let snap = store.snapshot();
        assert!(snap.update_available);
        assert!(snap.update_ready);
        assert!(snap.badge());
    }

    #[test]
    fn snapshot_ignores_older_tag_than_running_version() {
        let store = UpdateStore::detached();
        {
            let mut st = store.shared.lock().unwrap();
            st.install = InstallKind::Managed;
            st.current_version = "0.10.0".into();
            st.status.installed_commit = "aaa".into();
            st.latest = Some(TagRef {
                name: "v0.9.0".into(),
                commit: "bbb".into(),
            });
        }
        let snap = store.snapshot();
        assert!(!snap.update_available);
        assert!(!snap.badge());
    }

    #[test]
    fn lifecycle_invocation_maps_posix_and_powershell() {
        // POSIX keeps the .sh entry points and flag syntax.
        assert_eq!(
            lifecycle_invocation(&LifecycleOp::Stage(Some("v0.10.1".into())), false),
            ("update.sh", vec!["v0.10.1".to_string()])
        );
        assert_eq!(
            lifecycle_invocation(&LifecycleOp::Stage(None), false),
            ("update.sh", Vec::<String>::new())
        );
        assert_eq!(
            lifecycle_invocation(&LifecycleOp::Apply, false),
            ("update.sh", vec!["--apply".to_string()])
        );
        assert_eq!(
            lifecycle_invocation(&LifecycleOp::Rollback, false),
            ("rollback.sh", vec!["--allow-restart".to_string()])
        );
        // Windows resolves the .ps1 that actually ships and translates
        // the arguments to PowerShell parameters (issue #1614).
        assert_eq!(
            lifecycle_invocation(&LifecycleOp::Stage(Some("v0.10.1".into())), true),
            ("update.ps1", vec!["-Ref".to_string(), "v0.10.1".to_string()])
        );
        assert_eq!(
            lifecycle_invocation(&LifecycleOp::Stage(None), true),
            ("update.ps1", Vec::<String>::new())
        );
        assert_eq!(
            lifecycle_invocation(&LifecycleOp::Apply, true),
            ("update.ps1", vec!["-Apply".to_string()])
        );
        assert_eq!(
            lifecycle_invocation(&LifecycleOp::Rollback, true),
            ("rollback.ps1", Vec::<String>::new())
        );
    }

    #[test]
    fn detached_store_ignores_requests() {
        let store = UpdateStore::detached();
        store.request_check();
        store.request_stage();
        store.request_apply();
        store.request_rollback();
        store.sync();
        let snap = store.snapshot();
        assert_eq!(snap.install, InstallKind::Dev);
        assert!(!snap.badge());
        assert!(matches!(snap.check, CheckState::Idle));
    }
}
