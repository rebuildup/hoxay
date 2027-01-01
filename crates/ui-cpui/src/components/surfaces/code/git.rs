//! CPUI port of `GitSurfaceView`/`GitSurfaceFixture` in
//! `src/components/plugins/code/GitSurface.tsx` (issue #939, `git.surface`),
//! driven by the `GitSurfaceFixture` story fixture.
//!
//! The real surface needs the git store + `plugin_call` bridge, so
//! the fixture resolves every `io.*` call spec synchronously:
//! `pending` mounts the real loading branch forever, `error`
//! rejects through `classify_git_error`/`classify_forge_error`, and
//! `result` deserializes into the `git.rs` domain types — the same
//! shapes the TS fixture hands the view. Every section keeps its
//! real gating (`supports`/`supportsMutation` tri-state), grouping,
//! and mutation feedback branches; nothing is stubbed at the render
//! layer.
//!
//! Unlike sibling fixtures whose clicks are evidence-only noops, the
//! git story asserts post-click state (`then.text`: "unstaged all
//! changes", "fetch completed", the PR view), so `GitFixtureState`
//! in `MountCx.git` holds the fixture's `useState` slots — section,
//! file/PR selection, form fields, and per-mutation busy/error/
//! notice — and click handlers mutate it for real. A click resolves
//! state during the same frame the feedback row renders after it,
//! matching the Web leg's settled DOM.
//!
//! Recorded approximations (same class as sibling surfaces):
//! `toLocaleDateString` has no CPUI analogue (`relativeTime` keeps
//! the `just now`/`Nm/Nh/Nd ago` rungs, older dates fall back to the
//! ISO `YYYY-MM-DD` slice); `Textarea` renders the single-line
//! `ui.text_input` surrogate (#952 scope); `Tooltip` trigger/popup
//! collapse to the trigger text; `Select` popups are closed-state
//! only; scroll clipping (`max-h-* overflow-auto`) is not
//! reproduced; `font-mono` maps to the mono face; `truncate`,
//! `flex-wrap` spacing and `Switch` visuals are approximations.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use cpui::accesskit::Role;
use cpui::{CursorIcon, IconName, Key, Place, Sizing, Ui};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};

use super::overlay::{hidden, text as txt, text_center};
use crate::git::{
    self, classify_forge_error, classify_git_error, supports, supports_mutation, CapTriState,
    GitCapability, GitClassified, GitCompareResult, GitDiffResult, GitFileEntry, GitFilesResult,
    GitLogResult, GitPrSummary, GitPrView, GitRemoteResult, GitStatusState,
};
use crate::manifest::Node;
use crate::mount::{render_node, MountCx};

const UI_BADGE: &str = "src/components/ui/feedback/status-badge.tsx";
const UI_SELECT: &str = "src/components/ui/fields/select.tsx";

/* --------------------------- fixture state ---------------------------- */

/// `Section` — the segmented switcher's six tabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Changes,
    Commit,
    History,
    Compare,
    Sync,
    Pr,
}

impl Section {
    fn label(self) -> &'static str {
        match self {
            Self::Changes => "Changes",
            Self::Commit => "Commit",
            Self::History => "History",
            Self::Compare => "Compare",
            Self::Sync => "Sync",
            Self::Pr => "PRs",
        }
    }
    fn from_id(s: &str) -> Self {
        match s {
            "commit" => Self::Commit,
            "history" => Self::History,
            "compare" => Self::Compare,
            "sync" => Self::Sync,
            "pr" => Self::Pr,
            _ => Self::Changes,
        }
    }
    const ALL: [Section; 6] = [
        Self::Changes,
        Self::Commit,
        Self::History,
        Self::Compare,
        Self::Sync,
        Self::Pr,
    ];
}

/// One `useGitMutation` slot: busy/error/notice.
#[derive(Debug, Clone, Default)]
pub struct MutSlot {
    pub busy: bool,
    pub error: Option<String>,
    pub notice: Option<String>,
}

/// Serializable text field — `Rc<RefCell<String>>` like
/// `MountCx.inputs`; fixture inputs start blank.
type Field = Rc<RefCell<String>>;

fn field() -> Field {
    Rc::new(RefCell::new(String::new()))
}

/// Click handler mutating fixture state — the static mount's
/// stand-in for the section components' `onClick` closures.
pub type GitAction = Rc<dyn Fn(&mut GitFixtureState)>;

/// Every `useState` slot the fixture view owns, keyed by the
/// fixture's `component_index` in `MountCx.git`.
#[derive(Debug)]
pub struct GitFixtureState {
    pub pane_id: Option<String>,
    pub status: GitStatusState,
    pub refreshing: bool,
    pub cap: CapTriState,
    pub io: Value,
    pub section: Section,
    pub refresh_key: u64,

    /* changes */
    pub selected: Option<String>,
    pub diff_staged: bool,
    pub changes_mut: MutSlot,

    /* commit */
    pub commit_message: Field,
    pub allow_empty: bool,
    pub commit_mut: MutSlot,

    /* history */
    pub history_more: u64,

    /* compare */
    pub compare_base: Field,
    pub compare_head: Field,

    /* sync */
    pub create_name: Field,
    pub switch_name: Field,
    pub switch_after: bool,
    pub create_mut: MutSlot,
    pub switch_mut: MutSlot,
    pub upstream_ref: Field,
    pub upstream_mut: MutSlot,
    pub fetch_remote: Field,
    pub prune: bool,
    pub fetch_mut: MutSlot,
    pub push_remote: Field,
    pub refspec: Field,
    pub set_upstream: bool,
    pub force_with_lease: bool,
    pub push_mut: MutSlot,

    /* forge */
    pub list_state: String,
    pub head_filter: Field,
    pub repo_input: Field,
    pub selected_pr: Option<f64>,
    pub show_create: bool,
    pub pr_title: Field,
    pub pr_body: Field,
    pub pr_base: Field,
    pub pr_head: Field,
    pub pr_draft: bool,
    pub pr_create_mut: MutSlot,
}

impl GitFixtureState {
    /// `GitSurfaceFixture` props → initial state. Absent `status`
    /// defaults like the TS wrapper (loading for `paneId: null`,
    /// `defaultStatusReport` otherwise); `io` absent = empty spec
    /// (every call falls back to the EMPTY_* constants).
    fn from_props(props: &Value) -> Self {
        let pane_id = match props.get("paneId") {
            None => Some("pane-1".to_string()),
            Some(Value::Null) => None,
            Some(v) => v.as_str().map(str::to_string),
        };
        let status = match props.get("status") {
            Some(v) => serde_json::from_value::<GitStatusState>(v.clone())
                .unwrap_or(GitStatusState::Loading),
            None => match &pane_id {
                None => GitStatusState::Loading,
                Some(pid) => GitStatusState::Ready {
                    status: default_status_report(pid),
                },
            },
        };
        let cap = match props.get("cap") {
            None => CapTriState::Probing,
            Some(Value::Null) => CapTriState::Unavailable,
            Some(v) => CapTriState::Ready(cap_from_fixture(v)),
        };
        GitFixtureState {
            pane_id,
            status,
            refreshing: props
                .get("refreshing")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            cap,
            io: props.get("io").cloned().unwrap_or_else(|| json!({})),
            section: Section::from_id(
                props
                    .get("section")
                    .and_then(Value::as_str)
                    .unwrap_or("changes"),
            ),
            refresh_key: 0,
            selected: None,
            diff_staged: false,
            changes_mut: MutSlot::default(),
            commit_message: field(),
            allow_empty: false,
            commit_mut: MutSlot::default(),
            history_more: 0,
            compare_base: field(),
            compare_head: field(),
            create_name: field(),
            switch_name: field(),
            switch_after: false,
            create_mut: MutSlot::default(),
            switch_mut: MutSlot::default(),
            upstream_ref: field(),
            upstream_mut: MutSlot::default(),
            fetch_remote: field(),
            prune: false,
            fetch_mut: MutSlot::default(),
            push_remote: field(),
            refspec: field(),
            set_upstream: false,
            force_with_lease: false,
            push_mut: MutSlot::default(),
            list_state: "open".to_string(),
            head_filter: field(),
            repo_input: field(),
            selected_pr: None,
            show_create: false,
            pr_title: field(),
            pr_body: field(),
            pr_base: field(),
            pr_head: field(),
            pr_draft: false,
            pr_create_mut: MutSlot::default(),
        }
    }
}

/// `capFromFixture` — arrays normalize into the capability sets;
/// absent keys fall back to the FIXTURE_COMMANDS/MUTATIONS lists.
fn cap_from_fixture(v: &Value) -> GitCapability {
    let names = |key: &str, fallback: &[&str]| -> HashSet<String> {
        match v.get(key).and_then(Value::as_array) {
            Some(arr) => arr
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect(),
            None => fallback.iter().map(|s| s.to_string()).collect(),
        }
    };
    GitCapability {
        contract_ok: v
            .get("contractOk")
            .and_then(Value::as_bool)
            .unwrap_or(true),
        contract: v
            .get("contract")
            .and_then(Value::as_str)
            .unwrap_or("herdr-plugins.git/v1")
            .to_string(),
        commands: names("commands", &["files", "log", "compare", "remote", "pr"]),
        mutation_commands: names(
            "mutationCommands",
            &[
                "stage", "unstage", "commit", "branch", "upstream", "fetch", "push", "pr",
            ],
        ),
        read_only: v
            .get("readOnly")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    }
}

/// `defaultStatusReport` — the fixture's canned ready status.
fn default_status_report(pane_id: &str) -> git::GitStatusReport {
    git::GitStatusReport {
        pane_id: pane_id.to_string(),
        generated_at: None,
        repo: git::GitRepoInfo {
            root: "/repo/hoxay".to_string(),
            git_dir: "/repo/hoxay/.git".to_string(),
            git_common_dir: "/repo/hoxay/.git".to_string(),
            bare: false,
        },
        branch: git::GitBranchInfo {
            name: "main".to_string(),
            detached: false,
            upstream: Some("origin/main".to_string()),
            ahead: Some(2.0),
            behind: Some(0.0),
        },
        changes: git::GitChangesInfo {
            staged: 1.0,
            unstaged: 2.0,
            untracked: 1.0,
            conflicted: 0.0,
        },
        warnings: Vec::new(),
    }
}

/* ------------------------- call resolution ---------------------------- */

/// One `io.*` call spec resolved synchronously — the static mount's
/// stand-in for the fixture's `Promise` (which settles on the next
/// microtask; `pending` never settles).
enum Res<T> {
    Loading,
    Failed(String),
    Ready(T),
}

/// `UNAVAILABLE_LABELS` lookup.
fn unavailable_label(reason: &str) -> &'static str {
    match reason {
        "not_installed" => "git plugin not installed",
        "disabled" => "git plugin disabled",
        "incompatible" => "git contract incompatible",
        "unreachable" => "git host unreachable",
        _ => "git unavailable",
    }
}

/// `REPO_ERROR_LABELS` lookup.
fn repo_error_label(code: &str) -> String {
    let label = match code {
        "not_a_repo" => "not a git repository",
        "bare_repo" => "bare repository (no work tree)",
        "git_missing" => "git not found on the host",
        "pane_not_found" => "pane no longer exists",
        "no_pane_cwd" => "pane has no working directory",
        "timeout" => "git command timed out",
        "usage" => "plugin usage error",
        "git_error" => "git error",
        "gh_missing" => "gh CLI not found on the host",
        "gh_error" => "gh error — check `gh auth status` on the host",
        _ => return format!("git error ({code})"),
    };
    label.to_string()
}

/// `gitErrorText` — classified state → one-line display text.
fn classified_text(c: &GitClassified) -> String {
    match c {
        GitClassified::Unavailable { reason, detail } => {
            let label = unavailable_label(reason.as_str());
            if detail.is_empty() {
                label.to_string()
            } else {
                format!("{label} — {detail}")
            }
        }
        GitClassified::RepoError {
            code, detail, ..
        } => {
            let label = repo_error_label(code);
            if detail.is_empty() {
                label
            } else {
                format!("{label} — {detail}")
            }
        }
    }
}

/// `spec.error` → classified text; `forge` selects
/// `classifyForgeError` (pr reads/writes) over `classifyGitError`.
fn spec_error(spec: &Value, forge: bool) -> Option<String> {
    let err = spec.get("error")?;
    let code = err.get("code").and_then(Value::as_str).unwrap_or("");
    let detail = err.get("detail").and_then(Value::as_str).unwrap_or("");
    let c = if forge {
        classify_forge_error(code, detail, None)
    } else {
        classify_git_error(code, detail, None)
    };
    Some(classified_text(&c))
}

/// Resolve one `io.*` fetch spec into a domain value — absent spec
/// is the EMPTY_* fallback, `pending` loads forever, `error`
/// classifies, `result` deserializes (malformed → default like a
/// parser miss).
fn resolve<T: DeserializeOwned + Default>(spec: Option<&Value>, forge: bool) -> Res<T> {
    let Some(spec) = spec else {
        return Res::Ready(T::default());
    };
    if spec.get("pending").and_then(Value::as_bool) == Some(true) {
        return Res::Loading;
    }
    if spec.get("error").is_some() {
        return Res::Failed(
            spec_error(spec, forge).unwrap_or_else(|| "git error".to_string()),
        );
    }
    let doc = spec.get("result").cloned().unwrap_or(Value::Null);
    match serde_json::from_value::<T>(doc) {
        Ok(v) => Res::Ready(v),
        Err(_) => Res::Ready(T::default()),
    }
}

fn jstr<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(Value::as_str)
}

fn jpaths_len(v: &Value) -> usize {
    v.get("paths")
        .and_then(Value::as_array)
        .map(|a| a.len())
        .unwrap_or(0)
}

