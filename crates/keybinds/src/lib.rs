//! Canonical effective keybinding registry — Rust port of
//! `src/lib/keybinds.ts` over the same `shared/keybinds.json`.
//!
//! Single source of truth for app-scope chords on every leg
//! (`electron`, `herdr-ui`, `ui-cpui`): dispatch predicates, the
//! help-overlay rows and palette hints all resolve through this
//! module, so the advertised chords are exactly the dispatched ones
//! (issues #1287/#1278/#1279). Terminal-encoder chords live in the
//! surface core (`terminal-surface`), not here.
//!
//! Semantics preserved from the TS implementation:
//!
//! - `mod` is platform-resolved: meta on macOS, ctrl elsewhere.
//! - `ctrlOrMeta` is the palette exception: ctrl OR meta on every
//!   platform.
//! - Absent modifier fields are unconstrained; `os` gates a trigger
//!   to `macos`|`other`.
//! - `keyArgs` maps trigger keys to handler arguments (arrow ->
//!   direction); a trigger without `key` delegates the key set to it.
//! - Actions are declared in precedence order; the first matching
//!   active binding wins. `status != "active"` never matches.
//! - `legs` records where dispatch exists — help rows are filtered
//!   per leg so a chord is never advertised where it cannot fire.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::OnceLock;

use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer};

const REGISTRY_JSON: &str = include_str!("../../../shared/keybinds.json");

#[derive(Debug, Clone, Deserialize)]
pub struct RegistryFile {
    groups: Vec<Group>,
    actions: Vec<Action>,
}

#[derive(Debug, Clone, Deserialize)]
struct Group {
    id: String,
    label: String,
}

#[derive(Debug, Clone, Deserialize)]
struct Action {
    id: String,
    label: String,
    group: String,
    keywords: String,
    context: String,
    legs: Vec<String>,
    bindings: Vec<Binding>,
}

#[derive(Debug, Clone, Deserialize)]
struct Binding {
    status: String,
    #[serde(default)]
    triggers: Vec<Trigger>,
    /// Compat metadata (#1360 review): display chords are derived
    /// from effective triggers + reachability, so a stale hint can
    /// never advertise a chord that does not fire. Parsed for patch
    /// compatibility and asserted by the differential fixture.
    #[allow(dead_code)]
    #[serde(default)]
    hint: Option<Hint>,
    /// `terminal.send_text` payload — bytes sent to the pane on match.
    #[serde(default)]
    send: Option<BindingSend>,
    /// `"user"` on bindings created by the override patch (#1279/#1360).
    #[serde(default)]
    origin: Option<String>,
    /// Patch op index — later ops beat earlier ones across actions.
    #[serde(default)]
    seq: Option<u64>,
}

#[derive(Debug, Clone, Deserialize)]
struct BindingSend {
    text: String,
}

#[derive(Debug, Clone, Deserialize)]
struct Trigger {
    #[serde(default)]
    key: Option<String>,
    #[serde(default)]
    os: Option<String>,
    #[serde(default)]
    mods: ModsSpec,
    /// Key -> handler argument map for keyless triggers (arrow ->
    /// direction). Lives on the trigger — not the binding — so a
    /// directional unbind removes the argument only from the trigger
    /// shells it names (#1360 review).
    #[serde(default, rename = "keyArgs")]
    key_args: KeyArgs,
}

/// Ordered `key -> arg` map. `HashMap` would lose the registry's
/// declaration order, but chord derivation must emit `keyArgs` units
/// in the same order `Object.entries` does in `keybinds.ts` — the
/// differential fixture pins the strings byte-for-byte.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct KeyArgs(Vec<(String, String)>);

impl KeyArgs {
    fn get_exact(&self, key: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    /// `keyArgs[key] ?? keyArgs[key.toLowerCase()]` — mirrors TS
    /// exactly: exact key first, then the lowercased key (no
    /// case-insensitive scan).
    fn get(&self, key: &str, lowered: &str) -> Option<&str> {
        self.get_exact(key).or_else(|| self.get_exact(lowered))
    }

    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn iter(&self) -> impl Iterator<Item = (&String, &String)> {
        self.0.iter().map(|(k, v)| (k, v))
    }
}

impl<'de> Deserialize<'de> for KeyArgs {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct KeyArgsVisitor;
        impl<'de> Visitor<'de> for KeyArgsVisitor {
            type Value = KeyArgs;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a keyArgs object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<KeyArgs, A::Error> {
                let mut entries = Vec::new();
                while let Some((k, v)) = map.next_entry::<String, String>()? {
                    entries.push((k, v));
                }
                Ok(KeyArgs(entries))
            }
        }
        deserializer.deserialize_map(KeyArgsVisitor)
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
struct ModsSpec {
    #[serde(default)]
    ctrl: Option<bool>,
    #[serde(default)]
    alt: Option<bool>,
    #[serde(default)]
    shift: Option<bool>,
    #[serde(default)]
    meta: Option<bool>,
    #[serde(default)]
    #[serde(rename = "mod")]
    modifier: Option<bool>,
    #[serde(default)]
    #[serde(rename = "ctrlOrMeta")]
    ctrl_or_meta: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
#[allow(dead_code)]
struct Hint {
    mac: String,
    other: String,
}

fn registry() -> &'static RegistryFile {
    static REGISTRY: OnceLock<RegistryFile> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        serde_json::from_str(REGISTRY_JSON).expect("shared/keybinds.json must parse")
    })
}

/// `isMacPlatform()` — compile-time per target, same as the TS
/// navigator check being effectively per-OS.
pub fn is_mac() -> bool {
    cfg!(target_os = "macos")
}

/// DOM `KeyboardEvent` modifier view. `meta` is DOM `metaKey` (Cmd on
/// macOS, Win/Super elsewhere); each leg maps its platform event onto
/// this so the spec rules stay platform-neutral.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct KeyMods {
    pub meta: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

fn mods_match(spec: &ModsSpec, mods: &KeyMods, os: &str) -> bool {
    // `mod` resolves meta on macOS, ctrl elsewhere.
    let resolved_mod = if os == "macos" { mods.meta } else { mods.ctrl };
    if let Some(required) = spec.modifier {
        if resolved_mod != required {
            return false;
        }
    }
    if let Some(required) = spec.ctrl_or_meta {
        if (mods.ctrl || mods.meta) != required {
            return false;
        }
    }
    if let Some(required) = spec.ctrl {
        if mods.ctrl != required {
            return false;
        }
    }
    if let Some(required) = spec.alt {
        if mods.alt != required {
            return false;
        }
    }
    if let Some(required) = spec.shift {
        if mods.shift != required {
            return false;
        }
    }
    if let Some(required) = spec.meta {
        if mods.meta != required {
            return false;
        }
    }
    true
}

/// Result of a registry match — the action id, the `keyArgs` value
/// for the pressed key when the binding declares one, and the `send`
/// payload for `terminal.send_text` bindings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeybindMatch {
    pub action_id: String,
    pub arg: Option<String>,
    pub send_text: Option<String>,
}

/// `matchKeybind` — resolve a normalized DOM-style `event.key`
/// (e.g. `"k"`, `"/"`, `"ArrowLeft"`) against the registry for one
/// dispatch context and leg. `None` when no active binding matches.
pub fn match_keybind(
    key: &str,
    mods: KeyMods,
    context: &str,
    leg: &str,
) -> Option<KeybindMatch> {
    match_keybind_with(registry(), key, mods, context, leg)
}

/// `match_keybind` against an explicit registry — the effective set
/// when user overrides are loaded (#1279).
pub fn match_keybind_with(
    reg: &RegistryFile,
    key: &str,
    mods: KeyMods,
    context: &str,
    leg: &str,
) -> Option<KeybindMatch> {
    let os = if is_mac() { "macos" } else { "other" };
    match_keybind_os(reg, key, mods, context, leg, os)
}

/// `match_keybind_with` with an explicit platform — hosts that
/// simulate the other OS (tests, wasm legs) pass `"macos"`|`"other"`.
pub fn match_keybind_os(
    reg: &RegistryFile,
    key: &str,
    mods: KeyMods,
    context: &str,
    leg: &str,
    os: &str,
) -> Option<KeybindMatch> {
    let (action, binding, arg) = first_match(reg, key, mods, context, leg, os)?;
    Some(KeybindMatch {
        action_id: action.id.clone(),
        arg,
        send_text: binding.send.as_ref().map(|s| s.text.clone()),
    })
}

