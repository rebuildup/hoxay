//! CPUI port of `src/components/ui/feedback/toast.tsx` + `toast.logic.ts`
//! (issue #956, program #908).
//!
//! Spec source: `toast.logic.ts` is ported verbatim (layout math,
//! action visibility, collapsed-content rule); `toast.tsx`'s pure
//! helpers (`toastAgeLabel`, `toastMetaParts`) likewise. The visual
//! layer ports the `ToastFixture` story path: a `dropdown-glass`
//! card (approximated to the solid `--popover` surface + border +
//! shadow, same as the other overlay ports), corner dismiss orb,
//! type icon, title/description/meta/action rows.
//!
//! Recorded approximations vs the Web leg:
//! - Portal/viewport `position: fixed` becomes `ui.overlay(Place::At)`
//!   in window coordinates; the stack's collapsed peek/scale transform
//!   is approximated by equivalent offsets plus per-metric scaling
//!   (CPUI has no transforms — see below).
//! - Toast heights are *estimated* from content (`estimate_height`)
//!   because CPUI has no layout-time text measurement outside paint;
//!   collapsed-behind card heights therefore approximate the Web
//!   leg's measured `--toast-frontmost-height`.
//! - Entry transitions and swipe-to-dismiss are runtime scope — the
//!   exit fade (`TOAST_EXIT_MS`, `MountCx.ending_started`) is ported
//!   for the live mount, and the enter fade+translate rides `Ui::fade`
//!   (live path only: the Web leg's `data-starting-style` transform —
//!   top-right slides in from the right edge, other top positions drop
//!   from above, bottom positions rise from below; fixture/evidence
//!   mounts keep rendering the settled position). The exit fade+translate
//!   is ported for the live mount (`data-ending-style`: top-right exits
//!   right, every other position drops down); swipe gestures remain
//!   deferred to the application slice.
//!   The Web leg's enter animation can leave `translateX` residue in
//!   story evidence (observed ~66px on `attention.notices`); CPUI
//!   fixtures render the final position, which the geometry axis
//!   records as a diff.
//! - `priority === "high"` toasts render `role="alertdialog"` plus a
//!   visually-hidden `role="alert"` live region whose label is
//!   title+description concatenated (Base UI assertive announcement);
//!   low-priority toasts stay `role="dialog"` with no announcer.
//! - The collapsed deck's `transform: scale()` is reproduced by
//!   scaling every inner metric (padding, gaps, text size, chip
//!   metrics, orb size) about the `origin-top`/`origin-bottom` edge —
//!   CPUI has no transform primitive. Residual sub-pixel diffs vs the
//!   Web leg's fractional transforms are expected.
//! - `data.actionIcon` never renders on the Web leg either:
//!   `ToastAction` computes `children = actionProps.children ??
//!   elementProps.children`, and `actionProps.children` (the label) is
//!   always set — the JSX `<ActionIcon/>` inside `<Toast.Action>` is
//!   discarded. Verified against `@base-ui/react` ToastAction.js; the
//!   CPUI chip renders the label only, matching observed DOM.
//! - Action-chip width carries the program-wide font-advance
//!   divergence (CPUI system font vs the Web leg's font): the spec
//!   padding/border are preserved rather than compensating.

use std::collections::{HashMap, HashSet};
use std::time::{SystemTime, UNIX_EPOCH};

use cpui::accesskit::Role;
use cpui::{Color, Place, Rect, Sizing, Ui};
use crate::lucide::Icon;
use serde_json::Value;

use super::overlay::{prop_f32, prop_str};
use crate::manifest::Node;
use crate::mount::MountCx;

// ---------------------------------------------------------------------------
// toast.logic.ts port (verbatim semantics)
// ---------------------------------------------------------------------------

/// `hasVisibleToastAction`: Base UI `actionProps` count as visible only
/// with defined `children` that is not null/false/"". The CPUI
/// representation carries the label as `Option<String>`, so `Some("")`
/// is the only invisible case (`children: 0`-style truthy non-strings
/// cannot arrive through the manifest).
pub fn has_visible_toast_action(action_label: Option<&str>) -> bool {
    action_label.is_some_and(|l| !l.is_empty())
}

/// `shouldHideCollapsedToastContent`: only stacked-behind toasts hide
/// their content while the deck is collapsed.
pub fn should_hide_collapsed_toast_content(visible_index: usize, visible_count: usize) -> bool {
    if visible_count <= 1 {
        return false;
    }
    visible_index > 0
}

fn normalize_toast_height(height: Option<f32>) -> f32 {
    height.filter(|h| h.is_finite() && *h > 0.0).unwrap_or(0.0)
}

/// One laid-out toast: `visible_index` counts *live* (non-ending)
/// toasts while `offset_y` stacks every toast's measured height —
/// mirrors `VisibleToastLayoutItem` in `toast.logic.ts`.
pub struct VisibleToastLayoutItem<'a, T> {
    pub toast: &'a T,
    pub visible_index: usize,
    pub offset_y: f32,
}

pub struct VisibleToastLayout<'a, T> {
    pub frontmost_height: f32,
    pub items: Vec<VisibleToastLayoutItem<'a, T>>,
}

/// `buildVisibleToastLayout`: ending toasts keep a full-index slot but
/// do not advance the live index; every toast advances the full
/// offset. `height`/`ending` extract the per-toast fields the TS
/// version reads structurally.
pub fn build_visible_toast_layout<'a, T>(
    toasts: &'a [T],
    height: impl Fn(&T) -> Option<f32>,
    ending: impl Fn(&T) -> bool,
) -> VisibleToastLayout<'a, T> {
    let mut full_index = 0usize;
    let mut full_offset_y = 0.0f32;
    let mut live_index = 0usize;
    let mut live_offset_y = 0.0f32;
    let mut items = Vec::with_capacity(toasts.len());

    for toast in toasts {
        let h = normalize_toast_height(height(toast));
        if ending(toast) {
            items.push(VisibleToastLayoutItem {
                toast,
                visible_index: full_index,
                offset_y: full_offset_y,
            });
            full_offset_y += h;
            full_index += 1;
            continue;
        }
        items.push(VisibleToastLayoutItem {
            toast,
            visible_index: live_index,
            offset_y: live_offset_y,
        });
        full_offset_y += h;
        full_index += 1;
        live_offset_y += h;
        live_index += 1;
    }

    let frontmost = toasts.iter().find(|t| !ending(t));
    VisibleToastLayout {
        frontmost_height: frontmost
            .map(|t| normalize_toast_height(height(t)))
            .unwrap_or(0.0),
        items,
    }
}

// ---------------------------------------------------------------------------
// toast.tsx pure helpers
// ---------------------------------------------------------------------------

