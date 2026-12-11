//! CPUI port of `SecretsSurfaceView`/`SecretsSurfaceFixture` in
//! `src/components/plugins/services/SecretsSurface.tsx` (issue #939,
//! `secrets.surface`), driven by the `SecretsSurfaceFixture` story
//! fixture.
//!
//! The real surface needs the secrets store + `plugin_call`
//! bridge, so the fixture takes the resolved `SecretsMachineStatus`
//! plus every surface-local `useState` slot (provider probe,
//! resolve report, mutation form state, pending confirm) as props.
//! This module mirrors the view's JSX:
//!
//! - header row: `text-2xs` muted explainer (the nested
//!   `text-muted-foreground/80` span flattens into the run —
//!   recorded alpha diff) + `Refresh` ghost `xs` Button
//!   (`RefreshIcon` sm, `aria-label="Refresh secrets"`).
//! - `loading`/`unavailable` centered `py-4 text-xs` muted lines
//!   (`UNAVAILABLE_LABELS` + ` — {detail}` +
//!   ` (showing last known capability)` when a capability document
//!   is retained); `capability failed:` `text-2xs` destructive.
//! - `mt-3 flex flex-col gap-4` content block when ready or a
//!   capability document exists: Provider section (Probe
//!   reachability ghost button + provider card + reachability
//!   row), Bindings section (selectable binding cards + invalid
//!   bindings), Resolve preview (gated on `commands` containing
//!   `resolve`), Mutations section (inject/run forms gated on
//!   `secretsSupportsMutation`, confirm `Dialog` `max-w-md`),
//!   Config warnings, and the contract footer.
//!
//! VALUE GUARANTEE (ADR-0027): the fixture only carries the same
//! metadata the contract allows — parsers drop value-shaped
//! fields, mutation results render `env_names` (names only) and
//! surface ids. `formatTime` approximates `toLocaleString` with the
//! ISO `YYYY-MM-DD HH:MM` slice like the sibling surfaces;
//! `SelectTrigger` drops `aria-label` on the Web leg and
//! `SelectValue` renders the raw value, so triggers show
//! `workspace`/`right` verbatim; select popups, `flex-wrap` rows,
//! `truncate`, `title` tooltips and scroll clipping are recorded
//! diffs / #940 application scope.

use std::collections::HashSet;

use cpui::accesskit::Role;
use cpui::{IconName, Key, Sizing, Ui};
use serde::Deserialize;
use serde_json::{json, Value};

use super::overlay::{surface, text as txt, text_block, text_center, type_line_height};
use crate::manifest::Node;
use crate::mount::{render_node, MountCx};

const SURFACE_TSX: &str = "src/components/plugins/services/SecretsSurface.tsx";
const UI_BADGE: &str = "src/components/ui/feedback/status-badge.tsx";
const UI_BUTTON: &str = "src/components/ui/actions/button.tsx";
const UI_INPUT: &str = "src/components/ui/fields/input.tsx";
const UI_SELECT: &str = "src/components/ui/fields/select.tsx";
const UI_REFRESH_ICON: &str = "src/components/ui/actions/refresh-icon.tsx";
const UI_DIALOG: &str = "src/components/ui/overlays/dialog.tsx";

/* ------------------------------ fixture props ------------------------- */

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct FixtureProps {
    /// The bound machine — keys the mutation inputs' `stateKey` named
    /// slots (`secrets:{machine}:*`).
    machine: String,
    status: StatusProps,
    capability_error: Option<String>,
    /// `cap` tri-state collapses: absent and explicit `null` both
    /// mean "no capability document" (the TS `undefined`/`null`
    /// distinction only gates the section slots identically).
    cap: Option<CapProps>,
    refreshing: bool,
    selected: Vec<String>,
    provider: Option<ProviderFixtureProps>,
    resolve: Option<ResolveFixtureProps>,
    mutations: Option<MutationsFixtureProps>,
}