/// The winning `(action, binding, arg)` triple — binding identity is
/// what `binding_chord` needs to prove a probed keystroke resolves
/// back to *this* binding, not merely the same action.
fn first_match<'a>(
    reg: &'a RegistryFile,
    key: &str,
    mods: KeyMods,
    context: &str,
    leg: &str,
    os: &str,
) -> Option<(&'a Action, &'a Binding, Option<String>)> {
    let lowered = key.to_lowercase();
    // Precedence (#1360): user bindings (`origin == "user"`) beat
    // every default; among user bindings the later patch op (`seq`)
    // wins; otherwise the first active binding in registry order.
    type Match<'a> = (&'a Action, &'a Binding, Option<String>);
    let mut user_best: Option<(u64, Match<'a>)> = None;
    let mut fallback: Option<Match<'a>> = None;
    for action in &reg.actions {
        if !action.legs.iter().any(|l| l == leg) || action.context != context {
            continue;
        }
        for binding in &action.bindings {
            if binding.status != "active" {
                continue;
            }
            let is_user = binding.origin.as_deref() == Some("user");
            if !is_user && fallback.is_some() {
                continue;
            }
            for trigger in &binding.triggers {
                if let Some(trigger_os) = &trigger.os {
                    if trigger_os != os {
                        continue;
                    }
                }
                if !mods_match(&trigger.mods, &mods, os) {
                    continue;
                }
                // A trigger either names its key explicitly or
                // delegates the key set to its own `keyArgs` — the map
                // lives on the trigger so os-gated siblings can carry
                // different argument sets (#1360 review).
                let arg = if let Some(trigger_key) = &trigger.key {
                    if !trigger_key.eq_ignore_ascii_case(key)
                        && trigger_key.to_lowercase() != lowered
                    {
                        continue;
                    }
                    None
                } else if !trigger.key_args.is_empty() {
                    match trigger.key_args.get(key, &lowered) {
                        Some(arg) => Some(arg.to_string()),
                        None => continue,
                    }
                } else {
                    continue;
                };
                let m = (action, binding, arg);
                if is_user {
                    let seq = binding.seq.unwrap_or(0);
                    if user_best.as_ref().is_none_or(|(s, _)| seq > *s) {
                        user_best = Some((seq, m));
                    }
                } else if fallback.is_none() {
                    fallback = Some(m);
                }
                // Remaining triggers of this binding resolve to the
                // same action/arg/send — no need to inspect them.
                break;
            }
        }
    }
    user_best.map(|(_, m)| m).or(fallback)
}

/// Convenience predicate: true when the keystroke's first registry
/// match in `context` is `action_id` (precedence-aware — a higher
/// precedence action winning means this returns false).
pub fn matches_action(
    action_id: &str,
    key: &str,
    mods: KeyMods,
    context: &str,
    leg: &str,
) -> bool {
    matches_action_with(registry(), action_id, key, mods, context, leg)
}

/// `matches_action` against an explicit registry (#1279 effective set).
pub fn matches_action_with(
    reg: &RegistryFile,
    action_id: &str,
    key: &str,
    mods: KeyMods,
    context: &str,
    leg: &str,
) -> bool {
    match_keybind_with(reg, key, mods, context, leg)
        .map(|m| m.action_id == action_id)
        .unwrap_or(false)
}

/// Minimal concrete modifier set satisfying a `ModsSpec` on `os` —
/// mirrors `concreteMods` in `keybinds.ts`. The result is only a
/// probe: reachability is decided by an actual `first_match`, so
/// contradictory specs simply produce no chord.
fn concrete_mods(spec: &ModsSpec, os: &str) -> KeyMods {
    let mut m = KeyMods {
        ctrl: spec.ctrl.unwrap_or(false),
        alt: spec.alt.unwrap_or(false),
        shift: spec.shift.unwrap_or(false),
        meta: spec.meta.unwrap_or(false),
    };
    if let Some(v) = spec.ctrl_or_meta {
        if v {
            if os == "macos" {
                m.meta = true;
            } else {
                m.ctrl = true;
            }
        } else {
            m.ctrl = false;
            m.meta = false;
        }
    }
    if let Some(v) = spec.modifier {
        if os == "macos" {
            m.meta = v;
        } else {
            m.ctrl = v;
        }
    }
    m
}

/// One chord unit — `⌥⌘B` on macOS, `Ctrl+Alt+B` elsewhere. Mirrors
/// `renderChordUnit` in `keybinds.ts`.
fn render_chord_unit(key: &str, mods: &KeyMods, os: &str) -> String {
    let k = key_display(key);
    if os == "macos" {
        return format!(
            "{}{}{}{}{}",
            if mods.ctrl { "⌃" } else { "" },
            if mods.alt { "⌥" } else { "" },
            if mods.shift { "⇧" } else { "" },
            if mods.meta { "⌘" } else { "" },
            k
        );
    }
    let mut parts: Vec<&str> = Vec::new();
    if mods.ctrl {
        parts.push("Ctrl");
    }
    if mods.alt {
        parts.push("Alt");
    }
    if mods.shift {
        parts.push("Shift");
    }
    if mods.meta {
        parts.push("Meta");
    }
    if parts.is_empty() {
        k
    } else {
        format!("{}+{}", parts.join("+"), k)
    }
}

/// `keybindChord` — display chord for one binding, derived from the
/// *effective* registry (#1360 review): every trigger reachable on
/// `os` is rendered, and a `keyArgs` entry is advertised only when
/// dispatching that exact keystroke in the action's context/leg
/// actually resolves back to this binding — so help can never show a
/// chord a higher-precedence binding stole, nor a platform-gated
/// trigger that cannot fire. The stored `binding.hint` is compat
/// metadata and is ignored.
fn binding_chord(reg: &RegistryFile, action: &Action, binding: &Binding, leg: &str, os: &str) -> String {
    let mut units: Vec<String> = Vec::new();
    for trigger in &binding.triggers {
        if let Some(trigger_os) = &trigger.os {
            if trigger_os != os {
                continue;
            }
        }
        let mods = concrete_mods(&trigger.mods, os);
        // `keyArgs` keeps registry declaration order — identical to
        // `Object.entries` order in `keybinds.ts`.
        let candidates: Vec<(String, Option<String>)> = if let Some(key) = &trigger.key {
            vec![(key.clone(), None)]
        } else {
            trigger
                .key_args
                .iter()
                .map(|(k, v)| (k.clone(), Some(v.clone())))
                .collect()
        };
        for (key, arg) in candidates {
            let Some((matched_action, matched_binding, matched_arg)) =
                first_match(reg, &key, mods, &action.context, leg, os)
            else {
                continue;
            };
            if !std::ptr::eq(matched_action, action) || !std::ptr::eq(matched_binding, binding) {
                continue;
            }
            if let Some(expected) = &arg {
                if matched_arg.as_deref() != Some(expected.as_str()) {
                    continue;
                }
            }
            let unit = render_chord_unit(&key, &mods, os);
            if !units.contains(&unit) {
                units.push(unit);
            }
        }
    }
    units.join(" ")
}

/// Platform-resolved display hint for an action's first active
/// binding (`⌘K`, `Ctrl+/` …). `None` when the leg cannot reach the
/// action or no binding advertises a chord on this OS.
pub fn action_hint(action_id: &str, leg: &str) -> Option<String> {
    action_hint_with(registry(), action_id, leg)
}

/// `action_hint` against an explicit registry (#1279 effective set).
pub fn action_hint_with(reg: &RegistryFile, action_id: &str, leg: &str) -> Option<String> {
    let os = if is_mac() { "macos" } else { "other" };
    action_hint_os(reg, action_id, leg, os)
}

/// `action_hint_with` with an explicit platform — the differential
/// fixture asserts both OS projections deterministically.
pub fn action_hint_os(reg: &RegistryFile, action_id: &str, leg: &str, os: &str) -> Option<String> {
    let action = reg
        .actions
        .iter()
        .find(|a| a.id == action_id && a.legs.iter().any(|l| l == leg))?;
    let binding = action.bindings.iter().find(|b| b.status == "active")?;
    let chord = binding_chord(reg, action, binding, leg, os);
    (!chord.is_empty()).then_some(chord)
}

/// One help-overlay row — `HelpRow` from `keybinds.ts`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelpRow {
    pub id: String,
    pub group: String,
    pub group_label: String,
    pub label: String,
    pub chord: String,
    pub keywords: String,
}

