//! In-app update surface for the pc-setup managed install
//! (rebuildup/hoxay#1606).
//!
//! The GUI completes the user-driven update flow the lifecycle scripts
//! define: `check` resolves the newest stable `v*` tag and the
//! `$STATE_DIR` markers (`current`/`previous`/`installed`/`pending`),
//! `stage` runs `update.sh <tag>` (stage-only — never touches the
//! running app), `apply` runs `update.sh --apply` and `rollback` runs
//! `rollback.sh --allow-restart`, each only on an explicit user click.
//! Nothing here ever kills or overwrites the running app on its own.
//!
//! All blocking work (network `git ls-remote`, multi-minute builds)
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

/// `git ls-remote` budget — a dead remote must not pin the worker.
const LS_REMOTE_TIMEOUT: Duration = Duration::from_secs(30);
/// Recheck cadence after a successful tag fetch.
const CHECK_TTL_OK: Duration = Duration::from_secs(60 * 60);
/// Backoff after a failed tag fetch — long enough that an offline
/// machine never storms the remote.
const CHECK_TTL_ERR: Duration = Duration::from_secs(6 * 60 * 60);
/// Worker wake cadence — pending-file/log polling while a lifecycle
/// script runs.
const TICK: Duration = Duration::from_secs(1);

const DEFAULT_REPO_URL: &str = "https://github.com/rebuildup/hoxay.git";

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
    /// pc-setup deploy checkout + state dir both resolved — the
    /// managed-install contract is present. Dev/unmanaged builds show
    /// the section as informational only.
    pub managed: bool,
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
    /// A newer stable tag exists than the installed commit.
    pub update_available: bool,
}

impl UpdateSnapshot {
    /// `true` when the About badge should show — an update is staged
    /// or a newer stable tag is known. Checking/error states stay
    /// quiet (the badge is an affordance, not a diagnostic).
    pub fn badge(&self) -> bool {
        self.update_ready || self.update_available
    }
}

