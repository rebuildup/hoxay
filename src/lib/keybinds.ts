/*
 * Canonical effective keybinding registry (issues #1287/#1278/#1279).
 *
 * `shared/keybinds.json` is the single source of truth for app-scope
 * chords: dispatch predicates, the help overlay and palette hints all
 * resolve through this module, and the Rust legs (herdr-ui, ui-cpui)
 * consume the same JSON via `include_str!`. `context: "terminal"`
 * actions (scroll/selection/send-text, #1360) resolve inside each
 * surface core through the same effective registry — the Electron
 * surface via `matchKeybindStroke`, the Rust legs via
 * `keybinds::match_keybind_os`.
 *
 * `legs` in the JSON records where dispatch actually exists — the
 * help overlay filters on it, so a chord is never advertised on a leg
 * that cannot reach it. `status` reserves unbound/disabled/conflicting
 * for user-defined bindings (#1279).
 */

import registryJson from "../../shared/keybinds.json";
import { isMacPlatform, isEditableTarget } from "./prefs/shortcuts.ts";

export type KeybindLeg = "electron" | "herdr-ui" | "ui-cpui";
export type KeybindContext = "global" | "canvas" | "pane" | "terminal" | "settings";
export type KeybindGroupId = "general" | "navigation" | "panes" | "tabs" | "terminal" | "settings";

interface ModsSpec {
  ctrl?: boolean;
  alt?: boolean;
  shift?: boolean;
  meta?: boolean;
  /** Platform-resolved mod: meta on macOS, ctrl elsewhere. */
  mod?: boolean;
  /** The palette exception: ctrl OR meta on every platform. */
  ctrlOrMeta?: boolean;
}

interface Trigger {
  key?: string;
  os?: "macos" | "other";
  mods?: ModsSpec;
}

interface BindingSend {
  /** Literal UTF-8 text delivered to the pane's PTY input once. */
  text: string;
}

interface Binding {
  status: string;
  triggers: Trigger[];
  keyArgs?: Record<string, string>;
  hint?: { mac: string; other: string };
  /** `terminal.send_text` payload — bytes sent to the pane on match. */
  send?: BindingSend;
  /** `"user"` on bindings created by the override patch (#1279/#1360). */
  origin?: "user";
  /** Patch op index — later ops beat earlier ones across actions. */
  seq?: number;
}

export interface KeybindAction {
  id: string;
  label: string;
  group: KeybindGroupId;
  keywords: string;
  context: KeybindContext;
  legs: KeybindLeg[];
  bindings: Binding[];
}

interface RegistryFile {
  version: number;
  groups: { id: KeybindGroupId; label: string }[];
  actions: KeybindAction[];
}

const REGISTRY = registryJson as unknown as RegistryFile;

export const KEYBIND_GROUPS: { id: KeybindGroupId; label: string }[] = REGISTRY.groups;

/*
 * User keybind overrides (#1279, `docs/design/keybind-overrides.md`).
 *
 * `<config_dir>/keybinds.json` is a patch file over this registry:
 * `{version: 1, bindings: [{action, op: "bind"|"unbind", trigger, hint?}]}`.
 * Effective bindings = defaults ⊕ patch. `unbind` removes the matching
 * trigger from the named action; `bind` steals the trigger from every
 * action that claims it (user binds always beat defaults, later ops
 * beat earlier ones) and prepends a new active binding so the override
 * wins within the action too. Legs/context are immutable — an override
 * can never move an action to another leg or dispatch context.
 *
 * Invalid rows are skipped with warnings; an unparsable file falls back
 * to the defaults (fail-open). v1 loads once at startup.
 */

export interface KeybindOverrideTrigger {
  key: string;
  os?: "macos" | "other";
  mods?: ModsSpec;
}

export interface KeybindOverrideOp {
  action: string;
  op: "bind" | "unbind";
  trigger: KeybindOverrideTrigger;
  hint?: { mac: string; other: string };
  /** Required for `terminal.send_text` binds; rejected elsewhere. */
  send?: { text: string };
}

interface KeybindOverridesFile {
  version?: number;
  bindings?: unknown;
}

const MOD_KEYS = ["ctrl", "alt", "shift", "meta", "mod", "ctrlOrMeta"] as const;

function isModsSpec(value: unknown): value is ModsSpec {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return false;
  return Object.entries(value).every(
    ([k, v]) => (MOD_KEYS as readonly string[]).includes(k) && typeof v === "boolean",
  );
}