/// `helpRows` — registry-projected rows for one leg: active bindings
/// only, platform-gated hints resolved, substring filter over
/// label + keywords + chord. Actions with no active chord are
/// omitted (they stay reachable via the palette, itself listed).
pub fn help_rows(leg: &str, query: &str) -> Vec<HelpRow> {
    help_rows_with(registry(), leg, query)
}

/// `help_rows` against an explicit registry (#1279 effective set).
pub fn help_rows_with(reg: &RegistryFile, leg: &str, query: &str) -> Vec<HelpRow> {
    let q = query.trim().to_lowercase();
    let group_label = |id: &str| {
        reg.groups
            .iter()
            .find(|g| g.id == id)
            .map(|g| g.label.clone())
            .unwrap_or_else(|| id.to_string())
    };
    let os = if is_mac() { "macos" } else { "other" };
    let mut rows = Vec::new();
    for action in &reg.actions {
        if !action.legs.iter().any(|l| l == leg) {
            continue;
        }
        // One row per action: an action may carry several bindings
        // (e.g. `terminal.send_text` has one payload per
        // Ghostty-default chord), and the help overlay lists actions,
        // not bindings.
        let mut chords: Vec<String> = Vec::new();
        for binding in &action.bindings {
            if binding.status != "active" {
                continue;
            }
            // The chord is derived from the effective triggers — the
            // stored `hint` is compat metadata and never displayed.
            let chord = binding_chord(reg, action, binding, leg, os);
            if !chord.is_empty() && !chords.contains(&chord) {
                chords.push(chord);
            }
        }
        if chords.is_empty() {
            continue;
        }
        let chord = chords.join(" ");
        let haystack = format!("{} {} {}", action.label, action.keywords, chord)
            .to_lowercase();
        if !q.is_empty() && !haystack.contains(&q) {
            continue;
        }
        rows.push(HelpRow {
            id: action.id.clone(),
            group: action.group.clone(),
            group_label: group_label(&action.group),
            label: action.label.clone(),
            chord,
            keywords: action.keywords.clone(),
        });
    }
    rows
}

/// Group ids in registry order with their labels — the help overlay's
/// section headers.
pub fn groups() -> Vec<(String, String)> {
    registry()
        .groups
        .iter()
        .map(|g| (g.id.clone(), g.label.clone()))
        .collect()
}

// ---------------------------------------------------------------------------
// User keybind overrides (#1279, `docs/design/keybind-overrides.md`)
//
// `<config_dir>/keybinds.json` is a patch file over the compiled-in
// registry: `{version: 1, bindings: [{action, op, trigger, hint?}]}`.
// Merge semantics mirror `applyKeybindOverrides` in `src/lib/keybinds.ts`
// exactly — `shared/keybinds-overrides.fixture.json` pins both sides.
// ---------------------------------------------------------------------------

/// One row of the patch file — mirrors `KeybindOverrideOp` in TS.
#[derive(Debug, Clone, Deserialize)]
pub struct OverrideOp {
    pub action: String,
    pub op: String,
    pub trigger: OverrideTrigger,
    #[serde(default)]
    pub hint: Option<OverrideHint>,
    #[serde(default)]
    pub send: Option<OverrideSend>,
}

/// `send` payload on a patch op — required for `terminal.send_text`
/// binds, rejected elsewhere (#1360).
#[derive(Debug, Clone, Deserialize)]
pub struct OverrideSend {
    pub text: String,
}

/// User-declared trigger. `key` is required (keyArgs-style triggers
/// are not overridable in v1); `os` is `macos`|`other`.
#[derive(Debug, Clone, Deserialize)]
pub struct OverrideTrigger {
    pub key: String,
    #[serde(default)]
    pub os: Option<String>,
    #[serde(default)]
    pub mods: OverrideMods,
}

/// Same six fields as [`ModsSpec`]; `deny_unknown_fields` makes an
/// unrecognized modifier invalidate just that row, matching the TS
/// `isModsSpec` check.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OverrideMods {
    #[serde(default)]
    ctrl: Option<bool>,
    #[serde(default)]
    alt: Option<bool>,
    #[serde(default)]
    shift: Option<bool>,
    #[serde(default)]
    meta: Option<bool>,
    #[serde(default)]
    #[serde(rename = "mod")]
    modifier: Option<bool>,
    #[serde(default)]
    #[serde(rename = "ctrlOrMeta")]
    ctrl_or_meta: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct OverrideHint {
    pub mac: String,
    pub other: String,
}

fn mods_spec_from_override(mods: &OverrideMods) -> ModsSpec {
    ModsSpec {
        ctrl: mods.ctrl,
        alt: mods.alt,
        shift: mods.shift,
        meta: mods.meta,
        modifier: mods.modifier,
        ctrl_or_meta: mods.ctrl_or_meta,
    }
}

fn flag(v: Option<bool>) -> &'static str {
    match v {
        None => "-",
        Some(true) => "1",
        Some(false) => "0",
    }
}

/// Canonical trigger identity — identical string to `triggerKey` in
/// `keybinds.ts`: lowercased key, `os`, then the six mod flags in
/// fixed order (`-` = absent).
fn trigger_key(key: Option<&str>, os: Option<&str>, mods: &ModsSpec) -> String {
    format!(
        "{}|{}|{}|{}|{}|{}|{}|{}",
        key.unwrap_or("").to_lowercase(),
        os.unwrap_or(""),
        flag(mods.ctrl),
        flag(mods.alt),
        flag(mods.shift),
        flag(mods.meta),
        flag(mods.modifier),
        flag(mods.ctrl_or_meta),
    )
}

fn override_trigger_key(o: &OverrideOp) -> String {
    trigger_key(
        Some(&o.trigger.key),
        o.trigger.os.as_deref(),
        &mods_spec_from_override(&o.trigger.mods),
    )
}

fn valid_override_op(o: &OverrideOp) -> bool {
    !o.action.is_empty()
        && matches!(o.op.as_str(), "bind" | "unbind")
        && !o.trigger.key.is_empty()
        && o.trigger
            .os
            .as_deref()
            .is_none_or(|os| os == "macos" || os == "other")
        && o.send.as_ref().is_none_or(|s| !s.text.is_empty())
}

/// Parse the patch file's raw JSON. Returns validated ops plus one
/// warning per skipped row; a malformed document yields no ops and a
/// single warning (fail-open to defaults).
pub fn parse_overrides(json: &str) -> (Vec<OverrideOp>, Vec<String>) {
    let doc: serde_json::Value = match serde_json::from_str(json) {
        Ok(v) => v,
        Err(_) => {
            return (
                Vec::new(),
                vec!["keybinds.json: invalid JSON — using default bindings".to_string()],
            )
        }
    };
    if !doc.is_object() {
        return (
            Vec::new(),
            vec!["keybinds.json: not an object — using default bindings".to_string()],
        );
    }
    if let Some(version) = doc.get("version") {
        if version.as_f64() != Some(1.0) {
            return (
                Vec::new(),
                vec![format!(
                    "keybinds.json: unsupported version {} — using default bindings",
                    version
                )],
            );
        }
    }
    let Some(bindings) = doc.get("bindings").and_then(|b| b.as_array()) else {
        return (
            Vec::new(),
            vec!["keybinds.json: missing bindings array — using default bindings".to_string()],
        );
    };
    let mut ops = Vec::new();
    let mut warnings = Vec::new();
    for (i, row) in bindings.iter().enumerate() {
        // `hint: null` / `send: null` are invalid in TS (only
        // `undefined` means absent) — serde maps both to `None`.
        let hint_null = row.get("hint").is_some_and(|h| h.is_null());
        let send_null = row.get("send").is_some_and(|s| s.is_null());
        match serde_json::from_value::<OverrideOp>(row.clone()) {
            Ok(op) if valid_override_op(&op) && !hint_null && !send_null => ops.push(op),
            _ => warnings.push(format!("keybinds.json: bindings[{i}] is invalid — skipped")),
        }
    }
    (ops, warnings)
}

/// `os` + mod flags of a trigger — the identity a `keyArgs`-keyed
/// unbind must match (the key itself comes from `keyArgs`).
/// Mirrors `triggerShellKey` in `keybinds.ts`.
fn trigger_shell_key(os: Option<&str>, mods: &ModsSpec) -> String {
    format!(
        "{}|{}|{}|{}|{}|{}|{}",
        os.unwrap_or(""),
        flag(mods.ctrl),
        flag(mods.alt),
        flag(mods.shift),
        flag(mods.meta),
        flag(mods.modifier),
        flag(mods.ctrl_or_meta),
    )
}

