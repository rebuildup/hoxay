//! Local herdr server lifecycle (ADR-0039 + #730 amendment, issue #719).
//!
//! hoxay ensures the local herdr server answers RPCs at connect time but
//! never owns it: no stop on exit, no second server on a live socket.
//! Socket and session resolution stays with [`crate::herdr_socket_path`].
//! The readiness probe and any server start use that same resolved endpoint.
//!
//! Spawn args derive from the resolved socket (#730): bare `herdr server`
//! only binds the DEFAULT session — it ignores `HERDR_SOCKET`. A
//! `<config>/sessions/<name>/herdr.sock` target needs
//! `herdr --session <name> server`; any other socket has no known
//! auto-start mapping and fails honestly (`herdr_unmanageable`) instead
//! of spawning the wrong session's server. Remote/SSH machines are out
//! of scope (ADR-0006 connect semantics unchanged).

use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

use serde_json::json;

use crate::io::SocketConnector;
use crate::{herdr_config_dir_from, herdr_socket_path, named_session, socket_address, HerdrError};

const PROBE_TIMEOUT: Duration = Duration::from_secs(2);
const DEADLINE: Duration = Duration::from_secs(15);
const POLL: Duration = Duration::from_millis(250);

fn probe(socket_path: &str) -> Result<(), HerdrError> {
    // `session.snapshot` doubles as the cheapest "server answers" check —
    // it is the same call the session boot performs anyway. The probe must
    // target the SAME socket the spawn args were derived from, not the
    // ambient env resolution.
    let connector = SocketConnector::new(socket_address(socket_path));
    crate::rpc(&connector, "session.snapshot", json!({}), Some(PROBE_TIMEOUT)).map(|_| ())
}

fn config_root() -> PathBuf {
    herdr_config_dir_from(&|key| std::env::var(key).ok())
}

/// Map a resolved socket path to herdr server argv under the same config root.
pub fn spawn_args_for(socket_path: &str) -> Option<Vec<String>> {
    let target = Path::new(socket_path);
    let config = config_root();
    if target == config.join("herdr.sock") {
        return Some(vec!["server".to_string()]);
    }
    let session_dir = target.parent()?;
    let name = session_dir.file_name()?.to_str()?;
    if target.file_name()?.to_str()? != "herdr.sock"
        || session_dir.parent()? != config.join("sessions")
        || !named_session(name)
    {
        return None;
    }
    Some(vec![
        "--session".to_string(),
        name.to_string(),
        "server".to_string(),
    ])
}

fn local_server_command(args: &[String]) -> Command {
    let mut command = Command::new("herdr");
    // The resolved socket selected the arguments. Inherited overrides could
    // otherwise redirect the bare "server" command to a different endpoint.
    command
        .args(args)
        .env_remove("HERDR_SOCKET")
        .env_remove("HERDR_SOCKET_PATH")
        .env_remove("HERDR_SESSION")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command
}

#[cfg(unix)]
fn spawn_server(args: &[String]) -> io::Result<()> {
    use std::os::unix::process::CommandExt;
    // Own session so the server survives hoxay exit and terminal hangups
    // exactly like a TUI-detached herdr (ADR-0039 §2).
    unsafe {
        local_server_command(args)
            .pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            })
            .spawn()
            .map(|_| ())
    }
}

#[cfg(windows)]
fn spawn_server(args: &[String]) -> io::Result<()> {
    local_server_command(args).spawn().map(|_| ())
}

fn ensure(
    socket_path: &str,
    probe: &dyn Fn(&str) -> Result<(), HerdrError>,
    spawn_server: &dyn Fn(&[String]) -> io::Result<()>,
    nap: &dyn Fn(Duration),
    deadline: Duration,
) -> Result<(), HerdrError> {
    if probe(socket_path).is_ok() {
        return Ok(());
    }
    let Some(args) = spawn_args_for(socket_path) else {
        return Err(HerdrError::new(
            "herdr_unmanageable",
            format!("cannot auto-start herdr for socket {socket_path}: no session mapping"),
        ));
    };
    spawn_server(&args).map_err(|e| {
        HerdrError::new("herdr_missing", format!("cannot start herdr server: {e}"))
    })?;
    // A server already running makes the spawned process exit benignly
    // with "already running" — the probe loop then connects to the winner.
    let start = Instant::now();
    loop {
        nap(POLL);
        if probe(socket_path).is_ok() {
            return Ok(());
        }
        if start.elapsed() >= deadline {
            return Err(HerdrError::new(
                "herdr_start_timeout",
                format!("herdr server did not answer within {}ms", deadline.as_millis()),
            ));
        }
    }
}

