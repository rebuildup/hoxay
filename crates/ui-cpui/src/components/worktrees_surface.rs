//! CPUI port of `src/components/WorktreesSurface.tsx` (issue #114,
//! herdr-native worktree manager; #333 docked right-panel surface).
//! Wired for the product leg under #1015 — canonical exports the plain
//! `WorktreesSurface` component (no story fixture), so `render` takes
//! the host-built prop bag directly.
//!
//! Data + mutation state arrive as props from
//! `SurfaceDataHost::worktrees_props` (the component's `useState`
//! slots); clicks emit the same `click:{label}[:{eventId}]` records
//! the other surface components produce, routed by `shell.rs` to
//! `SurfaceDataHost::worktrees_action`. The create-form
//! branch/base/label fields are REAL `ui.text_input`s bound to
//! `MountCx.worktrees[stateKey]` — the canonical `useState` strings —
//! so typed values reach `worktree.create` params.
//!
//! Recorded diffs vs the Web leg: the remove-confirm `Dialog`'s
//! backdrop/Escape/X dismiss is unwired (same gap as the sessions
//! mutation dialogs); `Switch` toggling rides a click canvas over the
//! canonical `Switch` node; description `<span class="font-mono">`
//! collapses into the run text; `ScrollArea` maps to `ui.scroll`.

use std::cell::RefCell;
use std::rc::Rc;

use cpui::{CursorIcon, IconName, Rect, Sizing, Ui};
use serde::Deserialize;
use serde_json::{json, Value};

use super::overlay::text as txt;
use crate::manifest::Node;
use crate::mount::{render_node, MountCx};
use crate::tokens::RADIUS;

const UI_BADGE: &str = "src/components/ui/status-badge.tsx";
const UI_BUTTON: &str = "src/components/ui/button.tsx";
const UI_SWITCH: &str = "src/components/ui/switch.tsx";
const UI_ALERT: &str = "src/components/ui/alert.tsx";
const UI_DIALOG: &str = "src/components/ui/dialog.tsx";
const SURFACE_LAYOUT: &str = "src/components/surfaceLayout.tsx";
const SURFACE_TSX: &str = "src/components/WorktreesSurface.tsx";

/* ------------------------- create-form fields ------------------------ */

/// Serializable text field — `Rc<RefCell<String>>` like
/// `MountCx.inputs`; the three create-form inputs bind to these.
type Field = Rc<RefCell<String>>;

fn field() -> Field {
    Rc::new(RefCell::new(String::new()))
}

/// The component's form `useState` slots (`branch`, `base`, `label`),
/// persisted per right-panel scope in `MountCx.worktrees`.
#[derive(Debug)]
pub struct WorktreesFields {
    pub branch: Field,
    pub base: Field,
    pub label: Field,
}

impl WorktreesFields {
    pub fn new() -> Self {
        WorktreesFields {
            branch: field(),
            base: field(),
            label: field(),
        }
    }
}

impl Default for WorktreesFields {
    fn default() -> Self {
        Self::new()
    }
}

/* ------------------------------ fixture props ------------------------- */

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct FixtureProps {
    /// Right-panel scope — keys `MountCx.worktrees` for the form fields.
    state_key: String,
    /// `listParams !== null` — a repo target resolved.
    has_target: bool,
    /// `result?.source.repo_name ?? workspace?.worktree?.repo_name`.
    repo_name: Option<String>,
    loading: bool,
    list_error: Option<String>,
    /// `result.worktrees` — empty when no current result.
    entries: Vec<EntryProps>,
    /// `result !== null` — distinguishes "No worktrees found" from
    /// loading/error states.
    has_result: bool,
    /// Mutation failure (`Worktree action failed` alert).
    error: Option<String>,
    /// `busy !== null` — disables every action button.
    busy: bool,
    /// `confirmEntry` — the entry pending removal confirmation.
    confirm: Option<EntryProps>,
    force_remove: bool,
    /// `createDisabled`.
    create_disabled: bool,
}

/// One `WorktreeListEntry` — serialized straight from
/// `protocol_codec` (snake_case wire keys, `Option` → absent), so no
/// `rename_all`: the Rust field names already match the JSON.
#[derive(Debug, Default, Clone, Deserialize)]
#[serde(default)]
struct EntryProps {
    path: String,
    branch: Option<String>,
    label: Option<String>,
    is_bare: bool,
    is_detached: bool,
    is_prunable: bool,
    is_linked_worktree: bool,
    open_workspace_id: Option<String>,
}