fn override_shell_key(o: &OverrideOp) -> String {
    trigger_shell_key(
        o.trigger.os.as_deref(),
        &mods_spec_from_override(&o.trigger.mods),
    )
}

fn key_display(key: &str) -> String {
    let lower = key.to_lowercase();
    let named = match lower.as_str() {
        "arrowleft" => "←",
        "arrowright" => "→",
        "arrowup" => "↑",
        "arrowdown" => "↓",
        "escape" => "Esc",
        "enter" => "Enter",
        "tab" => "Tab",
        "backspace" => "Backspace",
        "delete" => "Del",
        " " => "Space",
        _ => "",
    };
    if !named.is_empty() {
        return named.to_string();
    }
    if lower.chars().count() == 1 {
        return lower.to_uppercase();
    }
    key.to_string()
}

/// The only action whose dispatch consumes a `send` payload.
const SEND_TEXT_ACTION: &str = "terminal.send_text";

/// Every `keyArgs` key an action declares across its triggers,
/// lowercased -> the set of handler args it maps to. Decided from the
/// *default* registry so unbinding every trigger cannot make an
/// explicit-key bind look arg-free. Mirrors `actionArgTable` in
/// `keybinds.ts`.
fn action_arg_table(base: &RegistryFile, action_id: &str) -> HashMap<String, HashSet<String>> {
    let mut table: HashMap<String, HashSet<String>> = HashMap::new();
    let Some(action) = base.actions.iter().find(|a| a.id == action_id) else {
        return table;
    };
    for binding in &action.bindings {
        for trigger in &binding.triggers {
            for (key, arg) in trigger.key_args.iter() {
                table
                    .entry(key.to_lowercase())
                    .or_default()
                    .insert(arg.clone());
            }
        }
    }
    table
}

/// A trigger is dispatchable when it names an explicit key or
/// carries a populated `keyArgs` map (keyless trigger + args).
fn trigger_live(trigger: &Trigger) -> bool {
    trigger.key.is_some() || !trigger.key_args.is_empty()
}

/// Remove `key_lower` (case-insensitive) from a keyless trigger's
/// `keyArgs` when its os+mods shell matches `shell`. Returns the
/// updated trigger, or `None` when the `keyArgs` map emptied and the
/// trigger died. Mirrors `stripTriggerArg` in `keybinds.ts`.
fn strip_trigger_arg(trigger: &Trigger, key_lower: &str, shell: &str) -> Option<Trigger> {
    if trigger.key.is_some() || trigger.key_args.is_empty() {
        return Some(trigger.clone());
    }
    if trigger_shell_key(trigger.os.as_deref(), &trigger.mods) != shell {
        return Some(trigger.clone());
    }
    if !trigger
        .key_args
        .iter()
        .any(|(k, _)| k.to_lowercase() == key_lower)
    {
        return Some(trigger.clone());
    }
    let mut stripped = trigger.clone();
    stripped
        .key_args
        .0
        .retain(|(k, _)| k.to_lowercase() != key_lower);
    if stripped.key_args.is_empty() {
        None
    } else {
        Some(stripped)
    }
}

/// Whether `a`'s matching trigger may be stripped outright for
/// `bind` (#1360/#1279): same dispatch context AND every leg `a`
/// serves is also served by the target — wherever `a` could fire the
/// chord the target's user binding wins by precedence, so removal
/// loses nothing. A leg-partial overlap keeps the victim's trigger:
/// the per-leg resolver arbitrates the shared legs (the user binding
/// beats the default there) while the victim's own legs retain the
/// chord. Mirrors `stealStrips` in `keybinds.ts`.
fn steal_strips(target: &Action, a: &Action) -> bool {
    a.context == target.context
        && a
            .legs
            .iter()
            .all(|l| target.legs.iter().any(|t| t == l))
}

/// Apply override ops to a copy of `base`. Bindings left
/// undispatchable are dropped so they cannot leave phantom help rows.
/// Created bindings carry `origin`/`seq` so dispatch can apply
/// user-bind priority (any user binding beats a default; among user
/// bindings the later op wins). Mirrors `applyKeybindOverrides` in
/// `keybinds.ts` — `shared/keybinds-overrides.fixture.json` pins both.
pub fn merge_overrides(base: &RegistryFile, ops: &[OverrideOp]) -> (RegistryFile, Vec<String>) {
    let mut out = base.clone();
    let mut warnings = Vec::new();
    for (i, o) in ops.iter().enumerate() {
        let at = format!("bindings[{i}]");
        let Some(idx) = out.actions.iter().position(|a| a.id == o.action) else {
            warnings.push(format!(
                "keybinds.json: {at} unknown action \"{}\" — skipped",
                o.action
            ));
            continue;
        };
        let tk = override_trigger_key(o);
        let arg_key = o.trigger.key.to_lowercase();
        let shell = override_shell_key(o);
        if o.op == "unbind" {
            // Directional unbind (#1360): the trigger key names a
            // `keyArgs` entry and its os+mods shell matches a keyless
            // trigger — that argument alone is removed from *that
            // trigger only*, so the chord dies on the platforms the
            // op names and survives elsewhere.
            let action = &mut out.actions[idx];
            for binding in &mut action.bindings {
                binding.triggers = binding
                    .triggers
                    .drain(..)
                    .flat_map(|t| {
                        if trigger_key(t.key.as_deref(), t.os.as_deref(), &t.mods) == tk {
                            return Vec::new();
                        }
                        if t.key.is_none() {
                            return strip_trigger_arg(&t, &arg_key, &shell)
                                .into_iter()
                                .collect();
                        }
                        vec![t]
                    })
                    .collect();
            }
            action.bindings.retain(|b| !b.triggers.is_empty());
            continue;
        }
        // bind guards (#1360): `send` is only meaningful — and
        // required — for `terminal.send_text`.
        if o.action == SEND_TEXT_ACTION && o.send.is_none() {
            warnings.push(format!(
                "keybinds.json: {at} action \"{}\" requires send.text — skipped",
                o.action
            ));
            continue;
        }
        if o.action != SEND_TEXT_ACTION && o.send.is_some() {
            warnings.push(format!(
                "keybinds.json: {at} send is only valid for \"{SEND_TEXT_ACTION}\" — skipped"
            ));
            continue;
        }
        // Arg'd actions take a bind only when the trigger key names a
        // declared `keyArgs` entry — the handler argument is fixed by
        // the action's typed contract, never invented.
        let arg_table = action_arg_table(base, &o.action);
        let mut arg_bind: Option<(String, String)> = None;
        if !arg_table.is_empty() {
            let Some(args) = arg_table.get(&arg_key) else {
                warnings.push(format!(
                    "keybinds.json: {at} action \"{}\" has no key argument \"{}\" — skipped",
                    o.action, o.trigger.key
                ));
                continue;
            };
            if args.len() > 1 {
                warnings.push(format!(
                    "keybinds.json: {at} key argument \"{}\" maps to multiple args — skipped",
                    o.trigger.key
                ));
                continue;
            }
            // Canonical `keyArgs` spelling comes from the defaults.
            let canonical = base
                .actions
                .iter()
                .find(|a| a.id == o.action)
                .into_iter()
                .flat_map(|a| &a.bindings)
                .flat_map(|b| &b.triggers)
                .flat_map(|t| t.key_args.iter())
                .map(|(k, _)| k)
                .find(|k| k.to_lowercase() == arg_key)
                .cloned()
                .unwrap_or_else(|| o.trigger.key.clone());
            arg_bind = Some((canonical, args.iter().next().unwrap().clone()));
        }
        // bind: the chord is claimed exclusively where the steal is
        // total — strip it from every fully-covered in-scope action
        // (defaults and earlier user binds alike), then prepend a
        // fresh binding so the override wins within the action's own
        // order. Leg-partial victims keep their trigger; per-leg
        // dispatch precedence resolves the shared legs (#1279).
        for ai in 0..out.actions.len() {
            let strips = {
                let target = &out.actions[idx];
                steal_strips(target, &out.actions[ai])
            };
            if !strips {
                continue;
            }
            let action = &mut out.actions[ai];
            for binding in &mut action.bindings {
                binding.triggers = binding
                    .triggers
                    .drain(..)
                    .flat_map(|t| {
                        if trigger_key(t.key.as_deref(), t.os.as_deref(), &t.mods) == tk {
                            return Vec::new();
                        }
                        if t.key.is_none() {
                            return strip_trigger_arg(&t, &arg_key, &shell)
                                .into_iter()
                                .collect();
                        }
                        vec![t]
                    })
                    .collect();
            }
            action
                .bindings
                .retain(|b| b.triggers.iter().any(trigger_live));
        }
        let action = &mut out.actions[idx];
        let mods = mods_spec_from_override(&o.trigger.mods);
        let trigger = match &arg_bind {
            Some((canonical, arg)) => Trigger {
                key: None,
                os: o.trigger.os.clone(),
                mods,
                key_args: KeyArgs(vec![(canonical.clone(), arg.clone())]),
            },
            None => Trigger {
                key: Some(o.trigger.key.clone()),
                os: o.trigger.os.clone(),
                mods,
                key_args: KeyArgs::default(),
            },
        };
        action.bindings.insert(
            0,
            Binding {
                status: "active".to_string(),
                triggers: vec![trigger],
                hint: o.hint.as_ref().map(|h| Hint {
                    mac: h.mac.clone(),
                    other: h.other.clone(),
                }),
                send: o.send.as_ref().map(|s| BindingSend {
                    text: s.text.clone(),
                }),
                origin: Some("user".to_string()),
                seq: Some(i as u64),
            },
        );
    }
    (out, warnings)
}