/// Run one mutation spec against a slot — mirrors `useGitMutation`:
/// pending → busy forever, error → classified error, result → the
/// notice the TS `action()` closure returns, computed off the
/// merged `{pane_id, repo_root, command, ...extra, ...result}` doc.
fn run_mutation(
    io: &Value,
    pane_id: Option<&str>,
    slot: &mut MutSlot,
    io_key: &str,
    command: &str,
    extra: Value,
    notice: impl Fn(&Value) -> String,
) {
    slot.busy = false;
    slot.error = None;
    slot.notice = None;
    let spec = io.get(io_key).cloned().unwrap_or(Value::Null);
    if spec.get("pending").and_then(Value::as_bool) == Some(true) {
        slot.busy = true;
        return;
    }
    if spec.get("error").is_some() {
        slot.error = spec_error(&spec, false);
        return;
    }
    let mut doc = json!({
        "pane_id": pane_id.unwrap_or_default(),
        "repo_root": Value::Null,
        "command": command,
    });
    if let (Some(d), Value::Object(m)) = (doc.as_object_mut(), &extra) {
        for (k, v) in m {
            d.insert(k.clone(), v.clone());
        }
    }
    if let (Some(d), Some(Value::Object(r))) = (
        doc.as_object_mut(),
        spec.get("result").filter(|v| v.is_object()),
    ) {
        for (k, v) in r {
            d.insert(k.clone(), v.clone());
        }
    }
    slot.notice = Some(notice(&doc));
}

/// Stage/unstage per-path notice — `staged N path(s)`.
fn paths_notice(verb: &'static str) -> impl Fn(&Value) -> String + 'static {
    move |d| {
        let n = jpaths_len(d);
        format!("{verb} {n} path{}", if n == 1 { "" } else { "s" })
    }
}

/* ------------------------------ node helpers -------------------------- */

fn text_node(s: &str) -> Node {
    Node::Text {
        text: s.to_string(),
    }
}

fn component(path: &str, name: &str, props: Value, children: Vec<Node>) -> Node {
    Node::Component {
        component: format!("{path}#{name}"),
        props: Some(props),
        children,
    }
}

fn badge_node(status: &str, label: &str) -> Node {
    component(
        UI_BADGE,
        "StatusBadge",
        json!({ "status": status, "size": "sm" }),
        vec![text_node(label)],
    )
}

/// Closed `Select` — `SelectTrigger` + `SelectValue`; the value text
/// is the trigger's content (select popups are recorded diffs).
fn select_node(value: &str, width: f32) -> Node {
    component(
        UI_SELECT,
        "Select",
        json!({ "value": value }),
        vec![component(
            UI_SELECT,
            "SelectTrigger",
            // Web leg: the trigger carries `aria-label`, but the
            // observed combobox name is the value text — omit the
            // prop so `label_of(children)` resolves identically.
            json!({ "width": width }),
            vec![component(
                UI_SELECT,
                "SelectValue",
                json!({}),
                vec![text_node(value)],
            )],
        )],
    )
}

/* ------------------------------ text sink ----------------------------- */

/// Section-label accumulator — `<section>` accessible names are the
/// DOM `textContent` concatenation; helpers push every painted run.
type Sink = RefCell<String>;

fn push(sn: &Sink, s: &str) {
    sn.borrow_mut().push_str(s);
}

/// Plain text run + sink.
fn ptxt(ui: &mut Ui<'_>, sn: &Sink, s: &str, size: f32, color: cpui::Color) {
    push(sn, s);
    txt(ui, s, size, color);
}

/// `SurfaceNote` — `text-xs` line, muted or destructive.
fn note(ui: &mut Ui<'_>, sn: &Sink, s: &str, error: bool, cx: &MountCx) {
    let color = if error {
        cx.tokens.destructive
    } else {
        cx.tokens.muted_foreground
    };
    ptxt(ui, sn, s, 12.0, color);
}

/// `MutationFeedback` — error (destructive) wins over notice.
fn mutation_feedback(ui: &mut Ui<'_>, sn: &Sink, slot: &MutSlot, cx: &MountCx) {
    if let Some(e) = &slot.error {
        note(ui, sn, e, true, cx);
    } else if let Some(n) = &slot.notice {
        note(ui, sn, n, false, cx);
    }
}

/// `SurfaceEmpty` — centered `py-6` title (+ optional muted desc);
/// the py-8/py-4 variants collapse to the same block (recorded
/// pixel diff on padding only).
fn surface_empty(ui: &mut Ui<'_>, sn: &Sink, title: &str, desc: Option<&str>, cx: &MountCx) {
    push(sn, title);
    if let Some(d) = desc {
        push(sn, d);
    }
    let t = cx.tokens;
    ui.column().w_fill().py(24.0).items_center().children(|ui| {
        // Web `SurfaceEmpty` inherits `text-center` — the run must
        // claim the container width or `Sizing::Fit` shrink-wraps
        // and wrapped lines stay left-aligned.
        text_center(ui, title, 14.0, t.foreground);
        if let Some(d) = desc {
            text_center(ui, d, 12.0, t.muted_foreground);
        }
    });
}

/// `SurfaceLoadingRows` — `role="status"` skeleton block; the
/// sr-only label text joins the section textContent.
fn loading_rows_n(ui: &mut Ui<'_>, sn: &Sink, label: &str, rows: u64, cx: &mut MountCx) {
    push(sn, label);
    super::surface::render_loading_rows(
        ui,
        &json!({ "label": label, "rows": rows }),
        &[],
        cx,
    );
}

/* ------------------------- interactive primitives --------------------- */

#[derive(Clone, Copy, PartialEq)]
enum BtnKind {
    Primary,
    Secondary,
    Ghost,
}

#[derive(Clone, Copy)]
enum BtnSize {
    Xs,
    Sm,
}

/// `Button` — T3 button chrome per size/variant with a full-size
/// semantic canvas (click + Space/Enter). `acc` is the accessible
/// name (aria-label wins over child text like the Web leg);
/// `sn` collects the visible text for section labels.
#[allow(clippy::too_many_arguments)]
fn btn(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    st: &Rc<RefCell<GitFixtureState>>,
    sn: Option<&Sink>,
    label: &str,
    acc: &str,
    kind: BtnKind,
    size: BtnSize,
    disabled: bool,
    icon: Option<(IconName, f32)>,
    action: Option<GitAction>,
) {
    let t = cx.tokens;
    // button.rs size_spec rungs: xs h24 px7 font12 gap4, sm h28
    // px9 font14 gap6, icon-xs 24×24 square.
    let (h, px, font, gap) = match size {
        BtnSize::Xs => (24.0, 7.0, 12.0, 4.0),
        BtnSize::Sm => (28.0, 9.0, 14.0, 6.0),
    };
    // variant_look: primary=default bg/border primary; secondary =
    // bg secondary; ghost = transparent (None). Every Web variant
    // still carries the 1px `border` (border-transparent for
    // secondary/ghost), which occupies layout in the border-box.
    let clear = cpui::Color::hex(0x000000).alpha(0.0);
    let (bg, fg, border) = match kind {
        BtnKind::Primary => (Some(t.primary), t.primary_foreground, t.primary),
        BtnKind::Secondary => (Some(t.secondary), t.secondary_foreground, clear),
        BtnKind::Ghost => (None, t.foreground, clear),
    };
    if let Some(sn) = sn {
        push(sn, label);
    }
    let a11y = if acc.is_empty() { label } else { acc };
    ui.stack().disabled(disabled).children(|ui| {
        let mut row = ui.row().h(h).rounded(8.0).items_center().justify_center().gap(gap).px(px);
        if let Some(bg) = bg {
            row = row.bg(bg);
        }
        row = row.border(1.0, border);
        row = row.hover(move |s| match kind {
            BtnKind::Ghost => s.bg(t.accent),
            BtnKind::Secondary => s.bg(t.secondary.alpha(0.9)),
            BtnKind::Primary => s.bg(t.primary.alpha(0.9)),
        });
        if disabled {
            row = row.opacity(0.64);
        }
        let (_, response) = row.children_with_response(|ui| {
            if let Some((name, sz)) = icon {
                paint_glyph(ui, cx, name, sz, fg);
            }
            if !label.is_empty() {
                // `buttonVariants` base is `font-medium` — the Web leg
                // measures ~1px wider per short label at weight 500.
                super::overlay::text_medium(ui, label, font, fg);
            }
        });
        if !disabled && response.hovered() {
            ui.set_cursor(CursorIcon::Pointer);
        }
        let canvas = ui
            .canvas(Sizing::FILL, Sizing::FILL)
            .rounded(8.0)
            .aria_role(Role::Button)
            .aria_label(a11y.to_string())
            .keys(&[Key::Space, Key::Enter])
            .paint(|_| {});
        let activated = !disabled
            && (canvas.clicked()
                || ui.key_pressed_on(&canvas, Key::Space)
                || ui.key_pressed_on(&canvas, Key::Enter));
        cx.events.push(format!("click:{a11y}"));
        if activated {
            if let Some(a) = action {
                let mut g = st.borrow_mut();
                a(&mut g);
            }
        }
    });
}

/// Painted lucide-class glyph — bumps `assets_icon` like the
/// registered glyph components.
fn paint_glyph(ui: &mut Ui<'_>, cx: &mut MountCx, name: IconName, size: f32, color: cpui::Color) {
    cx.assets_icon += 1;
    let index = cx.component_index;
    let suppressed = cx.drop_asset && cx.asset_drop_index == Some(index);
    // `[&_svg]:-mx-0.5` inside `ui.button` — same canvas
    // shrink as refresh_icon et al.
    let (iw, ih, idx) = super::overlay::icon_canvas_metrics(cx, size);
    ui.canvas(iw, ih).paint(move |p| {
        if suppressed {
            return;
        }
        p.icon(
            name,
            cpui::Rect::new(1.0 + idx, 1.0, size - 2.0, size - 2.0),
            color,
        );
    });
}

/// `Switch size="sm"` — track + knob with `role="switch"`, the
/// hidden-checkbox `textbox` surrogate (Base UI renders one), and
/// the adjacent `Label` text pushed to the section sink.
/// `switch_ctl` activation pair — the fixture state cell plus the
/// click action carried as one unit.
struct SwitchTarget<'a> {
    st: &'a Rc<RefCell<GitFixtureState>>,
    action: GitAction,
}

fn switch_ctl(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    sn: &Sink,
    checked: bool,
    aria: &str,
    text: &str,
    target: SwitchTarget<'_>,
) {
    let SwitchTarget { st, action } = target;
    let t = cx.tokens;
    ui.row().items_center().gap(6.0).children(|ui| {
        ui.stack().children(|ui| {
            let stack = ui
                .row()
                .w(28.0)
                .h(16.0)
                .rounded(9999.0)
                .items_center()
                .when(checked, |r| r.bg(t.primary).justify_end())
                .when(!checked, |r| r.bg(t.input).justify_start());
            let (_, response) = stack.children_with_response(|ui| {
                ui.row()
                    .w(12.0)
                    .h(12.0)
                    .px(2.0)
                    .items_center()
                    .justify_start()
                    .children(|ui| {
                        ui.column()
                            .w(12.0)
                            .h(12.0)
                            .rounded(9999.0)
                            .bg(if checked {
                                t.primary_foreground
                            } else {
                                t.background
                            });
                    });
            });
            if response.hovered() {
                ui.set_cursor(CursorIcon::Pointer);
            }
            let activated = response.clicked();
            cx.events.push(format!("click:{aria}"));
            ui.canvas(Sizing::FILL, Sizing::FILL)
                .aria_role(Role::Switch)
                .aria_label(aria.to_string())
                .aria_value(if checked { "true" } else { "false" })
                .paint(|_| {});
            if activated {
                let mut g = st.borrow_mut();
                action(&mut g);
            }
        });
        ptxt(ui, sn, text, 12.0, t.foreground);
    });
    // Base UI renders a visually-hidden checkbox input per switch —
    // parked at the window origin like `switch.rs`/the Web `sr-only`.
    ui.overlay(Place::At(0.0, 0.0))
        .children(|ui| hidden(ui, Role::TextInput, ""));
}

/// Compact mono text input bound to a fixture field — the Web
/// `<Input size="compact" font="mono">` (h-7, text-xs, mono). A
/// real `ui.text_input` so the `type` action edits it.
fn field_input(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    slot: &Field,
    placeholder: &str,
    aria: &str,
    mono: bool,
) {
    let _ = mono;
    let t = cx.tokens;
    let mut theme = ui.theme();
    theme.control_height_sm = 28.0;
    theme.control_height = 28.0;
    theme.control_height_lg = 28.0;
    theme.font_size_sm = 12.0;
    theme.font_size = 12.0;
    theme.spacing = 9.0 / 1.25;
    theme.radius = 6.0;
    theme.surface = t.background;
    theme.border = t.input;
    theme.border_strong = t.input;
    theme.muted_foreground = t.placeholder;
    theme.disabled_opacity = 0.64;
    // `with_theme`, not `set_theme`: `set_theme` routes through
    // `Context::resolve_theme`'s animated fade, leaving `ctx.theme`
    // blended toward the app theme so the widget paints the wrong
    // surface every frame (same fix as components/input.rs).
    ui.with_theme(theme, |ui| {
        let mut value = slot.borrow_mut();
        {
            let mut el = ui.text_input(&mut value).placeholder(placeholder);
            el = el.aria_label(aria);
            drop(el);
        }
        drop(value);
    });
}

/// `Textarea` — real `ui.textarea` (multiline, 3 rows ≈ the Web
/// `min-h-16`) so the `type` action edits it like the product.
fn area_input(ui: &mut Ui<'_>, cx: &mut MountCx, slot: &Field, placeholder: &str, aria: &str) {
    let t = cx.tokens;
    let mut theme = ui.theme();
    theme.font_size = 12.0;
    theme.control_height = 32.0;
    theme.radius = 6.0;
    theme.surface = t.background;
    theme.border = t.input;
    theme.border_strong = t.input;
    theme.muted_foreground = t.placeholder;
    theme.disabled_opacity = 0.64;
    ui.with_theme(theme, |ui| {
        let mut value = slot.borrow_mut();
        {
            // Web `Textarea` is `min-h-20` overridden by caller `min-h-16`
            // (64px border-box) with `py-1.5`; `multiline(3)` overshoots at
            // 68px, so two rows + a 64px floor reproduces the empty state.
            let mut el = ui
                .textarea(&mut value)
                .placeholder(placeholder)
                .w_fill()
                .multiline(2)
                .min_h(64.0);
            el = el.aria_label(aria);
            drop(el);
        }
        drop(value);
    });
}