function isOverrideTrigger(value: unknown): value is KeybindOverrideTrigger {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return false;
  const t = value as Record<string, unknown>;
  if (typeof t.key !== "string" || t.key.length === 0) return false;
  if (t.os !== undefined && t.os !== "macos" && t.os !== "other") return false;
  if (t.mods !== undefined && !isModsSpec(t.mods)) return false;
  return true;
}

function isOverrideOp(value: unknown): value is KeybindOverrideOp {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return false;
  const o = value as Record<string, unknown>;
  if (typeof o.action !== "string" || o.action.length === 0) return false;
  if (o.op !== "bind" && o.op !== "unbind") return false;
  if (!isOverrideTrigger(o.trigger)) return false;
  if (o.hint !== undefined) {
    const h = o.hint;
    if (
      typeof h !== "object" || h === null ||
      typeof (h as Record<string, unknown>).mac !== "string" ||
      typeof (h as Record<string, unknown>).other !== "string"
    ) return false;
  }
  if (o.send !== undefined) {
    const s = o.send;
    if (
      typeof s !== "object" || s === null ||
      typeof (s as Record<string, unknown>).text !== "string" ||
      (s as { text: string }).text.length === 0
    ) return false;
  }
  return true;
}

/**
 * Canonical trigger identity for equality/steal matching: lowercased
 * key, `os`, then the six mod flags in fixed order (`-` = absent).
 * The Rust port in `crates/keybinds` produces the identical string —
 * `shared/keybinds-overrides.fixture.json` pins both sides.
 */
export function triggerKey(trigger: KeybindOverrideTrigger | Trigger): string {
  const mods = trigger.mods;
  const flag = (v: boolean | undefined) => (v === undefined ? "-" : v ? "1" : "0");
  return [
    (trigger.key ?? "").toLowerCase(),
    trigger.os ?? "",
    flag(mods?.ctrl),
    flag(mods?.alt),
    flag(mods?.shift),
    flag(mods?.meta),
    flag(mods?.mod),
    flag(mods?.ctrlOrMeta),
  ].join("|");
}

/**
 * Parse the patch file. Returns validated ops plus one warning per
 * skipped row; a malformed document yields no ops and a single warning
 * (fail-open to defaults).
 */
export function parseKeybindOverrides(json: string): {
  ops: KeybindOverrideOp[];
  warnings: string[];
} {
  let doc: unknown;
  try {
    doc = JSON.parse(json);
  } catch {
    return { ops: [], warnings: ["keybinds.json: invalid JSON — using default bindings"] };
  }
  if (typeof doc !== "object" || doc === null || Array.isArray(doc)) {
    return { ops: [], warnings: ["keybinds.json: not an object — using default bindings"] };
  }
  const file = doc as KeybindOverridesFile;
  if (file.version !== undefined && file.version !== 1) {
    return {
      ops: [],
      warnings: [`keybinds.json: unsupported version ${String(file.version)} — using default bindings`],
    };
  }
  if (!Array.isArray(file.bindings)) {
    return { ops: [], warnings: ["keybinds.json: missing bindings array — using default bindings"] };
  }
  const ops: KeybindOverrideOp[] = [];
  const warnings: string[] = [];
  file.bindings.forEach((row, i) => {
    if (isOverrideOp(row)) {
      ops.push(row);
    } else {
      warnings.push(`keybinds.json: bindings[${i}] is invalid — skipped`);
    }
  });
  return { ops, warnings };
}

/** `os` + mod flags of a trigger — the identity a `keyArgs`-keyed
 *  unbind must match (the key itself comes from `keyArgs`). */
function triggerShellKey(trigger: { os?: string; mods?: ModsSpec }): string {
  const mods = trigger.mods;
  const flag = (v: boolean | undefined) => (v === undefined ? "-" : v ? "1" : "0");
  return [
    trigger.os ?? "",
    flag(mods?.ctrl),
    flag(mods?.alt),
    flag(mods?.shift),
    flag(mods?.meta),
    flag(mods?.mod),
    flag(mods?.ctrlOrMeta),
  ].join("|");
}

const KEY_DISPLAY: Record<string, string> = {
  arrowleft: "←",
  arrowright: "→",
  arrowup: "↑",
  arrowdown: "↓",
  escape: "Esc",
  enter: "Enter",
  tab: "Tab",
  backspace: "Backspace",
  delete: "Del",
  " ": "Space",
};

function displayKey(key: string): string {
  const lower = key.toLowerCase();
  return KEY_DISPLAY[lower] ?? (lower.length === 1 ? lower.toUpperCase() : key);
}

/**
 * Derive the help/palette chord text for a user trigger (#1360) —
 * the v1 bug was inheriting the displaced binding's hint, which
 * advertised a chord the override did not actually claim. `os`-gated
 * triggers leave the other platform's side empty so help never
 * shows a chord that cannot fire there.
 */