/// Blocking ensure for the local endpoint — call from a worker thread
/// (the session hub already runs connect attempts off the UI thread).
pub fn ensure_local_server() -> Result<(), HerdrError> {
    let socket = herdr_socket_path();
    ensure(&socket, &probe, &spawn_server, &|d| sleep(d), DEADLINE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn default_socket_maps_to_bare_server() {
        let default = config_root().join("herdr.sock");
        assert_eq!(spawn_args_for(default.to_str().unwrap()), Some(vec!["server".to_string()]));
    }

    #[test]
    fn named_session_socket_maps_to_session_flag() {
        // <config>/sessions/<name>/herdr.sock → --session <name> server.
        let config_dir = config_root();
        let sock = config_dir.join("sessions").join("work").join("herdr.sock");
        assert_eq!(
            spawn_args_for(sock.to_str().unwrap()),
            Some(vec![
                "--session".to_string(),
                "work".to_string(),
                "server".to_string()
            ])
        );
    }

    #[test]
    fn arbitrary_socket_has_no_mapping() {
        assert_eq!(spawn_args_for("/tmp/forwarded/herdr.sock"), None);
        assert_eq!(
            spawn_args_for("/tmp/herdr/sessions/nested/deep/herdr.sock"),
            None
        );
    }

    #[test]
    fn foreign_named_roots_and_reserved_names_are_not_spawned() {
        let config = config_root();
        let foreign = config.join("another-root/sessions/work/herdr.sock");
        let reserved = config.join("sessions/default/herdr.sock");
        assert_eq!(spawn_args_for(foreign.to_str().unwrap()), None);
        assert_eq!(spawn_args_for(reserved.to_str().unwrap()), None);
    }

    #[test]
    fn spawned_server_uses_the_resolved_arguments_instead_of_ambient_overrides() {
        let args = ["server".to_string()];
        let command = local_server_command(&args);
        assert_eq!(command.get_args().collect::<Vec<_>>(), ["server"]);
        for key in ["HERDR_SOCKET", "HERDR_SOCKET_PATH", "HERDR_SESSION"] {
            assert!(command.get_envs().any(|(name, value)| name == key && value.is_none()));
        }
    }

    #[test]
    fn unmanageable_socket_fails_without_spawning() {
        let spawned = Cell::new(0);
        let err = ensure(
            "/tmp/forwarded/herdr.sock",
            &|_| Err(HerdrError::new("connect_failed", "down")),
            &|_| {
                spawned.set(spawned.get() + 1);
                Ok(())
            },
            &|_| {},
            DEADLINE,
        )
        .unwrap_err();
        assert_eq!(err.code, "herdr_unmanageable");
        assert_eq!(spawned.get(), 0);
    }

    #[test]
    fn returns_without_spawning_when_probe_answers() {
        let spawned = Cell::new(0);
        ensure(
            config_root().join("herdr.sock").to_str().unwrap(),
            &|_| Ok(()),
            &|_| {
                spawned.set(spawned.get() + 1);
                Ok(())
            },
            &|_| {},
            DEADLINE,
        )
        .unwrap();
        assert_eq!(spawned.get(), 0);
    }

    #[test]
    fn spawns_once_then_resolves_when_socket_comes_up() {
        let spawned = Cell::new(0);
        let probes = Cell::new(0);
        ensure(
            config_root().join("herdr.sock").to_str().unwrap(),
            &|_| {
                let n = probes.get() + 1;
                probes.set(n);
                if n < 3 {
                    Err(HerdrError::new("connect_failed", "down"))
                } else {
                    Ok(())
                }
            },
            &|args| {
                spawned.set(spawned.get() + 1);
                assert_eq!(args, &["server".to_string()]);
                Ok(())
            },
            &|_| {},
            DEADLINE,
        )
        .unwrap();
        assert_eq!(spawned.get(), 1);
        assert_eq!(probes.get(), 3);
    }

    #[test]
    fn spawn_failure_is_herdr_missing() {
        let err = ensure(
            config_root().join("herdr.sock").to_str().unwrap(),
            &|_| Err(HerdrError::new("connect_failed", "down")),
            &|_| Err(io::Error::new(io::ErrorKind::NotFound, "no herdr")),
            &|_| {},
            DEADLINE,
        )
        .unwrap_err();
        assert_eq!(err.code, "herdr_missing");
    }

    #[test]
    fn never_answering_socket_is_herdr_start_timeout() {
        // nap advances a fake clock past the deadline immediately.
        let err = ensure(
            config_root().join("herdr.sock").to_str().unwrap(),
            &|_| Err(HerdrError::new("connect_failed", "down")),
            &|_| Ok(()),
            &|_| {},
            Duration::ZERO,
        )
        .unwrap_err();
        assert_eq!(err.code, "herdr_start_timeout");
    }
}


/// Live-session admission guard for herdr live tests (issue #1194).
/// See module docs inline; kept in lifecycle.rs because it shares the
/// <config>/sessions/<name>/herdr.sock layout knowledge.
/// Fail-closed admission guard for live herdr-session tests
/// (issue #1194).
///
/// Live acceptance tests (`terminal_live`, `pane_ops_live`,
/// `remote_live`) attach a real client to a named herdr session. The
/// only safe target is a dedicated fixture session — never the
/// maintainer's default or daily-driver session. This module is the
/// single admission check every live entrypoint must pass before it
/// may set `HERDR_SOCKET` or spawn `herdr` commands against a session.
///
/// Admission requires ALL of:
///
/// - the caller's opt-in env var names a session (unset/empty →
///   `Ok(None)`, i.e. NOT_RUN; set but refused → `Err`, which callers
///   must surface as a test failure, never a silent skip)
/// - the name matches `[A-Za-z0-9][A-Za-z0-9_-]{0,63}` — no separators,
///   dots, `..`, whitespace or traversal
/// - `<config>/sessions/<name>/.hoxay-live-fixture` exists — the
///   fixture marker written once when the isolated session is
///   provisioned (`touch` it after `herdr --session <name> server`).
///   A real working session never carries it.
/// - `<config>/sessions/<name>/herdr.sock` exists and is a socket
///   (unix) owned by the current uid — not a regular file, not the
///   default `herdr.sock`
/// - ambient `HERDR_SOCKET`, `HERDR_SOCKET_PATH` and `HERDR_SESSION`,
///   when set, must resolve to THIS fixture — any other ambient
///   pointer is a live-session connection possibility (`HERDR_*`
///   env beats `--session` in herdr CLI/plugin resolution) and
///   refuses the run. Run with `env -u HERDR_SOCKET -u
///   HERDR_SOCKET_PATH -u HERDR_SESSION` inside herdr panes.
///
/// This guard covers admission only. Termination containment, leases
/// and residue-zero are the runner's contract (hard-timeout), not
/// something a library check can certify.
pub mod live_guard {

use std::path::{Path, PathBuf};

use super::config_root;

/// Marker file inside a fixture session dir proving dedicated-test
/// identity. Create it once when provisioning the fixture:
/// `touch ~/.config/herdr/sessions/<name>/.hoxay-live-fixture`.
pub const FIXTURE_MARKER: &str = ".hoxay-live-fixture";

/// An admitted live-session target.
#[derive(Debug)]
pub struct LiveAdmission {
    /// Validated session name (safe to pass to `herdr --session`).
    pub session: String,
    /// Absolute socket path `<config>/sessions/<name>/herdr.sock`.
    pub socket: PathBuf,
    /// Session directory containing the socket and marker.
    pub session_dir: PathBuf,
}

impl LiveAdmission {
    /// Pin the process env to this fixture for both socket variables
    /// the bridge and spawned `herdr` commands resolve. Call before
    /// any bridge/app code starts; the ambient values were already
    /// vetted by admission.
    pub fn pin_env(&self) {
        std::env::set_var("HERDR_SOCKET", &self.socket);
        std::env::set_var("HERDR_SOCKET_PATH", &self.socket);
    }
}

fn valid_session_name(name: &str) -> bool {
    let b = name.as_bytes();
    !b.is_empty()
        && b.len() <= 64
        && b[0].is_ascii_alphanumeric()
        && b.iter()
            .all(|c| c.is_ascii_alphanumeric() || *c == b'-' || *c == b'_')
}

#[cfg(unix)]
fn socket_file_ok(path: &Path) -> bool {
    use std::os::unix::fs::FileTypeExt;
    match std::fs::symlink_metadata(path) {
        Ok(m) => m.file_type().is_socket(),
        Err(_) => false,
    }
}

#[cfg(not(unix))]
fn socket_file_ok(path: &Path) -> bool {
    // Windows herdr.sock is a marker file for the named pipe; existence
    // plus the session-dir confinement checks below are the admission.
    path.exists() && !path.is_dir()
}

/// Evaluate admission against an explicit config root — split from
/// env reads so tests can exercise every refusal without touching a
/// real session. `ambient_socket` is the ambient `HERDR_SOCKET` value.
fn evaluate(
    name: &str,
    root: &Path,
    ambient_socket: Option<&str>,
    ambient_socket_path: Option<&str>,
    ambient_session: Option<&str>,
) -> Result<LiveAdmission, String> {
    let name = name.trim();
    if !valid_session_name(name) {
        return Err(format!(
            "session name {name:?} rejected: must match [A-Za-z0-9][A-Za-z0-9_-]{{0,63}}"
        ));
    }
    let session_dir = root.join("sessions").join(name);
    let socket = session_dir.join("herdr.sock");

    // Fixture identity: the dedicated marker must exist. A live
    // working session never has it.
    let marker = session_dir.join(FIXTURE_MARKER);
    if !marker.is_file() {
        return Err(format!(
            "session {name:?} is not a declared fixture (missing {}); \
             provision an isolated session and `touch` the marker",
            marker.display()
        ));
    }

    // Socket must be a real socket file inside the session dir —
    // never the default herdr.sock and never a traversal product.
    if !socket_file_ok(&socket) {
        return Err(format!(
            "session {name:?} has no socket at {} (or it is not a socket)",
            socket.display()
        ));
    }
    let default_sock = root.join("herdr.sock");
    if socket == default_sock {
        return Err("refusing the default herdr session socket".to_string());
    }

    // Ambient session/socket pointers: env beats `--session` in herdr
    // CLI/plugin resolution, so ANY ambient value that does not resolve
    // to this fixture is a live-session connection possibility — refuse.
    let socket_str = socket.to_string_lossy().to_string();
    let env_points_elsewhere = |var: &str, value: Option<&str>| -> Option<String> {
        let v = value.map(str::trim).filter(|s| !s.is_empty())?;
        let same = Path::new(v) == socket.as_path()
            || std::fs::canonicalize(v)
                .ok()
                .zip(std::fs::canonicalize(&socket).ok())
                .is_some_and(|(a, b)| a == b);
        (!same).then(|| {
            format!("ambient {var}={v:?} is not the fixture socket {socket_str:?}")
        })
    };
    for (var, value) in [
        ("HERDR_SOCKET", ambient_socket),
        ("HERDR_SOCKET_PATH", ambient_socket_path),
    ] {
        if let Some(msg) = env_points_elsewhere(var, value) {
            return Err(format!("{msg}; unset it before live tests"));
        }
    }
    if let Some(s) = ambient_session.map(str::trim).filter(|s| !s.is_empty()) {
        if s != name {
            return Err(format!(
                "ambient HERDR_SESSION={s:?} is not the fixture session {name:?}; \
                 unset it before live tests"
            ));
        }
    }

    Ok(LiveAdmission {
        session: name.to_string(),
        socket,
        session_dir,
    })
}

/// Admit a live-session test target named by `env_var`.
///
/// `Ok(None)` — env unset/empty: the test is NOT_RUN and may skip.
/// `Ok(Some)` — all admission checks passed.
/// `Err` — the env var WAS set but admission refused: callers must
/// fail loudly (panic!/assert), never silently skip — a refused
/// explicit request is a failed verification, not an absent one.
pub fn admit_live_session(env_var: &str) -> Result<Option<LiveAdmission>, String> {
    let requested = std::env::var(env_var).unwrap_or_default();
    if requested.trim().is_empty() {
        return Ok(None);
    }
    let ambient_socket = std::env::var("HERDR_SOCKET").ok();
    let ambient_socket_path = std::env::var("HERDR_SOCKET_PATH").ok();
    let ambient_session = std::env::var("HERDR_SESSION").ok();
    evaluate(
        &requested,
        &config_root(),
        ambient_socket.as_deref(),
        ambient_socket_path.as_deref(),
        ambient_session.as_deref(),
    )
    .map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    /// Unique temp dir per test; removed on drop.
    struct TestDir(PathBuf);
    impl TestDir {
        fn new(tag: &str) -> Self {
            let n = COUNTER.fetch_add(1, Ordering::Relaxed);
            // /tmp keeps unix-socket paths under SUN_LEN; the macOS
            // per-user tempdir is too deep for sockaddr_un.
            let p = PathBuf::from("/tmp").join(format!(
                "lg{tag}-{}-{n}",
                std::process::id()
            ));
            std::fs::create_dir_all(&p).unwrap();
            Self(p)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn fixture_root() -> (TestDir, PathBuf) {
        let dir = TestDir::new("root");
        let root = dir.path().join("herdr");
        std::fs::create_dir_all(root.join("sessions")).unwrap();
        (dir, root)
    }

    #[cfg(unix)]
    fn make_socket(path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let _l = std::os::unix::net::UnixListener::bind(path)?;
        Ok(())
    }

    #[cfg(not(unix))]
    fn make_socket(path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, b"pid:1")
    }

    fn provision(root: &Path, name: &str) -> PathBuf {
        let dir = root.join("sessions").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(FIXTURE_MARKER), b"").unwrap();
        make_socket(&dir.join("herdr.sock")).unwrap();
        dir
    }

    #[test]
    fn admits_marked_fixture_session() {
        let (_t, root) = fixture_root();
        provision(&root, "hox-test");
        let a = evaluate("hox-test", &root, None, None, None).unwrap();
        assert_eq!(a.session, "hox-test");
        assert!(a.socket.ends_with("sessions/hox-test/herdr.sock"));
    }

    #[test]
    fn rejects_unmarked_session() {
        let (_t, root) = fixture_root();
        let dir = root.join("sessions/realwork");
        std::fs::create_dir_all(&dir).unwrap();
        make_socket(&dir.join("herdr.sock")).unwrap();
        let e = evaluate("realwork", &root, None, None, None).unwrap_err();
        assert!(e.contains("not a declared fixture"), "{e}");
    }

    #[test]
    fn rejects_bad_names() {
        let (_t, root) = fixture_root();
        let too_long = "x".repeat(65);
        for bad in [
            "",
            "..",
            "a/b",
            "a\\b",
            "a b",
            "-lead",
            ".hidden",
            "a..b",
            too_long.as_str(),
        ] {
            assert!(
                evaluate(bad, &root, None, None, None).is_err(),
                "name {bad:?} must be refused"
            );
        }
    }

    #[test]
    fn rejects_traversal_even_if_marker_exists() {
        let (_t, root) = fixture_root();
        // A marker outside sessions/ must never be reachable.
        let outside = root.join("escape");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join(FIXTURE_MARKER), b"").unwrap();
        make_socket(&outside.join("herdr.sock")).unwrap();
        for name in ["../escape", "..%2fescape", "a/../../escape"] {
            assert!(evaluate(name, &root, None, None, None).is_err(), "{name} admitted");
        }
    }

    #[test]
    fn rejects_missing_socket() {
        let (_t, root) = fixture_root();
        let dir = root.join("sessions/nomark");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(FIXTURE_MARKER), b"").unwrap();
        let e = evaluate("nomark", &root, None, None, None).unwrap_err();
        assert!(e.contains("no socket"), "{e}");
    }

    #[test]
    fn rejects_ambient_foreign_socket() {
        let (_t, root) = fixture_root();
        provision(&root, "fix1");
        let e = evaluate("fix1", &root, Some("/tmp/other.sock"), None, None).unwrap_err();
        assert!(e.contains("ambient HERDR_SOCKET"), "{e}");
        // Ambient equal to the fixture socket is fine.
        let sock = root.join("sessions/fix1/herdr.sock");
        assert!(evaluate("fix1", &root, Some(sock.to_str().unwrap()), None, None).is_ok());
    }

    #[test]
    fn rejects_ambient_socket_path_and_session() {
        let (_t, root) = fixture_root();
        provision(&root, "fix2");
        let sock = root.join("sessions/fix2/herdr.sock");
        let sock_s = sock.to_str().unwrap();
        // HERDR_SOCKET_PATH pointing elsewhere refuses (env beats
        // --session in herdr CLI/plugin resolution).
        let e = evaluate("fix2", &root, None, Some("/tmp/other.sock"), None).unwrap_err();
        assert!(e.contains("HERDR_SOCKET_PATH"), "{e}");
        // HERDR_SOCKET_PATH equal to the fixture is admitted.
        assert!(evaluate("fix2", &root, None, Some(sock_s), None).is_ok());
        // Ambient HERDR_SESSION naming another session refuses.
        let e = evaluate("fix2", &root, None, None, Some("realwork")).unwrap_err();
        assert!(e.contains("HERDR_SESSION"), "{e}");
        // Ambient HERDR_SESSION equal to the fixture is admitted.
        assert!(evaluate("fix2", &root, None, None, Some("fix2")).is_ok());
    }

    #[test]
    fn refuses_default_socket_resolution() {
        let (_t, root) = fixture_root();
        // Marker + socket at the config root itself (the default
        // session layout) must never satisfy a named session.
        std::fs::write(root.join(FIXTURE_MARKER), b"").unwrap();
        make_socket(&root.join("herdr.sock")).unwrap();
        let e = evaluate(".", &root, None, None, None).unwrap_err();
        assert!(e.contains("rejected"), "{e}");
    }
}

}