/// `ToggleGroup variant="segmented"` — rounded track with `Toggle`
/// items; pressed = background/foreground, unpressed = muted.
/// Emits `group` role + aria-label; items are buttons.
fn seg_group(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    st: &Rc<RefCell<GitFixtureState>>,
    sn: Option<&Sink>,
    aria: &str,
    items: &[(String, bool, GitAction)],
    disabled: bool,
) {
    let t = cx.tokens;
    // Web `ToggleGroup` is inline-flex — shrink-wraps. The column
    // cross-Stretch default would stretch the stack to full width, so
    // opt out with `self_start` (same pattern as overlay.rs).
    ui.stack().self_start().children(|ui| {
        ui.row()
            .p(2.0)
            .gap(2.0)
            .rounded(8.0)
            .bg(t.input.alpha(0.4))
            .items_center()
            .children(|ui| {
                for (label, pressed, action) in items {
                    let fg = if *pressed {
                        t.foreground
                    } else {
                        t.muted_foreground
                    };
                    if let Some(sn) = sn {
                        push(sn, label);
                    }
                    ui.stack().children(|ui| {
                        let stack = ui
                            .row()
                            .h(24.0)
                            .px(10.0)
                            .items_center()
                            .justify_center()
                            .rounded(6.0)
                            .when(*pressed, |r| r.bg(t.background))
                            .when(disabled, |r| r.opacity(0.64));
                        let (_, response) = stack.children_with_response(|ui| {
                            // Toggle base class is `font-medium`; like
                            // toggle.rs's size_metrics, `text-xs` loses
                            // the cascade to base `sm:text-sm` at the
                            // 1440px viewport — Web renders 14px.
                            super::overlay::text_medium(ui, label, 14.0, fg);
                        });
                        if !disabled && response.hovered() {
                            ui.set_cursor(CursorIcon::Pointer);
                        }
                        let activated = !disabled && response.clicked();
                        cx.events.push(format!("click:{label}"));
                        ui.canvas(Sizing::FILL, Sizing::FILL)
                            .aria_role(Role::Button)
                            .aria_label(label.clone())
                            .paint(|_| {});
                        if activated {
                            let mut g = st.borrow_mut();
                            action(&mut g);
                        }
                    });
                }
            });
        ui.canvas(Sizing::FILL, Sizing::FILL)
            .aria_role(Role::Group)
            .aria_label(aria.to_string())
            .paint(|_| {});
    });
}

/// Icon-only ghost `icon-xs` button (24×24) — RefreshIcon /
/// Chevron / Arrow glyphs with an aria-label. `refreshing` swaps
/// the glyph for the spinner stand-in (recorded animation diff).
#[allow(clippy::too_many_arguments)]
fn icon_btn(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    st: &Rc<RefCell<GitFixtureState>>,
    acc: &str,
    icon: IconName,
    disabled: bool,
    refreshing: bool,
    action: Option<GitAction>,
) {
    let t = cx.tokens;
    ui.stack().children(|ui| {
        let stack = ui
            .row()
            .w(24.0)
            .h(24.0)
            .items_center()
            .justify_center()
            .rounded(6.0);
        let (_, response) = stack.children_with_response(|ui| {
            paint_glyph(
                ui,
                cx,
                if refreshing { IconName::Loader } else { icon },
                14.0,
                t.foreground,
            );
        });
        if !disabled && response.hovered() {
            ui.set_cursor(CursorIcon::Pointer);
        }
        let activated = !disabled && response.clicked();
        cx.events.push(format!("click:{acc}"));
        ui.canvas(Sizing::FILL, Sizing::FILL)
            .aria_role(Role::Button)
            .aria_label(acc.to_string())
            .paint(|_| {});
        if activated {
            if let Some(a) = action {
                let mut g = st.borrow_mut();
                a(&mut g);
            }
        }
    });
}

/// Composite row button — `button` role with the concatenated
/// textContent accessible name, `bg-accent` when selected.
#[allow(clippy::too_many_arguments)]
fn row_btn(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    st: &Rc<RefCell<GitFixtureState>>,
    acc: &str,
    selected: bool,
    action: GitAction,
    build: impl FnOnce(&mut Ui<'_>, &mut MountCx),
) {
    let t = cx.tokens;
    ui.stack().w_fill().min_w(0.0).children(|ui| {
        let stack = ui
            .row()
            .w_fill()
            .min_w(0.0)
            .items_center()
            .gap(6.0)
            .rounded(4.0)
            .px(6.0)
            .py(4.0)
            .when(selected, |r| r.bg(t.accent));
        let (_, response) = stack.children_with_response(|ui| {
            build(ui, &mut *cx);
        });
        if response.hovered() {
            ui.set_cursor(CursorIcon::Pointer);
        }
        let activated = response.clicked();
        cx.events.push(format!("click:{acc}"));
        ui.canvas(Sizing::FILL, Sizing::FILL)
            .aria_role(Role::Button)
            .aria_label(acc.to_string())
            .paint(|_| {});
        if activated {
            let mut g = st.borrow_mut();
            action(&mut g);
        }
    });
}

/* --------------------------- section pieces --------------------------- */

const UNSUPPORTED_TEXT: &str = "not supported by this plugin version";
const CAP_CHECKING: &str = "checking plugin capabilities…";

/// `supports`/`supportsMutation` over the tri-state — probing →
/// `None`, unavailable → `Some(false)`, ready → the set probe.
fn sup(cap: &CapTriState, command: &str) -> Option<bool> {
    match cap {
        CapTriState::Probing => None,
        CapTriState::Unavailable => Some(false),
        CapTriState::Ready(c) => supports(Some(c), command),
    }
}
fn sup_mut(cap: &CapTriState, command: &str) -> Option<bool> {
    match cap {
        CapTriState::Probing => None,
        CapTriState::Unavailable => Some(false),
        CapTriState::Ready(c) => supports_mutation(Some(c), command),
    }
}

/// `CapabilityGate` — unavailable / probing / unsupported notes.
fn capability_gate(
    ui: &mut Ui<'_>,
    sn: &Sink,
    cap: &CapTriState,
    supported: Option<bool>,
    cx: &MountCx,
) {
    if matches!(cap, CapTriState::Unavailable) {
        note(ui, sn, "git plugin unavailable", false, cx);
        return;
    }
    match supported {
        None => note(ui, sn, CAP_CHECKING, false, cx),
        Some(false) => note(ui, sn, UNSUPPORTED_TEXT, false, cx),
        Some(true) => {}
    }
}

/// `details_section` header inputs — `(title, count, description)`
/// carried as one unit so the helper stays under the argument limit.
struct SectionHead<'a> {
    title: &'a str,
    count: Option<usize>,
    description: Option<String>,
}