impl EntryProps {
    /// `entryTitle` — `label?.trim() || branch?.trim() || path`.
    fn title(&self) -> String {
        self.label
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| {
                self.branch
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
            })
            .unwrap_or_else(|| self.path.clone())
    }

    /// `removable` — `open_workspace_id && is_linked_worktree`.
    fn removable(&self) -> bool {
        self.open_workspace_id.is_some() && self.is_linked_worktree
    }
}

/* ------------------------------ small helpers ------------------------- */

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

fn button_node(props: Value, children: Vec<Node>) -> Node {
    component(UI_BUTTON, "Button", props, children)
}

/// Styled text run — size/color/medium/mono/truncate knobs the plain
/// `overlay::text` helper doesn't expose (same helper as the sibling
/// surface ports).
fn styled_text(
    ui: &mut Ui<'_>,
    s: &str,
    size: f32,
    color: cpui::Color,
    medium: bool,
    mono: bool,
    truncate: bool,
) {
    let mut el = ui.text(s.to_string()).text_size(size).text_color(color);
    if medium {
        el = el.font_medium();
    }
    if mono {
        el = el.mono();
    }
    if truncate {
        el = el.truncate();
    }
    drop(el);
}

/// `WorktreesGlyph` — lucide-class icon for the surface's internal
/// nodes (entry rows, alerts, the create button). Mirrors the per-
/// surface `*Glyph` convention (`UsageGlyph` et al.).
pub fn render_glyph(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let name = match props.get("icon").and_then(Value::as_str).unwrap_or("") {
        "git-branch" => IconName::GitBranch,
        "alert-triangle" => IconName::Warning,
        "plus" => IconName::Plus,
        _ => IconName::Info,
    };
    let size = props.get("size").and_then(Value::as_f64).unwrap_or(16.0) as f32;
    let color = cx.tokens.muted_foreground;
    cx.assets_icon += 1;
    let index = cx.component_index;
    let suppressed = cx.drop_asset && cx.asset_drop_index == Some(index);
    let (iw, ih, idx) = super::overlay::icon_canvas_metrics(cx, size);
    ui.canvas(iw, ih).paint(move |p| {
        if suppressed {
            return;
        }
        p.icon(name, Rect::new(idx, 0.0, size, size), color);
    });
}

fn glyph_node(icon: &str, size: f32) -> Node {
    component(
        SURFACE_TSX,
        "WorktreesGlyph",
        json!({ "icon": icon, "size": size }),
        vec![],
    )
}

/* ------------------------------- entries ------------------------------ */

/// `Alert variant="error"` — TriangleAlertIcon + title + description.
fn error_alert(ui: &mut Ui<'_>, title: &str, desc: &str, cx: &mut MountCx) {
    render_node(
        ui,
        &component(
            UI_ALERT,
            "Alert",
            json!({ "variant": "error" }),
            vec![
                glyph_node("alert-triangle", 16.0),
                component(UI_ALERT, "AlertTitle", json!({}), vec![text_node(title)]),
                component(
                    UI_ALERT,
                    "AlertDescription",
                    json!({}),
                    vec![text_node(desc)],
                ),
            ],
        ),
        cx,
        false,
    );
}