export function hintFromTrigger(trigger: KeybindOverrideTrigger | Trigger): {
  mac: string;
  other: string;
} {
  const mods = trigger.mods;
  const render = (os: "macos" | "other"): string => {
    const parts: string[] = [];
    const resolvedMod = mods?.mod ?? mods?.ctrlOrMeta;
    if (os === "macos") {
      if (mods?.ctrl) parts.push("⌃");
      if (mods?.alt) parts.push("⌥");
      if (mods?.shift) parts.push("⇧");
      if (mods?.meta || resolvedMod) parts.push("⌘");
      return parts.join("") + displayKey(trigger.key ?? "");
    }
    if (mods?.ctrl || (resolvedMod && !mods?.meta)) parts.push("Ctrl");
    if (mods?.alt) parts.push("Alt");
    if (mods?.shift) parts.push("Shift");
    if (mods?.meta && !resolvedMod) parts.push("Meta");
    const prefix = parts.length > 0 ? parts.join("+") + "+" : "";
    return prefix + displayKey(trigger.key ?? "");
  };
  if (trigger.os === "macos") return { mac: render("macos"), other: "" };
  if (trigger.os === "other") return { mac: "", other: render("other") };
  return { mac: render("macos"), other: render("other") };
}

/** The only action whose dispatch consumes a `send` payload. */
const SEND_TEXT_ACTION = "terminal.send_text";

/**
 * Whether the action's dispatch contract needs a `keyArgs` argument —
 * decided from the *default* registry so unbinding every trigger
 * cannot make an explicit-key bind look arg-free. Such binds are
 * rejected: the handler would receive `arg === undefined`.
 */
function actionNeedsArgs(
  defaults: KeybindAction[],
  actionId: string,
): boolean {
  const action = defaults.find((a) => a.id === actionId);
  return action?.bindings.some((b) => b.keyArgs !== undefined) ?? false;
}

/** A binding is dispatchable when it has an explicit-key trigger or
 *  a populated `keyArgs` map (keyless trigger + args). */
function bindingLive(binding: Binding): boolean {
  if (binding.triggers.length === 0) return false;
  if (binding.triggers.some((t) => t.key !== undefined)) return true;
  return binding.keyArgs !== undefined && Object.keys(binding.keyArgs).length > 0;
}

/**
 * Apply override ops to a copy of the default actions. Pure — the
 * input is not mutated. Bindings left undispatchable are dropped so
 * they cannot leave phantom help rows. `seq` records the op index so
 * dispatch can apply user-bind priority (any user binding beats a
 * default; among user bindings the later op wins).
 */
export function applyKeybindOverrides(
  actions: KeybindAction[],
  ops: KeybindOverrideOp[],
): { actions: KeybindAction[]; warnings: string[] } {
  const out = actions.map((a) => ({
    ...a,
    bindings: a.bindings.map((b) => ({ ...b, triggers: [...b.triggers] })),
  }));
  const warnings: string[] = [];
  ops.forEach((o, i) => {
    const at = `bindings[${i}]`;
    const action = out.find((a) => a.id === o.action);
    if (!action) {
      warnings.push(`keybinds.json: ${at} unknown action "${o.action}" — skipped`);
      return;
    }
    const tk = triggerKey(o.trigger);
    if (o.op === "unbind") {
      // Directional unbind (#1360): when the trigger key names a
      // `keyArgs` entry and its os+mods shell matches one of the
      // binding's keyless triggers, remove that argument — the
      // grouped chord loses one direction on every platform it
      // covers (keyArgs is shared across the binding's triggers).
      const argKey = o.trigger.key.toLowerCase();
      const shell = triggerShellKey(o.trigger);
      for (const binding of action.bindings) {
        binding.triggers = binding.triggers.filter((t) => triggerKey(t) !== tk);
        if (binding.keyArgs) {
          const shellMatch = binding.triggers.some(
            (t) => t.key === undefined && triggerShellKey(t) === shell,
          );
          if (shellMatch) {
            for (const k of Object.keys(binding.keyArgs)) {
              if (k.toLowerCase() === argKey) delete binding.keyArgs[k];
            }
          }
        }
      }
      action.bindings = action.bindings.filter(bindingLive);
      return;
    }
    // bind guards (#1360): arg'd actions cannot take an explicit-key
    // binding (the handler would get no argument), and `send` is only
    // meaningful — and required — for `terminal.send_text`.
    if (actionNeedsArgs(actions, o.action)) {
      warnings.push(
        `keybinds.json: ${at} action "${o.action}" requires key arguments — bind unsupported, use unbind`,
      );
      return;
    }
    if (o.action === SEND_TEXT_ACTION && o.send === undefined) {
      warnings.push(
        `keybinds.json: ${at} action "${o.action}" requires send.text — skipped`,
      );
      return;
    }
    if (o.action !== SEND_TEXT_ACTION && o.send !== undefined) {
      warnings.push(
        `keybinds.json: ${at} send is only valid for "${SEND_TEXT_ACTION}" — skipped`,
      );
      return;
    }
    // bind: the trigger is claimed exclusively — strip it from every
    // action (defaults and earlier user binds alike), then prepend a
    // fresh binding so the override wins within the action's own order.
    for (const a of out) {
      for (const binding of a.bindings) {
        binding.triggers = binding.triggers.filter((t) => triggerKey(t) !== tk);
        if (binding.keyArgs) {
          // A bind claiming a keyArgs key removes that argument too —
          // the new binding owns the chord outright.
          for (const k of Object.keys(binding.keyArgs)) {
            if (k.toLowerCase() === o.trigger.key.toLowerCase()) {
              // Only when the shell also matches — otherwise this is
              // an unrelated chord that merely shares the key name.
              const shell = triggerShellKey(o.trigger);
              if (binding.triggers.length === 0 || binding.triggers.some(
                (t) => t.key === undefined && triggerShellKey(t) === shell,
              )) {
                delete binding.keyArgs[k];
              }
            }
          }
        }
      }
      a.bindings = a.bindings.filter(bindingLive);
    }
    action.bindings.unshift({
      status: "active",
      triggers: [o.trigger],
      ...(o.hint ? { hint: o.hint } : { hint: hintFromTrigger(o.trigger) }),
      ...(o.send ? { send: { text: o.send.text } } : {}),
      origin: "user",
      seq: i,
    });
  });
  return { actions: out, warnings };
}