/// `SurfaceDetailsSection` — `<section>` (role + textContent label)
/// with hairline+`pt-3` except `first`, `min-h-8` header row (h3
/// title+count heading, right-side actions), optional muted
/// description, then the body. The section label collects every
/// descendant text run via the sink during build.
fn details_section<A, B>(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    first: bool,
    head: SectionHead<'_>,
    actions: A,
    build: B,
) where
    A: FnOnce(&mut Ui<'_>, &mut MountCx),
    B: FnOnce(&mut Ui<'_>, &Sink, &mut MountCx),
{
    let SectionHead {
        title,
        count,
        description,
    } = head;
    let sn = Sink::default();
    push(&sn, title);
    if let Some(n) = count {
        push(&sn, &n.to_string());
    }
    ui.column().w_fill().children(|ui| {
        if !first {
            ui.row().w_fill().h(1.0).bg(cx.tokens.border.alpha(0.6));
        }
        ui.column()
            .w_fill()
            .gap(8.0)
            .when(!first, |c| c.pt(12.0))
            .children(|ui| {
                ui.row()
                    .w_fill()
                    .min_h(32.0)
                    .items_center()
                    .justify_between()
                    .gap(8.0)
                    .children(|ui| {
                        ui.row()
                            .items_baseline()
                            .gap(6.0)
                            .min_w(0.0)
                            .children(|ui| {
                                let hlabel = match count {
                                    Some(n) => format!("{title}{n}"),
                                    None => title.to_string(),
                                };
                                ui.stack().children(|ui| {
                                    ui.row()
                                        .items_baseline()
                                        .gap(6.0)
                                        .children(|ui| {
                                            // `text-2xs font-medium` title,
                                            // regular tabular count.
                                            super::overlay::text_medium(
                                                ui,
                                                title,
                                                11.0,
                                                cx.tokens.muted_foreground,
                                            );
                                            if let Some(n) = count {
                                                txt(
                                                    ui,
                                                    &n.to_string(),
                                                    11.0,
                                                    cx.tokens.muted_foreground,
                                                );
                                            }
                                        });
                                    ui.canvas(Sizing::FILL, Sizing::FILL)
                                        .aria_role(Role::Heading)
                                        .aria_label(hlabel)
                                        .paint(|_| {});
                                });
                            });
                        ui.row()
                            .items_center()
                            .gap(4.0)
                            .children(|ui| {
                                actions(ui, cx);
                            });
                    });
                if let Some(d) = &description {
                    ptxt(ui, &sn, d, 12.0, cx.tokens.muted_foreground);
                }
                build(ui, &sn, cx);
            });
        let section_label = sn.borrow().clone();
        ui.canvas(Sizing::FILL, Sizing::FILL)
            .aria_role(Role::Section)
            .aria_label(section_label)
            .paint(|_| {});
    });
}

/// `SurfaceGroupHeader` — `h-8 px-1` row: medium title + count,
/// accessory right. Plain divs on the Web leg (no role).
fn group_header(
    ui: &mut Ui<'_>,
    sn: &Sink,
    title: &str,
    count: Option<usize>,
    cx: &MountCx,
) {
    let t = cx.tokens;
    ui.row()
        .w_fill()
        .h(32.0)
        .px(4.0)
        .items_center()
        .gap(4.0)
        .children(|ui| {
            ptxt(ui, sn, title, 12.0, t.foreground);
            if let Some(n) = count {
                ptxt(ui, sn, &n.to_string(), 12.0, t.muted_foreground);
            }
        });
}

/// `relativeTime` — `just now`/`Nm ago`/`Nh ago`/`Nd ago`, else the
/// ISO `YYYY-MM-DD` slice (`toLocaleDateString` approximation).
fn relative_time(iso: Option<&str>) -> String {
    let Some(iso) = iso else { return String::new() };
    let Some(then) = iso_to_epoch_secs(iso) else {
        return String::new();
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let seconds = (now - then).max(0);
    if seconds < 60 {
        return "just now".to_string();
    }
    let minutes = seconds / 60;
    if minutes < 60 {
        return format!("{minutes}m ago");
    }
    let hours = minutes / 60;
    if hours < 24 {
        return format!("{hours}h ago");
    }
    let days = hours / 24;
    if days < 30 {
        return format!("{days}d ago");
    }
    iso.get(..10).unwrap_or(iso).to_string()
}

/// Minimal ISO-8601 → epoch seconds (UTC). None on malformed input
/// like `Date.parse` → NaN.
fn iso_to_epoch_secs(iso: &str) -> Option<i64> {
    let b = iso.as_bytes();
    if b.len() < 19 || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' {
        return None;
    }
    let num = |i: usize, n: usize| -> Option<i64> { iso.get(i..i + n)?.parse::<i64>().ok() };
    let (y, mo, d) = (num(0, 4)?, num(5, 2)?, num(8, 2)?);
    let (h, mi, s) = (num(11, 2)?, num(14, 2)?, num(17, 2)?);
    let y = if mo <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (mo + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    Some(days * 86400 + h * 3600 + mi * 60 + s)
}

/* ------------------------------ StatusBody ---------------------------- */

/// `StatusBody` — the Repository section's status content.
fn status_body(ui: &mut Ui<'_>, sn: &Sink, state: &GitStatusState, cx: &mut MountCx) {
    match state {
        GitStatusState::Loading => loading_rows_n(ui, sn, "Loading git status", 2, cx),
        GitStatusState::Unavailable { reason, detail } => {
            let label = unavailable_label(reason);
            let s = if detail.is_empty() {
                label.to_string()
            } else {
                format!("{label} — {detail}")
            };
            note(ui, sn, &s, false, cx);
        }
        GitStatusState::RepoError { code, detail, .. } => {
            let label = repo_error_label(code);
            let s = if detail.is_empty() {
                label
            } else {
                format!("{label} — {detail}")
            };
            note(ui, sn, &s, true, cx);
        }
        GitStatusState::Ready { status } => {
            let t = cx.tokens;
            let branch = &status.branch;
            let changes = &status.changes;
            let total = changes.staged + changes.unstaged + changes.untracked + changes.conflicted;
            // `${ahead ?? 0} ahead / ${behind ?? 0} behind ${upstream}`
            // when upstream set and either count present; upstream
            // alone when both counts are null.
            let ahead_behind = match &branch.upstream {
                Some(up) => {
                    if branch.ahead.is_none() && branch.behind.is_none() {
                        Some(up.clone())
                    } else {
                        Some(format!(
                            "{} ahead / {} behind {}",
                            branch.ahead.unwrap_or(0.0) as i64,
                            branch.behind.unwrap_or(0.0) as i64,
                            up
                        ))
                    }
                }
                None => None,
            };
            let linked = !status.repo.git_common_dir.is_empty()
                && !status.repo.git_dir.is_empty()
                && status.repo.git_dir != status.repo.git_common_dir;
            ui.column().w_fill().gap(8.0).text_size(12.0).children(|ui| {
                ui.row().items_center().gap(8.0).children(|ui| {
                    // font-mono font-medium approximated by the run.
                    ptxt(ui, sn, &branch.name, 12.0, t.foreground);
                    if branch.detached {
                        ui.row()
                            .px(4.0)
                            .py(2.0)
                            .rounded(2.0)
                            .bg(t.muted)
                            .children(|ui| {
                                ptxt(ui, sn, "detached", 10.0, t.muted_foreground);
                            });
                    }
                });
                if let Some(ab) = &ahead_behind {
                    ptxt(ui, sn, ab, 12.0, t.muted_foreground);
                }
                ui.row().flex_wrap().gap_x(12.0).gap_y(4.0).children(|ui| {
                    ptxt(ui, sn, &format!("{} changed", total as i64), 12.0, t.muted_foreground);
                    if changes.staged > 0.0 {
                        ptxt(ui, sn, &format!("{} staged", changes.staged as i64), 12.0, t.muted_foreground);
                    }
                    if changes.unstaged > 0.0 {
                        ptxt(ui, sn, &format!("{} unstaged", changes.unstaged as i64), 12.0, t.muted_foreground);
                    }
                    if changes.untracked > 0.0 {
                        ptxt(ui, sn, &format!("{} untracked", changes.untracked as i64), 12.0, t.muted_foreground);
                    }
                    if changes.conflicted > 0.0 {
                        ptxt(ui, sn, &format!("{} conflicted", changes.conflicted as i64), 12.0, t.destructive);
                    }
                });
                // Tooltip trigger collapses to its text (popup recorded).
                ptxt(
                    ui,
                    sn,
                    &format!(
                        "{}{}",
                        status.repo.root,
                        if linked { " · linked worktree" } else { "" }
                    ),
                    10.0,
                    t.muted_foreground,
                );
                for w in &status.warnings {
                    ptxt(ui, sn, w, 10.0, t.muted_foreground);
                }
            });
        }
    }
}

/* ------------------------------ Changes ------------------------------- */

#[derive(Clone, Copy, PartialEq, Eq)]
enum FileGroup {
    Staged,
    Unstaged,
    Untracked,
    Conflicted,
}

const GROUP_ORDER: [FileGroup; 4] = [
    FileGroup::Staged,
    FileGroup::Unstaged,
    FileGroup::Untracked,
    FileGroup::Conflicted,
];

fn group_label(g: FileGroup) -> &'static str {
    match g {
        FileGroup::Staged => "Staged",
        FileGroup::Unstaged => "Unstaged",
        FileGroup::Untracked => "Untracked",
        FileGroup::Conflicted => "Conflicted",
    }
}

fn group_of(entry: &GitFileEntry) -> Option<FileGroup> {
    if entry.kind == "conflicted" {
        return Some(FileGroup::Conflicted);
    }
    if entry.kind == "untracked" || entry.kind == "ignored" {
        return Some(FileGroup::Untracked);
    }
    if entry.staged {
        return Some(FileGroup::Staged);
    }
    if entry.unstaged {
        return Some(FileGroup::Unstaged);
    }
    None
}

/// `statusLetters` — index/worktree letters or the kind fallback.
fn status_letters(entry: &GitFileEntry) -> String {
    let index = entry.index.as_deref().unwrap_or("");
    let worktree = entry.worktree.as_deref().unwrap_or("");
    if index.is_empty() && worktree.is_empty() {
        return match entry.kind.as_str() {
            "untracked" => "?".to_string(),
            "conflicted" => "U".to_string(),
            "added" => "A".to_string(),
            "deleted" => "D".to_string(),
            "renamed" => "R".to_string(),
            "copied" => "C".to_string(),
            _ => "M".to_string(),
        };
    }
    let s = format!("{index}{worktree}");
    let trimmed = s.trim_end();
    if trimmed.is_empty() {
        "M".to_string()
    } else {
        trimmed.to_string()
    }
}

/// `fileLabel` — `old → new` for renamed/copied entries.
fn file_label(entry: &GitFileEntry) -> String {
    if (entry.kind == "renamed" || entry.kind == "copied") && entry.old_path.is_some() {
        return format!("{} → {}", entry.old_path.as_deref().unwrap(), entry.path);
    }
    entry.path.clone()
}

/// `ChangesSection` — two-column grid: file groups + scope toggle |
/// diff body. The grid is approximated as a 50/50 row split
/// (`sm:grid-cols-2` has no responsive channel; recorded pixel
/// diff on narrow viewports).
fn changes_section(ui: &mut Ui<'_>, cx: &mut MountCx, st: &Rc<RefCell<GitFixtureState>>) {
    let sn = Sink::default();
    let (cap, io, mut_slot, selected, diff_staged) = {
        let g = st.borrow();
        (
            g.cap.clone(),
            g.io.clone(),
            g.changes_mut.clone(),
            g.selected.clone(),
            g.diff_staged,
        )
    };
    let supported = sup(&cap, "files");
    let can_stage = sup_mut(&cap, "stage");
    let can_unstage = sup_mut(&cap, "unstage");

    if matches!(cap, CapTriState::Unavailable) || supported.is_none() || supported == Some(false) {
        capability_gate(ui, &sn, &cap, supported, cx);
        return;
    }
    let files_res = resolve::<GitFilesResult>(io.get("files"), false);
    let files = match files_res {
        Res::Loading => {
            loading_rows_n(ui, &sn, "Loading changed files", 5, cx);
            return;
        }
        Res::Failed(e) => {
            note(ui, &sn, &format!("files unavailable: {e}"), true, cx);
            return;
        }
        Res::Ready(f) => f,
    };
    if files.files.is_empty() {
        surface_empty(ui, &sn, "No changes", None, cx);
        return;
    }
    let diff_res = resolve::<GitDiffResult>(io.get("diff"), false);

    let mut groups: [Vec<GitFileEntry>; 4] = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
    for entry in &files.files {
        if let Some(g) = group_of(entry) {
            groups[g as usize].push(entry.clone());
        }
    }

    ui.row().w_fill().gap(16.0).children(|ui| {
        ui.column().w_fill().w_fill().min_w(0.0).gap(8.0).children(|ui| {
            if can_stage == Some(true) || can_unstage == Some(true) {
                ui.row().flex_wrap().items_center().gap(4.0).children(|ui| {
                    if can_stage == Some(true) {
                        btn(
                            ui, cx, st, None, "Stage all", "", BtnKind::Secondary, BtnSize::Xs,
                            mut_slot.busy, None,
                            Some(Rc::new(|g: &mut GitFixtureState| {
                                run_mutation(&g.io, g.pane_id.as_deref(), &mut g.changes_mut, "stage", "stage",
                                    json!({"all": true}),
                                    |_| "staged all changes".to_string());
                            })),
                        );
                    }
                    if can_unstage == Some(true) {
                        btn(
                            ui, cx, st, None, "Unstage all", "", BtnKind::Secondary, BtnSize::Xs,
                            mut_slot.busy, None,
                            Some(Rc::new(|g: &mut GitFixtureState| {
                                run_mutation(&g.io, g.pane_id.as_deref(), &mut g.changes_mut, "unstage", "unstage",
                                    json!({"all": true}),
                                    |_| "unstaged all changes".to_string());
                            })),
                        );
                    }
                });
            }
            mutation_feedback(ui, &sn, &mut_slot, cx);
            ui.column().w_fill().max_h(320.0).gap(4.0).children(|ui| {
                for (gi, group) in GROUP_ORDER.iter().enumerate() {
                    let entries = &groups[gi];
                    if entries.is_empty() {
                        continue;
                    }
                    let group_paths: Vec<String> =
                        entries.iter().map(|e| e.path.clone()).collect();
                    let group_stage = *group != FileGroup::Conflicted
                        && *group != FileGroup::Staged
                        && can_stage == Some(true);
                    let group_unstage = *group == FileGroup::Staged && can_unstage == Some(true);
                    ui.column().w_fill().gap(2.0).children(|ui| {
                        // Group header + icon actions.
                        ui.row().w_fill().h(32.0).px(4.0).items_center().gap(4.0).children(|ui| {
                            ptxt(ui, &sn, group_label(*group), 12.0, cx.tokens.foreground);
                            ptxt(ui, &sn, &entries.len().to_string(), 12.0, cx.tokens.muted_foreground);
                            ui.row().w_fill().justify_end().items_center().gap(4.0).children(|ui| {
                                if group_stage {
                                    let label = format!(
                                        "Stage all {} changes",
                                        group_label(*group).to_lowercase()
                                    );
                                    let paths = group_paths.clone();
                                    icon_btn(
                                        ui, cx, st, &label, IconName::ArrowDown, mut_slot.busy,
                                        false,
                                        Some(Rc::new(move |g: &mut GitFixtureState| {
                                            run_mutation(&g.io, g.pane_id.as_deref(), &mut g.changes_mut, "stage", "stage",
                                                json!({"paths": paths}),
                                                paths_notice("staged"));
                                        })),
                                    );
                                }
                                if group_unstage {
                                    let label = format!(
                                        "Unstage all {} changes",
                                        group_label(*group).to_lowercase()
                                    );
                                    let paths = group_paths.clone();
                                    icon_btn(
                                        ui, cx, st, &label, IconName::ArrowUp, mut_slot.busy,
                                        false,
                                        Some(Rc::new(move |g: &mut GitFixtureState| {
                                            run_mutation(&g.io, g.pane_id.as_deref(), &mut g.changes_mut, "unstage", "unstage",
                                                json!({"paths": paths}),
                                                paths_notice("unstaged"));
                                        })),
                                    );
                                }
                            });
                        });
                        for entry in entries {
                            let is_selected = selected.as_deref() == Some(entry.path.as_str());
                            let file_can_stage = entry.kind != "conflicted"
                                && (!entry.staged || entry.unstaged);
                            let file_can_unstage = entry.staged && entry.kind != "conflicted";
                            let letters = status_letters(entry);
                            let flabel = file_label(entry);
                            let mut acc = format!("{letters}{flabel}");
                            if entry.binary == Some(true) {
                                acc.push_str("binary");
                            }
                            let path = entry.path.clone();
                            let group_is_staged = *group == FileGroup::Staged;
                            let group_is_unstaged = *group == FileGroup::Unstaged;
                            let binary = entry.binary == Some(true);
                            ui.row().w_fill().items_center().gap(4.0).children(|ui| {
                                row_btn(
                                    ui, cx, st, &acc, is_selected,
                                    Rc::new(move |g: &mut GitFixtureState| {
                                        g.selected = if g.selected.as_deref()
                                            == Some(path.as_str())
                                        {
                                            None
                                        } else {
                                            Some(path.clone())
                                        };
                                        if group_is_staged {
                                            g.diff_staged = true;
                                        } else if group_is_unstaged {
                                            g.diff_staged = false;
                                        }
                                    }),
                                    |ui, cx| {
                                        let t = cx.tokens;
                                        txt(ui, &letters, 10.0, t.muted_foreground);
                                        ui.row().w_fill().min_w(0.0).children(|ui| {
                                            txt(ui, &flabel, 12.0, t.foreground);
                                        });
                                        if binary {
                                            render_node(
                                                ui,
                                                &badge_node("neutral", "binary"),
                                                cx,
                                                false,
                                            );
                                        }
                                    },
                                );
                                if file_can_stage && can_stage == Some(true) {
                                    let p = entry.path.clone();
                                    btn(
                                        ui, cx, st, None, "Stage", "", BtnKind::Ghost,
                                        BtnSize::Xs, mut_slot.busy, None,
                                        Some(Rc::new(move |g: &mut GitFixtureState| {
                                            run_mutation(&g.io, g.pane_id.as_deref(), &mut g.changes_mut, "stage", "stage",
                                                json!({"paths": [p]}),
                                                paths_notice("staged"));
                                        })),
                                    );
                                }
                                if file_can_unstage && can_unstage == Some(true) {
                                    let p = entry.path.clone();
                                    btn(
                                        ui, cx, st, None, "Unstage", "", BtnKind::Ghost,
                                        BtnSize::Xs, mut_slot.busy, None,
                                        Some(Rc::new(move |g: &mut GitFixtureState| {
                                            run_mutation(&g.io, g.pane_id.as_deref(), &mut g.changes_mut, "unstage", "unstage",
                                                json!({"paths": [p]}),
                                                paths_notice("unstaged"));
                                        })),
                                    );
                                }
                            });
                        }
                    });
                }
            });
            // Diff scope segmented toggle.
            let scope = match (&selected, diff_staged) {
                (None, _) => 0usize,
                (Some(_), false) => 1,
                (Some(_), true) => 2,
            };
            let labels = ["all", "unstaged", "staged"];
            let texts = ["All files", "Unstaged", "Staged"];
            let items: Vec<(String, bool, GitAction)> = (0..3)
                .map(|i| {
                    let key = labels[i].to_string();
                    (
                        texts[i].to_string(),
                        scope == i,
                        Rc::new(move |g: &mut GitFixtureState| match key.as_str() {
                            "all" => g.selected = None,
                            "staged" => g.diff_staged = true,
                            "unstaged" => g.diff_staged = false,
                            _ => {}
                        }) as GitAction,
                    )
                })
                .collect();
            seg_group(ui, cx, st, None, "Diff scope", &items, false);
        });
        ui.column().w_fill().w_fill().min_w(0.0).gap(4.0).children(|ui| {
            diff_body(ui, cx, &diff_res, &selected, diff_staged, Some(320.0));
        });
    });
}

/// `DiffBody` — loading/error/empty/pre diff for the selected scope.
fn diff_body(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    diff_res: &Res<GitDiffResult>,
    selected: &Option<String>,
    staged: bool,
    height_limit: Option<f32>,
) {
    let sn = Sink::default();
    match diff_res {
        Res::Loading => loading_rows_n(ui, &sn, "Loading diff", 3, cx),
        Res::Failed(e) => note(ui, &sn, &format!("diff unavailable: {e}"), true, cx),
        Res::Ready(result) => {
            if result.text.trim().is_empty() {
                let empty_label = match selected {
                    None => format!("no {} changes", if staged { "staged" } else { "unstaged" }),
                    Some(p) => format!(
                        "no {} changes for {p}",
                        if staged { "staged" } else { "unstaged" }
                    ),
                };
                surface_empty(ui, &sn, &empty_label, None, cx);
            } else {
                ui.column().w_fill().min_w(0.0).gap(4.0).children(|ui| {
                    if result.truncated {
                        note(
                            ui,
                            &sn,
                            &format!(
                                "diff truncated at {} bytes — narrow the scope to see the rest",
                                result.bytes
                            ),
                            false,
                            cx,
                        );
                    }
                    // The story has a fixed box; in the product the scroll
                    // parent must see the full content height.
                    let mut patch = ui.column().w_fill();
                    if let Some(limit) = height_limit {
                        patch = patch.max_h(limit);
                    }
                    patch
                        .rounded(6.0)
                        .border(1.0, cx.tokens.border)
                        .bg(cx.tokens.muted.alpha(0.4))
                        .p(8.0)
                        .children(|ui| {
                            for line in result.text.lines() {
                                txt(ui, line, 10.0, cx.tokens.foreground);
                            }
                        });
                });
            }
        }
    }
}

/* ------------------------------- Commit ------------------------------- */

fn commit_section(ui: &mut Ui<'_>, cx: &mut MountCx, st: &Rc<RefCell<GitFixtureState>>) {
    let sn = Sink::default();
    let (cap, mut_slot, msg_empty) = {
        let g = st.borrow();
        let msg_empty = { let v = g.commit_message.borrow(); v.trim().is_empty() };
        (g.cap.clone(), g.commit_mut.clone(), msg_empty)
    };
    let supported = sup_mut(&cap, "commit");
    if matches!(cap, CapTriState::Unavailable) || supported.is_none() || supported == Some(false) {
        capability_gate(ui, &sn, &cap, supported, cx);
        return;
    }
    // `-m` required; `--allow-empty` never substitutes for a message.
    let can_submit = !mut_slot.busy && !msg_empty;
    ui.column().w_fill().max_w(576.0).gap(8.0).children(|ui| {
        let msg = { st.borrow().commit_message.clone() };
        area_input(ui, cx, &msg, "Commit message", "Commit message");
        ui.row().items_center().gap(8.0).children(|ui| {
            let ae = { st.borrow().allow_empty };
            switch_ctl(ui,cx,&sn,ae,"Allow empty commit","Allow empty commit",
        SwitchTarget {
            st,
            action: Rc::new(|g: &mut GitFixtureState| g.allow_empty = !g.allow_empty),
        });
            ui.row().w_fill().justify_end().children(|ui| {
                let busy = { st.borrow().commit_mut.busy };
                let disabled = !can_submit;
                btn(
                    ui, cx, st, None,
                    if busy { "Committing…" } else { "Commit" },
                    "", BtnKind::Primary, BtnSize::Sm, disabled, None,
                    Some(Rc::new(|g: &mut GitFixtureState| {
                        let message = g.commit_message.borrow().clone();
                        let allow = g.allow_empty;
                        run_mutation(&g.io, g.pane_id.as_deref(), &mut g.commit_mut, "commit", "commit",
                            json!({"messages": [message], "allowEmpty": allow}),
                            |d| {
                                let sha = jstr(d, "sha").unwrap_or("");
                                let short = &sha[..sha.len().min(7)];
                                let summary = jstr(d, "summary").unwrap_or("");
                                if summary.is_empty() {
                                    format!("committed {short}")
                                } else {
                                    format!("{short} {summary}")
                                }
                            });
                    })),
                );
            });
        });
        mutation_feedback(ui, &sn, &mut_slot, cx);
    });
}

/* ------------------------------- History ------------------------------ */

fn history_section(ui: &mut Ui<'_>, cx: &mut MountCx, st: &Rc<RefCell<GitFixtureState>>) {
    let sn = Sink::default();
    let (cap, io, more) = {
        let g = st.borrow();
        (g.cap.clone(), g.io.clone(), g.history_more)
    };
    let supported = sup(&cap, "log");
    if matches!(cap, CapTriState::Unavailable) || supported.is_none() || supported == Some(false) {
        capability_gate(ui, &sn, &cap, supported, cx);
        return;
    }
    let log_res = resolve::<GitLogResult>(io.get("log"), false);
    ui.column().w_fill().gap(8.0).children(|ui| {
        ui.row().items_center().gap(8.0).children(|ui| {
            ui.column().w(80.0).children(|ui| {
                render_node(ui, &select_node("50", 80.0), cx, false);
            });
            if let Res::Ready(log) = &log_res {
                if log.has_more {
                    btn(
                        ui, cx, st, None, "Load more", "", BtnKind::Ghost, BtnSize::Xs,
                        false, None,
                        Some(Rc::new(|g: &mut GitFixtureState| g.history_more += 1)),
                    );
                }
            }
        });
        match &log_res {
            Res::Loading => loading_rows_n(ui, &sn, "Loading history", 5, cx),
            Res::Failed(e) => note(ui, &sn, &format!("history unavailable: {e}"), true, cx),
            Res::Ready(log) => {
                if log.commits.is_empty() && more == 0 {
                    surface_empty(ui, &sn, "No commits", None, cx);
                }
                ui.column().w_fill().max_h(320.0).gap(2.0).children(|ui| {
                    // `loadMore` appends the same fixture page again —
                    // `more` counts extra pages like React state.
                    for _ in 0..=more {
                        for commit in &log.commits {
                            let sha = &commit.sha[..commit.sha.len().min(7)];
                            let rel = relative_time(commit.author.date.as_deref());
                            let mut right = commit.author.name.clone();
                            if !rel.is_empty() {
                                right.push_str(&format!(" · {rel}"));
                            }
                            push(&sn, sha);
                            push(&sn, &commit.subject);
                            push(&sn, &right);
                            ui.row()
                                .w_fill()
                                .items_baseline()
                                .gap(8.0)
                                .rounded(4.0)
                                .px(6.0)
                                .py(4.0)
                                .text_size(12.0)
                                .children(|ui| {
                                    txt(ui, sha, 10.0, cx.tokens.muted_foreground);
                                    ui.row().w_fill().min_w(0.0).children(|ui| {
                                        txt(ui, &commit.subject, 12.0, cx.tokens.foreground);
                                    });
                                    txt(ui, &right, 10.0, cx.tokens.muted_foreground);
                                });
                        }
                    }
                });
            }
        }
    });
}

/* ------------------------------- Compare ------------------------------ */

fn compare_section(ui: &mut Ui<'_>, cx: &mut MountCx, st: &Rc<RefCell<GitFixtureState>>) {
    let sn = Sink::default();
    let (cap, io, base_v, head_v) = {
        let g = st.borrow();
        let base_v = g.compare_base.borrow().clone();
        let head_v = g.compare_head.borrow().clone();
        (g.cap.clone(), g.io.clone(), base_v, head_v)
    };
    let supported = sup(&cap, "compare");
    if matches!(cap, CapTriState::Unavailable) || supported.is_none() || supported == Some(false) {
        capability_gate(ui, &sn, &cap, supported, cx);
        return;
    }
    // Lazy `run()` on mount resolves synchronously here.
    let cmp_res = resolve::<GitCompareResult>(io.get("compare"), false);
    let base_t = base_v.trim().to_string();
    let head_t = head_v.trim().to_string();
    let range = match &cmp_res {
        Res::Ready(r) => format!(
            "{}…{}",
            r.base.as_deref().unwrap_or("…"),
            r.head.as_deref().unwrap_or("…")
        ),
        _ => {
            if !base_t.is_empty() || !head_t.is_empty() {
                format!(
                    "{}…{}",
                    if base_t.is_empty() { "HEAD" } else { base_t.as_str() },
                    if head_t.is_empty() { "HEAD" } else { head_t.as_str() }
                )
            } else {
                "upstream…HEAD".to_string()
            }
        }
    };
    ui.column().w_fill().gap(8.0).children(|ui| {
        ui.row().items_center().gap(6.0).children(|ui| {
            ui.column().w_fill().min_w(0.0).children(|ui| {
                let b = { st.borrow().compare_base.clone() };
                field_input(ui, cx, &b, "base (default: upstream)", "Compare base revision", true);
            });
            ptxt(ui, &sn, "…", 10.0, cx.tokens.muted_foreground);
            ui.column().w_fill().min_w(0.0).children(|ui| {
                let h = { st.borrow().compare_head.clone() };
                field_input(ui, cx, &h, "head (default: HEAD)", "Compare head revision", true);
            });
            btn(
                ui, cx, st, None, "Compare", "", BtnKind::Secondary, BtnSize::Xs,
                false, None, None,
            );
        });
        match &cmp_res {
            Res::Loading => loading_rows_n(ui, &sn, "Comparing revisions", 3, cx),
            Res::Failed(e) => note(ui, &sn, &format!("compare unavailable: {e}"), true, cx),
            Res::Ready(result) => {
                ui.column().w_fill().gap(8.0).children(|ui| {
                    ui.row().flex_wrap().items_center().gap_x(12.0).gap_y(4.0).children(|ui| {
                        ptxt(ui, &sn, &range, 12.0, cx.tokens.muted_foreground);
                        if result.ahead.is_some() || result.behind.is_some() {
                            ptxt(ui, &sn, &format!("{} ahead / {} behind",
                                result.ahead.unwrap_or(0.0) as i64,
                                result.behind.unwrap_or(0.0) as i64),
                                12.0, cx.tokens.muted_foreground);
                        }
                        if let Some(mb) = &result.merge_base {
                            ptxt(ui, &sn, &format!("merge-base {}", &mb[..mb.len().min(7)]),
                                10.0, cx.tokens.muted_foreground);
                        }
                    });
                    if let Some(stat) = &result.stat {
                        if !stat.trim().is_empty() {
                            ui.column().w_fill().max_h(160.0).rounded(6.0)
                                .border(1.0, cx.tokens.border)
                                .bg(cx.tokens.muted.alpha(0.4)).p(8.0)
                                .children(|ui| {
                                    for line in stat.lines() {
                                        txt(ui, line, 10.0, cx.tokens.foreground);
                                    }
                                });
                        }
                    }
                    if !result.files.is_empty() {
                        ui.column().w_fill().max_h(160.0).gap(2.0).children(|ui| {
                            for file in &result.files {
                                let label = match &file.old_path {
                                    Some(o) => format!("{} → {}", o, file.path),
                                    None => file.path.clone(),
                                };
                                push(&sn, &file.status);
                                push(&sn, &label);
                                ui.row().w_fill().items_center().gap(6.0).px(6.0).py(2.0)
                                    .text_size(12.0).children(|ui| {
                                        txt(ui, &file.status, 10.0, cx.tokens.muted_foreground);
                                        ui.row().w_fill().min_w(0.0).children(|ui| {
                                            txt(ui, &label, 12.0, cx.tokens.foreground);
                                        });
                                    });
                            }
                        });
                    }
                    match &result.patch {
                        Some(patch) if !patch.trim().is_empty() => {
                            ui.column().w_fill().gap(4.0).children(|ui| {
                                if result.patch_truncated {
                                    let bytes = result.patch_bytes
                                        .map(|b| format!(" at {} bytes", b as i64))
                                        .unwrap_or_default();
                                    note(ui, &sn, &format!(
                                        "patch truncated{bytes} — narrow the range to see the rest"),
                                        false, cx);
                                }
                                ui.column().w_fill().max_h(288.0).rounded(6.0)
                                    .border(1.0, cx.tokens.border)
                                    .bg(cx.tokens.muted.alpha(0.4)).p(8.0)
                                    .children(|ui| {
                                        for line in patch.lines() {
                                            txt(ui, line, 10.0, cx.tokens.foreground);
                                        }
                                    });
                            });
                        }
                        _ => {
                            if result.files.is_empty() {
                                surface_empty(ui, &sn, "No differences", None, cx);
                            }
                        }
                    }
                });
            }
        }
    });
}

/* --------------------------------- Sync -------------------------------- */

/// `BranchBlock` — create/switch inputs + mutations inside the
/// "Branch" details section.
fn branch_block(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    st: &Rc<RefCell<GitFixtureState>>,
    sn: &Sink,
    current_branch: Option<String>,
) {
    let (create_mut, switch_mut, create_empty, switch_empty) = {
        let g = st.borrow();
        let create_empty = { let v = g.create_name.borrow(); v.trim().is_empty() };
        let switch_empty = { let v = g.switch_name.borrow(); v.trim().is_empty() };
        (
            g.create_mut.clone(),
            g.switch_mut.clone(),
            create_empty,
            switch_empty,
        )
    };
    let busy = create_mut.busy || switch_mut.busy;
    ui.column().w_fill().gap(8.0).children(|ui| {
        ui.row().flex_wrap().items_center().gap(6.0).children(|ui| {
            ui.column().w(176.0).children(|ui| {
                let f = { st.borrow().create_name.clone() };
                field_input(ui, cx, &f, "new branch name", "New branch name", true);
            });
            let sw = { st.borrow().switch_after };
            switch_ctl(ui,cx,sn,sw,"Switch to new branch","switch after create",
        SwitchTarget {
            st,
            action: Rc::new(|g: &mut GitFixtureState| g.switch_after = !g.switch_after),
        });
            btn(
                ui, cx, st, Some(sn), "Create", "", BtnKind::Secondary, BtnSize::Xs,
                busy || create_empty, None,
                Some(Rc::new(|g: &mut GitFixtureState| {
                    let name = g.create_name.borrow().trim().to_string();
                    let switch_after = g.switch_after;
                    run_mutation(&g.io, g.pane_id.as_deref(), &mut g.create_mut, "branchCreate", "branch",
                        json!({"name": name, "switchTo": switch_after}),
                        move |d| {
                            let n = jstr(d, "name").unwrap_or("");
                            let action = jstr(d, "action").unwrap_or("");
                            if action == "create" && switch_after {
                                format!("created {n} (switched)")
                            } else {
                                format!("created {n}")
                            }
                        });
                    if g.create_mut.error.is_none() {
                        *g.create_name.borrow_mut() = String::new();
                    }
                })),
            );
        });
        mutation_feedback(ui, sn, &create_mut, cx);
        ui.row().flex_wrap().items_center().gap(6.0).children(|ui| {
            ui.column().w(176.0).children(|ui| {
                let f = { st.borrow().switch_name.clone() };
                field_input(ui, cx, &f, "branch to switch to", "Branch to switch to", true);
            });
            btn(
                ui, cx, st, Some(sn), "Switch", "", BtnKind::Secondary, BtnSize::Xs,
                busy || switch_empty, None,
                Some(Rc::new(|g: &mut GitFixtureState| {
                    let name = g.switch_name.borrow().trim().to_string();
                    run_mutation(&g.io, g.pane_id.as_deref(), &mut g.switch_mut, "branchSwitch", "branch",
                        json!({"name": name}),
                        |d| format!("switched to {}", jstr(d, "name").unwrap_or("")));
                    if g.switch_mut.error.is_none() {
                        *g.switch_name.borrow_mut() = String::new();
                    }
                })),
            );
        });
        mutation_feedback(ui, sn, &switch_mut, cx);
    });
    let _ = current_branch;
}

/// `UpstreamBlock` — upstream ref input + set mutation.
fn upstream_block(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    st: &Rc<RefCell<GitFixtureState>>,
    sn: &Sink,
) {
    let (mut_slot, ref_empty) = {
        let g = st.borrow();
        let ref_empty = { let v = g.upstream_ref.borrow(); v.trim().is_empty() };
        (g.upstream_mut.clone(), ref_empty)
    };
    ui.column().w_fill().gap(8.0).children(|ui| {
        ui.row().flex_wrap().items_center().gap(6.0).children(|ui| {
            ui.column().w(224.0).children(|ui| {
                let f = { st.borrow().upstream_ref.clone() };
                field_input(ui, cx, &f, "e.g. origin/main", "Upstream ref", true);
            });
            btn(
                ui, cx, st, Some(sn), "Set upstream", "", BtnKind::Secondary, BtnSize::Xs,
                mut_slot.busy || ref_empty, None,
                Some(Rc::new(|g: &mut GitFixtureState| {
                    let r = g.upstream_ref.borrow().trim().to_string();
                    run_mutation(&g.io, g.pane_id.as_deref(), &mut g.upstream_mut, "upstream", "upstream",
                        json!({"upstream": r}),
                        |d| format!("upstream set to {}", jstr(d, "upstream").unwrap_or("")));
                    if g.upstream_mut.error.is_none() {
                        *g.upstream_ref.borrow_mut() = String::new();
                    }
                })),
            );
        });
        mutation_feedback(ui, sn, &mut_slot, cx);
    });
}

/// `RemoteSyncBlock` — remote list + fetch/push mutation rows.
fn remote_sync_block(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    st: &Rc<RefCell<GitFixtureState>>,
    sn: &Sink,
    can_list: bool,
    can_fetch: bool,
    can_push: bool,
) {
    let (remotes_res, fetch_mut, push_mut) = {
        let g = st.borrow();
        let rr = if can_list {
            resolve::<GitRemoteResult>(g.io.get("remote"), false)
        } else {
            Res::Ready(GitRemoteResult::default())
        };
        (rr, g.fetch_mut.clone(), g.push_mut.clone())
    };
    ui.column().w_fill().gap(12.0).children(|ui| {
        if can_list {
            match &remotes_res {
                Res::Loading => loading_rows_n(ui, sn, "Loading remotes", 2, cx),
                Res::Failed(e) => note(ui, sn, &format!("remotes unavailable: {e}"), true, cx),
                Res::Ready(remotes) => {
                    if remotes.remotes.is_empty() {
                        surface_empty(ui, sn, "No remotes configured", None, cx);
                    } else {
                        ui.column().w_fill().max_h(128.0).gap(2.0).children(|ui| {
                            for remote in &remotes.remotes {
                                push(sn, &remote.name);
                                push(sn, &remote.url);
                                if remote.push_url != remote.url {
                                    let s = format!("push: {}", remote.push_url);
                                    push(sn, &s);
                                }
                                ui.row().w_fill().items_baseline().gap(8.0)
                                    .rounded(4.0).px(6.0).py(2.0).text_size(12.0)
                                    .children(|ui| {
                                        txt(ui, &remote.name, 12.0, cx.tokens.foreground);
                                        ui.row().w_fill().min_w(0.0).children(|ui| {
                                            txt(ui, &remote.url, 12.0, cx.tokens.muted_foreground);
                                        });
                                        if remote.push_url != remote.url {
                                            txt(ui, &format!("push: {}", remote.push_url),
                                                10.0, cx.tokens.muted_foreground);
                                        }
                                    });
                            }
                        });
                    }
                }
            }
        }
        if can_fetch {
            ui.column().w_fill().gap(4.0).children(|ui| {
                ui.row().flex_wrap().items_center().gap(6.0).children(|ui| {
                    ui.column().w(160.0).children(|ui| {
                        let f = { st.borrow().fetch_remote.clone() };
                        field_input(ui, cx, &f, "remote (default)", "Fetch remote", true);
                    });
                    let prune = { st.borrow().prune };
                    switch_ctl(ui,cx,sn,prune,"Prune deleted remote branches","prune",
        SwitchTarget {
            st,
            action: Rc::new(|g: &mut GitFixtureState| g.prune = !g.prune),
        });
                    let busy = { st.borrow().fetch_mut.busy };
                    btn(
                        ui, cx, st, Some(sn),
                        if busy { "Fetching…" } else { "Fetch" }, "", BtnKind::Secondary,
                        BtnSize::Xs, busy, None,
                        Some(Rc::new(|g: &mut GitFixtureState| {
                            let remote = g.fetch_remote.borrow().trim().to_string();
                            let prune = g.prune;
                            run_mutation(&g.io, g.pane_id.as_deref(), &mut g.fetch_mut, "fetch", "fetch",
                                json!({"remote": if remote.is_empty() { Value::Null } else { json!(remote) },
                                       "prune": prune}),
                                |_| "fetch completed".to_string());
                        })),
                    );
                });
                mutation_feedback(ui, sn, &fetch_mut, cx);
            });
        }
        if can_push {
            ui.column().w_fill().gap(4.0).children(|ui| {
                ui.row().flex_wrap().items_center().gap(6.0).children(|ui| {
                    ui.column().w(128.0).children(|ui| {
                        let f = { st.borrow().push_remote.clone() };
                        field_input(ui, cx, &f, "remote (default)", "Push remote", true);
                    });
                    ui.column().w(176.0).children(|ui| {
                        let f = { st.borrow().refspec.clone() };
                        field_input(ui, cx, &f, "refspec (optional)", "Push refspec", true);
                    });
                    let busy = { st.borrow().push_mut.busy };
                    btn(
                        ui, cx, st, Some(sn),
                        if busy { "Pushing…" } else { "Push" }, "", BtnKind::Secondary,
                        BtnSize::Xs, busy, None,
                        Some(Rc::new(|g: &mut GitFixtureState| {
                            let remote = g.push_remote.borrow().trim().to_string();
                            let refspec = g.refspec.borrow().trim().to_string();
                            let su = g.set_upstream;
                            let fwl = g.force_with_lease;
                            run_mutation(&g.io, g.pane_id.as_deref(), &mut g.push_mut, "push", "push",
                                json!({"remote": if remote.is_empty() { Value::Null } else { json!(remote) },
                                       "refspec": if refspec.is_empty() { Value::Null } else { json!(refspec) },
                                       "setUpstream": su, "forceWithLease": fwl}),
                                |_| "push completed".to_string());
                        })),
                    );
                });
                ui.row().flex_wrap().gap_x(12.0).gap_y(4.0).children(|ui| {
                    let su = { st.borrow().set_upstream };
                    switch_ctl(ui,cx,sn,su,"Set upstream on push","set upstream",
        SwitchTarget {
            st,
            action: Rc::new(|g: &mut GitFixtureState| g.set_upstream = !g.set_upstream),
        });
                    let fwl = { st.borrow().force_with_lease };
                    switch_ctl(ui,cx,sn,fwl,"Force push with lease","force with lease",
        SwitchTarget {
            st,
            action: Rc::new(|g: &mut GitFixtureState| g.force_with_lease = !g.force_with_lease),
        });
                });
                mutation_feedback(ui, sn, &push_mut, cx);
            });
        }
    });
}

/// `SyncSection` — Branch/Upstream/Remotes blocks gated per command.
fn sync_section(ui: &mut Ui<'_>, cx: &mut MountCx, st: &Rc<RefCell<GitFixtureState>>) {
    let sn = Sink::default();
    let (cap, status, remotes_res) = {
        let g = st.borrow();
        (g.cap.clone(), g.status.clone(), g.io.clone())
    };
    if matches!(cap, CapTriState::Unavailable) {
        note(ui, &sn, "git plugin unavailable", false, cx);
        return;
    }
    let branch_supported = sup_mut(&cap, "branch");
    let upstream_supported = sup_mut(&cap, "upstream");
    let remote_supported = sup(&cap, "remote");
    let fetch_supported = sup_mut(&cap, "fetch");
    let push_supported = sup_mut(&cap, "push");
    let (current_branch, current_upstream) = match &status {
        GitStatusState::Ready { status } => (
            Some(status.branch.name.clone()),
            status.branch.upstream.clone(),
        ),
        _ => (None, None),
    };
    let remotes_gate = if remote_supported == Some(true)
        || fetch_supported == Some(true)
        || push_supported == Some(true)
    {
        Some(true)
    } else if remote_supported.is_none()
        || fetch_supported.is_none()
        || push_supported.is_none()
    {
        None
    } else {
        Some(false)
    };
    let _ = remotes_res;
    ui.column().w_fill().max_w(672.0).gap(16.0).children(|ui| {
        // Branch block.
        match branch_supported {
            None => note(ui, &sn, CAP_CHECKING, false, cx),
            Some(false) => note(ui, &sn, UNSUPPORTED_TEXT, false, cx),
            Some(true) => {
                details_section(ui,cx,true,
        SectionHead {
                title: "Branch",
                count: None,
                description: current_branch.as_ref().map(|b| format!("current: {b}")),
            },
        |_, _| {},|ui, sn, cx| branch_block(ui, cx, st, sn, current_branch.clone()));
            }
        }
        // Upstream block.
        match upstream_supported {
            None => note(ui, &sn, CAP_CHECKING, false, cx),
            Some(false) => note(ui, &sn, UNSUPPORTED_TEXT, false, cx),
            Some(true) => {
                details_section(ui,cx,false,
        SectionHead {
                title: "Upstream",
                count: None,
                description: current_upstream.as_ref().map(|u| format!("current: {u}")),
            },
        |_, _| {},|ui, sn, cx| upstream_block(ui, cx, st, sn));
            }
        }
        // Remotes block.
        match remotes_gate {
            None => note(ui, &sn, CAP_CHECKING, false, cx),
            Some(false) => note(ui, &sn, UNSUPPORTED_TEXT, false, cx),
            Some(true) => {
                details_section(ui,cx,false,
        SectionHead {
                title: "Remotes",
                count: None,
                description: None,
            },
        |ui, cx| {
                        if remote_supported == Some(true) {
                            icon_btn(ui, cx, st, "Reload remotes", IconName::Refresh,
                                false, false, None);
                        }
                    },|ui, sn, cx| remote_sync_block(
                        ui, cx, st, sn,
                        remote_supported == Some(true),
                        fetch_supported == Some(true),
                        push_supported == Some(true),
                    ));
            }
        }
    });
}

/* ------------------------------- Forge -------------------------------- */

/// `prBadge` — draft (neutral) + state (info for OPEN) StatusBadges.
fn pr_badges(ui: &mut Ui<'_>, cx: &mut MountCx, sn: &Sink, state: &str, is_draft: bool) {
    let mut push_badge = |status: &str, label: &str| {
        push(sn, label);
        render_node(ui, &badge_node(status, label), cx, false);
    };
    if is_draft {
        push_badge("neutral", "draft");
    }
    if !state.is_empty() {
        push_badge(
            if state == "OPEN" { "info" } else { "neutral" },
            &state.to_lowercase(),
        );
    }
}

/// `PrSummaryRow` — composite row button (`#n title badges head→base`).
fn pr_summary_row(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    st: &Rc<RefCell<GitFixtureState>>,
    sn: &Sink,
    pr: &GitPrSummary,
    selected: bool,
) {
    let num = format!("#{}", pr.number as i64);
    let branches = format!("{}→{}", pr.head_ref_name, pr.base_ref_name);
    let mut acc = format!("{num}{}", pr.title);
    if pr.is_draft {
        acc.push_str("draft");
    }
    if !pr.state.is_empty() {
        acc.push_str(&pr.state.to_lowercase());
    }
    acc.push_str(&branches);
    push(sn, &num);
    push(sn, &pr.title);
    if pr.is_draft {
        push(sn, "draft");
    }
    if !pr.state.is_empty() {
        push(sn, &pr.state.to_lowercase());
    }
    push(sn, &branches);
    let number = pr.number;
    row_btn(
        ui, cx, st, &acc, selected,
        Rc::new(move |g: &mut GitFixtureState| {
            g.selected_pr = Some(number);
        }),
        |ui, cx| {
            let t = cx.tokens;
            txt(ui, &num, 10.0, t.muted_foreground);
            ui.row().w_fill().min_w(0.0).children(|ui| {
                txt(ui, &pr.title, 12.0, t.foreground);
            });
            pr_badges(ui, cx, sn, &pr.state, pr.is_draft);
            txt(ui, &branches, 10.0, t.muted_foreground);
        },
    );
}

/// `PrViewDetail` — the right-column PR detail block.
fn pr_view_detail(ui: &mut Ui<'_>, cx: &mut MountCx, sn: &Sink, view: &GitPrView) {
    let t = cx.tokens;
    ui.column().w_fill().gap(8.0).max_h(384.0).children(|ui| {
        ui.row().flex_wrap().items_center().gap(6.0).children(|ui| {
            let num = format!("#{}", view.number as i64);
            push(sn, &num);
            push(sn, &view.title);
            txt(ui, &num, 12.0, t.foreground);
            ui.row().w_fill().min_w(0.0).children(|ui| {
                txt(ui, &view.title, 12.0, t.foreground);
            });
            pr_badges(ui, cx, sn, &view.state, view.is_draft);
        });
        ui.row().flex_wrap().gap_x(12.0).gap_y(4.0).children(|ui| {
            if let Some(login) = &view.author.login {
                let s = format!("@{login}");
                push(sn, &s);
                txt(ui, &s, 10.0, t.muted_foreground);
            }
            let refs = format!("{} → {}", view.head_ref_name, view.base_ref_name);
            push(sn, &refs);
            txt(ui, &refs, 10.0, t.muted_foreground);
            if view.additions.is_some() || view.deletions.is_some() {
                let mut s = format!(
                    "+{} −{}",
                    view.additions.unwrap_or(0.0) as i64,
                    view.deletions.unwrap_or(0.0) as i64
                );
                if let Some(n) = view.changed_files {
                    s.push_str(&format!(" · {} files", n as i64));
                }
                push(sn, &s);
                txt(ui, &s, 10.0, t.muted_foreground);
            }
            if let Some(m) = &view.mergeable {
                let s = format!("mergeable: {m}");
                push(sn, &s);
                txt(ui, &s, 10.0, t.muted_foreground);
            }
            if let Some(m) = &view.merge_state_status {
                push(sn, m);
                txt(ui, m, 10.0, t.muted_foreground);
            }
            if let Some(r) = &view.review_decision {
                let s = format!("review: {r}");
                push(sn, &s);
                txt(ui, &s, 10.0, t.muted_foreground);
            }
        });
        if !view.url.is_empty() {
            push(sn, &view.url);
            txt(ui, &view.url, 10.0, t.muted_foreground);
        }
        if !view.body.trim().is_empty() {
            push(sn, &view.body);
            ui.column().w_fill().rounded(6.0).border(1.0, t.border)
                .bg(t.muted.alpha(0.4)).p(8.0)
                .children(|ui| {
                    for line in view.body.lines() {
                        txt(ui, line, 10.0, t.foreground);
                    }
                });
        }
        if view.body_truncated {
            note(ui, sn, "body truncated at 8000 chars", false, cx);
        }
        if !view.checks.is_empty() || view.checks_truncated {
            ui.column().w_fill().gap(2.0).children(|ui| {
                group_header(ui, sn, "Checks", None, cx);
                if view.checks_truncated {
                    note(ui, sn, "check list truncated", false, cx);
                }
                for check in &view.checks {
                    let name = check.name.clone().unwrap_or_else(|| "check".into());
                    let status = check
                        .conclusion
                        .clone()
                        .or_else(|| check.status.clone())
                        .unwrap_or_default();
                    push(sn, &name);
                    push(sn, &status);
                    ui.row().w_fill().items_baseline().gap(6.0).px(4.0).text_size(10.0)
                        .children(|ui| {
                            ui.row().w_fill().min_w(0.0).children(|ui| {
                                txt(ui, &name, 10.0, t.foreground);
                            });
                            txt(ui, &status, 10.0, t.muted_foreground);
                        });
                }
            });
        }
        if !view.reviews.is_empty() {
            ui.column().w_fill().gap(2.0).children(|ui| {
                group_header(ui, sn, "Reviews", Some(view.reviews.len()), cx);
                for review in &view.reviews {
                    let author = review.author.clone().unwrap_or_else(|| "unknown".into());
                    let state = review.state.clone().unwrap_or_default();
                    let rel = relative_time(review.submitted_at.as_deref());
                    push(sn, &author);
                    push(sn, &state);
                    push(sn, &rel);
                    ui.row().w_fill().items_baseline().gap(6.0).px(4.0).text_size(10.0)
                        .children(|ui| {
                            txt(ui, &author, 10.0, t.foreground);
                            txt(ui, &state, 10.0, t.muted_foreground);
                            ui.row().w_fill().min_w(0.0).children(|ui| {
                                txt(ui, &rel, 10.0, t.muted_foreground);
                            });
                        });
                }
            });
        }
    });
}

/// `pr list` rows from the flat fixture result doc.
fn pr_list_from_doc(doc: &Value) -> Vec<GitPrSummary> {
    doc.get("prs")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| serde_json::from_value::<GitPrSummary>(v.clone()).ok())
                .collect()
        })
        .unwrap_or_default()
}