/// `toastAgeLabel`: "just now" / "Nm ago" / "Nh ago" / date fallback.
/// The Web leg's `toLocaleString` is locale-dependent; the CPUI port
/// emits a fixed `YYYY-MM-DD HH:MM` UTC rendering (recorded diff —
/// only reachable for notices older than 24h, which fixtures avoid).
pub fn toast_age_label(created_at_ms: f64, now_ms: f64) -> String {
    let seconds = ((now_ms - created_at_ms) / 1000.0).round().max(0.0);
    if seconds < 45.0 {
        return "just now".to_string();
    }
    let minutes = (seconds / 60.0).round();
    if minutes < 60.0 {
        return format!("{minutes}m ago");
    }
    let hours = (minutes / 60.0).round();
    if hours < 24.0 {
        return format!("{hours}h ago");
    }
    format_date_utc(created_at_ms)
}

/// Days since 1970-01-01 → (year, month, day) — Howard Hinnant's
/// civil-from-days algorithm.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365; // [0, 399]
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32; // [1, 12]
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn format_date_utc(ms: f64) -> String {
    let secs = (ms / 1000.0).floor() as i64;
    let days = secs.div_euclid(86_400);
    let sod = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}",
        sod / 3600,
        (sod % 3600) / 60
    )
}

/// `toastMetaParts`: `[context, ageLabel]` trimmed, blanks dropped.
pub fn toast_meta_parts(
    context: Option<&str>,
    created_at_ms: Option<f64>,
    now_ms: f64,
) -> Vec<String> {
    let age = created_at_ms.map(|c| toast_age_label(c, now_ms));
    [context, age.as_deref()]
        .into_iter()
        .flatten()
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(str::to_string)
        .collect()
}

// ---------------------------------------------------------------------------
// Toast data + manager (app-facing queue; timers deferred)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Error,
    Info,
    Success,
    Warning,
}

impl ToastKind {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "error" => Self::Error,
            "info" => Self::Info,
            "success" => Self::Success,
            "warning" => Self::Warning,
            _ => return None,
        })
    }

    /// `TOAST_ICONS` mapping — canonical lucide glyphs
    /// (`CircleAlertIcon`/`InfoIcon`/`CircleCheckIcon`/`TriangleAlertIcon`).
    fn icon(self) -> Icon {
        match self {
            Self::Error => Icon::CircleAlert,
            Self::Info => Icon::Info,
            Self::Success => Icon::CircleCheck,
            Self::Warning => Icon::TriangleAlert,
        }
    }

    /// `in-data-[type=*]:text-*` icon color.
    fn color(self, cx: &MountCx) -> cpui::Color {
        let t = cx.tokens;
        match self {
            Self::Error => t.error,
            Self::Info => t.info,
            Self::Success => t.success,
            Self::Warning => t.warning,
        }
    }
}

/// One toast card's render-relevant payload — the CPUI analogue of a
/// Base UI `Toast` object + `ToastNoticeData`.
#[derive(Debug, Clone)]
pub struct ToastEntry {
    pub id: String,
    pub kind: Option<ToastKind>,
    pub title: String,
    pub description: Option<String>,
    pub action_label: Option<String>,
    /// `data.context` — leading meta segment.
    pub context: Option<String>,
    /// `data.createdAt` (epoch ms) — drives the age segment.
    pub created_at_ms: Option<f64>,
    /// `data.dismissAfterVisibleMs` — visible-time auto-dismiss budget.
    pub dismiss_after_visible_ms: Option<f64>,
    /// `data.agentStatus`/`data.agent` — attention glyph rendered via
    /// [`super::agent_status::render_identity`]; retained so the
    /// manager keeps the full payload.
    pub agent_status: Option<String>,
    pub agent: Option<String>,
    /// Measured height (`toast.height`); `None` until layout measures.
    pub height: Option<f32>,
    /// `transitionStatus === "ending"`.
    pub transition_ending: bool,
    /// `priority === "high"` — Base UI renders the card as
    /// `role="alertdialog"` and appends a visually-hidden
    /// `role="alert"` live-region announcement (title+description
    /// concatenated); low-priority toasts stay `role="dialog"` with
    /// no announcer.
    pub priority_high: bool,
}

/// Buffered toast queue — the CPUI analogue of `createBufferedToastManager`.
/// Base UI drops manager events while no provider subscribes; the CPUI
/// app polls `toasts()` each frame so nothing is ever dropped — the
/// buffer is inherent. `limit` trims oldest-first like Base UI; per-toast
/// `timeout` stays unused (`notices.ts` sets `timeout: 0` — the
/// `dismissAfterVisibleMs` budget owned by [`ToastAutoDismiss`] is the
/// only auto-dismiss path, issue #954).
#[derive(Debug, Default)]
pub struct ToastManager {
    toasts: Vec<ToastEntry>,
    limit: usize,
}

impl ToastManager {
    pub fn new(limit: usize) -> Self {
        Self {
            toasts: Vec::new(),
            limit,
        }
    }

    /// `toastManager.add`: an existing id updates in place (Base UI
    /// semantics), otherwise appends and trims to `limit`.
    pub fn add(&mut self, entry: ToastEntry) {
        if let Some(existing) = self.toasts.iter_mut().find(|t| t.id == entry.id) {
            *existing = entry;
            return;
        }
        self.toasts.push(entry);
        if self.limit > 0 && self.toasts.len() > self.limit {
            let excess = self.toasts.len() - self.limit;
            self.toasts.drain(..excess);
        }
    }

    /// `toastManager.close`: removes the toast; unknown ids are no-ops.
    pub fn close(&mut self, id: &str) {
        self.toasts.retain(|t| t.id != id);
    }

    pub fn toasts(&self) -> &[ToastEntry] {
        &self.toasts
    }
}

// ---------------------------------------------------------------------------
// Visible-time auto-dismiss (issue #954 — `ToastVisibleAutoDismiss`)
// ---------------------------------------------------------------------------

/// Per-toast dismiss bookkeeping — the state `ToastVisibleAutoDismiss`'s
/// effect keeps in `remainingMs`/`startedAtMs` locals plus the
/// module-level `toastVisibleTimeoutRemainingMs` map.
#[derive(Debug, Clone, Copy)]
struct ToastDismissState {
    /// `remainingMs` — survives pause/resume like
    /// `toastVisibleTimeoutRemainingMs`.
    remaining_ms: f64,
    /// `startedAtMs` — `Some` while the budget is running.
    started_at_ms: Option<f64>,
}

/// Polled analogue of the per-toast `ToastVisibleAutoDismiss` effect +
/// the `visibilitychange`/`focus`/`blur`/`TOAST_ACTIVITY_EVENT`
/// `syncTimer` listeners (issue #954). One `tick` per frame replaces
/// the event subscriptions: `window_active` folds
/// `document.visibilityState === "visible" && document.hasFocus()`
/// into the flag the host supplies, `hovered` is the `hoveredToasts`
/// set (`setToastHovered` parity — hover changes are picked up on the
/// next tick, same as the activity event re-running `syncTimer`).
#[derive(Debug, Default)]
pub struct ToastAutoDismiss {
    states: HashMap<String, ToastDismissState>,
}