let EFFECTIVE_ACTIONS: KeybindAction[] = REGISTRY.actions;

/**
 * Load user overrides from the patch file's raw JSON (`null`/`undefined`
 * resets to defaults). Returns the warnings produced. v1 contract:
 * called once at startup; later calls replace the effective set.
 */
export function configureKeybinds(patchJson: string | null | undefined): string[] {
  if (patchJson === null || patchJson === undefined || patchJson === "") {
    EFFECTIVE_ACTIONS = REGISTRY.actions;
    return [];
  }
  const parsed = parseKeybindOverrides(patchJson);
  const merged = applyKeybindOverrides(REGISTRY.actions, parsed.ops);
  EFFECTIVE_ACTIONS = merged.actions;
  return [...parsed.warnings, ...merged.warnings];
}

interface KeybindsBridge {
  keybinds?(): string | null;
}

/**
 * Electron bootstrap (#1279): pull the patch file over the preload
 * bridge and install it before the first keydown. No-op outside the
 * desktop shell (tests, dev browser); a bridge failure keeps defaults.
 */
export function configureKeybindsFromBridge(): void {
  const bridge = (globalThis as { herdrT3?: KeybindsBridge }).herdrT3;
  if (!bridge?.keybinds) return;
  let json: string | null = null;
  try {
    json = bridge.keybinds();
  } catch {
    return;
  }
  for (const warning of configureKeybinds(json)) {
    console.warn(`[keybinds] ${warning}`);
  }
}

/** Actions whose dispatch exists on this leg, in registry order. */
export function keybindActions(leg: KeybindLeg = "electron"): KeybindAction[] {
  return EFFECTIVE_ACTIONS.filter((a) => a.legs.includes(leg));
}

function currentOs(): "macos" | "other" {
  return isMacPlatform() ? "macos" : "other";
}

export interface KeyModsLike {
  meta: boolean;
  ctrl: boolean;
  alt: boolean;
  shift: boolean;
}

function modsMatch(spec: ModsSpec | undefined, mods: KeyModsLike, os: "macos" | "other"): boolean {
  if (!spec) return true;
  const mod = os === "macos" ? mods.meta : mods.ctrl;
  if (spec.mod !== undefined && mod !== spec.mod) return false;
  if (spec.ctrlOrMeta !== undefined && (mods.ctrl || mods.meta) !== spec.ctrlOrMeta) return false;
  if (spec.ctrl !== undefined && mods.ctrl !== spec.ctrl) return false;
  if (spec.alt !== undefined && mods.alt !== spec.alt) return false;
  if (spec.shift !== undefined && mods.shift !== spec.shift) return false;
  if (spec.meta !== undefined && mods.meta !== spec.meta) return false;
  return true;
}