/// `pr` field of a status/view doc → `GitPrView`.
fn pr_view_from_doc(doc: &Value) -> Option<GitPrView> {
    doc.get("pr")
        .filter(|v| !v.is_null())
        .and_then(|v| serde_json::from_value::<GitPrView>(v.clone()).ok())
}

/// `ForgeSection` — Current branch / Pull requests / New pull
/// request (left) + Pull request detail (right).
fn forge_section(ui: &mut Ui<'_>, cx: &mut MountCx, st: &Rc<RefCell<GitFixtureState>>) {
    let sn = Sink::default();
    let (cap, io, selected, show_create) = {
        let g = st.borrow();
        (g.cap.clone(), g.io.clone(), g.selected_pr, g.show_create)
    };
    let read_supported = sup(&cap, "pr");
    let create_supported = sup_mut(&cap, "pr");
    if matches!(cap, CapTriState::Unavailable)
        || read_supported.is_none()
        || read_supported == Some(false)
    {
        capability_gate(ui, &sn, &cap, read_supported, cx);
        return;
    }

    enum PrRes {
        Loading,
        Failed(String),
        Ready(Value),
    }
    fn pr_res(spec: Option<&Value>) -> PrRes {
        match resolve::<Value>(spec, true) {
            Res::Loading => PrRes::Loading,
            Res::Failed(e) => PrRes::Failed(e),
            Res::Ready(v) => PrRes::Ready(v),
        }
    }
    let status_res = pr_res(io.get("prStatus"));
    let list_res = pr_res(io.get("prList"));
    let view_res = pr_res(io.get("prView"));

    ui.row().w_fill().gap(16.0).items_start().children(|ui| {
        /* ------------------------- left column ------------------------ */
        ui.column().w_fill().w_fill().min_w(0.0).gap(16.0).children(|ui| {
            // Current branch.
            details_section(ui,cx,true,
        SectionHead {
                title: "Current branch",
                count: None,
                description: None,
            },
        |ui, cx| {
                    let loading = matches!(status_res, PrRes::Loading);
                    icon_btn(ui, cx, st, "Refresh branch status", IconName::Refresh,
                        loading, loading, None);
                },|ui, sn, cx| match &status_res {
                    PrRes::Loading => loading_rows_n(ui, sn, "Loading branch status", 2, cx),
                    PrRes::Failed(e) => {
                        note(ui, sn, &format!("status unavailable: {e}"), true, cx)
                    }
                    PrRes::Ready(doc) => {
                        let branch = jstr(doc, "branch").unwrap_or("").to_string();
                        let detached = doc
                            .get("detached")
                            .and_then(Value::as_bool)
                            .unwrap_or(false);
                        let repo = jstr(doc, "repo").map(str::to_string);
                        let pr = pr_view_from_doc(doc);
                        ui.column().w_fill().gap(4.0).text_size(12.0).children(|ui| {
                            ui.row().items_center().gap(6.0).children(|ui| {
                                push(sn, &branch);
                                txt(ui, &branch, 12.0, cx.tokens.foreground);
                                if detached {
                                    push(sn, "detached");
                                    render_node(
                                        ui,
                                        &badge_node("neutral", "detached"),
                                        cx,
                                        false,
                                    );
                                }
                                if let Some(r) = &repo {
                                    push(sn, r);
                                    txt(ui, r, 10.0, cx.tokens.muted_foreground);
                                }
                            });
                            match &pr {
                                Some(view) => {
                                    let num = format!("#{}", view.number as i64);
                                    push(sn, &num);
                                    push(sn, &view.title);
                                    if view.is_draft {
                                        push(sn, "draft");
                                    }
                                    if !view.state.is_empty() {
                                        push(sn, &view.state.to_lowercase());
                                    }
                                    push(sn, "View");
                                    ui.row().items_center().gap(6.0).children(|ui| {
                                        txt(ui, &num, 10.0, cx.tokens.muted_foreground);
                                        ui.row().w_fill().min_w(0.0).children(|ui| {
                                            txt(ui, &view.title, 12.0, cx.tokens.foreground);
                                        });
                                        pr_badges(ui, cx, sn, &view.state, view.is_draft);
                                        let number = view.number;
                                        btn(
                                            ui, cx, st, Some(sn), "View", "", BtnKind::Ghost,
                                            BtnSize::Xs, false, None,
                                            Some(Rc::new(move |g: &mut GitFixtureState| {
                                                g.selected_pr = Some(number);
                                            })),
                                        );
                                    });
                                }
                                None => note(ui, sn, "no open PR for this branch", false, cx),
                            }
                        });
                    }
                });

            // Pull requests.
            let list_count = match &list_res {
                PrRes::Ready(doc) => Some(pr_list_from_doc(doc).len()),
                _ => None,
            };
            details_section(ui,cx,false,
        SectionHead {
                title: "Pull requests",
                count: list_count,
                description: None,
            },
        |ui, cx| {
                    let loading = matches!(list_res, PrRes::Loading);
                    icon_btn(ui, cx, st, "Reload pull requests", IconName::Refresh,
                        loading, loading, None);
                },|ui, sn, cx| {
                    ui.column().w_fill().gap(8.0).children(|ui| {
                        ui.row().flex_wrap().items_center().gap(6.0).children(|ui| {
                            let ls = { st.borrow().list_state.clone() };
                            // select value joins the section label.
                            push(sn, &ls);
                            ui.column().w(96.0).children(|ui| {
                                render_node(
                                    ui,
                                    &select_node(&ls, 96.0),
                                    cx,
                                    false,
                                );
                            });
                            let hf = { st.borrow().head_filter.clone() };
                            ui.column().w(160.0).children(|ui| {
                                field_input(ui, cx, &hf, "head branch (optional)",
                                    "Filter by head branch", true);
                            });
                        });
                        let ri = { st.borrow().repo_input.clone() };
                        ui.column().w_fill().children(|ui| {
                            field_input(ui, cx, &ri, "repo override owner/name (optional)",
                                "Forge repo override", true);
                        });
                        match &list_res {
                            PrRes::Loading => {
                                loading_rows_n(ui, sn, "Loading pull requests", 4, cx)
                            }
                            PrRes::Failed(e) => {
                                note(ui, sn, &format!("list unavailable: {e}"), true, cx)
                            }
                            PrRes::Ready(doc) => {
                                let prs = pr_list_from_doc(doc);
                                if prs.is_empty() {
                                    surface_empty(ui, sn, "No pull requests", None, cx);
                                } else {
                                    let sel = selected;
                                    ui.column().w_fill().max_h(224.0).gap(2.0).children(|ui| {
                                        for pr in &prs {
                                            pr_summary_row(ui, cx, st, sn, pr, sel == Some(pr.number));
                                        }
                                    });
                                }
                            }
                        }
                    });
                });

            // New pull request.
            match create_supported {
                Some(true) => {
                    let sc = show_create;
                    details_section(ui,cx,false,
        SectionHead {
                title: "New pull request",
                count: None,
                description: None,
            },
        |ui, cx| {
                            let label = if sc {
                                "Hide new pull request form"
                            } else {
                                "Show new pull request form"
                            };
                            let icon = if sc { IconName::ChevronUp } else { IconName::ChevronDown };
                            icon_btn(ui, cx, st, label, icon, false, false,
                                Some(Rc::new(|g: &mut GitFixtureState| {
                                    g.show_create = !g.show_create;
                                })));
                        },|ui, sn, cx| {
                            if !sc {
                                return;
                            }
                            ui.column().w_fill().gap(8.0).children(|ui| {
                                let title = { st.borrow().pr_title.clone() };
                                ui.column().w_fill().children(|ui| {
                                    field_input(ui, cx, &title, "Title (required)",
                                        "Pull request title", false);
                                });
                                let body = { st.borrow().pr_body.clone() };
                                ui.column().w_fill().children(|ui| {
                                    area_input(ui, cx, &body, "Body (optional)",
                                        "Pull request body");
                                });
                                let empty = {
                                    let g = st.borrow();
                                    let v = g.pr_title.borrow();
                                    v.trim().is_empty()
                                };
                                let (busy, mut_slot) = {
                                    let g = st.borrow();
                                    (g.pr_create_mut.busy, g.pr_create_mut.clone())
                                };
                                ui.row().flex_wrap().items_center().gap(6.0).children(|ui| {
                                    ui.column().w(128.0).children(|ui| {
                                        let f = { st.borrow().pr_base.clone() };
                                        field_input(ui, cx, &f, "base branch", "Base branch", true);
                                    });
                                    ui.column().w(128.0).children(|ui| {
                                        let f = { st.borrow().pr_head.clone() };
                                        field_input(ui, cx, &f, "head branch", "Head branch", true);
                                    });
                                    let draft = { st.borrow().pr_draft };
                                    switch_ctl(ui,cx,sn,draft,"Draft pull request","draft",
        SwitchTarget {
            st,
            action: Rc::new(|g: &mut GitFixtureState| {
                                            g.pr_draft = !g.pr_draft;
                                        }),
        });
                                    ui.row().w_fill().justify_end().children(|ui| {
                                        btn(
                                            ui, cx, st, Some(sn),
                                            if busy { "Creating…" } else { "Create PR" },
                                            "", BtnKind::Secondary, BtnSize::Xs,
                                            busy || empty, None,
                                            Some(Rc::new(|g: &mut GitFixtureState| {
                                                let title = g.pr_title.borrow().trim().to_string();
                                                let body = g.pr_body.borrow().clone();
                                                let draft = g.pr_draft;
                                                let base = g.pr_base.borrow().trim().to_string();
                                                let head = g.pr_head.borrow().trim().to_string();
                                                run_mutation(&g.io, g.pane_id.as_deref(), &mut g.pr_create_mut, "prCreate",
                                                    "pr",
                                                    json!({"title": title,
                                                        "body": if body.is_empty() { Value::Null } else { json!(body) },
                                                        "draft": draft,
                                                        "base": if base.is_empty() { Value::Null } else { json!(base) },
                                                        "head": if head.is_empty() { Value::Null } else { json!(head) }}),
                                                    |d| {
                                                        let number = d.get("number")
                                                            .and_then(Value::as_f64);
                                                        let url = jstr(d, "url").unwrap_or("");
                                                        match number {
                                                            Some(n) => format!("created #{} {}", n as i64, url),
                                                            None => format!("created {url}"),
                                                        }
                                                    });
                                                if g.pr_create_mut.error.is_none() {
                                                    *g.pr_title.borrow_mut() = String::new();
                                                    *g.pr_body.borrow_mut() = String::new();
                                                    *g.pr_base.borrow_mut() = String::new();
                                                    *g.pr_head.borrow_mut() = String::new();
                                                    g.pr_draft = false;
                                                }
                                            })),
                                        );
                                    });
                                });
                                mutation_feedback(ui, sn, &mut_slot, cx);
                            });
                        });
                }
                Some(false) => note(ui, &sn, &format!("{UNSUPPORTED_TEXT} (pr create)"), false, cx),
                None => {}
            }
        });

        /* ------------------------- right column ----------------------- */
        ui.column().w_fill().w_fill().min_w(0.0).gap(16.0).children(|ui| {
            let title = match selected {
                Some(n) => format!("PR #{n}"),
                None => "Pull request".to_string(),
            };
            details_section(ui,cx,true,
        SectionHead {
                title: &title,
                count: None,
                description: None,
            },
        |_, _| {},|ui, sn, cx| match selected {
                    None => surface_empty(ui, sn, "Select a pull request to view it", None, cx),
                    Some(_) => match &view_res {
                        PrRes::Loading => loading_rows_n(ui, sn, "Loading pull request", 4, cx),
                        PrRes::Failed(e) => {
                            note(ui, sn, &format!("view unavailable: {e}"), true, cx)
                        }
                        PrRes::Ready(doc) => {
                            if let Some(view) = pr_view_from_doc(doc) {
                                if Some(view.number) == selected {
                                    pr_view_detail(ui, cx, sn, &view);
                                }
                            }
                        }
                    },
                });
        });
    });
}

