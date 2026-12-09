//! Single-instance guard for the CPUI product host (issue #1085).
//!
//! Port of `crates/herdr-ui/src/core/instance_lock.rs` — the Electron
//! (`shared/sessionLock.ts`) and GPUI hosts already refuse a second
//! `hoxay` process against the same herdr session; without this guard
//! the CPUI host could attach alongside any of them and the two
//! windows would fight over the operator role and pane focus.
//!
//! Two clients attaching to the same herdr session is a supported
//! scenario — the herdr TUI and hoxay coexist by design (issue #640
//! compares them against one session). What is *not* supported is the
//! same product attaching twice: a second `hoxay` process against the
//! same session fights the first one for the operator role and the pane
//! focus, and the user sees one of the two windows silently not
//! reacting.
//!
//! The guard is a lock file next to the herdr state, keyed by the
//! session it protects, holding the owning process id. The owner holds
//! it for its lifetime and removes it on exit. A second process that
//! finds a live owner refuses to start instead of attaching.
//!
//! Design constraints:
//!
//! - The lock must **never** kill or disturb the owning process, and it
//!   must never stop the herdr server (ADR-0039 — herdr's lifecycle is
//!   not the client's to own).
//! - A stale lock (owner died without cleanup) must not wedge the
//!   product forever: the liveness check decides, not the lock's
//!   existence.
//! - The lock is keyed by the *session*, so a user running hoxay
//!   against two different sessions is not blocked.
//! - This is a best-effort guard against accidental double-launch, not
//!   a security boundary. It uses the same advisory-lock discipline as
//!   the rest of the local state, not file permissions as a trust
//!   boundary.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

/// Directory that roots the session locks.
///
/// The lock must be visible to every hoxay backend and profile that can
/// attach to the session, so it lives next to the herdr socket rather
/// than under any app's own state dir — the Electron host keeps its
/// state under `hoxay`/`hoxay-dev` while the native hosts use
/// `herdr-t3`, and per-app roots let two backends attach to one session
/// simultaneously (issue #1085).
///
/// `session_socket_path` is the resolved herdr socket path. Returns
/// `None` when it has no usable parent directory; the caller then skips
/// the guard rather than anchoring it to the process cwd.
pub fn session_lock_root(session_socket_path: &str) -> Option<PathBuf> {
    let parent = Path::new(session_socket_path).parent()?;
    if parent.as_os_str().is_empty() {
        return None;
    }
    Some(parent.to_path_buf())
}

/// Where the lock lives for a given state dir.
fn lock_path(state_dir: &Path, session: &str) -> PathBuf {
    // Session names can contain path separators on some platforms;
    // flatten them so a session name can never escape the state dir.
    let flat: String = session
        .chars()
        .map(|c| if c == '/' || c == '\\' || c == ':' { '_' } else { c })
        .collect();
    state_dir.join("locks").join(format!("session-{flat}.lock"))
}

/// Is a process with this id alive?
///
/// On Unix this is `kill(pid, 0)`: it performs the existence and
/// permission check without delivering a signal. `EPERM` means the
/// process exists but belongs to another user — alive, just not ours to
/// signal. On Windows it is a query-only `OpenProcess` +
/// `GetExitCodeProcess`; the handle is opened *without*
/// `PROCESS_TERMINATE`, so the check cannot affect the target.
#[cfg(unix)]
fn process_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    // Signal 0 performs the permission/existence check without
    // delivering anything.
    let rc = unsafe { libc::kill(pid as libc::pid_t, 0) };
    if rc == 0 {
        return true;
    }
    // EPERM: the process exists but is owned by another user.
    std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

#[cfg(windows)]
fn process_alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    unsafe {
        // Query-only: no PROCESS_TERMINATE right, so this can never
        // affect the target process.
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return false;
        }
        let mut code: u32 = 0;
        let ok = GetExitCodeProcess(handle, &mut code);
        CloseHandle(handle);
        ok != 0 && code == STILL_ACTIVE as u32
    }
}

/// The result of trying to become the single instance for a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstanceState {
    /// This process now owns the session and must hold the lock until
    /// it exits.
    Acquired,
    /// Another live process already owns the session. The caller should
    /// not attach.
    AlreadyRunning(u32),
}