impl ToastAutoDismiss {
    /// One `syncTimer` pass over the live queue. Returns the ids whose
    /// `dismissAfterVisibleMs` budget reached zero — the caller closes
    /// them via `ToastManager::close` and drops bookkeeping with
    /// [`Self::remove`] (or lets the next `tick`'s prune handle it).
    pub fn tick(
        &mut self,
        toasts: &[ToastEntry],
        now_ms: f64,
        window_active: bool,
        hovered: &HashSet<String>,
    ) -> Vec<String> {
        // `toastVisibleTimeoutRemainingMs` entries for toasts that left
        // the queue are dead state — prune like the effect cleanup does.
        self.states
            .retain(|id, _| toasts.iter().any(|t| t.id == *id));
        let mut expired = Vec::new();
        for toast in toasts {
            // `if (!dismissAfterVisibleMs || dismissAfterVisibleMs <= 0) return;`
            let Some(budget) = toast.dismiss_after_visible_ms else {
                continue;
            };
            if budget <= 0.0 {
                continue;
            }
            let state = self
                .states
                .entry(toast.id.clone())
                .or_insert(ToastDismissState {
                    remaining_ms: budget,
                    started_at_ms: None,
                });
            let should_run = window_active && !hovered.contains(&toast.id);
            if should_run {
                match state.started_at_ms {
                    // `start()`: `remainingMs <= 0` closes immediately.
                    None if state.remaining_ms <= 0.0 => {
                        expired.push(toast.id.clone());
                    }
                    None => state.started_at_ms = Some(now_ms),
                    Some(started) => {
                        if now_ms - started >= state.remaining_ms {
                            // timeout fired: `remainingMs = 0`, close.
                            state.remaining_ms = 0.0;
                            state.started_at_ms = None;
                            expired.push(toast.id.clone());
                        }
                    }
                }
            } else if let Some(started) = state.started_at_ms.take() {
                // `pause()`: bank the elapsed slice into `remainingMs`.
                state.remaining_ms = (state.remaining_ms - (now_ms - started)).max(0.0);
            }
        }
        expired
    }

    /// `toastVisibleTimeoutRemainingMs.delete(toastId)` — call when a
    /// toast closes so a reused id starts with a fresh budget.
    pub fn remove(&mut self, id: &str) {
        self.states.remove(id);
    }
}

// ---------------------------------------------------------------------------
// Rendering — `ToastFixture` story mount
// ---------------------------------------------------------------------------

/// `--toast-inset` at the sm+ story viewport (`--spacing(8)` = 32px) and
/// `--workspace-topbar-height` (52px desktop).
const TOAST_INSET: f32 = 32.0;
const TOAST_HEADER_OFFSET: f32 = 52.0;
/// `max-w-90` = 22.5rem = 360px; `w-[calc(100%-2*inset)]` fills below it.
const TOAST_MAX_W: f32 = 360.0;
/// `[--toast-gap:--spacing(3)]` / `[--toast-peek:--spacing(3)]` = 12px.
const TOAST_PEEK: f32 = 12.0;

/// Exit-transition window — the Web leg's `transition: opacity .5s,
/// transform .5s, height .15s` on `Toast.Root`; Base UI keeps the toast
/// mounted for the transition before unmounting (issue #954).
pub(crate) const TOAST_EXIT_MS: f32 = 500.0;

/// Exit progress 0 → 1 over `TOAST_EXIT_MS` — `None` while live or
/// when no start timestamp was recorded (the static fixture's
/// `ending_toasts` marks layout state only).
fn exit_progress(cx: &MountCx, toast_id: &str) -> Option<f32> {
    cx.ending_started.get(toast_id).map(|started| {
        (started.elapsed().as_secs_f32() * 1000.0 / TOAST_EXIT_MS).min(1.0)
    })
}

/// `1 - progress` fade factor for a toast in its exit transition.
fn exit_opacity(cx: &MountCx, toast_id: &str) -> Option<f32> {
    exit_progress(cx, toast_id).map(|p| 1.0 - p)
}

pub(crate) fn now_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64() * 1000.0)
        .unwrap_or(0.0)
}

/// Deterministic height estimate for the collapsed-deck math — CPUI
/// cannot measure text during layout, so `frontmostHeight` and the
/// collapsed cards' clamped height use this estimate of the front
/// toast's rendered height (module docs record the diff).
fn estimate_height(e: &ToastEntry) -> f32 {
    // py-2 → 16px vertical padding; content row = max(24px icon, text
    // column). Text column: title/description at text-sm leading-tight
    // (~17.5px each), meta row = mt-1 (4px) + text-2xs line (~16px).
    let mut text_h: f32 = 0.0;
    if !e.title.is_empty() {
        text_h += 17.5;
    }
    if e.description.is_some() {
        text_h += 17.5;
    }
    if e.context.is_some() || e.created_at_ms.is_some() || e.action_label.is_some() {
        text_h += 20.0;
    }
    16.0 + text_h.max(24.0) + 2.0 // +1px border top/bottom
}

fn parse_fixture_entry(v: &Value, index: usize, now: f64) -> Option<ToastEntry> {
    let obj = v.as_object()?;
    let title = obj.get("title")?.as_str()?.to_string();
    let age_ms = obj.get("ageMs").and_then(Value::as_f64);
    Some(ToastEntry {
        id: obj
            .get("id")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| format!("fixture-{index}")),
        kind: obj
            .get("type")
            .and_then(Value::as_str)
            .and_then(ToastKind::parse),
        title,
        description: obj
            .get("description")
            .and_then(Value::as_str)
            .map(str::to_string),
        action_label: obj
            .get("actionLabel")
            .and_then(Value::as_str)
            .map(str::to_string),
        context: obj
            .get("context")
            .and_then(Value::as_str)
            .map(str::to_string),
        created_at_ms: age_ms.map(|a| now - a),
        dismiss_after_visible_ms: prop_f32(v, "dismissAfterVisibleMs").map(f64::from),
        agent_status: obj
            .get("agentStatus")
            .and_then(Value::as_str)
            .map(str::to_string),
        agent: obj.get("agent").and_then(Value::as_str).map(str::to_string),
        height: None,
        transition_ending: false,
        priority_high: false,
    })
}

/// Horizontal anchor for the six `ToastPosition` values.
fn viewport_x(position: &str, win_w: f32, toast_w: f32) -> f32 {
    if position.contains("left") {
        TOAST_INSET
    } else if position.contains("center") {
        (win_w - toast_w) / 2.0
    } else {
        win_w - TOAST_INSET - toast_w
    }
}

/// `ToastFixture` — renders the seeded toasts as positioned cards.
/// The Web leg portals them to `document.body` at `position: fixed`;
/// here each card is an `overlay(Place::At)` in window coordinates.
pub fn render_toast_fixture(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let position = prop_str(props, "position")
        .unwrap_or("top-right")
        .to_string();
    let Some(items) = props.get("toasts").and_then(Value::as_array) else {
        return;
    };
    if items.is_empty() {
        return;
    }
    let now = now_ms();
    let entries: Vec<ToastEntry> = items
        .iter()
        .enumerate()
        .filter_map(|(i, v)| parse_fixture_entry(v, i, now))
        .collect();
    if entries.is_empty() {
        return;
    }
    render_toast_entries(ui, entries, &position, cx, false);
}