/* ------------------------------ entry --------------------------------- */

/// `GitSurfaceView` + `GitSurfaceFixture` — intro line, Repository
/// details section + refresh, segmented section switcher, active
/// section content, "No pane selected" empty state.
pub fn render_fixture(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    // State persists across frames via `MountCx.git` (React state
    // stand-in); seeded from props on first mount.
    let st = {
        let index = cx.component_index;
        cx.git
            .entry(index)
            .or_insert_with(|| Rc::new(RefCell::new(GitFixtureState::from_props(props))))
            .clone()
    };

    let t = cx.tokens;
    let (pane_id, status, refreshing, section, sections_disabled) = {
        let g = st.borrow();
        (
            g.pane_id.clone(),
            g.status.clone(),
            g.refreshing || matches!(g.status, GitStatusState::Loading),
            g.section,
            matches!(
                g.status,
                GitStatusState::Unavailable { .. } | GitStatusState::RepoError { .. }
            ),
        )
    };

    // DialogPanel — `p-6 space-y-4` column (24px padding, 16px gaps).
    ui.column()
        .w_fill()
        .h_fill()
        .min_h(0.0)
        .p(24.0)
        .gap(16.0)
        .children(|ui| {
            let intro = format!(
                "Git status and history for {} via the host's git plugin.",
                pane_id.as_deref().unwrap_or("this pane")
            );
            txt(ui, &intro, 12.0, t.muted_foreground);

            if pane_id.is_none() {
                // No pane selected — centered SurfaceEmpty.
                ui.column()
                    .w_fill()
                    .w_fill()
                    .items_center()
                    .justify_center()
                    .px(20.0)
                    .py(32.0)
                    .children(|ui| {
                        ui.column().max_w(288.0).items_center().gap(4.0).children(|ui| {
                            txt(ui, "No pane selected", 14.0, t.foreground);
                            txt(
                                ui,
                                "The pane this surface was opened for is closed — close the tab and reopen Source Control from another pane.",
                                12.0,
                                t.muted_foreground,
                            );
                        });
                    });
                return;
            }

            // Repository section — the intro <p> precedes it so
            // `first:border-t-0` does NOT apply.
            let status_for_body = status.clone();
            details_section(ui,cx,false,
        SectionHead {
                title: "Repository",
                count: None,
                description: None,
            },
        |ui, cx| {
                    let loading = matches!(status_for_body, GitStatusState::Loading);
                    icon_btn(ui, cx, &st, "Refresh git status", IconName::Refresh,
                        false, refreshing || loading,
                        Some(Rc::new(|g: &mut GitFixtureState| {
                            g.refresh_key += 1;
                        })));
                },|ui, sn, cx| status_body(ui, sn, &status_for_body, cx));

            // Section switcher — disabled while status is broken.
            let items: Vec<(String, bool, GitAction)> = Section::ALL
                .iter()
                .map(|s| {
                    let s = *s;
                    (
                        s.label().to_string(),
                        section == s,
                        Rc::new(move |g: &mut GitFixtureState| g.section = s) as GitAction,
                    )
                })
                .collect();
            seg_group(ui, cx, &st, None, "Git surface sections", &items, sections_disabled);

            // Section content — skipped while status is broken
            // (issue #480 z5: errors must not render twice).
            if !sections_disabled {
                ui.column().w_fill().children(|ui| match section {
                    Section::Changes => changes_section(ui, cx, &st),
                    Section::Commit => commit_section(ui, cx, &st),
                    Section::History => history_section(ui, cx, &st),
                    Section::Compare => compare_section(ui, cx, &st),
                    Section::Sync => sync_section(ui, cx, &st),
                    Section::Pr => forge_section(ui, cx, &st),
                });
            }
        });
}