/// Parse `git ls-remote --tags` output into stable `vX.Y.Z` tags.
/// Annotated tags carry a `^{}` peeled line; the peeled commit wins.
pub fn parse_ls_remote_tags(output: &str) -> Vec<TagRef> {
    let mut peeled: HashMap<String, String> = HashMap::new();
    let mut tags: Vec<TagRef> = Vec::new();
    for line in output.lines() {
        let mut parts = line.split('\t');
        let (Some(sha), Some(reference)) = (parts.next(), parts.next()) else {
            continue;
        };
        if sha.len() != 40 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let Some(name) = reference.strip_prefix("refs/tags/") else {
            continue;
        };
        if let Some(base) = name.strip_suffix("^{}") {
            peeled.insert(base.to_string(), sha.to_string());
            continue;
        }
        if !is_stable_tag(name) {
            continue;
        }
        tags.push(TagRef {
            name: name.to_string(),
            commit: sha.to_string(),
        });
    }
    // A peeled line can arrive after its tag line; resolve commits in
    // a second pass (hoxay.ts parity).
    for tag in &mut tags {
        if let Some(commit) = peeled.get(&tag.name) {
            tag.commit = commit.clone();
        }
    }
    tags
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

/// Highest stable semver tag.
pub fn latest_stable_tag(tags: &[TagRef]) -> Option<TagRef> {
    tags.iter()
        .max_by(|a, b| compare_versions(&a.name, &b.name).cmp(&0))
        .cloned()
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
/// (`hoxay.ts resolvePcSetupDir` parity).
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
}

fn repo_url() -> String {
    env_var("HOXAY_REPO_URL").unwrap_or_else(|| DEFAULT_REPO_URL.to_string())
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

struct Shared {
    /// Static context resolved once at start.
    managed: bool,
    state_dir: PathBuf,
    deploy_dir: Option<PathBuf>,
    current_version: String,
    /// File-derived markers, refreshed on the worker tick.
    status: InstallStatus,
    latest: Option<TagRef>,
    check: CheckState,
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
            managed: false,
            state_dir: PathBuf::new(),
            deploy_dir: None,
            current_version: String::new(),
            status: InstallStatus::default(),
            latest: None,
            check: CheckState::Idle,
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
        let deploy_dir = resolve_pc_setup_dir();
        let managed = deploy_dir.is_some() && state_dir.join("current").is_file();
        let version = crate::identity::current()
            .get("version")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown")
            .to_string();
        let (tx, rx) = channel::<UpdateCommand>();
        let shared = Arc::new(Mutex::new(Shared {
            managed,
            state_dir: state_dir.clone(),
            deploy_dir,
            current_version: version,
            status: if managed {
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
            st.managed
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
        // `hoxay.ts check` parity is the commit compare, but a build
        // ahead of the newest tag (release-branch dogfooding before
        // the tag exists) must not flag a downgrade as "update
        // available" — require the tag's version to be at least the
        // running version too.
        let update_available = st.latest.as_ref().is_some_and(|l| {
            !st.status.installed_commit.is_empty()
                && l.commit != st.status.installed_commit
                && compare_versions(&l.name, &st.current_version) >= 0
        });
        UpdateSnapshot {
            managed: st.managed,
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
    // Tag check child — output is the ls-remote listing, not a log.
    let check_done = if let Some(cp) = st.check_child.as_mut() {
        match cp.child.try_wait() {
            Ok(Some(status)) => Some(status.success()),
            Ok(None) if cp.started.elapsed() > LS_REMOTE_TIMEOUT => {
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
        let cp = st.check_child.take().unwrap();
        let output = std::fs::read_to_string(&cp.out).unwrap_or_default();
        let _ = std::fs::remove_file(&cp.out);
        st.check = if ok {
            match latest_stable_tag(&parse_ls_remote_tags(&output)) {
                Some(tag) => {
                    st.latest = Some(tag);
                    CheckState::Ok
                }
                None => CheckState::Error("no stable v* tag found".into()),
            }
        } else {
            CheckState::Error("could not resolve remote tags".into())
        };
        st.last_check_finished = Some(Instant::now());
        st.last_check_unix = Some(unix_now());
        st.last_check_ok = ok && matches!(st.check, CheckState::Ok);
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

/// Re-read the state-dir markers — the worker tick keeps the UI's
/// `pending`/`current` fresh while a stage runs.
fn refresh_files(shared: &Arc<Mutex<Shared>>) {
    let mut st = shared.lock().unwrap();
    if st.managed {
        st.status = read_status(&st.state_dir.clone());
    }
}

fn handle_command(shared: &Arc<Mutex<Shared>>, cmd: UpdateCommand) {
    let mut st = shared.lock().unwrap();
    if !st.managed {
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
            let Some(cp) = spawn_check(&st.state_dir) else {
                st.check = CheckState::Error("git unavailable".into());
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
            let op = LifecycleOp::Stage(st.latest.as_ref().map(|t| t.name.clone()));
            let Some(cp) = spawn_lifecycle(
                &st.state_dir,
                st.deploy_dir.as_ref().unwrap(),
                &op,
            ) else {
                st.check = CheckState::Error("pc-setup lifecycle not found".into());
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
            let Some(cp) = spawn_lifecycle(
                &st.state_dir,
                st.deploy_dir.as_ref().unwrap(),
                &LifecycleOp::Apply,
            ) else {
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
            let Some(cp) = spawn_lifecycle(
                &st.state_dir,
                st.deploy_dir.as_ref().unwrap(),
                &LifecycleOp::Rollback,
            ) else {
                return;
            };
            st.last_log = Some(cp.out.clone());
            st.action = Some(ActionKind::Rollback);
            st.action_child = Some(cp);
            st.log_tail.clear();
        }
    }
}

/// `git ls-remote --tags <repo> refs/tags/v*` — output captured to a
/// file so `try_wait` polling stays simple and the 30 s budget can
/// kill a wedged remote.
fn spawn_check(state_dir: &Path) -> Option<ChildProc> {
    let out = state_dir
        .join("logs")
        .join(format!("ui-check-{}.out", unix_now()));
    if let Some(parent) = out.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let file = std::fs::File::create(&out).ok()?;
    let child = Command::new("git")
        .args(["ls-remote", "--tags", &repo_url(), "refs/tags/v*"])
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
    deploy_dir: &Path,
    op: &LifecycleOp,
) -> Option<ChildProc> {
    let lifecycle = deploy_dir.join("hoxay").join("lifecycle");
    let (script_name, args) = lifecycle_invocation(op, cfg!(windows));
    let path = lifecycle.join(script_name);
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

    const LS_REMOTE: &str = "\
aaaa000000000000000000000000000000000001\trefs/tags/v0.9.0
bbbb000000000000000000000000000000000002\trefs/tags/v0.9.0^{}
cccc000000000000000000000000000000000003\trefs/tags/v0.10.0
dddd000000000000000000000000000000000004\trefs/tags/v0.10.0-rc.1
eeee000000000000000000000000000000000005\trefs/tags/v0.10.0-rc.1^{}
ffff000000000000000000000000000000000006\trefs/tags/v1.0.0
1111111111111111111111111111111111111111\trefs/tags/v1.0.0^{}
2222222222222222222222222222222222222222\trefs/heads/main
";

    #[test]
    fn parse_tags_keeps_stable_and_prefers_peeled() {
        let tags = parse_ls_remote_tags(LS_REMOTE);
        let names: Vec<&str> = tags.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["v0.9.0", "v0.10.0", "v1.0.0"]);
        assert_eq!(tags[0].commit, "bbbb000000000000000000000000000000000002");
        assert_eq!(tags[2].commit, "1111111111111111111111111111111111111111");
    }

    #[test]
    fn latest_tag_ignores_prereleases() {
        let latest = latest_stable_tag(&parse_ls_remote_tags(LS_REMOTE)).unwrap();
        assert_eq!(latest.name, "v1.0.0");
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
            st.managed = true;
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
            st.managed = true;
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
        assert!(!snap.managed);
        assert!(!snap.badge());
        assert!(matches!(snap.check, CheckState::Idle));
    }
}