/// Web leg `data-starting-style` translate remainder, in px: the card
/// starts one own-size plus `--toast-inset` off its anchored edge and
/// eases to 0 with the enter fade. `top`+`right` slides in horizontally
/// (`translateX(100% + inset)` — the more specific rule overrides the
/// generic top drop); other `top` positions drop from above
/// (`translateY(-100% - inset)`); `bottom` positions rise from below
/// (`translateY(100% + inset)`).
fn enter_offset(position: &str, enter_t: f32, w: f32, h: f32) -> (f32, f32) {
    let remain = 1.0 - enter_t;
    if remain <= 0.0 {
        return (0.0, 0.0);
    }
    if position.starts_with("top") {
        if position.contains("right") {
            ((w + TOAST_INSET) * remain, 0.0)
        } else {
            (0.0, -(h + TOAST_INSET) * remain)
        }
    } else {
        (0.0, (h + TOAST_INSET) * remain)
    }
}

/// Web leg `data-ending-style` transform (non-swipe exits), in px:
/// the card travels one own-size plus `--toast-inset` toward its exit
/// edge as `progress` goes 0 → 1. `top`+`right` exits right
/// (`translateX(100% + inset)` — the more specific rule overrides the
/// generic drop); every other position drops down
/// (`translateY(100% + inset)`).
fn exit_offset(position: &str, progress: f32, w: f32, h: f32) -> (f32, f32) {
    if progress <= 0.0 {
        return (0.0, 0.0);
    }
    if position.starts_with("top") && position.contains("right") {
        ((w + TOAST_INSET) * progress, 0.0)
    } else {
        (0.0, (h + TOAST_INSET) * progress)
    }
}

/// Shared stack renderer: height estimates, ending-state flags, the
/// collapsed-deck layout and the back-to-front card/orb pass. Used by
/// `ToastFixture` and the `NoticesFixture` notice→toast mapping.
/// `animate_enter` enables the live mount's enter translate; static
/// fixtures pass `false` and keep rendering the settled position.
pub(crate) fn render_toast_entries(
    ui: &mut Ui<'_>,
    mut entries: Vec<ToastEntry>,
    position: &str,
    cx: &mut MountCx,
    animate_enter: bool,
) -> Vec<(String, Rect)> {
    for e in &mut entries {
        e.height = Some(estimate_height(e));
    }
    // Dismissed ids persist across frames via MountCx (the static
    // mount's stand-in for manager state) — they render in their
    // `ending` transition state, matching the Web leg's mid-exit
    // observation window.
    for e in &mut entries {
        e.transition_ending = cx.ending_toasts.contains(&e.id);
    }

    // Base UI's `toasts` are newest-first, so caller arrays list the
    // frontmost card LAST — reverse before layout.
    entries.reverse();
    let layout = build_visible_toast_layout(&entries, |e| e.height, |e| e.transition_ending);
    let front_h = layout.frontmost_height.max(1.0);
    let count = layout.items.len();
    let (win_w, win_h) = ui.window_size();
    let is_top = position.starts_with("top");
    let toast_w = (win_w - 2.0 * TOAST_INSET).min(TOAST_MAX_W);

    // Paint back-to-front so the frontmost card (index 0) lands on top,
    // matching `z-index: calc(9999 - index)`. Orbs go in a second pass
    // in layout order so the AccessKit observation order matches the
    // Web leg's DOM order (newest first) for the identical
    // "Dismiss notification" keys; visually the orbs sit at card
    // corners where overlap is negligible.
    //
    // Returns each card's transformed bounds (front-to-back) so the
    // live host can hit-test `Ui::pointer` for the `hoveredToasts`
    // pause set (issue #954); the static fixture ignores the return.
    let mut card_rects: Vec<(String, Rect)> = Vec::with_capacity(count);
    let mut orb_specs = Vec::with_capacity(count);
    for item in layout.items.iter().rev() {
        let idx = item.visible_index;
        let hide_content = should_hide_collapsed_toast_content(idx, count);
        // Collapsed transform approximation: the Web leg applies
        // `translateY(±(index*peek + shrink*frontHeight)) scale(s)` with
        // `origin-top` (top-*) / `origin-bottom` (bottom-*), so the
        // near edge stays anchored and the card shrinks toward it —
        // module docs. `card_h` is the unscaled layout height.
        let scale = (1.0 - idx as f32 * 0.1).max(0.0);
        let dy = idx as f32 * TOAST_PEEK + (1.0 - scale) * front_h;
        let card_h = if hide_content {
            front_h
        } else {
            estimate_height(item.toast)
        };
        let w = toast_w * scale;
        let h = card_h * scale;
        let base_x = viewport_x(position, win_w, toast_w);
        // Horizontal scale is about the card's horizontal center.
        let mut x = base_x + (toast_w - w) / 2.0;
        let mut y = if is_top {
            TOAST_INSET + TOAST_HEADER_OFFSET + dy
        } else {
            win_h - TOAST_INSET - dy - h
        };

        // One enter clock per toast drives opacity and — on the live
        // mount only — the Web leg's `data-starting-style` translate.
        // Stepping it here (once per frame per toast) keeps it in
        // lockstep with the card's opacity fade.
        let enter_t = ui.fade(format!("toast:{}", item.toast.id), true);
        let mut exit_shift = (0.0_f32, 0.0_f32);
        if animate_enter {
            let (dx, dy) = enter_offset(position, enter_t, w, h);
            x += dx;
            y += dy;
            // `data-ending-style` translate rides the same live-mount
            // gate; fixtures never carry `ending_started` timestamps.
            let (ex, ey) = exit_offset(
                position,
                exit_progress(cx, &item.toast.id).unwrap_or(0.0),
                w,
                h,
            );
            x += ex;
            y += ey;
            exit_shift = (ex, ey);
        }

        // Collapsed-behind cards clamp to the frontmost height; the
        // front toast sizes to its content (`h-auto` on the Web leg).
        let fixed_h = if hide_content { Some(h) } else { None };
        card_rects.push((
            item.toast.id.clone(),
            Rect::new(x, y, w, h),
        ));
        ui.overlay(Place::At(x, y)).children(|ui| {
            render_card(ui, item.toast, w, fixed_h, scale, cx, enter_t);
        });

        // Orb geometry under the same transform: the unscaled orb
        // center sits at (w0-6, 6) relative to the card's top-left, so
        // it is (w0/2-6, 6) from the top-center origin and (h0-6) above
        // the bottom-center origin; distances scale by `scale`.
        let (ox, oy, os) = if hide_content {
            let os = 24.0 * scale;
            // This branch derives from the settled layout position, so
            // the exit translate is added explicitly (the visible-card
            // branch inherits it through `x`/`y`).
            let ccx = base_x + toast_w / 2.0 + (toast_w / 2.0 - 6.0) * scale + exit_shift.0;
            let ccy = if is_top {
                TOAST_INSET + TOAST_HEADER_OFFSET + dy + 6.0 * scale + exit_shift.1
            } else {
                win_h - TOAST_INSET - dy - (card_h - 6.0) * scale + exit_shift.1
            };
            (ccx - os / 2.0, ccy - os / 2.0, os)
        } else {
            (x + w - 18.0, y - 6.0, 24.0)
        };
        // The orb is a `Toast.Root` child on the Web leg, so it shares
        // the enter fade on the live mount; fixtures keep exit-only.
        orb_specs.push((
            ox,
            oy,
            os,
            item.toast.id.clone(),
            if animate_enter { enter_t } else { 1.0 },
        ));
    }
    // Reverse: specs were collected back-to-front; the Web DOM lists
    // toasts front-to-back, and identical "Dismiss notification" keys
    // pair greedily in observation order.
    for (ox, oy, os, id, enter_t) in orb_specs.iter().rev() {
        render_dismiss_orb(ui, cx, *ox, *oy, *os, id, *enter_t);
    }

    // High-priority toasts append a visually-hidden `role="alert"`
    // live region (Base UI's assertive announcement) whose label is
    // the title and description textContent concatenated — no
    // separator, matching the Web leg's observed DOM.
    for e in &entries {
        if e.priority_high {
            let label = format!("{}{}", e.title, e.description.as_deref().unwrap_or(""));
            ui.overlay(Place::Exact(0.0, 0.0)).children(|ui| {
                ui.canvas(1.0, 48.0)
                    .aria_role(Role::Alert)
                    .aria_label(label)
                    .paint(|_| {});
            });
        }
    }

    // Collected back-to-front; return front-to-back so the first
    // containing rect is the topmost (frontmost) card.
    card_rects.reverse();
    card_rects
}