/* ------------------- live Source Control surface (#1753) ------------- */

/// `git_surface_props` `state` discriminator → the fixture `Res`
/// triple. Absent slot = still loading (the ensure pump seeds it on
/// the next frame); `error` carries the classified props JSON.
fn live_slot<T: DeserializeOwned>(v: Option<&Value>) -> Res<T> {
    match v.and_then(|s| s.get("state")).and_then(Value::as_str) {
        Some("ready") => v
            .and_then(|s| s.get("result"))
            .and_then(|r| serde_json::from_value(r.clone()).ok())
            .map(Res::Ready)
            .unwrap_or_else(|| Res::Failed("unrecognized result document".to_string())),
        Some("error") => Res::Failed(
            v.and_then(|s| s.get("error"))
                .map(live_error_text)
                .unwrap_or_else(|| "unknown error".to_string()),
        ),
        _ => Res::Loading,
    }
}

/// Props `error` JSON → `gitErrorText` line — the same label lookup
/// `classified_text` uses, fed from the host's structured failure.
fn live_error_text(v: &Value) -> String {
    let detail = v.get("detail").and_then(Value::as_str).unwrap_or("");
    match v.get("kind").and_then(Value::as_str) {
        Some("unavailable") => {
            let label =
                unavailable_label(v.get("reason").and_then(Value::as_str).unwrap_or("error"));
            if detail.is_empty() {
                label.to_string()
            } else {
                format!("{label} — {detail}")
            }
        }
        _ => {
            let label =
                repo_error_label(v.get("code").and_then(Value::as_str).unwrap_or("git_error"));
            if detail.is_empty() {
                label
            } else {
                format!("{label} — {detail}")
            }
        }
    }
}