/// One worktree row — `flex items-center gap-2 rounded-md px-2 py-1.5
/// text-sm hover:bg-accent/50`: branch glyph, title/branch/badges/path
/// stack, Open|Focus + Remove ghost `xs` Buttons (`eventId` = path).
fn render_entry_row(ui: &mut Ui<'_>, entry: &EntryProps, busy: bool, cx: &mut MountCx) {
    let t = cx.tokens;
    let path = entry.path.clone();
    let accent = t.accent;
    let (_, resp) = ui
        .row()
        .w_fill()
        .min_w(0.0)
        .items_center()
        .gap(8.0)
        .px(8.0)
        .py(6.0)
        .rounded(6.0)
        .hover(move |s| s.bg(accent.alpha(0.5)))
        .children_with_response(|ui| {
        render_node(ui, &glyph_node("git-branch", 14.0), cx, false);
        // `min-w-0 flex-1` text stack.
        ui.column().w(Sizing::FILL).min_w(0.0).children(|ui| {
            // `flex items-baseline gap-2` title row.
            ui.row().w_fill().min_w(0.0).items_baseline().gap(8.0).children(|ui| {
                styled_text(ui, &entry.title(), 14.0, t.foreground, true, false, true);
                if let Some(branch) = entry
                    .branch
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    styled_text(ui, branch, 11.0, t.muted_foreground, false, false, true);
                }
                if entry.open_workspace_id.is_some() {
                    render_node(ui, &badge_node("ok", "open"), cx, false);
                }
                if entry.is_bare {
                    render_node(ui, &badge_node("neutral", "bare"), cx, false);
                }
                if entry.is_detached {
                    render_node(ui, &badge_node("neutral", "detached"), cx, false);
                }
                if entry.is_prunable {
                    render_node(ui, &badge_node("warning", "prunable"), cx, false);
                }
            });
            styled_text(
                ui,
                &entry.path,
                11.0,
                t.muted_foreground.alpha(0.7),
                false,
                false,
                true,
            );
        });
        // Open/Focus — hidden for bare/prunable entries.
        if !entry.is_bare && !entry.is_prunable {
            let label = if entry.open_workspace_id.is_some() {
                "Focus"
            } else {
                "Open"
            };
            render_node(
                ui,
                &button_node(
                    json!({
                        "size": "xs",
                        "variant": "ghost",
                        "disabled": busy,
                        "eventId": path.as_str(),
                    }),
                    vec![text_node(label)],
                ),
                cx,
                false,
            );
        }
        if entry.removable() {
            render_node(
                ui,
                &button_node(
                    json!({
                        "size": "xs",
                        "variant": "ghost",
                        "disabled": busy,
                        "eventId": path.as_str(),
                    }),
                    vec![text_node("Remove")],
                ),
                cx,
                false,
            );
        }
    });
    if resp.hovered() {
        ui.set_cursor(CursorIcon::Pointer);
    }
}

/* ------------------------------ create form --------------------------- */

/// `Input` default-size metrics — `h-7.5 px-[calc(spacing(3)-1px)]
/// text-sm rounded-lg` → the `size_spec("default")` rung from
/// `components/input.rs` (h 30, px 11, font 14, radius 8).
fn scoped_input_theme(ui: &Ui<'_>, t: &crate::tokens::Tokens) -> cpui::Theme {
    let mut theme = ui.theme();
    theme.control_height_sm = 30.0;
    theme.control_height = 30.0;
    theme.control_height_lg = 30.0;
    theme.font_size_sm = 14.0;
    theme.font_size = 14.0;
    theme.spacing = 11.0 / 1.25;
    theme.radius = RADIUS;
    theme.surface = t.background;
    theme.border = t.input;
    theme.border_strong = t.input;
    theme.muted_foreground = t.placeholder;
    theme.disabled_opacity = 0.64;
    theme
}

/// Real `ui.text_input` bound to a form field — the Web `<Input>`
/// (default size). `with_theme`, not `set_theme` (the animated-fade
/// blend bug documented in `components/input.rs`).
fn form_input(
    ui: &mut Ui<'_>,
    cx: &MountCx,
    slot: &Field,
    placeholder: &str,
) {
    let t = cx.tokens;
    ui.with_theme(scoped_input_theme(ui, &t), |ui| {
        let mut value = slot.borrow_mut();
        {
            let mut el = ui.text_input(&mut value).placeholder(placeholder);
            // Web `<Input>` has no aria-label here — the accessible
            // name falls back to `placeholder` (input.rs convention).
            el = el.aria_label(placeholder);
            drop(el);
        }
        drop(value);
    });
}

/// Inner of a labeled form field — `flex flex-col gap-1 text-xs
/// text-muted-foreground`: label text over the input. Width is owned
/// by the caller's wrapper (`min-w-36` floors can't ride a
/// text_input directly).
fn form_field_inner(
    ui: &mut Ui<'_>,
    cx: &MountCx,
    label: &str,
    slot: &Field,
    placeholder: &str,
) {
    let t = cx.tokens;
    ui.column().w_fill().gap(4.0).children(|ui| {
        txt(ui, label, 12.0, t.muted_foreground);
        form_input(ui, cx, slot, placeholder);
    });
}