/// One `Toast.Root` card: `dropdown-glass` surface (`--popover` @83.6%
/// alpha + `--contrast-foreground` 10% border; blur unported, shadow
/// approximated) around `Toast.Content`. `height`
/// is `Some` only for collapsed-behind cards, whose Web leg clamps
/// `--toast-calc-height` to the frontmost toast's height.
fn render_card(
    ui: &mut Ui<'_>,
    entry: &ToastEntry,
    width: f32,
    height: Option<f32>,
    scale: f32,
    cx: &mut MountCx,
    enter_t: f32,
) {
    let t = cx.tokens;
    // Collapsed-behind cards are exactly the ones with a clamped
    // height — the caller sets `height` iff `hide_content`.
    let hide_content = height.is_some();
    let mut card = ui
        .column()
        .w(width)
        .rounded(8.0)
        .border(1.0, t.dropdown_glass_border)
        .bg(t.dropdown_glass)
        .shadow(24.0, 8.0, cpui::Color::hex(0x000000).alpha(0.25));
    if let Some(h) = height {
        card = card.h(h);
    }
    // Exit transition (`data-ending-style` opacity .5s): live toasts
    // and fixture-marked ending toasts carry no start timestamp and
    // stay opaque; the live host's `ending_started` fades 1 → 0.
    let opacity = exit_opacity(cx, &entry.id).unwrap_or(1.0) * enter_t;
    card = card.opacity(opacity);
    card.children(|ui| {
        // `Toast.Root` exposes `role="dialog"` (`alertdialog` for
        // high-priority toasts) labelled by the title.
        let role = if entry.priority_high {
            Role::AlertDialog
        } else {
            Role::Dialog
        };
        super::overlay::surface(ui, role, &entry.title, true, false, |ui| {
            if hide_content {
                // `not-data-expanded:opacity-0` + `pointer-events-none` —
                // paint-level only, so the semantic/text observation still
                // sees the same nodes as the Web leg's opacity-0 DOM.
                // The column is pinned to the card's visual height so the
                // dialog node's bounds match the transformed border-box,
                // and `scale` shrinks every inner metric the way the Web
                // `transform: scale()` does (CPUI has no transform).
                ui.column()
                    .w_fill()
                    .h(height.unwrap_or(0.0))
                    .opacity(0.0)
                    .children(|ui| {
                        render_card_content(ui, entry, cx, scale);
                    });
            } else {
                render_card_content(ui, entry, cx, scale);
            }
        });
    });
}

/// `Toast.Content` inner row (icon + title/description/meta/action).
fn render_card_content(ui: &mut Ui<'_>, entry: &ToastEntry, cx: &mut MountCx, scale: f32) {
    let t = cx.tokens;
    // py-9 (not py-8): the Web leg's `py-2` 16px plus its 1px border on
    // each side is border-box 18px; CPUI's border insets, so the extra
    // 2px of padding reproduces the same outer height. Collapsed cards
    // multiply every metric by `scale` to approximate the Web
    // `transform: scale()` about the card center.
    ui.column()
        .py(9.0 * scale)
        .pl(12.0 * scale)
        .pr(24.0 * scale)
        .w_fill()
        .children(|ui| {
            ui.row()
                .w_fill()
                .items_center()
                .gap(10.0 * scale)
                .children(|ui| {
                    if entry.agent_status.is_some() {
                        // Attention toasts lead with the unified
                        // agent-work glyph (`AgentIdentityIcon size="lg"`)
                        // instead of the bare type icon — issue #550.
                        // `scale` mirrors the Web card transform for
                        // collapsed-behind cards.
                        let props = serde_json::json!({
                            "agent": entry.agent.clone().unwrap_or_default(),
                            "status": entry.agent_status.clone().unwrap_or_default(),
                            "size": "lg",
                            "scale": scale,
                        });
                        super::agent_status::render_identity(ui, &props, &[], cx);
                    } else if let Some(kind) = entry.kind {
                        let color = kind.color(cx);
                        cx.assets_icon += 1;
                        let index = cx.component_index;
                        let suppressed = cx.drop_asset && cx.asset_drop_index == Some(index);
                        let s = 24.0 * scale;
                        ui.canvas(s, s).paint(move |p| {
                            if !suppressed {
                                let (data, width) = kind.icon().strokes();
                                p.icon_strokes(data, width, Rect::new(0.0, 0.0, s, s), color);
                            }
                        });
                    }
                    ui.column().w_fill().gap(0.0).children(|ui| {
                        if !entry.title.is_empty() {
                            // `Toast.Title` renders a heading element (block,
                            // full text-column width).
                            let title = entry.title.clone();
                            let label = title.clone();
                            let color = t.foreground;
                            super::overlay::surface(ui, Role::Heading, &label, true, false, |ui| {
                                // `leading-tight` gives the Web leg a 17.5px line
                                // box at text-sm; min_h reproduces it (and still
                                // grows if the title wraps).
                                ui.row()
                                    .w_fill()
                                    .min_h(17.5 * scale)
                                    .items_center()
                                    .children(|ui| {
                                        drop(
                                            ui.text(title)
                                                .text_size(14.0 * scale)
                                                .line_height(17.5 * scale)
                                                .font_medium()
                                                .text_color(color)
                                                .w_fill(),
                                        );
                                    });
                            });
                        }
                        if let Some(desc) = &entry.description {
                            let desc = desc.clone();
                            ui.row()
                                .w_fill()
                                .min_h(17.5 * scale)
                                .items_center()
                                .children(|ui| {
                                    drop(
                                        ui.text(desc)
                                            .text_size(14.0 * scale)
                                            .line_height(17.5 * scale)
                                            .text_color(t.muted_foreground),
                                    );
                                });
                        }
                        let now = now_ms();
                        let meta =
                            toast_meta_parts(entry.context.as_deref(), entry.created_at_ms, now);
                        let has_action = has_visible_toast_action(entry.action_label.as_deref());
                        if !meta.is_empty() || has_action {
                            ui.row()
                                .w_fill()
                                .pt(4.0 * scale)
                                // Web meta row: mt-1 + a 16px text-2xs line =
                                // 20px minimum (the action chip already exceeds it).
                                .min_h(20.0 * scale)
                                .items_center()
                                .gap(8.0 * scale)
                                .children(|ui| {
                                    if !meta.is_empty() {
                                        drop(
                                            ui.text(meta.join(" · "))
                                                .text_size(11.0 * scale)
                                                .text_color(t.muted_foreground.alpha(0.8))
                                                .w_fill()
                                                .truncate(),
                                        );
                                    } else {
                                        // `ml-auto` on the action: an empty
                                        // flex-1 spacer keeps it right-aligned.
                                        ui.row().w_fill();
                                    }
                                    if has_action {
                                        action_chip(
                                            ui,
                                            entry.action_label.as_deref().unwrap_or(""),
                                            &entry.id,
                                            cx,
                                            scale,
                                        );
                                    }
                                });
                        }
                    });
                });
        });
}