export interface MatchedKeybind {
  action: KeybindAction;
  binding: Binding;
  /** `keyArgs` value for the pressed key (e.g. "left"), when declared. */
  arg?: string | undefined;
}

/**
 * Resolve a normalized `event.key` + modifier set against the
 * registry for one dispatch context and leg (#1360). Precedence:
 *
 * 1. **User bindings beat defaults** — a patch-created binding
 *    (`origin: "user"`) matching the stroke wins over every default,
 *    even one earlier in registry order (semantic overlaps the
 *    structural steal cannot see, e.g. unconstrained vs pinned mods).
 * 2. Among user bindings the **later patch op wins** (`seq`).
 * 3. Otherwise the first matching active binding in registry order.
 *
 * `os`-gated triggers only match on their platform; `status !==
 * "active"` bindings never match. `osOverride` exists for hosts that
 * simulate the other platform (tests, wasm legs).
 */
export function matchKeybindStroke(
  key: string,
  mods: KeyModsLike,
  context: KeybindContext,
  leg: KeybindLeg = "electron",
  osOverride?: "macos" | "other",
): MatchedKeybind | null {
  const os = osOverride ?? currentOs();
  const lowered = key.toLowerCase();
  let userBest: { seq: number; match: MatchedKeybind } | null = null;
  let fallback: MatchedKeybind | null = null;
  for (const action of keybindActions(leg)) {
    if (action.context !== context) continue;
    for (const binding of action.bindings) {
      if (binding.status !== "active") continue;
      const isUser = binding.origin === "user";
      if (!isUser && fallback !== null) continue;
      for (const trigger of binding.triggers) {
        if (trigger.os !== undefined && trigger.os !== os) continue;
        if (!modsMatch(trigger.mods, mods, os)) continue;
        // A trigger either names its key explicitly or delegates the
        // key set to `keyArgs` (arrow -> direction style bindings).
        let arg: string | undefined;
        if (trigger.key !== undefined) {
          if (trigger.key.toLowerCase() !== lowered) continue;
        } else if (binding.keyArgs) {
          arg = binding.keyArgs[key] ?? binding.keyArgs[lowered];
          if (arg === undefined) continue;
        } else {
          continue;
        }
        const match: MatchedKeybind = { action, binding, arg };
        if (isUser) {
          const seq = binding.seq ?? 0;
          if (userBest === null || seq > userBest.seq) userBest = { seq, match };
        } else if (fallback === null) {
          fallback = match;
        }
        break; // first matching trigger of this binding is enough
      }
    }
  }
  return userBest?.match ?? fallback;
}

/**
 * Resolve a keydown against the registry for one dispatch context.
 * Thin wrapper over `matchKeybindStroke` for DOM `KeyboardEvent`s.
 */
export function matchKeybind(
  event: KeyboardEvent,
  context: KeybindContext,
  leg: KeybindLeg = "electron",
): MatchedKeybind | null {
  return matchKeybindStroke(
    event.key,
    {
      meta: event.metaKey,
      ctrl: event.ctrlKey,
      alt: event.altKey,
      shift: event.shiftKey,
    },
    context,
    leg,
  );
}

/** Platform-resolved display hint for a binding (`⌘K`, `Ctrl+/` …). */
export function keybindHint(binding: Binding): string {
  const hint = binding.hint;
  if (!hint) return "";
  return isMacPlatform() ? hint.mac : hint.other;
}

export interface HelpRow {
  id: string;
  group: KeybindGroupId;
  groupLabel: string;
  label: string;
  chord: string;
  keywords: string;
}

/**
 * Help-overlay rows derived from the same registry dispatch uses —
 * active bindings on this leg only, platform-gated hints resolved.
 * Actions with no active binding are omitted (they stay reachable via
 * the palette, which is itself listed).
 */
export function helpRows(leg: KeybindLeg = "electron", query = ""): HelpRow[] {
  const q = query.trim().toLowerCase();
  const groupLabel = new Map(KEYBIND_GROUPS.map((g) => [g.id, g.label]));
  const rows: HelpRow[] = [];
  for (const action of keybindActions(leg)) {
    for (const binding of action.bindings) {
      if (binding.status !== "active") continue;
      const chord = keybindHint(binding);
      if (!chord) continue;
      const haystack = `${action.label} ${action.keywords} ${chord}`.toLowerCase();
      if (q && !haystack.includes(q)) continue;
      rows.push({
        id: action.id,
        group: action.group,
        groupLabel: groupLabel.get(action.group) ?? action.group,
        label: action.label,
        chord,
        keywords: action.keywords,
      });
    }
  }
  return rows;
}

export { isEditableTarget };
