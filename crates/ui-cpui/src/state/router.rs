//! Hash router — port of `src/shell/nav/router.ts` (issue #83/#84;
//! CPUI leg for #1004, parent #940).
//!
//! Electron keeps routes in `window.location.hash` (`#/w/<machine>/
//! <workspaceId>`, `#/settings/<section>`) with a small entry stack for
//! back/forward. The CPUI host has no browser URL, so the router owns
//! the hash string internally; `hash_changed` remains for hosts/tests
//! that do observe an external hash source.
//!
//! Semantics preserved verbatim: route parse rules (incl. the legacy
//! single-segment `#/w/<workspaceId>` = local machine), the entry-stack
//! back/forward model, emit-only-on-change, `lastMainHash` for
//! `close_settings`, and the `noteNavigate` diag hook (wired through
//! [`Router::set_nav_hook`] instead of `diagProbe`).

use std::collections::VecDeque;

/// Route value space — see `router.ts` `ShellRoute`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShellRoute {
    Workspace {
        machine: Option<String>,
        workspace_id: Option<String>,
    },
    Settings { section: Option<String> },
}

impl Default for ShellRoute {
    fn default() -> Self {
        ShellRoute::Workspace {
            machine: None,
            workspace_id: None,
        }
    }
}

impl ShellRoute {
    /// Hash-path rendering for diagnostics — mirrors the Electron
    /// route's canonical `#/w/...` / `#/settings/...` forms.
    pub fn hash(&self) -> String {
        match self {
            ShellRoute::Workspace {
                machine,
                workspace_id,
            } => match (machine, workspace_id) {
                (Some(machine), Some(workspace_id)) => Router::workspace_hash(machine, workspace_id),
                (Some(machine), None) => format!("#/machine/{}", percent_encode(machine)),
                (None, Some(workspace_id)) => format!("#/w/{}", percent_encode(workspace_id)),
                _ => "#/".to_string(),
            },
            ShellRoute::Settings { section } => match section {
                Some(section) => format!("#/settings/{}", section),
                None => "#/settings".to_string(),
            },
        }
    }
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (
                (bytes[i + 1] as char).to_digit(16),
                (bytes[i + 2] as char).to_digit(16),
            ) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

/// `parse` in router.ts.
pub fn parse(hash: &str) -> ShellRoute {
    let path = hash.strip_prefix('#').unwrap_or(hash);
    let path = if path.is_empty() { "/" } else { path };
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    match parts.first().copied() {
        Some("settings") => ShellRoute::Settings {
            section: parts.get(1).map(|s| percent_decode(s)),
        },
        Some("machine") if parts.len() == 2 => ShellRoute::Workspace {
            machine: Some(percent_decode(parts[1])),
            workspace_id: None,
        },
        Some("w") => {
            let rest = &parts[1..];
            if rest.len() >= 2 {
                ShellRoute::Workspace {
                    machine: Some(percent_decode(rest[0])),
                    workspace_id: Some(percent_decode(rest[1])),
                }
            } else {
                ShellRoute::Workspace {
                    machine: None,
                    workspace_id: rest.first().map(|s| percent_decode(s)),
                }
            }
        }
        _ => ShellRoute::Workspace {
            machine: None,
            workspace_id: None,
        },
    }
}

/// The product router. Single-owner state — the `App` reads
/// [`Router::route`] each frame and calls [`Router::navigate`] from
/// actions; there is no listener registry because `App::ui` re-runs on
/// every event.
/// `noteNavigate` hook — the host wires its diag channel here.
type NavHook = Box<dyn FnMut(&str)>;

struct WorkspaceCreateNavigation {
    id: String,
    follow_result: bool,
}

pub struct Router {
    entries: VecDeque<String>,
    index: usize,
    snapshot: ShellRoute,
    current_hash: String,
    last_main_hash: String,
    nav_hook: Option<NavHook>,
    workspace_create: Option<WorkspaceCreateNavigation>,
}

impl Router {
    /// `initRouter` — seeds the stack from the initial hash (`#/`).
    pub fn new(initial_hash: &str) -> Self {
        let hash = if initial_hash.is_empty() {
            "#/".to_string()
        } else {
            initial_hash.to_string()
        };
        let snapshot = parse(&hash);
        let last_main_hash = if snapshot.name_is_workspace() {
            hash.clone()
        } else {
            "#/".to_string()
        };
        let mut entries = VecDeque::new();
        entries.push_back(hash.clone());
        Router {
            entries,
            index: 0,
            snapshot,
            current_hash: hash,
            last_main_hash,
            nav_hook: None,
            workspace_create: None,
        }
    }