/// `border-transparent` on the Web leg's `secondary` chip — a real 1px
/// border that paints nothing but occupies border-box width.
const TRANSPARENT: Color = Color {
    r: 0.0,
    g: 0.0,
    b: 0.0,
    a: 0.0,
};

/// `Toast.Action` chip — `buttonVariants({size:"micro",variant:"secondary"})`:
/// h-5, px-5(1.5-1 spacing calc ≈ 5px), gap-1, text-[11px], rounded-sm
/// (4px), `bg-secondary text-secondary-foreground`, `ml-auto`.
fn action_chip(ui: &mut Ui<'_>, label: &str, toast_id: &str, cx: &mut MountCx, scale: f32) {
    let t = cx.tokens;
    ui.stack().children(|ui| {
        ui.row()
            .h(20.0 * scale)
            // Base `buttonVariants` always renders `border` (1px); the
            // `secondary` variant's `border-transparent` still occupies
            // border-box width, so the chip carries a transparent border.
            .border(1.0 * scale, TRANSPARENT)
            .px(5.0 * scale)
            .gap(4.0 * scale)
            .rounded(4.0 * scale)
            .bg(t.secondary)
            .items_center()
            .justify_center()
            .children(|ui| {
                drop(
                    ui.text(label.to_string())
                        .text_size(11.0 * scale)
                        // `buttonVariants` base carries `font-medium`.
                        .font_medium()
                        .text_color(t.secondary_foreground),
                );
            });
        // Semantic carrier over the chip bounds (same stack+canvas
        // pattern as `overlay::surface`) — also the click target for
        // the live host's action dispatch (issue #954).
        let chip = ui
            .canvas(Sizing::FILL, Sizing::FILL)
            .aria_role(Role::Button)
            .aria_label(label.to_string())
            .paint(|_| {});
        if chip.clicked() {
            cx.ending_toasts.insert(toast_id.to_string());
            cx.events.push(format!("click:toast-action:{toast_id}"));
        }
    });
}

/// Corner dismiss orb (`toastCornerDismissClass` + `toastCornerOrbClass`):
/// 24px circle at `-top-1.5 -right-1.5`, `bg-popover/92`,
/// `border-border/60`, X glyph `size-3` (12px) at `muted-foreground`.
/// Clicking records the dismissal in `MountCx` so the toast unmounts on
/// the next frame — the static mount's stand-in for `toastManager.close`.
fn render_dismiss_orb(
    ui: &mut Ui<'_>,
    cx: &mut MountCx,
    x: f32,
    y: f32,
    size: f32,
    toast_id: &str,
    enter_t: f32,
) {
    let t = cx.tokens;
    cx.assets_icon += 1; // X glyph counts toward the Asset axis
    let id = toast_id.to_string();
    // The orb fades with its card through the same exit window and —
    // on the live mount — the shared enter fade (`Toast.Root` child).
    let fade = exit_opacity(cx, toast_id).unwrap_or(1.0) * enter_t;
    let fade_color = move |c: cpui::Color| cpui::Color {
        a: c.a * fade,
        ..c
    };
    ui.overlay(Place::At(x, y)).children(|ui| {
        let canvas = ui
            .canvas(size, size)
            .rounded(size / 2.0)
            .aria_role(Role::Button)
            .aria_label("Dismiss notification".to_string())
            .paint(move |p| {
                let r = size / 2.0;
                let rect = Rect::new(0.0, 0.0, size, size);
                p.rounded(rect, r, fade_color(t.popover.alpha(0.92)));
                p.circle((r, r), r - 0.5, 1.0, fade_color(t.border.alpha(0.6)));
                // X glyph: 12px inside a 24px orb → quarter-inset.
                let g = size / 4.0;
                let (data, width) = Icon::X.strokes();
                p.icon_strokes(data, width, Rect::new(g, g, size / 2.0, size / 2.0), fade_color(t.muted_foreground));
            });
        if canvas.clicked() {
            cx.ending_toasts.insert(id.clone());
            cx.events.push(format!("click:Dismiss notification:{id}"));
        }
    });
}