/// Try to become the single instance guarding `session`.
///
/// `state_dir` is the herdr socket's directory — the lock roots there,
/// not under the app's own state dir, so the Electron and native hosts
/// guard the same session against each other (issue #1085).
///
/// The lock file is created with `create_new(true)`, so exactly one
/// process wins the race without any additional locking primitive.
pub fn acquire(state_dir: &Path, session: &str) -> InstanceState {
    let path = lock_path(state_dir, session);
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    // First try to create it outright.
    match fs::OpenOptions::new().write(true).create_new(true).open(&path) {
        Ok(mut f) => {
            let _ = f.write_all(std::process::id().to_string().as_bytes());
            InstanceState::Acquired
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            // Someone holds it. Is that owner still alive?
            let owner = read_owner(&path);
            match owner {
                Some(pid) if process_alive(pid) => InstanceState::AlreadyRunning(pid),
                _ => {
                    // Stale lock (the owner died without cleanup).
                    // Take it over — the liveness check, not the lock's
                    // existence, is the authority.
                    let _ = fs::remove_file(&path);
                    match fs::OpenOptions::new().write(true).create_new(true).open(&path) {
                        Ok(mut f) => {
                            let _ = f.write_all(std::process::id().to_string().as_bytes());
                            InstanceState::Acquired
                        }
                        Err(_) => match read_owner(&path) {
                            Some(pid) => InstanceState::AlreadyRunning(pid),
                            None => InstanceState::Acquired,
                        },
                    }
                }
            }
        }
        Err(_) => {
            // The lock directory is not writable (read-only profile,
            // permissions). Do not block the product on a guard it
            // cannot maintain — report acquired so the app still runs.
            InstanceState::Acquired
        }
    }
}

/// Release a lock this process owns. Safe to call when the lock was
/// never acquired.
pub fn release(state_dir: &Path, session: &str) {
    let path = lock_path(state_dir, session);
    // Only remove the lock if we still own it — a stale-lock takeover by
    // another process must not be undone by the previous owner.
    if let Some(pid) = read_owner(&path) {
        if pid == std::process::id() {
            let _ = fs::remove_file(&path);
        }
    }
}

fn read_owner(path: &Path) -> Option<u32> {
    let text = fs::read_to_string(path).ok()?;
    text.trim().parse::<u32>().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    static NEXT: AtomicU32 = AtomicU32::new(0);

    fn temp_state() -> PathBuf {
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "hoxay-cpui-instance-lock-{}-{}-{}",
            std::process::id(),
            n,
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn session_lock_root_is_the_socket_directory() {
        assert_eq!(
            session_lock_root("/home/u/.config/herdr/sessions/s1/herdr.sock"),
            Some(PathBuf::from("/home/u/.config/herdr/sessions/s1"))
        );
        #[cfg(windows)]
        assert_eq!(
            session_lock_root("C:\\Users\\u\\AppData\\Roaming\\herdr\\herdr.sock"),
            Some(PathBuf::from("C:\\Users\\u\\AppData\\Roaming\\herdr"))
        );
        // A bare filename has no directory to anchor the lock to.
        assert_eq!(session_lock_root("herdr.sock"), None);
    }

    #[test]
    fn first_acquire_wins_and_second_is_rejected() {
        let dir = temp_state();
        assert_eq!(acquire(&dir, "s1"), InstanceState::Acquired);
        // The same process re-acquiring is still "already running" —
        // the owner check is by liveness, and we are alive.
        match acquire(&dir, "s1") {
            InstanceState::AlreadyRunning(pid) => assert_eq!(pid, std::process::id()),
            other => panic!("expected AlreadyRunning, got {other:?}"),
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn different_sessions_do_not_block_each_other() {
        let dir = temp_state();
        assert_eq!(acquire(&dir, "s1"), InstanceState::Acquired);
        assert_eq!(acquire(&dir, "s2"), InstanceState::Acquired);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_stale_lock_is_taken_over() {
        let dir = temp_state();
        let path = lock_path(&dir, "s1");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        // A pid that is very unlikely to be alive (and if it is, the
        // test still passes: the assertion below is about takeover only
        // when the owner is not alive).
        fs::write(&path, "4294967294").unwrap();
        assert!(!process_alive(4294967294));
        assert_eq!(acquire(&dir, "s1"), InstanceState::Acquired);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn release_only_removes_our_own_lock() {
        let dir = temp_state();
        assert_eq!(acquire(&dir, "s1"), InstanceState::Acquired);
        // Pretend another process owns it now.
        let path = lock_path(&dir, "s1");
        fs::write(&path, "4294967294").unwrap();
        release(&dir, "s1");
        assert!(path.exists(), "release must not remove another owner's lock");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn session_names_cannot_escape_the_state_dir() {
        let dir = temp_state();
        let path = lock_path(&dir, "../../etc/passwd");
        assert!(path.starts_with(dir.join("locks")));
        let _ = fs::remove_dir_all(&dir);
    }
}