    /// Default router — the Electron cold-start route (`#/`).
    pub fn new_default() -> Self {
        Self::new("#/")
    }

    /// Wire the `noteNavigate` diag hook (`diagProbe.pushEvent`).
    pub fn set_nav_hook(&mut self, hook: impl FnMut(&str) + 'static) {
        self.nav_hook = Some(Box::new(hook));
    }

    /// Current route snapshot (`useRoute`/`currentRoute`).
    pub fn route(&self) -> &ShellRoute {
        &self.snapshot
    }

    /// Current hash string (`currentHash`).
    pub fn current_hash(&self) -> &str {
        &self.current_hash
    }

    /// `emit` — recompute the snapshot from `current_hash`, update
    /// `lastMainHash` on workspace routes, fire the nav hook only when
    /// the route actually changed.
    fn emit(&mut self) {
        if let Some(hook) = self.nav_hook.as_mut() {
            hook(&self.current_hash);
        }
        let next = parse(&self.current_hash);
        if next.name_is_workspace() {
            self.last_main_hash = self.current_hash.clone();
        }
        if route_eq(&next, &self.snapshot) {
            return;
        }
        self.snapshot = next;
    }

    /// `navigate` — normalize, push onto the entry stack (truncating
    /// forward entries), update the hash and emit. When the target is
    /// already current, only emit runs (parity with the TS early
    /// return).
    pub fn navigate(&mut self, to: &str) {
        self.workspace_create = None;
        let hash = if to.starts_with('#') {
            to.to_string()
        } else {
            format!("#{}", to)
        };
        if self.current_hash == hash {
            self.emit();
            return;
        }
        while self.entries.len() > self.index + 1 {
            self.entries.pop_back();
        }
        self.entries.push_back(hash.clone());
        self.index = self.entries.len() - 1;
        self.current_hash = hash;
        self.emit();
    }

    /// `onHashChange` — an external hash source (tests, future deep-link
    /// hosts) reports a new hash; the entry stack reconciles exactly
    /// like the TS listener.
    pub fn hash_changed(&mut self, hash: &str) {
        if self.entries.get(self.index).map(String::as_str) == Some(hash) {
            self.current_hash = hash.to_string();
            self.emit();
            return;
        }
        self.workspace_create = None;
        if self.index > 0 && self.entries.get(self.index - 1).map(String::as_str) == Some(hash) {
            self.index -= 1;
        } else if self.index + 1 < self.entries.len()
            && self.entries.get(self.index + 1).map(String::as_str) == Some(hash)
        {
            self.index += 1;
        } else {
            while self.entries.len() > self.index + 1 {
                self.entries.pop_back();
            }
            self.entries.push_back(hash.to_string());
            self.index = self.entries.len() - 1;
        }
        self.current_hash = hash.to_string();
        self.emit();
    }

    /// `canNavigateHistory`.
    pub fn can_navigate_history(&self, direction: HistoryDirection) -> bool {
        match direction {
            HistoryDirection::Back => self.index > 0,
            HistoryDirection::Forward => self.index + 1 < self.entries.len(),
        }
    }

    /// `navigateHistory` — the TS version delegates to
    /// `window.history.back()/forward()` and lets `hashchange` reconcile
    /// the stack; the native host moves the index directly (same
    /// observable result: hash + snapshot update, entry stack stays
    /// consistent).
    pub fn navigate_history(&mut self, direction: HistoryDirection) {
        match direction {
            HistoryDirection::Back if self.index > 0 => self.index -= 1,
            HistoryDirection::Forward if self.index + 1 < self.entries.len() => self.index += 1,
            _ => return,
        }
        self.workspace_create = None;
        self.current_hash = self.entries[self.index].clone();
        self.emit();
    }