/// `ToastProvider` in a static manifest renders only its children —
/// the Web leg's `<Toasts>` viewport stays empty without manager
/// events, so there is nothing to mirror.
pub fn render_passthrough(ui: &mut Ui<'_>, _props: &Value, children: &[Node], cx: &mut MountCx) {
    for child in children {
        crate::mount::render_node(ui, child, cx, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `exit_opacity` — absent timestamp → `None` (live or fixture
    /// ending state stays opaque); fresh exit ≈ 1.0 fading to 0.0 at
    /// `TOAST_EXIT_MS`.
    #[test]
    fn exit_opacity_fades_over_window() {
        let mut cx = MountCx::new(crate::tokens::tokens(true), true);
        assert_eq!(exit_opacity(&cx, "t1"), None);
        cx.ending_started
            .insert("t1".to_string(), std::time::Instant::now());
        let o = exit_opacity(&cx, "t1").unwrap();
        assert!(o > 0.9 && o <= 1.0);
        cx.ending_started.insert(
            "t2".to_string(),
            std::time::Instant::now() - std::time::Duration::from_millis(600),
        );
        assert_eq!(exit_opacity(&cx, "t2"), Some(0.0));
    }

    #[test]
    fn action_visibility() {
        assert!(!has_visible_toast_action(None));
        assert!(!has_visible_toast_action(Some("")));
        // TS checks `children !== ""` — whitespace is truthy.
        assert!(has_visible_toast_action(Some("   ")));
        assert!(has_visible_toast_action(Some("Open")));
    }

    #[test]
    fn collapsed_content_rule() {
        assert!(!should_hide_collapsed_toast_content(0, 1));
        assert!(!should_hide_collapsed_toast_content(0, 3));
        assert!(should_hide_collapsed_toast_content(1, 3));
        assert!(should_hide_collapsed_toast_content(2, 3));
    }

    #[test]
    fn layout_stacks_heights_and_marks_ending() {
        // Mirrors toast.test.ts buildVisibleToastLayout case.
        let toasts = [
            ("a", Some(40.0), false),
            ("b", Some(60.0), true),
            ("c", Some(0.0), false),
        ];
        let layout = build_visible_toast_layout(&toasts, |t| t.1, |t| t.2);
        assert_eq!(layout.frontmost_height, 40.0);
        let got: Vec<(&str, usize, f32)> = layout
            .items
            .iter()
            .map(|i| (i.toast.0, i.visible_index, i.offset_y))
            .collect();
        assert_eq!(got, vec![("a", 0, 0.0), ("b", 1, 40.0), ("c", 1, 40.0)]);
    }

    #[test]
    fn age_label_buckets() {
        let now = 1_800_000_000_000.0;
        assert_eq!(toast_age_label(now - 1_000.0, now), "just now");
        assert_eq!(toast_age_label(now - 44_000.0, now), "just now");
        assert_eq!(toast_age_label(now + 60_000.0, now), "just now");
        assert_eq!(toast_age_label(now - 90_000.0, now), "2m ago");
        assert_eq!(toast_age_label(now - 3_600_000.0, now), "1h ago");
        assert_eq!(toast_age_label(now - 5.0 * 3_600_000.0, now), "5h ago");
        let old = toast_age_label(now - 3.0 * 86_400_000.0, now);
        assert!(!old.contains("ago"));
        assert!(!old.is_empty());
    }

    #[test]
    fn meta_parts_join_and_skip_blanks() {
        let now = 1_800_000_000_000.0;
        assert_eq!(
            toast_meta_parts(Some("my-app · mbp"), Some(now - 120_000.0), now),
            vec!["my-app · mbp".to_string(), "2m ago".to_string()]
        );
        assert!(toast_meta_parts(None, None, now).is_empty());
        assert!(toast_meta_parts(Some("  "), None, now).is_empty());
    }

    #[test]
    fn manager_add_close_limit() {
        let mut m = ToastManager::new(2);
        m.add(ToastEntry {
            id: "a".into(),
            kind: None,
            title: "A".into(),
            description: None,
            action_label: None,
            context: None,
            created_at_ms: None,
            dismiss_after_visible_ms: None,
            agent_status: None,
            agent: None,
            height: None,
            transition_ending: false,
            priority_high: false,
        });
        m.add(ToastEntry {
            id: "b".into(),
            kind: None,
            title: "B".into(),
            description: None,
            action_label: None,
            context: None,
            created_at_ms: None,
            dismiss_after_visible_ms: None,
            agent_status: None,
            agent: None,
            height: None,
            transition_ending: false,
            priority_high: false,
        });
        m.add(ToastEntry {
            id: "c".into(),
            kind: None,
            title: "C".into(),
            description: None,
            action_label: None,
            context: None,
            created_at_ms: None,
            dismiss_after_visible_ms: None,
            agent_status: None,
            agent: None,
            height: None,
            transition_ending: false,
            priority_high: false,
        });
        assert_eq!(m.toasts().len(), 2);
        assert_eq!(m.toasts()[0].id, "b");
        m.close("b");
        assert_eq!(m.toasts().len(), 1);
        assert_eq!(m.toasts()[0].id, "c");
    }

    fn timed_entry(id: &str, budget_ms: f64) -> ToastEntry {
        ToastEntry {
            id: id.into(),
            kind: None,
            title: id.into(),
            description: None,
            action_label: None,
            context: None,
            created_at_ms: None,
            dismiss_after_visible_ms: Some(budget_ms),
            agent_status: None,
            agent: None,
            height: None,
            transition_ending: false,
            priority_high: false,
        }
    }

    #[test]
    fn auto_dismiss_counts_only_while_active() {
        let toasts = vec![timed_entry("a", 100.0)];
        let mut clock = ToastAutoDismiss::default();
        let none = HashSet::new();
        // Inactive window: budget never starts.
        assert!(clock.tick(&toasts, 0.0, false, &none).is_empty());
        assert!(clock.tick(&toasts, 50.0, false, &none).is_empty());
        // Active: starts at first active tick, expires after the budget.
        assert!(clock.tick(&toasts, 100.0, true, &none).is_empty());
        assert!(clock.tick(&toasts, 150.0, true, &none).is_empty());
        assert_eq!(clock.tick(&toasts, 200.0, true, &none), vec!["a"]);
    }

    #[test]
    fn auto_dismiss_hover_pauses_and_resumes() {
        let toasts = vec![timed_entry("a", 100.0)];
        let mut clock = ToastAutoDismiss::default();
        let none = HashSet::new();
        let hovered: HashSet<String> = ["a".to_string()].into_iter().collect();
        clock.tick(&toasts, 0.0, true, &none);
        clock.tick(&toasts, 60.0, true, &none);
        // Hover at t=60 banks 60ms; remaining 40ms.
        clock.tick(&toasts, 200.0, true, &hovered);
        assert!(clock.tick(&toasts, 260.0, true, &hovered).is_empty());
        // Unhover resumes with the banked remainder: expires at 300.
        assert_eq!(clock.tick(&toasts, 300.0, true, &none), vec!["a"]);
    }

    #[test]
    fn auto_dismiss_inactive_window_banks_elapsed() {
        let toasts = vec![timed_entry("a", 100.0)];
        let mut clock = ToastAutoDismiss::default();
        let none = HashSet::new();
        clock.tick(&toasts, 0.0, true, &none);
        clock.tick(&toasts, 40.0, false, &none); // pause banks 40
        clock.tick(&toasts, 90.0, true, &none); // resumes at 90, 60 left
        assert!(clock.tick(&toasts, 140.0, true, &none).is_empty());
        assert_eq!(clock.tick(&toasts, 150.0, true, &none), vec!["a"]);
    }

    #[test]
    fn auto_dismiss_skips_zero_budget_and_prunes_closed() {
        let mut toasts = vec![timed_entry("a", 0.0), timed_entry("b", 50.0)];
        let mut clock = ToastAutoDismiss::default();
        let none = HashSet::new();
        clock.tick(&toasts, 0.0, true, &none);
        // `a` has a zero budget — never scheduled, never expires.
        toasts.retain(|t| t.id != "b");
        clock.tick(&toasts, 10_000.0, true, &none);
        assert!(clock.states.is_empty());
    }

    /// #1574: the live mount's enter translate — a `top-right` toast
    /// starts one card-width plus inset off the right edge and eases
    /// to its settled bounds; `animate_enter = false` (fixtures) keeps
    /// the settled position from the first frame.
    #[test]
    fn enter_translate_slides_top_right_card_then_settles() {
        use cpui::{App, Context, Frame, Offscreen, Rect};
        use std::time::{Duration, Instant};

        struct Rig {
            cx: MountCx,
            entries: Vec<ToastEntry>,
            animate_enter: bool,
            /// Frontmost card bounds per frame — the rects the live
            /// host hit-tests for `hoveredToasts`.
            card_x0: Vec<f32>,
        }
        impl App for Rig {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                let rects = render_toast_entries(
                    ui,
                    self.entries.clone(),
                    "top-right",
                    &mut self.cx,
                    self.animate_enter,
                );
                self.card_x0
                    .push(rects.first().map(|(_, r)| r.x).unwrap_or(f32::NAN));
            }
            fn paint(&mut self, _tag: u32, _frame: &mut Frame<'_>, _rect: Rect) {}
        }

        let entry = |id: &str| ToastEntry {
            id: id.into(),
            kind: Some(ToastKind::Info),
            title: format!("toast {id}"),
            description: None,
            action_label: None,
            context: None,
            created_at_ms: None,
            dismiss_after_visible_ms: None,
            agent_status: None,
            agent: None,
            height: None,
            transition_ending: false,
            priority_high: false,
        };
        let run = |animate_enter: bool| {
            let fonts = cpui::FontSet::default();
            let mut off = Offscreen::with_fonts(800.0, 600.0, 1.0, &fonts).expect("offscreen");
            let mut ctx = Context::new(crate::story_app::cpui_theme(true));
            let mut app = Rig {
                cx: MountCx::new(crate::tokens::tokens(true), true),
                entries: vec![entry("t1")],
                animate_enter,
                card_x0: Vec::new(),
            };
            let now = Instant::now();
            for frame in 0..40 {
                ctx.inject_input(|input| {
                    input.time = Some(now + Duration::from_millis(16 * frame));
                });
                ctx.frame(&mut off, &mut app);
            }
            app.card_x0
        };

        let live = run(true);
        // `top-right` settled slot: 800 - 32 inset - 360 card = 408.
        // First frames sit ~w + inset (392px) further right — off the
        // window's right edge like the Web leg's starting transform.
        assert!(
            live[0] > live[39] + 300.0,
            "enter frame must start offset right of the settled slot: {live:?}"
        );
        assert!(
            live[..39].windows(2).any(|w| w[0] > w[1] + 0.5),
            "offset must ease toward the settled slot, not jump: {live:?}"
        );
        assert!(
            (live[39] - 408.0).abs() < 0.5 && (live[38] - live[39]).abs() < 0.5,
            "must settle at the anchored slot: {live:?}"
        );

        let fixture = run(false);
        assert!(
            fixture.iter().all(|x| (*x - fixture[0]).abs() < 0.5),
            "fixtures keep the settled position every frame: {fixture:?}"
        );
        assert!(
            (fixture[0] - 408.0).abs() < 0.5,
            "fixture settled slot: {fixture:?}"
        );
    }

    /// #1577: the live mount's exit translate — a `top-right` toast in
    /// its `ending` window travels right (Web leg `data-ending-style`
    /// `translateX(100% + inset)`) while fading; `animate_enter =
    /// false` (fixtures) keeps the settled position even when an
    /// `ending_started` timestamp exists.
    #[test]
    fn exit_translate_slides_top_right_card_off_edge() {
        use cpui::{App, Context, Frame, Offscreen, Rect};
        use std::time::{Duration, Instant};

        struct Rig {
            cx: MountCx,
            entries: Vec<ToastEntry>,
            animate_enter: bool,
            record: bool,
            card_x0: Vec<f32>,
        }
        impl App for Rig {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                let rects = render_toast_entries(
                    ui,
                    self.entries.clone(),
                    "top-right",
                    &mut self.cx,
                    self.animate_enter,
                );
                if self.record {
                    self.card_x0
                        .push(rects.first().map(|(_, r)| r.x).unwrap_or(f32::NAN));
                }
            }
            fn paint(&mut self, _tag: u32, _frame: &mut Frame<'_>, _rect: Rect) {}
        }

        let entry = ToastEntry {
            id: "t1".into(),
            kind: Some(ToastKind::Info),
            title: "toast t1".into(),
            description: None,
            action_label: None,
            context: None,
            created_at_ms: None,
            dismiss_after_visible_ms: None,
            agent_status: None,
            agent: None,
            height: None,
            transition_ending: false,
            priority_high: false,
        };
        let run = |animate_enter: bool| {
            let fonts = cpui::FontSet::default();
            let mut off = Offscreen::with_fonts(800.0, 600.0, 1.0, &fonts).expect("offscreen");
            let mut ctx = Context::new(crate::story_app::cpui_theme(true));
            let mut app = Rig {
                cx: MountCx::new(crate::tokens::tokens(true), true),
                entries: vec![entry.clone()],
                animate_enter,
                record: false,
                card_x0: Vec::new(),
            };
            let now = Instant::now();
            // Phase 1: let the enter translate settle so the exit
            // offset is measured against the anchored slot.
            for i in 0..12 {
                ctx.inject_input(|input| {
                    input.time = Some(now + Duration::from_millis(16 * i));
                });
                ctx.frame(&mut off, &mut app);
            }
            // Phase 2: mark the toast `ending` 400ms ago → progress
            // ≈ 0.8 → the card sits ~(w + inset) * 0.8 ≈ 314px right of
            // its settled slot and keeps travelling as wall-clock
            // progress approaches 1.0.
            app.cx.ending_started.insert(
                "t1".to_string(),
                Instant::now() - Duration::from_millis(400),
            );
            app.cx.ending_toasts.insert("t1".to_string());
            app.record = true;
            for i in 12..22 {
                ctx.inject_input(|input| {
                    input.time = Some(now + Duration::from_millis(16 * i));
                });
                ctx.frame(&mut off, &mut app);
            }
            app.card_x0
        };

        let live = run(true);
        // Settled `top-right` slot is x = 408; the exit translate must
        // push every observed frame well past it toward the right edge.
        assert!(
            live.iter().all(|x| *x > 408.0 + 150.0),
            "exit frames must sit right of the settled slot: {live:?}"
        );
        assert!(
            live.windows(2).all(|w| w[1] >= w[0] - 0.5),
            "exit offset must grow (or saturate), never retreat: {live:?}"
        );

        let fixture = run(false);
        assert!(
            fixture.iter().all(|x| (*x - 408.0).abs() < 0.5),
            "fixtures keep the settled position even mid-exit: {fixture:?}"
        );
    }

    #[test]
    fn auto_dismiss_remove_restarts_budget() {
        let toasts = vec![timed_entry("a", 100.0)];
        let mut clock = ToastAutoDismiss::default();
        let none = HashSet::new();
        clock.tick(&toasts, 0.0, true, &none);
        clock.tick(&toasts, 80.0, true, &none);
        clock.remove("a");
        clock.tick(&toasts, 90.0, true, &none); // fresh budget starts
        assert!(clock.tick(&toasts, 185.0, true, &none).is_empty());
        assert_eq!(clock.tick(&toasts, 190.0, true, &none), vec!["a"]);
    }
}
