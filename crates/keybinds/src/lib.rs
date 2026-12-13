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

use std::collections::HashMap;
use std::sync::OnceLock;

use serde::Deserialize;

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
    #[serde(default, rename = "keyArgs")]
    key_args: HashMap<String, String>,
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
    let lowered = key.to_lowercase();
    // Precedence (#1360): user bindings (`origin == "user"`) beat
    // every default; among user bindings the later patch op (`seq`)
    // wins; otherwise the first active binding in registry order.
    let mut user_best: Option<(u64, KeybindMatch)> = None;
    let mut fallback: Option<KeybindMatch> = None;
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
                let arg = if let Some(trigger_key) = &trigger.key {
                    if !trigger_key.eq_ignore_ascii_case(key)
                        && trigger_key.to_lowercase() != lowered
                    {
                        continue;
                    }
                    None
                } else if !binding.key_args.is_empty() {
                    match binding
                        .key_args
                        .get(key)
                        .or_else(|| binding.key_args.get(&lowered))
                    {
                        Some(arg) => Some(arg.clone()),
                        None => continue,
                    }
                } else {
                    continue;
                };
                let m = KeybindMatch {
                    action_id: action.id.clone(),
                    arg,
                    send_text: binding.send.as_ref().map(|s| s.text.clone()),
                };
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

/// Platform-resolved display hint for an action's first active
/// binding (`⌘K`, `Ctrl+/` …). `None` when the leg cannot reach the
/// action or no binding advertises a chord on this OS.
pub fn action_hint(action_id: &str, leg: &str) -> Option<String> {
    action_hint_with(registry(), action_id, leg)
}

/// `action_hint` against an explicit registry (#1279 effective set).
pub fn action_hint_with(reg: &RegistryFile, action_id: &str, leg: &str) -> Option<String> {
    let action = reg
        .actions
        .iter()
        .find(|a| a.id == action_id && a.legs.iter().any(|l| l == leg))?;
    let hint = action
        .bindings
        .iter()
        .find(|b| b.status == "active")?
        .hint
        .as_ref()?;
    let resolved = if is_mac() { &hint.mac } else { &hint.other };
    (!resolved.is_empty()).then(|| resolved.clone())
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
    let mut rows = Vec::new();
    for action in &reg.actions {
        if !action.legs.iter().any(|l| l == leg) {
            continue;
        }
        for binding in &action.bindings {
            if binding.status != "active" {
                continue;
            }
            let Some(hint) = &binding.hint else { continue };
            let chord = if is_mac() { &hint.mac } else { &hint.other };
            if chord.is_empty() {
                continue;
            }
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
                chord: chord.clone(),
                keywords: action.keywords.clone(),
            });
        }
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

/// Derive the help/palette chord text for a user trigger (#1360) —
/// mirrors `hintFromTrigger` in `keybinds.ts`. `os`-gated triggers
/// leave the other platform's side empty.
fn hint_from_trigger(os: Option<&str>, key: &str, mods: &ModsSpec) -> Hint {
    let render = |platform: &str| {
        let mut parts: Vec<&str> = Vec::new();
        let resolved_mod = mods.modifier.or(mods.ctrl_or_meta);
        if platform == "macos" {
            if mods.ctrl == Some(true) {
                parts.push("⌃");
            }
            if mods.alt == Some(true) {
                parts.push("⌥");
            }
            if mods.shift == Some(true) {
                parts.push("⇧");
            }
            if mods.meta == Some(true) || resolved_mod == Some(true) {
                parts.push("⌘");
            }
            format!("{}{}", parts.concat(), key_display(key))
        } else {
            if mods.ctrl == Some(true) || (resolved_mod == Some(true) && mods.meta != Some(true)) {
                parts.push("Ctrl");
            }
            if mods.alt == Some(true) {
                parts.push("Alt");
            }
            if mods.shift == Some(true) {
                parts.push("Shift");
            }
            if mods.meta == Some(true) && resolved_mod != Some(true) {
                parts.push("Meta");
            }
            let prefix = if parts.is_empty() {
                String::new()
            } else {
                format!("{}+", parts.join("+"))
            };
            format!("{}{}", prefix, key_display(key))
        }
    };
    match os {
        Some("macos") => Hint {
            mac: render("macos"),
            other: String::new(),
        },
        Some("other") => Hint {
            mac: String::new(),
            other: render("other"),
        },
        _ => Hint {
            mac: render("macos"),
            other: render("other"),
        },
    }
}

/// The only action whose dispatch consumes a `send` payload.
const SEND_TEXT_ACTION: &str = "terminal.send_text";

/// Whether the action's dispatch contract needs a `keyArgs` argument —
/// decided from the *default* registry so unbinding every trigger
/// cannot make an explicit-key bind look arg-free.
fn action_needs_args(base: &RegistryFile, action_id: &str) -> bool {
    base.actions
        .iter()
        .find(|a| a.id == action_id)
        .is_some_and(|a| a.bindings.iter().any(|b| !b.key_args.is_empty()))
}

/// A binding is dispatchable when it has an explicit-key trigger or
/// a populated `keyArgs` map (keyless trigger + args).
fn binding_live(binding: &Binding) -> bool {
    if binding.triggers.is_empty() {
        return false;
    }
    if binding.triggers.iter().any(|t| t.key.is_some()) {
        return true;
    }
    !binding.key_args.is_empty()
}