/// The create row — `flex flex-wrap items-end gap-2 border-t
/// border-border pt-3`: Branch / Base / Label fields + "New worktree"
/// Button (`PlusIcon`, `size="sm"`, `disabled=createDisabled`). cpui
/// has no `border-t` — the hairline is a 1px child row above the
/// `items-end` row (same convention as shell.rs section separators).
fn render_create_form(
    ui: &mut Ui<'_>,
    props: &FixtureProps,
    fields: &WorktreesFields,
    cx: &mut MountCx,
) {
    let t = cx.tokens;
    ui.column().w_fill().children(|ui| {
        ui.column().w_fill().h(1.0).bg(t.border);
        ui.row().w_fill().items_end().gap(8.0).pt(12.0).children(|ui| {
            // `min-w-36 flex-1` ≈ FILL with a 144px floor.
            ui.column().w(Sizing::FILL).min_w(144.0).children(|ui| {
                form_field_inner(ui, cx, "Branch", &fields.branch, "auto");
            });
            ui.column().w(112.0).children(|ui| {
                form_field_inner(ui, cx, "Base", &fields.base, "HEAD");
            });
            ui.column().w(Sizing::FILL).min_w(144.0).children(|ui| {
                form_field_inner(ui, cx, "Label", &fields.label, "optional");
            });
            render_node(
                ui,
                &button_node(
                    json!({
                        "size": "sm",
                        "disabled": props.create_disabled,
                    }),
                    vec![
                        glyph_node("plus", 16.0),
                        text_node("New worktree"),
                    ],
                ),
                cx,
                false,
            );
        });
    });
}

/* --------------------------- remove-confirm --------------------------- */

/// `WorktreesDialogBody` — the confirm dialog's `DialogPanel` content:
/// `<label class="flex items-center gap-2 text-sm">` wrapping the
/// `Switch` + "Force removal". The whole label row is the click target
/// (canonical `<label>` semantics); toggling emits
/// `click:Force removal` for the host.
pub fn render_dialog_body(
    ui: &mut Ui<'_>,
    props: &Value,
    _children: &[Node],
    cx: &mut MountCx,
) {
    let checked = props
        .get("forceRemove")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let t = cx.tokens;
    ui.stack().w_fill().children(|ui| {
        ui.row().w_fill().items_center().gap(8.0).children(|ui| {
            render_node(
                ui,
                &component(
                    UI_SWITCH,
                    "Switch",
                    json!({ "checked": checked }),
                    vec![],
                ),
                cx,
                false,
            );
            txt(ui, "Force removal", 14.0, t.foreground);
        });
        // Click layer — the canonical `<label>` forwards clicks to the
        // switch; a bare canvas keeps the Switch's own a11y node sole.
        let canvas = ui
            .canvas(Sizing::FILL, Sizing::FILL)
            .paint(|_| {});
        if canvas.clicked() {
            cx.events.push("click:Force removal".to_string());
        }
    });
}

/// The remove-confirm `Dialog` — `DialogContent max-w-md` > Header
/// (title + description with the mono path) + Panel (force row) +
/// Footer (Cancel ghost / Remove destructive).
fn render_confirm_dialog(
    ui: &mut Ui<'_>,
    entry: &EntryProps,
    props: &FixtureProps,
    cx: &mut MountCx,
) {
    let path = entry.path.clone();
    let desc = format!(
        "herdr will delete the checkout at {path} and close its workspace. Uncommitted changes are lost unless forced off."
    );
    let body_props = json!({ "forceRemove": props.force_remove });
    render_node(
        ui,
        &component(
            UI_DIALOG,
            "Dialog",
            json!({ "open": true }),
            vec![component(
                UI_DIALOG,
                "DialogContent",
                json!({ "className": "max-w-md" }),
                vec![
                    component(
                        UI_DIALOG,
                        "DialogHeader",
                        json!({}),
                        vec![
                            component(
                                UI_DIALOG,
                                "DialogTitle",
                                json!({}),
                                vec![text_node("Remove worktree?")],
                            ),
                            component(
                                UI_DIALOG,
                                "DialogDescription",
                                json!({}),
                                vec![text_node(&desc)],
                            ),
                        ],
                    ),
                    component(
                        UI_DIALOG,
                        "DialogPanel",
                        json!({}),
                        vec![component(
                            SURFACE_TSX,
                            "WorktreesDialogBody",
                            body_props,
                            vec![],
                        )],
                    ),
                    component(
                        UI_DIALOG,
                        "DialogFooter",
                        json!({}),
                        vec![
                            component(
                                UI_BUTTON,
                                "Button",
                                json!({ "size": "sm", "variant": "ghost" }),
                                vec![text_node("Cancel")],
                            ),
                            component(
                                UI_BUTTON,
                                "Button",
                                json!({
                                    "size": "sm",
                                    "variant": "destructive",
                                    "disabled": props.busy || entry.path.is_empty(),
                                }),
                                vec![text_node("Remove")],
                            ),
                        ],
                    ),
                ],
            )],
        ),
        cx,
        false,
    );
}