    /// `workspaceHash`.
    pub fn workspace_hash(machine: &str, workspace_id: &str) -> String {
        format!(
            "#/w/{}/{}",
            percent_encode(machine),
            percent_encode(workspace_id)
        )
    }

    pub(crate) fn begin_workspace_create(&mut self, machine: &str, request_id: String) {
        self.navigate(&ShellRoute::Workspace {
            machine: Some(machine.to_owned()),
            workspace_id: None,
        }.hash());
        self.workspace_create = Some(WorkspaceCreateNavigation { id: request_id, follow_result: true });
    }

    pub(crate) fn workspace_create_pending(&self) -> bool {
        self.workspace_create.is_some()
    }

    pub(crate) fn detach_workspace_create_navigation(&mut self) {
        if let Some(intent) = self.workspace_create.as_mut() {
            intent.follow_result = false;
        }
    }

    pub(crate) fn settle_workspace_create(&mut self, request_id: &str) -> bool {
        if self.workspace_create.as_ref().is_none_or(|intent| intent.id != request_id) {
            return false;
        }
        self.workspace_create.take().is_some_and(|intent| intent.follow_result)
    }

    /// `settingsHash`.
    pub fn settings_hash(section: Option<&str>) -> String {
        match section {
            Some(section) => format!("#/settings/{}", percent_encode(section)),
            None => "#/settings".to_string(),
        }
    }

    /// `closeSettings` — leaves settings for the workspace route that
    /// opened it.
    pub fn close_settings(&mut self) {
        if self.current_hash.starts_with("#/settings") {
            let target = self.last_main_hash.clone();
            self.navigate(&target);
        }
    }