/// Full-width click row for the canonical composite file selection control.
/// Unlike the fixture `btn` (whose `click:*` record is assertion
/// evidence only), this pushes the event **only on activation** so
/// the shell's per-frame drain routes it once.
fn live_row(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    a11y: &str,
    event: &str,
    disabled: bool,
    build: impl FnOnce(&mut Ui<'_>),
) {
    let t = cx.tokens;
    ui.stack().w_fill().disabled(disabled).children(|ui| {
        let mut row = ui
            .row()
            .w_fill()
            .items_center()
            .gap(6.0)
            .px(6.0)
            .py(4.0)
            .rounded(4.0);
        if !disabled {
            row = row.hover(move |s| s.bg(t.accent));
        }
        let (_, response) = row.children_with_response(|ui| build(ui));
        if !disabled && response.hovered() {
            ui.set_cursor(CursorIcon::Pointer);
        }
        let canvas = ui
            .canvas(Sizing::FILL, Sizing::FILL)
            .rounded(4.0)
            .aria_role(Role::Button)
            .aria_label(a11y.to_string())
            .keys(&[Key::Space, Key::Enter])
            .paint(|_| {});
        let activated = !disabled
            && (canvas.clicked()
                || ui.key_pressed_on(&canvas, Key::Space)
                || ui.key_pressed_on(&canvas, Key::Enter));
        if activated {
            cx.events.push(event.to_string());
        }
    });
}

fn live_btn(ui: &mut Ui<'_>, cx: &mut MountCx, label: &str) {
    super::button::render(
        ui,
        &json!({"variant": "ghost", "size": "xs", "eventId": "git"}),
        &[text_node(label)],
        cx,
    );
}

/// `ChangesSection` list half — grouped change set with real counts;
/// read-only (no stage/unstage controls in this unit). Selecting a
/// file emits `click:Git file:{s|u}:{path}`.
fn live_changes(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    sn: &Sink,
    cap: &CapTriState,
    files_res: &Res<GitFilesResult>,
) {
    let supported = sup(cap, "files");
    if matches!(cap, CapTriState::Unavailable) || supported.is_none() || supported == Some(false) {
        capability_gate(ui, sn, cap, supported, cx);
        return;
    }
    let files = match files_res {
        Res::Loading => {
            loading_rows_n(ui, sn, "Loading changed files", 5, cx);
            return;
        }
        Res::Failed(e) => {
            note(ui, sn, &format!("files unavailable: {e}"), true, cx);
            return;
        }
        Res::Ready(f) => f,
    };
    if files.files.is_empty() {
        surface_empty(ui, sn, "No changes", None, cx);
        return;
    }

    let can_diff = sup(cap, "diff") == Some(true);
    if !can_diff {
        note(ui, sn, "Diff not supported by this plugin version", false, cx);
    }
    let mut groups: [Vec<&GitFileEntry>; 4] = Default::default();
    for entry in &files.files {
        if let Some(g) = group_of(entry) {
            groups[g as usize].push(entry);
            if g == FileGroup::Staged && entry.has_side(false) {
                groups[FileGroup::Unstaged as usize].push(entry);
            }
        }
    }

    let t = cx.tokens;
    ui.column().w_fill().gap(8.0).children(|ui| {
        for (gi, group) in GROUP_ORDER.iter().enumerate() {
            let entries = &groups[gi];
            if entries.is_empty() {
                continue;
            }
            // `SurfaceGroupHeader` — title + real count.
            ui.row()
                .w_fill()
                .h(28.0)
                .px(4.0)
                .items_center()
                .gap(6.0)
                .children(|ui| {
                    ptxt(ui, sn, group_label(*group), 12.0, t.foreground);
                    ptxt(ui, sn, &entries.len().to_string(), 12.0, t.muted_foreground);
                });
            for entry in entries {
                let staged_side = *group == FileGroup::Staged;
                let flag = if staged_side { 's' } else { 'u' };
                let letters = status_letters(entry);
                let label = file_label(entry);
                let a11y = if entry.has_side(true) && entry.has_side(false) {
                    format!("{} {letters} {label}", group_label(*group))
                } else {
                    format!("{letters} {label}")
                };
                let event = format!("click:Git file:{flag}:{}", entry.path);
                let binary = entry.binary == Some(true);
                live_row(ui, cx, &a11y, &event, !can_diff, |ui| {
                    ptxt(ui, sn, &letters, 10.0, t.muted_foreground);
                    drop(ui.text(label.clone())
                        .text_size(12.0)
                        .text_color(t.foreground)
                        .truncate());
                    if binary {
                        ptxt(ui, sn, "binary", 10.0, t.muted_foreground);
                    }
                });
            }
        }
    });
}

/// Selected file's diff — `DiffBody` reuse: loading / error / empty /
/// truncated-text branches all come from the fixture port.
fn live_diff_detail(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    sn: &Sink,
    diff_res: &Res<GitDiffResult>,
    path: &str,
    staged: bool,
) {
    let t = cx.tokens;
    ui.column().w_fill().h_fill().min_h(0.0).gap(8.0).children(|ui| {
        // Detail header — Back + path + diff side.
        ui.row().w_fill().items_center().gap(8.0).children(|ui| {
            live_btn(ui, cx, "Back to changes");
            drop(ui.text(path.to_string())
                .text_size(12.0)
                .font_medium()
                .text_color(t.foreground)
                .truncate());
            ptxt(
                ui,
                sn,
                if staged { "staged" } else { "unstaged" },
                10.0,
                t.muted_foreground,
            );
        });
        let selected = Some(path.to_string());
        ui.scroll().w_fill().h_fill().children(|ui| {
            diff_body(ui, cx, diff_res, &selected, staged, None);
        });
    });
}

/// `render_live` — the real-data Source Control surface (issue
/// #1753): `git_surface_props` JSON in, cpui chrome out. Read-only —
/// no mutation controls exist in this unit, so a clean tree can
/// never show an enabled Commit action.
pub fn render_live(ui: &mut Ui<'_>, props: &Value, cx: &mut MountCx) {
    let sn = Sink::default();
    let pane_id = props
        .get("paneId")
        .and_then(Value::as_str)
        .map(str::to_string);
    let status = props
        .get("status")
        .and_then(|v| serde_json::from_value::<git::GitStatusState>(v.clone()).ok())
        .unwrap_or(GitStatusState::Loading);
    let cap = match props.get("cap") {
        None => CapTriState::Probing,
        Some(Value::Null) => CapTriState::Unavailable,
        Some(v) => CapTriState::Ready(cap_from_fixture(v)),
    };
    let selected = props
        .get("selected")
        .and_then(|s| s.get("path"))
        .and_then(Value::as_str)
        .map(|p| {
            (
                p.to_string(),
                props
                    .get("selected")
                    .and_then(|s| s.get("staged"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            )
        });

    ui.column()
        .w_fill()
        .h_fill()
        .min_h(0.0)
        .p(16.0)
        .gap(12.0)
        .children(|ui| {
            if let Some(message) = props.get("unavailable").and_then(Value::as_str) {
                surface_empty(ui, &sn, message, None, cx);
                return;
            }
            if pane_id.is_some() {
                ui.row().w_fill().justify_end().children(|ui| {
                    live_btn(ui, cx, "Refresh");
                });
            }
            let Some(_) = pane_id else {
                surface_empty(
                    ui,
                    &sn,
                    "No pane selected",
                    Some(
                        "The pane this surface was opened for is closed — close the tab and reopen Source Control from another pane.",
                    ),
                    cx,
                );
                return;
            };
            // Repository status — Loading / Unavailable (plugin
            // missing, disabled, incompatible, unreachable) /
            // RepoError (non-repo, bare, pane gone, git missing, …)
            // / Ready all render through the ported `status_body`.
            status_body(ui, &sn, &status, cx);
            if !matches!(status, GitStatusState::Ready { .. }) {
                return;
            }
            if let Some((path, staged)) = &selected {
                live_diff_detail(
                    ui,
                    cx,
                    &sn,
                    &live_slot::<GitDiffResult>(props.get("diff")),
                    path,
                    *staged,
                );
            } else {
                ui.scroll().w_fill().h_fill().children(|ui| {
                    live_changes(
                        ui,
                        cx,
                        &sn,
                        &cap,
                        &live_slot::<GitFilesResult>(props.get("files")),
                    );
                });
            }
        });
}