/// Clone of the compiled-in defaults — the base every merge starts
/// from and the fallback when no patch file exists.
pub fn default_registry() -> RegistryFile {
    registry().clone()
}

/// Effective registry = defaults ⊕ `<config_dir>/keybinds.json`.
/// Resolution matches the legs' `config_dir` rule
/// (`HERDR_T3_CONFIG_DIR` wins, else the platform `herdr-t3` dir).
/// A missing file yields the defaults silently; an unreadable or
/// invalid file falls back to defaults with warnings.
fn effective_inner() -> &'static (RegistryFile, Vec<String>) {
    static EFFECTIVE: OnceLock<(RegistryFile, Vec<String>)> = OnceLock::new();
    EFFECTIVE.get_or_init(|| {
        let json = config_dir()
            .and_then(|d| std::fs::read_to_string(d.join("keybinds.json")).ok());
        match json {
            Some(j) if !j.trim().is_empty() => {
                let (ops, mut warnings) = parse_overrides(&j);
                let (merged, merge_warnings) = merge_overrides(&default_registry(), &ops);
                warnings.extend(merge_warnings);
                (merged, warnings)
            }
            _ => (default_registry(), Vec::new()),
        }
    })
}

/// Profile config dir — the single resolver every Rust leg shares
/// (#1279 review: the rule was previously copied into `persist`,
/// `ui-cpui`'s `startup` and `local_storage`, and the copies had
/// drifted — the ui-cpui ones ignored `XDG_CONFIG_HOME`).
/// `HERDR_T3_CONFIG_DIR` (non-empty) wins, else the platform
/// `herdr-t3` dir.
pub fn config_dir() -> Option<std::path::PathBuf> {
    let platform = if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else {
        "other"
    };
    resolve_config_dir(platform, |key| std::env::var_os(key))
}

/// Pure form of [`config_dir`] — `platform` is `"macos"`,
/// `"windows"` or `"other"` (the registry's `os` vocabulary) so every
/// branch is testable on any host; `env` supplies raw variable values.
fn resolve_config_dir(
    platform: &str,
    env: impl Fn(&str) -> Option<std::ffi::OsString>,
) -> Option<std::path::PathBuf> {
    if let Some(dir) = env("HERDR_T3_CONFIG_DIR")
        .and_then(|v| v.into_string().ok())
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
    {
        return Some(std::path::PathBuf::from(dir));
    }
    let home = env("HOME")
        .or_else(|| env("USERPROFILE"))
        .map(std::path::PathBuf::from)?;
    match platform {
        "macos" => Some(home.join("Library").join("Application Support").join("herdr-t3")),
        "windows" => {
            if let Some(appdata) = env("APPDATA") {
                return Some(std::path::PathBuf::from(appdata).join("herdr-t3"));
            }
            if let Some(local) = env("LOCALAPPDATA") {
                return Some(std::path::PathBuf::from(local).join("herdr-t3"));
            }
            Some(home.join("AppData").join("Roaming").join("herdr-t3"))
        }
        _ => {
            if let Some(xdg) = env("XDG_CONFIG_HOME") {
                let xdg = std::path::PathBuf::from(xdg);
                if !xdg.as_os_str().is_empty() {
                    return Some(xdg.join("herdr-t3"));
                }
            }
            Some(home.join(".config").join("herdr-t3"))
        }
    }
}

/// The effective registry with user overrides applied — what product
/// legs dispatch and advertise against.
pub fn effective() -> &'static RegistryFile {
    &effective_inner().0
}

/// Warnings produced while loading the patch file (parse skips,
/// unknown actions, unsupported version). Empty when no file exists.
pub fn effective_warnings() -> &'static [String] {
    &effective_inner().1
}

/// `match_keybind` against the effective (override-applied) registry.
pub fn effective_match_keybind(
    key: &str,
    mods: KeyMods,
    context: &str,
    leg: &str,
) -> Option<KeybindMatch> {
    match_keybind_with(effective(), key, mods, context, leg)
}

/// `matches_action` against the effective registry.
pub fn effective_matches_action(
    action_id: &str,
    key: &str,
    mods: KeyMods,
    context: &str,
    leg: &str,
) -> bool {
    matches_action_with(effective(), action_id, key, mods, context, leg)
}

/// `action_hint` against the effective registry.
pub fn effective_action_hint(action_id: &str, leg: &str) -> Option<String> {
    action_hint_with(effective(), action_id, leg)
}