/// Remove `key` from every `keyArgs` map whose binding has a keyless
/// trigger matching `shell` — shared by the unbind (directional
/// removal) and bind (chord steal) paths.
fn strip_key_arg(binding: &mut Binding, key_lower: &str, shell: &str) {
    if binding.key_args.is_empty() {
        return;
    }
    let shell_match = binding
        .triggers
        .iter()
        .any(|t| t.key.is_none() && trigger_shell_key(t.os.as_deref(), &t.mods) == shell);
    if !shell_match {
        return;
    }
    binding.key_args.retain(|k, _| k.to_lowercase() != key_lower);
}

/// Apply override ops to a copy of `base`. Bindings left
/// undispatchable are dropped so they cannot leave phantom help rows.
/// Created bindings carry `origin`/`seq` so dispatch can apply
/// user-bind priority (any user binding beats a default; among user
/// bindings the later op wins).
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
        if o.op == "unbind" {
            let action = &mut out.actions[idx];
            let arg_key = o.trigger.key.to_lowercase();
            let shell = override_shell_key(o);
            for binding in &mut action.bindings {
                binding
                    .triggers
                    .retain(|t| trigger_key(t.key.as_deref(), t.os.as_deref(), &t.mods) != tk);
                // Directional unbind (#1360): a trigger key naming a
                // `keyArgs` entry removes that argument when its
                // os+mods shell matches a keyless trigger.
                strip_key_arg(binding, &arg_key, &shell);
            }
            action.bindings.retain(binding_live);
            continue;
        }
        // bind guards (#1360): arg'd actions cannot take an
        // explicit-key binding, and `send` is only meaningful — and
        // required — for `terminal.send_text`.
        if action_needs_args(base, &o.action) {
            warnings.push(format!(
                "keybinds.json: {at} action \"{}\" requires key arguments — bind unsupported, use unbind",
                o.action
            ));
            continue;
        }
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
        // bind: the trigger is claimed exclusively — strip it from
        // every action (defaults and earlier user binds alike), then
        // prepend a fresh binding so the override wins within the
        // action's own order.
        let arg_key = o.trigger.key.to_lowercase();
        let shell = override_shell_key(o);
        for action in &mut out.actions {
            for binding in &mut action.bindings {
                binding
                    .triggers
                    .retain(|t| trigger_key(t.key.as_deref(), t.os.as_deref(), &t.mods) != tk);
                // A bind claiming a keyArgs key removes that argument
                // too — the new binding owns the chord outright.
                strip_key_arg(binding, &arg_key, &shell);
            }
            action.bindings.retain(binding_live);
        }
        let action = &mut out.actions[idx];
        let mods = mods_spec_from_override(&o.trigger.mods);
        let hint = o
            .hint
            .as_ref()
            .map(|h| Hint {
                mac: h.mac.clone(),
                other: h.other.clone(),
            })
            .unwrap_or_else(|| hint_from_trigger(o.trigger.os.as_deref(), &o.trigger.key, &mods));
        action.bindings.insert(
            0,
            Binding {
                status: "active".to_string(),
                triggers: vec![Trigger {
                    key: Some(o.trigger.key.clone()),
                    os: o.trigger.os.clone(),
                    mods,
                }],
                key_args: HashMap::new(),
                hint: Some(hint),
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

/// Profile config dir — same resolution as `herdr-ui`'s
/// `persist::config_dir` / `ui-cpui`'s `chrome::startup::config_dir`:
/// `HERDR_T3_CONFIG_DIR` (non-empty) wins, else the platform
/// `herdr-t3` dir.
fn config_dir() -> Option<std::path::PathBuf> {
    if let Ok(dir) = std::env::var("HERDR_T3_CONFIG_DIR") {
        let trimmed = dir.trim();
        if !trimmed.is_empty() {
            return Some(std::path::PathBuf::from(trimmed));
        }
    }
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(std::path::PathBuf::from)?;
    #[cfg(target_os = "macos")]
    {
        Some(home.join("Library").join("Application Support").join("herdr-t3"))
    }
    #[cfg(target_os = "windows")]
    {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            return Some(std::path::PathBuf::from(appdata).join("herdr-t3"));
        }
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            return Some(std::path::PathBuf::from(local).join("herdr-t3"));
        }
        Some(home.join("AppData").join("Roaming").join("herdr-t3"))
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
            let xdg = std::path::PathBuf::from(xdg);
            if !xdg.as_os_str().is_empty() {
                return Some(xdg.join("herdr-t3"));
            }
        }
        Some(home.join(".config").join("herdr-t3"))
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

        for (id, expected) in fixture["expect"]["hints"].as_object().unwrap() {
            assert_eq!(
                action_hint_with(&merged, id, "electron").as_deref(),
                expected.as_str(),
                "hint for {id}"
            );
        }

        // `hintsRaw` pins the unresolved {mac, other} pair so
        // platform-divergent chords stay platform-independent.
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
            let hint = binding.hint.as_ref().expect("binding hint");
            assert_eq!(hint.mac, expected["mac"].as_str().unwrap(), "{id} mac hint");
            assert_eq!(hint.other, expected["other"].as_str().unwrap(), "{id} other hint");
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
}