    /// The workspace route the settings surface overlays (issue
    /// #1605): settings is a route but renders as a modal above the
    /// workspace that opened it, so the shell keeps resolving
    /// machine/workspace from `lastMainHash` while `#/settings` is
    /// current.
    pub fn main_route(&self) -> ShellRoute {
        parse(&self.last_main_hash)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HistoryDirection {
    Back,
    Forward,
}

impl ShellRoute {
    fn name_is_workspace(&self) -> bool {
        matches!(self, ShellRoute::Workspace { .. })
    }
}

fn route_eq(a: &ShellRoute, b: &ShellRoute) -> bool {
    match (a, b) {
        (
            ShellRoute::Workspace {
                machine: m1,
                workspace_id: w1,
            },
            ShellRoute::Workspace {
                machine: m2,
                workspace_id: w2,
            },
        ) => m1 == m2 && w1 == w2,
        (ShellRoute::Settings { section: s1 }, ShellRoute::Settings { section: s2 }) => s1 == s2,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_create_scope_round_trips_and_navigation_releases_ownership() {
        let mut router = Router::new_default();
        router.begin_workspace_create("remote / 1", "request".into());
        assert_eq!(router.current_hash(), "#/machine/remote%20%2F%201");
        assert_eq!(router.route(), &ShellRoute::Workspace {
            machine: Some("remote / 1".into()),
            workspace_id: None,
        });
        let pending = router.current_hash().to_string();
        router.navigate(&Router::settings_hash(None));
        router.close_settings();
        assert_eq!(router.current_hash(), pending);
        assert!(!router.settle_workspace_create("request"));
        assert_eq!(parse("#/w/remote%20%2F%201"), ShellRoute::Workspace {
            machine: None,
            workspace_id: Some("remote / 1".into()),
        });
        router.begin_workspace_create("remote / 1", "new-request".into());
        router.detach_workspace_create_navigation();
        assert!(router.workspace_create_pending());
        assert!(!router.settle_workspace_create("new-request"));
        assert!(!router.workspace_create_pending());
    }

    #[test]
    fn parse_workspace_routes() {
        assert_eq!(
            parse("#/"),
            ShellRoute::Workspace {
                machine: None,
                workspace_id: None
            }
        );
        assert_eq!(
            parse("#/w/ws1"),
            ShellRoute::Workspace {
                machine: None,
                workspace_id: Some("ws1".into())
            }
        );
        assert_eq!(
            parse("#/w/machine%20a/ws%2F1"),
            ShellRoute::Workspace {
                machine: Some("machine a".into()),
                workspace_id: Some("ws/1".into())
            }
        );
        // Extra segments are ignored like the TS `rest[0]/rest[1]` reads.
        assert_eq!(
            parse("#/w/m/w/extra"),
            ShellRoute::Workspace {
                machine: Some("m".into()),
                workspace_id: Some("w".into())
            }
        );
        assert_eq!(
            parse("#/settings"),
            ShellRoute::Settings { section: None }
        );
        assert_eq!(
            parse("#/settings/terminal"),
            ShellRoute::Settings {
                section: Some("terminal".into())
            }
        );
        assert_eq!(
            parse("#/other"),
            ShellRoute::Workspace {
                machine: None,
                workspace_id: None
            }
        );
    }

    #[test]
    fn navigate_builds_entry_stack() {
        let mut r = Router::new_default();
        r.navigate("/w/m/ws1");
        assert_eq!(r.current_hash(), "#/w/m/ws1");
        r.navigate("/settings/terminal");
        assert_eq!(r.current_hash(), "#/settings/terminal");
        assert!(r.can_navigate_history(HistoryDirection::Back));
        assert!(!r.can_navigate_history(HistoryDirection::Forward));
        r.navigate_history(HistoryDirection::Back);
        assert_eq!(r.current_hash(), "#/w/m/ws1");
        assert!(r.can_navigate_history(HistoryDirection::Forward));
        // Navigating after going back truncates the forward entries.
        r.navigate("/w/m/ws2");
        assert!(!r.can_navigate_history(HistoryDirection::Forward));
    }

    #[test]
    fn emit_only_fires_on_route_change() {
        use std::cell::RefCell;
        use std::rc::Rc;
        let navs = Rc::new(RefCell::new(Vec::new()));
        let mut r = Router::new_default();
        let navs2 = navs.clone();
        r.set_nav_hook(move |h| navs2.borrow_mut().push(h.to_string()));
        // Same hash → emit runs (hook fires, per TS noteNavigate) but the
        // snapshot does not change; a different hash updates it.
        let before = r.route().clone();
        r.navigate("#/");
        assert_eq!(r.route(), &before);
        assert_eq!(navs.borrow().len(), 1);
        r.navigate("/settings");
        assert_eq!(r.route(), &ShellRoute::Settings { section: None });
        assert_eq!(navs.borrow().len(), 2);
    }

    #[test]
    fn close_settings_returns_to_last_main() {
        let mut r = Router::new_default();
        r.navigate("/w/m/ws1");
        r.navigate("/settings");
        r.close_settings();
        assert_eq!(r.current_hash(), "#/w/m/ws1");
        assert_eq!(
            r.route(),
            &ShellRoute::Workspace {
                machine: Some("m".into()),
                workspace_id: Some("ws1".into())
            }
        );
    }

    #[test]
    fn workspace_and_settings_hash_helpers() {
        assert_eq!(
            Router::workspace_hash("machine a", "ws/1"),
            "#/w/machine%20a/ws%2F1"
        );
        assert_eq!(Router::settings_hash(Some("git")), "#/settings/git");
        assert_eq!(Router::settings_hash(None), "#/settings");
    }

    #[test]
    fn hash_changed_reconciles_stack() {
        let mut r = Router::new_default();
        r.navigate("/w/m/ws1");
        r.navigate("/w/m/ws2");
        // External back: hash matches entries[index-1].
        r.hash_changed("#/w/m/ws1");
        assert_eq!(r.current_hash(), "#/w/m/ws1");
        assert!(r.can_navigate_history(HistoryDirection::Forward));
    }
}