impl Default for FixtureProps {
    fn default() -> Self {
        FixtureProps {
            machine: String::new(),
            // TS fixture default: ready on the pinned contract.
            status: StatusProps::Ready {
                contract: "herdr-plugins.secrets/v1".to_string(),
                version: "0.9.0".to_string(),
            },
            capability_error: None,
            cap: None,
            refreshing: false,
            selected: Vec::new(),
            provider: None,
            resolve: None,
            mutations: None,
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
#[allow(dead_code)] // contract/version ride the status for parity; the footer reads capability.contract
enum StatusProps {
    #[default]
    Loading,
    Ready {
        contract: String,
        version: String,
    },
    Unavailable {
        reason: String,
        detail: Option<String>,
    },
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct CapProps {
    contract: Option<String>,
    version: Option<String>,
    plugin: Option<String>,
    provider: Option<ProviderProps>,
    bindings: Vec<BindingProps>,
    invalid_bindings: Vec<InvalidBindingProps>,
    config_warnings: Vec<String>,
    commands: Vec<String>,
    mutation_commands: Vec<String>,
    generated_at: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ProviderProps {
    name: Option<String>,
    domain: Option<String>,
    cli: Option<CliProps>,
    project_id_configured: bool,
    reachability: Option<ReachabilityProps>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct CliProps {
    bin: Option<String>,
    available: bool,
    version: Option<String>,
    detail: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ReachabilityProps {
    status: Option<String>,
    detail: Option<String>,
}

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct BindingProps {
    name: String,
    env: Option<String>,
    #[serde(rename = "ref")]
    refr: Option<String>,
    project_id: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct InvalidBindingProps {
    name: String,
    error: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ProviderFixtureProps {
    probing: bool,
    probe: Option<ReachabilityProps>,
    error: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ResolveFixtureProps {
    report: Option<ResolveReportProps>,
    loading: bool,
    error: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ResolveReportProps {
    ok: bool,
    bindings: Vec<BindingReportProps>,
    generated_at: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct BindingReportProps {
    name: String,
    env: Option<String>,
    #[serde(rename = "ref")]
    refr: Option<String>,
    status: String,
    detail: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct MutationsFixtureProps {
    inject_surface: Option<String>,
    inject_workspace: Option<String>,
    inject_target_pane: Option<String>,
    inject_direction: Option<String>,
    inject_cwd: Option<String>,
    inject_label: Option<String>,
    run_command: Option<String>,
    run_args: Option<String>,
    pending: Option<PendingMutationProps>,
    busy: bool,
    notice: Option<String>,
    error: Option<String>,
    inject_result: Option<InjectResultProps>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
#[allow(dead_code)] // `args` rides the pending payload; the dialog copy names only the command like the Web leg
enum PendingMutationProps {
    Inject { options: InjectOptionsProps },
    Run { command: String, args: String },
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct InjectOptionsProps {
    surface: Option<String>,
    workspace_id: Option<String>,
    target_pane_id: Option<String>,
    direction: Option<String>,
    cwd: Option<String>,
    label: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct InjectResultProps {
    surface: Option<String>,
    pane_id: Option<String>,
    tab_id: Option<String>,
    workspace_id: Option<String>,
    env_names: Vec<String>,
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

/// Styled text run — size/color/medium/mono/truncate knobs. Always
/// single-line (`truncate` is cpui's only nowrap); wrapped in its
/// Tailwind line box since cpui font metrics under-size the rungs.
fn styled_text(
    ui: &mut Ui<'_>,
    s: &str,
    size: f32,
    color: cpui::Color,
    medium: bool,
    mono: bool,
    truncate: bool,
) {
    ui.column()
        .min_h(type_line_height(size))
        .justify_center()
        .children(|ui| {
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
        });
}

/// Painted lucide-class glyph inside hand-rendered rows/buttons —
/// bumps `assets_icon` like the registered glyph components.
fn paint_glyph(ui: &mut Ui<'_>, cx: &mut MountCx, name: IconName, size: f32, color: cpui::Color) {
    cx.assets_icon += 1;
    let index = cx.component_index;
    let suppressed = cx.drop_asset && cx.asset_drop_index == Some(index);
    // `[&_svg]:-mx-0.5` inside `ui.button` — same canvas shrink as
    // refresh_icon et al.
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

/// `SecretsGlyph`-style painted lucide glyph for fixture internals.
fn glyph_node(icon: &str, size: f32) -> Node {
    component(
        SURFACE_TSX,
        "SecretsGlyph",
        json!({ "icon": icon, "size": size }),
        vec![],
    )
}

/// Button children pairing a lucide glyph with its text label —
/// `[glyph, "Label"]` like the Web `<Button><Icon />Label</Button>`.
fn icon_label_children(icon: &str, label: &str) -> Vec<Node> {
    vec![glyph_node(icon, 14.0), text_node(label)]
}

/// `resolveStatus` — verbatim status → StatusBadge status mapping.
fn resolve_status(status: &str) -> &'static str {
    match status {
        "resolved" | "ok" => "ok",
        "unresolved" | "auth_missing" | "config_error" => "error",
        "provider_unreachable" | "provider_error" => "warning",
        _ => "neutral",
    }
}

/// `formatTime` — ISO → `YYYY-MM-DD HH:MM` like the sibling
/// surfaces' approximation (`toLocaleString` has no CPUI analogue;
/// invalid input renders verbatim like the TS `iso` fallback).
fn format_time(iso: Option<&str>) -> String {
    let Some(iso) = iso else {
        return "—".to_string();
    };
    if iso.len() >= 16 && iso.as_bytes().get(4) == Some(&b'-') {
        return format!("{} {}", &iso[..10], &iso[11..16]);
    }
    iso.to_string()
}

/// `UNAVAILABLE_LABELS` lookup.
fn unavailable_label(reason: &str) -> &'static str {
    match reason {
        "not_installed" => "secrets plugin not installed",
        "disabled" => "secrets plugin disabled",
        "incompatible" => "secrets contract incompatible",
        "unreachable" => "secrets host unreachable",
        _ => "secrets unavailable",
    }
}

/// Section heading — `text-2xs font-medium uppercase tracking-wide
/// text-muted-foreground` h3. `heading_label` is the DOM
/// textContent (untransformed); the painted text is the
/// CSS-uppercased form. `fill` mirrors the Web box: block-flow
/// headings stretch, `justify-between` row headings shrink.
fn section_heading(ui: &mut Ui<'_>, heading_label: &str, fill: bool, cx: &MountCx) {
    let t = cx.tokens;
    let painted = heading_label.to_uppercase();
    surface(ui, Role::Heading, heading_label, fill, false, |ui| {
        // tracking-wide letter-spacing has no text-run API —
        // recorded pixel diff.
        styled_text(ui, &painted, 11.0, t.muted_foreground, true, false, false);
    });
}

/// Centered `py-4 text-center text-xs text-muted-foreground` line.
fn centered_status(ui: &mut Ui<'_>, s: &str, cx: &MountCx) {
    let t = cx.tokens;
    ui.column().w_fill().py(16.0).items_center().children(|ui| {
        text_center(ui, s, 12.0, t.muted_foreground);
    });
}

/// `text-2xs text-destructive` error line.
fn error_line(ui: &mut Ui<'_>, s: &str, cx: &MountCx) {
    text_block(ui, s, 11.0, cx.tokens.destructive);
}

/// Closed `Select` — `SelectTrigger` + `SelectValue`. The Web leg
/// drops `SelectTrigger`'s `aria-label` and `SelectValue` renders
/// the raw value, so the trigger shows the value verbatim.
fn select_node(value: &str, width: f32) -> Node {
    component(
        UI_SELECT,
        "Select",
        json!({ "value": value }),
        vec![component(
            UI_SELECT,
            "SelectTrigger",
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

/// `Select` interactivity for the product path — the manifest Select
/// is a static closed trigger (no popup channel), so an overlay
/// canvas cycles `options` on activation and pushes
/// `click:secrets-cycle:{field}:{next}` (recorded diff vs the Web
/// dropdown; same shape as the binding-card toggle).
fn render_cycle_select(
    ui: &mut Ui<'_>,
    field: &str,
    value: &str,
    options: &[&str],
    width: f32,
    cx: &mut MountCx,
) {
    let next = options
        .iter()
        .position(|o| *o == value)
        .map(|i| options[(i + 1) % options.len()])
        .unwrap_or(options[0]);
    ui.stack().w(width).children(|ui| {
        render_node(ui, &select_node(value, width), cx, false);
        let canvas = ui
            .canvas(Sizing::FILL, Sizing::FILL)
            .aria_role(Role::Button)
            .aria_label(format!("{field}: {value}"))
            .keys(&[Key::Space, Key::Enter])
            .paint(|_| {});
        if canvas.clicked()
            || ui.key_pressed_on(&canvas, Key::Space)
            || ui.key_pressed_on(&canvas, Key::Enter)
        {
            cx.events.push(format!("click:secrets-cycle:{field}:{next}"));
        }
    });
}

/// `Input size="sm"` — Tailwind width classes have no manifest
/// channel; callers wrap the node in a sized column. `state_key`
/// opts the field into `MountCx.named_inputs` readback (the
/// product-path `onChange` channel — issue #1015).
fn input_node(value: &str, placeholder: &str, aria_label: &str, state_key: &str) -> Node {
    component(
        UI_INPUT,
        "Input",
        json!({
            "size": "sm",
            "value": value,
            "placeholder": placeholder,
            "aria-label": aria_label,
            "stateKey": state_key,
        }),
        vec![],
    )
}

/// Render an input node inside a fixed-width column (`w-32`→128,
/// `w-24`→96, `w-28`→112, `w-48`→192 approximations).
fn render_sized_input(
    ui: &mut Ui<'_>,
    node: Node,
    width: f32,
    cx: &mut MountCx,
) {
    ui.column().w(width).children(|ui| {
        render_node(ui, &node, cx, false);
    });
}

/// Render an input node inside a `min-w-* flex-1` column.
fn render_flex_input(ui: &mut Ui<'_>, node: Node, min_w: f32, cx: &mut MountCx) {
    ui.column().w_fill().min_w(min_w).children(|ui| {
        render_node(ui, &node, cx, false);
    });
}

/* ---------------------------- provider section ------------------------ */

fn provider_section(
    ui: &mut Ui<'_>,
    cap: &CapProps,
    slot: &ProviderFixtureProps,
    cx: &mut MountCx,
) {
    let t = cx.tokens;
    let Some(provider) = &cap.provider else {
        return;
    };
    // `flex flex-col gap-1.5` section.
    ui.column().w_fill().gap(6.0).children(|ui| {
        // header row: h3 + Probe button.
        ui.row().w_fill().items_center().justify_between().children(|ui| {
            section_heading(ui, "Provider", false, cx);
            let label = if slot.probing { "Probing…" } else { "Probe reachability" };
            render_node(
                ui,
                &button_node(
                    json!({
                        "size": "xs",
                        "variant": "ghost",
                        "disabled": slot.probing,
                        "title": "capability --probe: classify provider reachability/auth via a guaranteed-absent sentinel — never touches a real secret",
                    }),
                    icon_label_children("shield-check", label),
                ),
                cx,
                false,
            );
        });
        // provider card — `rounded-md border border-border/60 px-2
        // py-1.5` `flex min-w-0 flex-col gap-0.5`.
        ui.column()
            .w_fill()
            .min_w(0.0)
            .gap(2.0)
            .px(8.0)
            .py(6.0)
            .rounded(6.0)
            .border(1.0, t.border.alpha(0.6))
            .children(|ui| {
                // line 1: name + domain (mono, flex-1 truncate) +
                // project-id badge.
                ui.row().w_fill().min_w(0.0).items_center().gap(8.0).children(|ui| {
                    txt(
                        ui,
                        provider.name.as_deref().unwrap_or("provider"),
                        11.0,
                        t.muted_foreground,
                    );
                    ui.column().w_fill().min_w(0.0).children(|ui| {
                        styled_text(
                            ui,
                            provider.domain.as_deref().unwrap_or("—"),
                            11.0,
                            t.foreground,
                            false,
                            true,
                            true,
                        );
                    });
                    render_node(
                        ui,
                        &badge_node(
                            if provider.project_id_configured { "ok" } else { "warning" },
                            if provider.project_id_configured {
                                "project id set"
                            } else {
                                "no project id"
                            },
                        ),
                        cx,
                        false,
                    );
                });
                if let Some(cli) = &provider.cli {
                    // cli row — `flex min-w-0 flex-wrap items-center
                    // gap-x-3 gap-y-0.5 text-2xs muted`.
                    ui.row()
                        .w_fill()
                        .min_w(0.0)
                        .items_center()
                        .gap(12.0)
                        .children(|ui| {
                            let mut head = format!("cli {} ", cli.bin.as_deref().unwrap_or("?"));
                            head.push_str(if cli.available { "available" } else { "missing" });
                            styled_text(ui, &head, 11.0, t.muted_foreground, false, false, true);
                            if let Some(v) = &cli.version {
                                styled_text(ui, v, 11.0, t.muted_foreground, false, true, true);
                            }
                            if let Some(d) = &cli.detail {
                                styled_text(
                                    ui,
                                    d,
                                    11.0,
                                    t.muted_foreground.alpha(0.7),
                                    false,
                                    false,
                                    true,
                                );
                            }
                        });
                }
                // reachability — probe result wins over the
                // capability document's last report.
                let reachability = slot.probe.as_ref().or(provider.reachability.as_ref());
                if let Some(reach) = reachability {
                    ui.row().w_fill().min_w(0.0).items_center().gap(8.0).children(|ui| {
                        txt(ui, "reachability", 11.0, t.muted_foreground);
                        render_node(
                            ui,
                            &badge_node(
                                resolve_status(reach.status.as_deref().unwrap_or("unknown")),
                                reach.status.as_deref().unwrap_or("unknown"),
                            ),
                            cx,
                            false,
                        );
                        if let Some(d) = &reach.detail {
                            styled_text(
                                ui,
                                d,
                                11.0,
                                t.muted_foreground.alpha(0.7),
                                false,
                                false,
                                true,
                            );
                        }
                        txt(
                            ui,
                            if slot.probe.is_some() {
                                "(probed now)"
                            } else {
                                "(last capability report)"
                            },
                            11.0,
                            t.muted_foreground.alpha(0.7),
                        );
                    });
                }
            });
        if let Some(err) = &slot.error {
            error_line(ui, &format!("probe failed: {err}"), cx);
        }
    });
}

/* ---------------------------- bindings section ------------------------ */

/// One selectable binding card — Web `<button aria-pressed>` with
/// `border-primary/60 bg-accent/40` when selected.
fn binding_card(
    ui: &mut Ui<'_>,
    binding: &BindingProps,
    selected: bool,
    cx: &mut MountCx,
) {
    let t = cx.tokens;
    // Accessible name = the card's textContent — Web concatenates the
    // child text nodes with no separator.
    let mut acc = binding.name.clone();
    acc.push_str(binding.env.as_deref().unwrap_or("—"));
    if let Some(pid) = &binding.project_id {
        acc.push_str(&format!("project {pid}"));
    }
    acc.push_str(binding.refr.as_deref().unwrap_or("—"));
    // `aria-pressed` toggle button — the stack + overlay canvas is the
    // `surface()` shape plus click/key activation pushing the routed
    // `binding-toggle` event the product host consumes.
    ui.stack().w_fill().children(|ui| {
        ui.column()
            .w_fill()
            .min_w(0.0)
            .gap(2.0)
            .px(8.0)
            .py(6.0)
            .rounded(6.0)
            .border(1.0, if selected { t.primary.alpha(0.6) } else { t.border.alpha(0.6) })
            .when(selected, |el| el.bg(t.accent.alpha(0.4)))
            .children(|ui| {
                ui.row().w_fill().min_w(0.0).items_center().gap(8.0).children(|ui| {
                    txt(ui, &binding.name, 11.0, t.muted_foreground);
                    ui.column().w_fill().min_w(0.0).children(|ui| {
                        styled_text(
                            ui,
                            binding.env.as_deref().unwrap_or("—"),
                            11.0,
                            t.foreground,
                            false,
                            true,
                            true,
                        );
                    });
                    if let Some(pid) = &binding.project_id {
                        styled_text(
                            ui,
                            &format!("project {pid}"),
                            11.0,
                            t.muted_foreground.alpha(0.7),
                            false,
                            false,
                            false,
                        );
                    }
                });
                styled_text(
                    ui,
                    binding.refr.as_deref().unwrap_or("—"),
                    11.0,
                    t.muted_foreground.alpha(0.8),
                    false,
                    true,
                    true,
                );
            });
        let canvas = ui
            .canvas(Sizing::FILL, Sizing::FILL)
            .aria_role(Role::Button)
            .aria_label(acc.clone())
            .keys(&[Key::Space, Key::Enter])
            .paint(|_| {});
        if canvas.clicked()
            || ui.key_pressed_on(&canvas, Key::Space)
            || ui.key_pressed_on(&canvas, Key::Enter)
        {
            cx.events.push(format!("click:binding-toggle:{}", binding.name));
        }
    });
}

fn bindings_section(
    ui: &mut Ui<'_>,
    cap: &CapProps,
    selected: &HashSet<String>,
    cx: &mut MountCx,
) {
    let t = cx.tokens;
    ui.column().w_fill().gap(6.0).children(|ui| {
        // `Bindings ` + normal-case muted span — DOM textContent is
        // the joined label.
        section_heading(
            ui,
            "Bindings (metadata only — select rows for resolve / inject / run)",
            false,
            cx,
        );
        if cap.bindings.is_empty() && cap.invalid_bindings.is_empty() {
            txt(
                ui,
                "no bindings declared in config.json on this host",
                11.0,
                t.muted_foreground,
            );
        } else {
            ui.column().w_fill().gap(4.0).children(|ui| {
                for binding in &cap.bindings {
                    binding_card(ui, binding, selected.contains(&binding.name), cx);
                }
                for invalid in &cap.invalid_bindings {
                    // `border-destructive/40` card.
                    ui.column()
                        .w_fill()
                        .min_w(0.0)
                        .gap(2.0)
                        .px(8.0)
                        .py(6.0)
                        .rounded(6.0)
                        .border(1.0, t.destructive.alpha(0.4))
                        .children(|ui| {
                            ui.row().w_fill().min_w(0.0).items_center().gap(8.0).children(|ui| {
                                render_node(ui, &badge_node("error", &invalid.name), cx, false);
                                txt(ui, "invalid binding", 11.0, t.destructive);
                            });
                            if let Some(err) = &invalid.error {
                                txt(ui, err, 11.0, t.muted_foreground);
                            }
                        });
                }
            });
        }
    });
}

/* ---------------------------- resolve preview ------------------------- */

fn resolve_section(
    ui: &mut Ui<'_>,
    cap: &CapProps,
    selected_names: &[String],
    slot: &ResolveFixtureProps,
    cx: &mut MountCx,
) {
    let t = cx.tokens;
    // `secretsSupports(capability, "resolve")`.
    if !cap.commands.iter().any(|c| c == "resolve") {
        return;
    }
    ui.column().w_fill().gap(6.0).children(|ui| {
        ui.row().w_fill().items_center().justify_between().children(|ui| {
            section_heading(ui, "Resolve preview", false, cx);
            let label = if slot.loading { "Resolving…" } else { "Preview resolve" };
            render_node(
                ui,
                &button_node(
                    json!({
                        "size": "xs",
                        "variant": "ghost",
                        "disabled": slot.loading || selected_names.is_empty(),
                        "title": "Metadata-only: resolves each selected binding against the provider, discards the values, reports statuses. Secret values are never returned.",
                    }),
                    icon_label_children("play", label),
                ),
                cx,
                false,
            );
        });
        txt(
            ui,
            "metadata-only check — the contract has no value-returning command; statuses only",
            11.0,
            t.muted_foreground.alpha(0.7),
        );
        if let Some(err) = &slot.error {
            error_line(ui, &format!("resolve failed: {err}"), cx);
        }
        if let Some(report) = &slot.report {
            ui.column().w_fill().min_w(0.0).gap(4.0).children(|ui| {
                ui.row().w_fill().min_w(0.0).items_center().gap(8.0).children(|ui| {
                    render_node(
                        ui,
                        &badge_node(
                            if report.ok { "ok" } else { "warning" },
                            if report.ok { "all resolved" } else { "not all resolved" },
                        ),
                        cx,
                        false,
                    );
                    if let Some(generated) = &report.generated_at {
                        txt(ui, &format_time(Some(generated)), 11.0, t.muted_foreground.alpha(0.7));
                    }
                });
                for row in &report.bindings {
                    ui.column()
                        .w_fill()
                        .min_w(0.0)
                        .gap(2.0)
                        .px(8.0)
                        .py(6.0)
                        .rounded(6.0)
                        .border(1.0, t.border.alpha(0.6))
                        .children(|ui| {
                            ui.row().w_fill().min_w(0.0).items_center().gap(8.0).children(|ui| {
                                txt(ui, &row.name, 11.0, t.muted_foreground);
                                ui.column().w_fill().min_w(0.0).children(|ui| {
                                    styled_text(
                                        ui,
                                        row.env.as_deref().unwrap_or("—"),
                                        11.0,
                                        t.foreground,
                                        false,
                                        true,
                                        true,
                                    );
                                });
                                render_node(
                                    ui,
                                    &badge_node(resolve_status(&row.status), &row.status),
                                    cx,
                                    false,
                                );
                            });
                            ui.row().w_fill().min_w(0.0).items_center().gap(12.0).children(|ui| {
                                if let Some(r) = &row.refr {
                                    styled_text(ui, r, 11.0, t.muted_foreground, false, true, true);
                                }
                                if let Some(d) = &row.detail {
                                    styled_text(
                                        ui,
                                        d,
                                        11.0,
                                        t.muted_foreground.alpha(0.7),
                                        false,
                                        false,
                                        true,
                                    );
                                }
                            });
                        });
                }
            });
        }
    });
}

/* ------------------------------ mutations ----------------------------- */

/// `secretsSupportsMutation` — local allowlist ∩ `commands` ∩
/// non-empty `mutation_commands` membership.
fn supports_mutation_fixture(cap: &CapProps, command: &str) -> bool {
    if !matches!(command, "run" | "inject") {
        return false;
    }
    if !cap.commands.iter().any(|c| c == command) {
        return false;
    }
    if !cap.mutation_commands.is_empty() && !cap.mutation_commands.iter().any(|c| c == command) {
        return false;
    }
    true
}

/// pendingCopy — the confirm dialog's title/description/confirm
/// label, verbatim from the view.
fn pending_copy(
    pending: &PendingMutationProps,
    names: &[String],
    env_names: &[String],
) -> (String, String, &'static str) {
    match pending {
        PendingMutationProps::Inject { options } => {
            let surface = options.surface.as_deref().unwrap_or("workspace");
            (
                "Inject secrets into a new herdr surface?".to_string(),
                format!(
                    "Resolves {} and creates a {} carrying env {}. Values are injected into the surface's environment — never displayed.",
                    names.join(", "),
                    surface,
                    env_names.join(", ")
                ),
                "Inject",
            )
        }
        PendingMutationProps::Run { command, .. } => (
            "Run command with resolved secrets?".to_string(),
            format!(
                "Resolves {} and spawns `{}` with env {}. The child's stdio is inherited plugin-side and is NOT streamed through this surface — a silent successful run reports as a bridge error.",
                names.join(", "),
                command,
                env_names.join(", ")
            ),
            "Run",
        ),
    }
}

fn mutations_section(
    ui: &mut Ui<'_>,
    cap: &CapProps,
    selected: &[BindingProps],
    props: &FixtureProps,
    cx: &mut MountCx,
) {
    let t = cx.tokens;
    let can_run = supports_mutation_fixture(cap, "run");
    let can_inject = supports_mutation_fixture(cap, "inject");
    if !can_run && !can_inject {
        return;
    }
    // `names`/`envNames` from the selected bindings in capability
    // order (the fixture's `selected` prop is already the filtered
    // list order — bindings order preserved by the manifest).
    let names: Vec<String> = selected.iter().map(|b| b.name.clone()).collect();
    let env_names: Vec<String> = selected
        .iter()
        .filter_map(|b| b.env.clone())
        .collect();

    if names.is_empty() {
        ui.column().w_fill().gap(6.0).children(|ui| {
            section_heading(ui, "Mutations", false, cx);
            txt(
                ui,
                "select at least one binding above to enable inject / run",
                11.0,
                t.muted_foreground,
            );
        });
        return;
    }

    let mut_slot = props.mutations.as_ref();
    let inject_surface = mut_slot
        .and_then(|m| m.inject_surface.as_deref())
        .unwrap_or("workspace")
        .to_string();
    let inject_workspace = mut_slot
        .and_then(|m| m.inject_workspace.clone())
        .unwrap_or_default();
    let inject_target_pane = mut_slot
        .and_then(|m| m.inject_target_pane.clone())
        .unwrap_or_default();
    let inject_direction = mut_slot
        .and_then(|m| m.inject_direction.as_deref())
        .unwrap_or("right")
        .to_string();
    let inject_cwd = mut_slot
        .and_then(|m| m.inject_cwd.clone())
        .unwrap_or_default();
    let inject_label = mut_slot
        .and_then(|m| m.inject_label.clone())
        .unwrap_or_default();
    let run_command = mut_slot
        .and_then(|m| m.run_command.clone())
        .unwrap_or_default();
    let run_args = mut_slot
        .and_then(|m| m.run_args.clone())
        .unwrap_or_default();
    let pending = mut_slot.and_then(|m| m.pending.as_ref());
    let busy = mut_slot.map(|m| m.busy).unwrap_or(false);

    ui.column().w_fill().gap(6.0).children(|ui| {
        // `Mutations ` + normal-case span — joined DOM label.
        let heading_label = format!("Mutations ({} → {})", names.join(", "), env_names.join(", "));
        section_heading(ui, &heading_label, false, cx);
        // form card — `rounded-md border border-border/60 px-2 py-2`
        // `flex flex-col gap-2`.
        ui.column()
            .w_fill()
            .gap(8.0)
            .px(8.0)
            .py(8.0)
            .rounded(6.0)
            .border(1.0, t.border.alpha(0.6))
            .children(|ui| {
                if can_inject {
                    // `flex flex-wrap items-center gap-1.5` inject row.
                    ui.row().w_fill().items_center().gap(6.0).children(|ui| {
                        txt(ui, "inject into", 11.0, t.muted_foreground);
                        render_cycle_select(
                            ui,
                            "inject-surface",
                            &inject_surface,
                            &["workspace", "tab", "pane"],
                            128.0,
                            cx,
                        );
                        if inject_surface != "workspace" {
                            render_sized_input(
                                ui,
                                input_node(
                                    &inject_workspace,
                                    "workspace id",
                                    "Target workspace",
                                    &format!("secrets:{}:inject-workspace", props.machine),
                                ),
                                128.0,
                                cx,
                            );
                        }
                        if inject_surface == "pane" {
                            render_sized_input(
                                ui,
                                input_node(
                                    &inject_target_pane,
                                    "target pane id",
                                    "Target pane",
                                    &format!("secrets:{}:inject-pane", props.machine),
                                ),
                                128.0,
                                cx,
                            );
                            render_cycle_select(
                                ui,
                                "inject-direction",
                                &inject_direction,
                                &["right", "down"],
                                96.0,
                                cx,
                            );
                        }
                        render_flex_input(
                            ui,
                            input_node(
                                &inject_cwd,
                                "cwd (optional)",
                                "Working directory",
                                &format!("secrets:{}:inject-cwd", props.machine),
                            ),
                            128.0,
                            cx,
                        );
                        render_flex_input(
                            ui,
                            input_node(
                                &inject_label,
                                "label (optional)",
                                "Surface label",
                                &format!("secrets:{}:inject-label", props.machine),
                            ),
                            128.0,
                            cx,
                        );
                        render_node(
                            ui,
                            &button_node(
                                json!({ "size": "xs", "variant": "default", "disabled": busy }),
                                icon_label_children("plus", "Inject…"),
                            ),
                            cx,
                            false,
                        );
                    });
                }
                if can_run {
                    // `flex flex-wrap items-center gap-1.5` run row.
                    ui.row().w_fill().items_center().gap(6.0).children(|ui| {
                        txt(ui, "run", 11.0, t.muted_foreground);
                        render_flex_input(
                            ui,
                            input_node(
                                &run_command,
                                "command (e.g. infisical run -- printenv)",
                                "Command to run",
                                &format!("secrets:{}:run-command", props.machine),
                            ),
                            192.0,
                            cx,
                        );
                        render_flex_input(
                            ui,
                            input_node(
                                &run_args,
                                "args (space-separated)",
                                "Command arguments",
                                &format!("secrets:{}:run-args", props.machine),
                            ),
                            128.0,
                            cx,
                        );
                        render_node(
                            ui,
                            &button_node(
                                json!({
                                    "size": "xs",
                                    "variant": "default",
                                    "disabled": busy || run_command.trim().is_empty(),
                                }),
                                icon_label_children("play", "Run…"),
                            ),
                            cx,
                            false,
                        );
                    });
                }
                if busy {
                    txt(ui, "working…", 11.0, t.muted_foreground);
                }
                if let Some(m) = mut_slot {
                    if let Some(notice) = &m.notice {
                        txt(ui, notice, 11.0, t.muted_foreground);
                    }
                    if let Some(err) = &m.error {
                        error_line(ui, &format!("mutation failed: {err}"), cx);
                    }
                    if let Some(result) = &m.inject_result {
                        // `flex flex-wrap items-center gap-1.5` result
                        // row — ids + env NAMES only.
                        ui.row().w_fill().min_w(0.0).items_center().gap(6.0).children(|ui| {
                            let mut head = result.surface.clone().unwrap_or_else(|| "?".into());
                            if let Some(ws) = &result.workspace_id {
                                head.push_str(&format!(" · ws {ws}"));
                            }
                            if let Some(tab) = &result.tab_id {
                                head.push_str(&format!(" · tab {tab}"));
                            }
                            if let Some(pane) = &result.pane_id {
                                head.push_str(&format!(" · pane {pane}"));
                            }
                            txt(ui, &head, 11.0, t.muted_foreground);
                            for name in &result.env_names {
                                styled_text(ui, name, 11.0, t.muted_foreground, false, true, false);
                            }
                        });
                    }
                }
            });

        // Confirm dialog — `Dialog open={pending !== null}`,
        // `DialogContent max-w-md`; presence = open.
        if let Some(p) = pending {
            let (title, description, confirm) = pending_copy(p, &names, &env_names);
            let is_run = matches!(p, PendingMutationProps::Run { .. });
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
                                        vec![text_node(&title)],
                                    ),
                                    component(
                                        UI_DIALOG,
                                        "DialogDescription",
                                        json!({}),
                                        vec![text_node(&description)],
                                    ),
                                ],
                            ),
                            component(
                                UI_DIALOG,
                                "DialogFooter",
                                json!({}),
                                vec![
                                    component(
                                        UI_BUTTON,
                                        "Button",
                                        json!({ "size": "sm", "variant": "ghost", "disabled": busy }),
                                        vec![text_node("Cancel")],
                                    ),
                                    component(
                                        UI_BUTTON,
                                        "Button",
                                        json!({
                                            "size": "sm",
                                            "variant": if is_run { "destructive" } else { "default" },
                                            "disabled": busy,
                                        }),
                                        vec![text_node(if busy { "Working…" } else { confirm })],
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
    });
}

/* ---------------------------- config warnings ------------------------- */

fn warnings_section(ui: &mut Ui<'_>, cap: &CapProps, cx: &MountCx) {
    if cap.config_warnings.is_empty() {
        return;
    }
    let t = cx.tokens;
    ui.column().w_fill().gap(4.0).children(|ui| {
        section_heading(ui, "Config warnings", false, cx);
        for warning in &cap.config_warnings {
            txt(ui, warning, 11.0, t.warning);
        }
    });
}

/* --------------------------------- view -------------------------------- */

fn render_view(ui: &mut Ui<'_>, props: &FixtureProps, cx: &mut MountCx) {
    let t = cx.tokens;
    let cap = props.cap.as_ref();
    let selected: HashSet<String> = props.selected.iter().cloned().collect();
    // `selectedBindings`/`selectedNames` — capability.bindings
    // order filtered by the selection.
    let selected_bindings: Vec<BindingProps> = cap
        .map(|c| {
            c.bindings
                .iter()
                .filter(|b| selected.contains(&b.name))
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    let selected_names: Vec<String> = selected_bindings.iter().map(|b| b.name.clone()).collect();

    // `flex h-full min-h-0 flex-col` > `… overflow-y-auto p-3`.
    ui.column().w_fill().h_fill().children(|ui| {
        ui.column().w_fill().h_fill().p(12.0).children(|ui| {
            // header row: `flex items-start justify-between gap-2`.
            ui.row().w_fill().items_start().gap(8.0).children(|ui| {
                ui.column().w_fill().min_w(0.0).children(|ui| {
                    // explainer — main run + `text-muted-foreground/80`
                    // span flattened (recorded alpha diff).
                    styled_text(
                        ui,
                        "Secret bindings from the rebuildup.secrets plugin — declared env names resolved against Infisical and injected into child processes or new herdr surfaces. Secret values are never displayed, logged, or placed in argv (ADR-0027); resolve reports statuses only.",
                        11.0,
                        t.muted_foreground,
                        false,
                        false,
                        false,
                    );
                });
                render_node(
                    ui,
                    &button_node(
                        json!({
                            "size": "xs",
                            "variant": "ghost",
                            "disabled": props.refreshing,
                            "aria-label": "Refresh secrets",
                            "ariaLabel": "Refresh secrets",
                        }),
                        vec![
                            component(
                                UI_REFRESH_ICON,
                                "RefreshIcon",
                                json!({
                                    "refreshing": props.refreshing,
                                    "size": "sm",
                                }),
                                vec![],
                            ),
                            text_node("Refresh"),
                        ],
                    ),
                    cx,
                    false,
                );
            });

            match &props.status {
                StatusProps::Loading => {
                    centered_status(ui, "loading secrets…", cx);
                }
                StatusProps::Unavailable { reason, detail } => {
                    let mut line = unavailable_label(reason).to_string();
                    if let Some(d) = detail {
                        line.push_str(&format!(" — {d}"));
                    }
                    if cap.is_some() {
                        line.push_str(" (showing last known capability)");
                    }
                    centered_status(ui, &line, cx);
                }
                StatusProps::Ready { .. } => {}
            }

            if let Some(err) = &props.capability_error {
                error_line(ui, &format!("capability failed: {err}"), cx);
            }

            let ready_or_cap = matches!(props.status, StatusProps::Ready { .. }) || cap.is_some();
            if ready_or_cap {
                match cap {
                    Some(cap) => {
                        // `mt-3 flex flex-col gap-4` content block.
                        ui.column().w_fill().children(|ui| {
                            ui.column().h(12.0);
                            ui.column().w_fill().gap(16.0).children(|ui| {
                                if let Some(slot) = props.provider.as_ref() {
                                    provider_section(ui, cap, slot, cx);
                                } else {
                                    provider_section(ui, cap, &ProviderFixtureProps::default(), cx);
                                }
                                bindings_section(ui, cap, &selected, cx);
                                if let Some(slot) = props.resolve.as_ref() {
                                    resolve_section(ui, cap, &selected_names, slot, cx);
                                } else {
                                    resolve_section(
                                        ui,
                                        cap,
                                        &selected_names,
                                        &ResolveFixtureProps::default(),
                                        cx,
                                    );
                                }
                                mutations_section(ui, cap, &selected_bindings, props, cx);
                                warnings_section(ui, cap, cx);
                                // footer — `contract … · plugin …
                                // v… · reported …`.
                                let mut line = format!(
                                    "contract {} · plugin {} v{}",
                                    cap.contract.clone().unwrap_or_else(|| "herdr-plugins.secrets/v1".into()),
                                    cap.plugin.clone().unwrap_or_else(|| "rebuildup.secrets".into()),
                                    cap.version.clone().filter(|v| !v.is_empty()).unwrap_or_else(|| "?".into()),
                                );
                                if cap.generated_at.is_some() {
                                    line.push_str(&format!(
                                        " · reported {}",
                                        format_time(cap.generated_at.as_deref())
                                    ));
                                }
                                txt(ui, &line, 11.0, t.muted_foreground.alpha(0.7));
                            });
                        });
                    }
                    None => {
                        centered_status(ui, "capability document unavailable on this host", cx);
                    }
                }
            }
        });
    });
}

/// `SecretsSurfaceFixture` — the story entry point.
pub fn render_fixture(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let parsed: FixtureProps = serde_json::from_value(props.clone()).unwrap_or_default();
    render_view(ui, &parsed, cx);
}

/* ------------------------------ glyph --------------------------------- */

/// `SecretsGlyph` — lucide-class icon for fixture internals.
/// Approximations: `play`→`Play`, `plus`→`Plus`,
/// `shield-check`→`ShieldCheck`.
pub fn render_glyph(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let name = match props.get("icon").and_then(Value::as_str).unwrap_or("") {
        "play" => IconName::Play,
        "plus" => IconName::Plus,
        "shield-check" => IconName::ShieldCheck,
        _ => IconName::Sparkle,
    };
    let size = props.get("size").and_then(Value::as_f64).unwrap_or(16.0) as f32;
    paint_glyph(ui, cx, name, size, cx.tokens.muted_foreground);
}