/* --------------------------------- view -------------------------------- */

/// `WorktreesSurface` — `flex h-full min-h-0 flex-col` > `DialogPanel`
/// (`ScrollArea` + `space-y-4 p-6`) > header/loading/empty/alerts/
/// rows/create-form, then the confirm `Dialog`.
pub fn render(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let parsed: FixtureProps = serde_json::from_value(props.clone()).unwrap_or_default();
    render_view(ui, &parsed, cx);
}

fn render_view(ui: &mut Ui<'_>, props: &FixtureProps, cx: &mut MountCx) {
    // Form fields persist per scope in `MountCx.worktrees` — the
    // component's `useState` stand-in for real text inputs.
    let fields = {
        let key = if props.state_key.is_empty() {
            "__worktrees__".to_string()
        } else {
            props.state_key.clone()
        };
        cx.worktrees
            .entry(key)
            .or_insert_with(|| Rc::new(RefCell::new(WorktreesFields::new())))
            .clone()
    };
    let fields = fields.borrow();

    // `flex h-full min-h-0 flex-col` > `DialogPanel` (`min-h-0 flex-1`
    // scroll area, `space-y-4 p-6` inner).
    ui.column().w_fill().h_fill().children(|ui| {
        ui.scroll().w_fill().h_fill().children(|ui| {
            ui.column()
                .w_fill()
                .gap(16.0)
                .p(24.0)
                .children(|ui| {
                    // `SurfacePanelHeader` — title + repo-scoped
                    // description (`repoName ?? "this repository"`).
                    let repo = props
                        .repo_name
                        .clone()
                        .unwrap_or_else(|| "this repository".to_string());
                    let desc = format!(
                        "Git worktrees herdr knows for {repo} — Open creates or focuses a workspace; remove deletes the checkout."
                    );
                    render_node(
                        ui,
                        &component(
                            SURFACE_LAYOUT,
                            "SurfacePanelHeader",
                            json!({ "title": "Worktrees", "description": desc }),
                            vec![],
                        ),
                        cx,
                        false,
                    );

                    if props.loading {
                        render_node(
                            ui,
                            &component(
                                SURFACE_LAYOUT,
                                "SurfaceLoadingRows",
                                json!({ "label": "Loading worktrees…" }),
                                vec![],
                            ),
                            cx,
                            false,
                        );
                    }
                    if !props.loading && !props.has_target {
                        render_node(
                            ui,
                            &component(
                                SURFACE_LAYOUT,
                                "SurfaceEmpty",
                                json!({
                                    "title": "Not a git repository",
                                    "description": "This workspace is not inside a git repository herdr can resolve.",
                                }),
                                vec![],
                            ),
                            cx,
                            false,
                        );
                    }
                    if !props.loading && props.has_target && props.has_result && props.entries.is_empty() {
                        render_node(
                            ui,
                            &component(
                                SURFACE_LAYOUT,
                                "SurfaceEmpty",
                                json!({ "title": "No worktrees found" }),
                                vec![],
                            ),
                            cx,
                            false,
                        );
                    }
                    if let Some(err) = &props.list_error {
                        error_alert(ui, "Could not list worktrees", err, cx);
                    }
                    if let Some(err) = &props.error {
                        error_alert(ui, "Worktree action failed", err, cx);
                    }
                    if props.has_result && !props.entries.is_empty() {
                        // `flex flex-col gap-1` entry list.
                        ui.column().w_fill().gap(4.0).children(|ui| {
                            for entry in &props.entries {
                                render_entry_row(ui, entry, props.busy, cx);
                            }
                        });
                    }

                    // Create form — unconditional (canonical renders it
                    // inside every state; `createDisabled` gates it).
                    render_create_form(ui, props, &fields, cx);
                });
        });
    });

    // Remove-confirm dialog — presence = open (canonical
    // `confirmEntry !== null` gated by the request key host-side).
    if let Some(entry) = &props.confirm {
        render_confirm_dialog(ui, entry, props, cx);
    }
    drop(fields);
}

/// Story/fixture entry alias — same prop bag, kept for symmetry with
/// the sibling `*SurfaceFixture` registrations.
pub fn render_fixture(ui: &mut Ui<'_>, props: &Value, children: &[Node], cx: &mut MountCx) {
    render(ui, props, children, cx);
}