/// `help_rows` against the effective registry.
pub fn effective_help_rows(leg: &str, query: &str) -> Vec<HelpRow> {
    help_rows_with(effective(), leg, query)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mods(meta: bool, ctrl: bool, alt: bool, shift: bool) -> KeyMods {
        KeyMods {
            meta,
            ctrl,
            alt,
            shift,
        }
    }

    #[test]
    fn registry_parses_and_covers_expected_actions() {
        let ids: Vec<&str> = registry().actions.iter().map(|a| a.id.as_str()).collect();
        for expected in [
            "app.palette",
            "app.help",
            "app.sidebar",
            "app.right_panel",
            "pane.focus_direction",
            "pane.find",
            "pane.last",
            "pane.scrollback_mode",
            "settings.search",
        ] {
            assert!(ids.contains(&expected), "missing {expected}");
        }
    }

    #[test]
    fn scrollback_mode_chord_is_platform_gated() {
        // ⌘⇧B on macOS, Ctrl+Shift+B elsewhere (issue #1265).
        if is_mac() {
            assert!(matches_action(
                "pane.scrollback_mode",
                "b",
                mods(true, false, false, true),
                "pane",
                "electron"
            ));
            assert!(!matches_action(
                "pane.scrollback_mode",
                "b",
                mods(false, true, false, true),
                "pane",
                "electron"
            ));
        } else {
            assert!(matches_action(
                "pane.scrollback_mode",
                "b",
                mods(false, true, false, true),
                "pane",
                "electron"
            ));
            assert!(!matches_action(
                "pane.scrollback_mode",
                "b",
                mods(true, false, false, true),
                "pane",
                "electron"
            ));
        }
        // Unmodified and alt-held presses never enter the mode.
        assert!(!matches_action(
            "pane.scrollback_mode",
            "b",
            mods(true, false, false, false),
            "pane",
            "electron"
        ));
        assert!(!matches_action(
            "pane.scrollback_mode",
            "b",
            mods(true, false, true, true),
            "pane",
            "electron"
        ));
    }

    #[test]
    fn palette_matches_ctrl_or_meta_on_every_platform() {
        assert!(matches_action(
            "app.palette",
            "k",
            mods(true, false, false, false),
            "global",
            "electron"
        ));
        assert!(matches_action(
            "app.palette",
            "k",
            mods(false, true, false, false),
            "global",
            "electron"
        ));
        assert!(!matches_action(
            "app.palette",
            "j",
            mods(true, false, false, false),
            "global",
            "electron"
        ));
    }

    #[test]
    fn help_chord_follows_mod_rule_and_alt_vetoes() {
        // On macOS meta is the mod; ctrl is not.
        if is_mac() {
            assert!(matches_action(
                "app.help",
                "/",
                mods(true, false, false, false),
                "global",
                "electron"
            ));
            assert!(!matches_action(
                "app.help",
                "/",
                mods(false, true, false, false),
                "global",
                "electron"
            ));
        } else {
            assert!(matches_action(
                "app.help",
                "/",
                mods(false, true, false, false),
                "global",
                "electron"
            ));
            assert!(!matches_action(
                "app.help",
                "/",
                mods(true, false, false, false),
                "global",
                "electron"
            ));
        }
        assert!(!matches_action(
            "app.help",
            "/",
            mods(true, false, true, false),
            "global",
            "electron"
        ));
        assert!(!matches_action(
            "app.help",
            "/",
            KeyMods::default(),
            "global",
            "electron"
        ));
    }

    #[test]
    fn os_gated_triggers_only_match_their_platform() {
        // app.sidebar is macOS-only; app.right_panel exists only on
        // herdr-ui and is alt-gated so it cannot shadow the sidebar.
        if is_mac() {
            for leg in ["electron", "herdr-ui", "ui-cpui"] {
                assert!(
                    matches_action("app.sidebar", "b", mods(true, false, false, false), "global", leg),
                    "sidebar chord missing on {leg}"
                );
            }
            // ⌥⌘B resolves to right_panel on herdr-ui, never sidebar.
            assert_eq!(
                match_keybind("b", mods(true, false, true, false), "global", "herdr-ui")
                    .map(|m| m.action_id)
                    .as_deref(),
                Some("app.right_panel")
            );
        } else {
            for leg in ["electron", "herdr-ui", "ui-cpui"] {
                assert!(!matches_action(
                    "app.sidebar",
                    "b",
                    mods(true, false, false, false),
                    "global",
                    leg
                ));
            }
        }
        // right_panel never matches on electron regardless of OS.
        assert!(!matches_action(
            "app.right_panel",
            "b",
            mods(true, true, true, false),
            "global",
            "electron"
        ));
        assert!(matches_action(
            "app.right_panel",
            "b",
            mods(true, true, true, false),
            "global",
            "herdr-ui"
        ));
    }

    #[test]
    fn key_args_resolve_direction_arguments() {
        let m = match_keybind(
            "ArrowLeft",
            if is_mac() {
                mods(true, false, false, false)
            } else {
                mods(false, true, true, false)
            },
            "canvas",
            "electron",
        );
        assert_eq!(
            m,
            Some(KeybindMatch {
                action_id: "pane.focus_direction".to_string(),
                arg: Some("left".to_string()),
                send_text: None,
            })
        );
        // herdr-ui has no canvas chord — legs must not advertise it.
        assert!(match_keybind(
            "ArrowLeft",
            mods(true, false, false, false),
            "canvas",
            "herdr-ui",
        )
        .is_none());
    }

    #[test]
    fn pane_last_follows_mod_rule_on_canvas() {
        let m = match_keybind(
            "`",
            if is_mac() {
                mods(true, false, false, false)
            } else {
                mods(false, true, false, false)
            },
            "canvas",
            "electron",
        );
        assert_eq!(m.map(|m| m.action_id), Some("pane.last".to_string()));
        // Shift/alt stay unconstrained like the DOM `mod` spec.
        assert!(match_keybind(
            "`",
            if is_mac() {
                mods(true, false, true, false)
            } else {
                mods(false, true, false, true)
            },
            "canvas",
            "ui-cpui",
        )
        .is_some());
        // The shifted char is a different key; bare and wrong-context
        // presses never dispatch.
        assert!(match_keybind(
            "~",
            mods(true, false, false, true),
            "canvas",
            "electron",
        )
        .is_none());
        assert!(match_keybind("`", mods(true, false, false, false), "pane", "electron").is_none());
        assert!(match_keybind("`", mods(true, false, false, false), "canvas", "herdr-ui").is_some());
    }

    #[test]
    fn help_rows_filter_by_leg_and_query() {
        let electron = help_rows("electron", "");
        assert!(electron.iter().any(|r| r.id == "app.palette"));
        assert!(electron.iter().any(|r| r.id == "settings.search"));
        assert!(!electron.iter().any(|r| r.id == "app.right_panel"));
        let herdr = help_rows("herdr-ui", "");
        assert!(herdr.iter().any(|r| r.id == "app.right_panel"));
        assert!(herdr.iter().any(|r| r.id == "settings.search"));
        assert!(!herdr.iter().any(|r| r.id == "pane.focus_direction"));
        assert!(help_rows("electron", "zzz-nothing").is_empty());
        // Every row carries a resolved chord and a known group.
        for row in &electron {
            assert!(!row.chord.is_empty());
            assert!(groups().iter().any(|(id, _)| *id == row.group));
        }
    }

    #[test]
    fn action_hint_resolves_platform_chord() {
        let hint = action_hint("app.palette", "electron").unwrap();
        assert_eq!(hint, if is_mac() { "⌘K" } else { "Ctrl+K" });
        assert_eq!(
            action_hint("app.help", "electron").as_deref(),
            Some(if is_mac() { "⌘/" } else { "Ctrl+/" })
        );
        // No chord on this OS -> no hint (sidebar is macOS-only).
        if !is_mac() {
            assert_eq!(action_hint("app.sidebar", "electron"), None);
        }
    }

    // ---- user overrides (#1279) -------------------------------------

    /// `shared/keybinds-overrides.fixture.json` is the differential
    /// contract shared with `src/lib/keybinds.test.ts`: the same patch
    /// must produce byte-identical warnings, match results and hints.
    #[test]
    fn overrides_fixture_matches_ts_contract() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../shared/keybinds-overrides.fixture.json"
        ))
        .unwrap();
        let patch = fixture["patch"].to_string();
        let (ops, mut warnings) = parse_overrides(&patch);
        let (merged, merge_warnings) = merge_overrides(&default_registry(), &ops);
        warnings.extend(merge_warnings);
        let expected_warnings: Vec<&str> = fixture["expect"]["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|w| w.as_str().unwrap())
            .collect();
        assert_eq!(warnings, expected_warnings);

        for m in fixture["expect"]["matches"].as_array().unwrap() {
            let mods_json = &m["mods"];
            let mods = KeyMods {
                meta: mods_json["meta"].as_bool().unwrap(),
                ctrl: mods_json["ctrl"].as_bool().unwrap(),
                alt: mods_json["alt"].as_bool().unwrap(),
                shift: mods_json["shift"].as_bool().unwrap(),
            };
            // `os` pins the platform for os-gated triggers so the
            // fixture is deterministic on every host; absent `os`
            // resolves like production.
            let os = m["os"].as_str().map(str::to_string).unwrap_or_else(|| {
                if is_mac() { "macos" } else { "other" }.to_string()
            });
            let got = match_keybind_os(
                &merged,
                m["key"].as_str().unwrap(),
                mods,
                m["context"].as_str().unwrap(),
                m["leg"].as_str().unwrap(),
                &os,
            );
            assert_eq!(
                got.as_ref().map(|m| m.action_id.as_str()),
                m["action"].as_str(),
                "match {:?} on leg {}",
                m["key"].as_str().unwrap(),
                m["leg"].as_str().unwrap(),
            );
            if let Some(arg) = m["arg"].as_str() {
                assert_eq!(
                    got.as_ref().and_then(|m| m.arg.as_deref()),
                    Some(arg),
                    "arg for {:?}",
                    m["key"].as_str().unwrap(),
                );
            }
            if let Some(send) = m["send"].as_str() {
                assert_eq!(
                    got.as_ref().and_then(|m| m.send_text.as_deref()),
                    Some(send),
                    "send for {:?}",
                    m["key"].as_str().unwrap(),
                );
            }
        }

        // `hintsRaw` pins the stored compat `hint` pair (explicit user
        // hints only — derived chords live in `chords`).
        for (id, expected) in fixture["expect"]["hintsRaw"]
            .as_object()
            .map(|o| o.iter().collect::<Vec<_>>())
            .unwrap_or_default()
        {
            let action = merged
                .actions
                .iter()
                .find(|a| a.id == *id && a.legs.iter().any(|l| l == "electron"))
                .unwrap_or_else(|| panic!("action {id} missing"));
            let binding = action
                .bindings
                .iter()
                .find(|b| b.status == "active")
                .unwrap_or_else(|| panic!("no active binding for {id}"));
            match expected {
                serde_json::Value::Null => assert!(
                    binding.hint.is_none(),
                    "{id} stored hint should be absent"
                ),
                pair => {
                    let hint = binding.hint.as_ref().expect("binding hint");
                    assert_eq!(hint.mac, pair["mac"].as_str().unwrap(), "{id} mac hint");
                    assert_eq!(hint.other, pair["other"].as_str().unwrap(), "{id} other hint");
                }
            }
        }

        // `chords` pins the *derived* display chord of each action's
        // first active binding on both platforms — identical to the
        // TS `keybindChord` assertions.
        for (id, per_os) in fixture["expect"]["chords"]
            .as_object()
            .map(|o| o.iter().collect::<Vec<_>>())
            .unwrap_or_default()
        {
            for os in ["macos", "other"] {
                // Empty string in the fixture means "no reachable
                // chord" — `action_hint_os` reports that as `None`.
                let expected = per_os[os].as_str().filter(|s| !s.is_empty());
                assert_eq!(
                    action_hint_os(&merged, id, "electron", os).as_deref(),
                    expected,
                    "chord for {id} on {os}"
                );
            }
        }
    }

    #[test]
    fn bind_stays_within_declared_leg_and_context() {
        // Overrides can never move an action: legs/context are
        // immutable, so a herdr-ui-only action bound by the user still
        // cannot dispatch on electron.
        let (ops, warnings) = parse_overrides(
            r#"{"version":1,"bindings":[
                {"action":"app.right_panel","op":"bind","trigger":{"key":"F2"}}
            ]}"#,
        );
        assert!(warnings.is_empty());
        let (merged, _) = merge_overrides(&default_registry(), &ops);
        assert!(match_keybind_with(
            &merged,
            "F2",
            KeyMods::default(),
            "global",
            "electron"
        )
        .is_none());
        assert_eq!(
            match_keybind_with(&merged, "F2", KeyMods::default(), "global", "herdr-ui")
                .map(|m| m.action_id)
                .as_deref(),
            Some("app.right_panel")
        );
    }

    #[test]
    fn merge_does_not_mutate_the_base_registry() {
        let base = default_registry();
        let before = format!("{:?}", base.actions);
        let (ops, _) = parse_overrides(
            r#"{"version":1,"bindings":[
                {"action":"app.palette","op":"unbind","trigger":{"key":"k","mods":{"ctrlOrMeta":true}}}
            ]}"#,
        );
        let _ = merge_overrides(&base, &ops);
        assert_eq!(format!("{:?}", base.actions), before);
        // Defaults still dispatch the original chord.
        assert!(matches_action(
            "app.palette",
            "k",
            if is_mac() {
                mods(true, false, false, false)
            } else {
                mods(false, true, false, false)
            },
            "global",
            "electron"
        ));
    }

    #[test]
    fn parse_failures_fall_back_to_defaults() {
        let (ops, warnings) = parse_overrides("{not json");
        assert!(ops.is_empty());
        assert_eq!(
            warnings,
            vec!["keybinds.json: invalid JSON — using default bindings"]
        );
        let (ops, warnings) = parse_overrides(r#"{"version":2,"bindings":[]}"#);
        assert!(ops.is_empty());
        assert_eq!(
            warnings,
            vec!["keybinds.json: unsupported version 2 — using default bindings"]
        );
        let (ops, warnings) = parse_overrides(r#"{"version":1}"#);
        assert!(ops.is_empty());
        assert_eq!(
            warnings,
            vec!["keybinds.json: missing bindings array — using default bindings"]
        );
    }

    // ---- #1360 review counterexamples -------------------------------
    // Each mirrors a TS test in src/lib/keybinds.test.ts: directional
    // unbind scoped to the named platform, context-scoped steal,
    // typed-arg binds, and merge purity.

    #[test]
    fn directional_unbind_removes_arg_only_on_named_platform() {
        let (ops, warnings) = parse_overrides(
            r#"{"version":1,"bindings":[
                {"action":"pane.focus_direction","op":"unbind","trigger":{"key":"ArrowLeft","os":"macos","mods":{"meta":true,"ctrl":false,"alt":false}}}
            ]}"#,
        );
        assert!(warnings.is_empty());
        let (merged, _) = merge_overrides(&default_registry(), &ops);
        let bare = KeyMods::default();
        // macOS: ⌘← is gone, ⌘→ survives.
        assert!(match_keybind_os(
            &merged,
            "ArrowLeft",
            KeyMods { meta: true, ..bare },
            "canvas",
            "electron",
            "macos"
        )
        .is_none());
        assert_eq!(
            match_keybind_os(
                &merged,
                "ArrowRight",
                KeyMods { meta: true, ..bare },
                "canvas",
                "electron",
                "macos",
            )
            .and_then(|m| m.arg)
            .as_deref(),
            Some("right")
        );
        // other: Ctrl+Alt+← MUST still fire — the old binding-level
        // keyArgs removal killed the argument on every platform.
        assert_eq!(
            match_keybind_os(
                &merged,
                "ArrowLeft",
                KeyMods { ctrl: true, alt: true, ..bare },
                "canvas",
                "electron",
                "other",
            )
            .and_then(|m| m.arg)
            .as_deref(),
            Some("left")
        );
    }

    #[test]
    fn bind_steals_trigger_only_inside_target_context() {
        let (ops, warnings) = parse_overrides(
            r#"{"version":1,"bindings":[
                {"action":"app.help","op":"bind","trigger":{"key":"/","mods":{"ctrl":false,"alt":false,"meta":false}}}
            ]}"#,
        );
        assert!(warnings.is_empty());
        let (merged, _) = merge_overrides(&default_registry(), &ops);
        // settings.search keeps its "/" — a different dispatch
        // context can never collide with a global chord.
        assert_eq!(
            match_keybind_os(
                &merged,
                "/",
                KeyMods::default(),
                "settings",
                "electron",
                "macos",
            )
            .map(|m| m.action_id)
            .as_deref(),
            Some("settings.search")
        );
        assert_eq!(
            match_keybind_os(
                &merged,
                "/",
                KeyMods::default(),
                "global",
                "electron",
                "macos",
            )
            .map(|m| m.action_id)
            .as_deref(),
            Some("app.help")
        );
    }

    #[test]
    fn bind_on_keyargs_action_creates_typed_arg_user_binding() {
        let (ops, warnings) = parse_overrides(
            r#"{"version":1,"bindings":[
                {"action":"pane.focus_direction","op":"bind","trigger":{"key":"ArrowLeft","os":"other","mods":{"ctrl":true,"alt":true}}}
            ]}"#,
        );
        assert!(warnings.is_empty());
        let (merged, _) = merge_overrides(&default_registry(), &ops);
        let m = match_keybind_os(
            &merged,
            "ArrowLeft",
            KeyMods { ctrl: true, alt: true, ..KeyMods::default() },
            "canvas",
            "electron",
            "other",
        )
        .expect("arg'd bind must dispatch");
        assert_eq!(m.action_id, "pane.focus_direction");
        assert_eq!(m.arg.as_deref(), Some("left"));
        // The produced binding is user-origin — verify via registry.
        let action = merged
            .actions
            .iter()
            .find(|a| a.id == "pane.focus_direction")
            .unwrap();
        assert_eq!(action.bindings[0].origin.as_deref(), Some("user"));
        assert!(action.bindings[0].triggers[0].key.is_none());
        assert_eq!(
            action.bindings[0].triggers[0]
                .key_args
                .get("ArrowLeft", "arrowleft"),
            Some("left")
        );
        // The macOS default trigger is untouched — os-scoped steal.
        assert_eq!(
            match_keybind_os(
                &merged,
                "ArrowLeft",
                KeyMods { meta: true, ..KeyMods::default() },
                "canvas",
                "electron",
                "macos",
            )
            .and_then(|m| m.arg)
            .as_deref(),
            Some("left")
        );
        // A key naming no declared argument is rejected.
        let (ops, _) = parse_overrides(
            r#"{"version":1,"bindings":[
                {"action":"pane.focus_direction","op":"bind","trigger":{"key":"F16"}}
            ]}"#,
        );
        let (_, warnings) = merge_overrides(&default_registry(), &ops);
        assert_eq!(
            warnings,
            vec![
                "keybinds.json: bindings[0] action \"pane.focus_direction\" has no key argument \"F16\" — skipped"
                    .to_string()
            ]
        );
    }

    #[test]
    fn merged_keyargs_maps_are_deep_copies() {
        let base = default_registry();
        let before = format!("{:?}", base.actions);
        let (ops, _) = parse_overrides(
            r#"{"version":1,"bindings":[
                {"action":"pane.focus_direction","op":"unbind","trigger":{"key":"ArrowLeft","os":"macos","mods":{"meta":true,"ctrl":false,"alt":false}}}
            ]}"#,
        );
        let (merged, _) = merge_overrides(&base, &ops);
        // The merged macOS trigger lost only ArrowLeft.
        let focus = merged
            .actions
            .iter()
            .find(|a| a.id == "pane.focus_direction")
            .unwrap();
        let mac_trigger = focus.bindings[0]
            .triggers
            .iter()
            .find(|t| t.os.as_deref() == Some("macos"))
            .unwrap();
        assert!(mac_trigger.key_args.get("ArrowLeft", "arrowleft").is_none());
        assert_eq!(
            mac_trigger.key_args.get("ArrowRight", "arrowright"),
            Some("right")
        );
        // Re-merging from the untouched base reproduces pristine args.
        let (again, _) = merge_overrides(&base, &[]);
        let pristine = again
            .actions
            .iter()
            .find(|a| a.id == "pane.focus_direction")
            .unwrap()
            .bindings[0]
            .triggers
            .iter()
            .find(|t| t.os.as_deref() == Some("macos"))
            .unwrap();
        assert_eq!(
            pristine.key_args.get("ArrowRight", "arrowright"),
            Some("right")
        );
        assert_eq!(format!("{:?}", base.actions), before);
    }

    /*
     * #1279 acceptance counterexample — mirrors the TS test in
     * src/lib/keybinds.test.ts: a `bind` on a leg-partial action must
     * not delete the victim's trigger on legs the target cannot
     * reach. `app.right_panel` exists only on herdr-ui; stealing
     * ⌘K/Ctrl+K from all-leg `app.palette` is arbitrated per leg by
     * dispatch precedence, not by a global structural strip.
     */
    #[test]
    fn leg_partial_steal_keeps_victim_chord_on_unreachable_legs() {
        let (ops, warnings) = parse_overrides(
            r#"{"version":1,"bindings":[
                {"action":"app.right_panel","op":"bind","trigger":{"key":"k","mods":{"ctrlOrMeta":true}}}
            ]}"#,
        );
        assert!(warnings.is_empty());
        let (merged, _) = merge_overrides(&default_registry(), &ops);
        let bare = KeyMods::default();
        for os in ["macos", "other"] {
            let chord_mods = if os == "macos" {
                KeyMods { meta: true, ..bare }
            } else {
                KeyMods { ctrl: true, ..bare }
            };
            // herdr-ui: the user binding wins the chord.
            assert_eq!(
                match_keybind_os(&merged, "k", chord_mods, "global", "herdr-ui", os)
                    .map(|m| m.action_id)
                    .as_deref(),
                Some("app.right_panel"),
                "herdr-ui {os}"
            );
            // electron / ui-cpui: palette keeps dispatch.
            for leg in ["electron", "ui-cpui"] {
                assert_eq!(
                    match_keybind_os(&merged, "k", chord_mods, "global", leg, os)
                        .map(|m| m.action_id)
                        .as_deref(),
                    Some("app.palette"),
                    "{leg} {os}"
                );
            }
        }
        // Display follows dispatch per leg.
        assert_eq!(
            action_hint_os(&merged, "app.palette", "electron", "macos").as_deref(),
            Some("⌘K")
        );
        assert_eq!(
            action_hint_os(&merged, "app.palette", "ui-cpui", "other").as_deref(),
            Some("Ctrl+K")
        );
        assert_eq!(
            action_hint_os(&merged, "app.palette", "herdr-ui", "macos"),
            None
        );
        assert_eq!(
            action_hint_os(&merged, "app.right_panel", "herdr-ui", "macos").as_deref(),
            Some("⌘K")
        );
        assert_eq!(
            action_hint_os(&merged, "app.right_panel", "electron", "macos"),
            None
        );
        // The victim binding keeps its trigger — the steal is resolved
        // by per-leg precedence, not a global strip.
        let palette = merged
            .actions
            .iter()
            .find(|a| a.id == "app.palette")
            .unwrap();
        assert!(palette
            .bindings
            .iter()
            .any(|b| b.triggers.iter().any(|t| t.key.as_deref() == Some("k"))));
        // Help rows mirror the same per-leg projection.
        let herdr_rows = help_rows_with(&merged, "herdr-ui", "");
        assert!(herdr_rows.iter().any(|r| r.id == "app.right_panel"));
        assert!(!herdr_rows.iter().any(|r| r.id == "app.palette"));
        let electron_rows = help_rows_with(&merged, "electron", "");
        assert!(electron_rows.iter().any(|r| r.id == "app.palette"));
        assert!(!electron_rows.iter().any(|r| r.id == "app.right_panel"));
    }

    // ---- profile config dir (#1279) -------------------------------

    /// `resolve_config_dir` is the single resolver every Rust leg
    /// delegates to; `desktop/configDir.test.ts` pins the same cases
    /// for the Electron leg — keep the two matrices in sync.
    fn env_of(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<std::ffi::OsString> {
        let map: std::collections::HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        move |key| map.get(key).map(std::ffi::OsString::from)
    }

    #[test]
    fn config_dir_env_override_wins_on_every_platform() {
        for platform in ["macos", "windows", "other"] {
            assert_eq!(
                resolve_config_dir(platform, env_of(&[("HERDR_T3_CONFIG_DIR", "/tmp/cfg")])),
                Some(std::path::PathBuf::from("/tmp/cfg")),
                "platform {platform}"
            );
        }
    }

    #[test]
    fn config_dir_blank_override_falls_through() {
        assert_eq!(
            resolve_config_dir(
                "macos",
                env_of(&[
                    ("HERDR_T3_CONFIG_DIR", "   "),
                    ("HOME", "/home/u"),
                ]),
            ),
            Some(std::path::PathBuf::from(
                "/home/u/Library/Application Support/herdr-t3"
            )),
        );
    }

    #[test]
    fn config_dir_platform_fallbacks() {
        let home = env_of(&[("HOME", "/home/u")]);
        assert_eq!(
            resolve_config_dir("macos", &home),
            Some(std::path::PathBuf::from(
                "/home/u/Library/Application Support/herdr-t3"
            )),
        );
        assert_eq!(
            resolve_config_dir("windows", &home),
            Some(std::path::PathBuf::from("/home/u/AppData/Roaming/herdr-t3")),
        );
        assert_eq!(
            resolve_config_dir("other", &home),
            Some(std::path::PathBuf::from("/home/u/.config/herdr-t3")),
        );
        // APPDATA beats LOCALAPPDATA beats ~/AppData/Roaming.
        let appdata = env_of(&[
            ("HOME", "/home/u"),
            ("APPDATA", "C:/AppData/Roaming"),
            ("LOCALAPPDATA", "C:/AppData/Local"),
        ]);
        assert_eq!(
            resolve_config_dir("windows", &appdata),
            Some(std::path::PathBuf::from("C:/AppData/Roaming/herdr-t3")),
        );
        let local = env_of(&[
            ("HOME", "/home/u"),
            ("LOCALAPPDATA", "C:/AppData/Local"),
        ]);
        assert_eq!(
            resolve_config_dir("windows", &local),
            Some(std::path::PathBuf::from("C:/AppData/Local/herdr-t3")),
        );
        // XDG_CONFIG_HOME wins on "other"; empty falls through.
        let xdg = env_of(&[("HOME", "/home/u"), ("XDG_CONFIG_HOME", "/xdg")]);
        assert_eq!(
            resolve_config_dir("other", &xdg),
            Some(std::path::PathBuf::from("/xdg/herdr-t3")),
        );
        let xdg_empty = env_of(&[("HOME", "/home/u"), ("XDG_CONFIG_HOME", "")]);
        assert_eq!(
            resolve_config_dir("other", &xdg_empty),
            Some(std::path::PathBuf::from("/home/u/.config/herdr-t3")),
        );
    }

    #[test]
    fn config_dir_no_home_is_none() {
        assert_eq!(resolve_config_dir("macos", env_of(&[])), None);
        // USERPROFILE alone satisfies the home lookup.
        let profile = env_of(&[("USERPROFILE", "C:/Users/u")]);
        assert_eq!(
            resolve_config_dir("windows", &profile),
            Some(std::path::PathBuf::from(
                "C:/Users/u/AppData/Roaming/herdr-t3"
            )),
        );
    }
}
