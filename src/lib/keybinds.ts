/*
 * Canonical effective keybinding registry (issues #1287/#1278/#1279).
 *
 * `shared/keybinds.json` is the single source of truth for app-scope
 * chords: dispatch predicates, the help overlay and palette hints all
 * resolve through this module, and the Rust legs (herdr-ui, ui-cpui)
 * consume the same JSON via `include_str!`. Terminal-encoder chords
 * (scroll/selection/send-text) live in the surface core, not here.
 *
 * `legs` in the JSON records where dispatch actually exists — the
 * help overlay filters on it, so a chord is never advertised on a leg
 * that cannot reach it. `status` reserves unbound/disabled/conflicting
 * for user-defined bindings (#1279).
 */

import registryJson from "../../shared/keybinds.json";
import { isMacPlatform, isEditableTarget } from "./prefs/shortcuts.ts";

export type KeybindLeg = "electron" | "herdr-ui" | "ui-cpui";
export type KeybindContext = "global" | "canvas" | "pane" | "settings";
export type KeybindGroupId = "general" | "navigation" | "panes" | "tabs" | "settings";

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

interface Binding {
  status: string;
  triggers: Trigger[];
  keyArgs?: Record<string, string>;
  hint?: { mac: string; other: string };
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

/**
 * Apply override ops to a copy of the default actions. Pure — the
 * input is not mutated. Bindings left with zero triggers are dropped
 * so they cannot leave phantom help rows.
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
      for (const binding of action.bindings) {
        binding.triggers = binding.triggers.filter((t) => triggerKey(t) !== tk);
      }
      action.bindings = action.bindings.filter((b) => b.triggers.length > 0);
      return;
    }
    // bind: the trigger is claimed exclusively — strip it from every
    // action (defaults and earlier user binds alike), then prepend a
    // fresh binding so the override wins within the action's own order.
    for (const a of out) {
      for (const binding of a.bindings) {
        binding.triggers = binding.triggers.filter((t) => triggerKey(t) !== tk);
      }
      a.bindings = a.bindings.filter((b) => b.triggers.length > 0);
    }
    const inherited = action.bindings.find((b) => b.status === "active")?.hint;
    const hint = o.hint ?? inherited;
    action.bindings.unshift({
      status: "active",
      triggers: [o.trigger],
      ...(hint ? { hint } : {}),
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

function modsMatch(spec: ModsSpec | undefined, event: KeyboardEvent): boolean {
  if (!spec) return true;
  const mod = isMacPlatform() ? event.metaKey : event.ctrlKey;
  if (spec.mod !== undefined && mod !== spec.mod) return false;
  if (spec.ctrlOrMeta !== undefined && (event.ctrlKey || event.metaKey) !== spec.ctrlOrMeta) return false;
  if (spec.ctrl !== undefined && event.ctrlKey !== spec.ctrl) return false;
  if (spec.alt !== undefined && event.altKey !== spec.alt) return false;
  if (spec.shift !== undefined && event.shiftKey !== spec.shift) return false;
  if (spec.meta !== undefined && event.metaKey !== spec.meta) return false;
  return true;
}

export interface MatchedKeybind {
  action: KeybindAction;
  binding: Binding;
  /** `keyArgs` value for the pressed key (e.g. "left"), when declared. */
  arg?: string | undefined;
}

/**
 * Resolve a keydown against the registry for one dispatch context.
 * Actions are declared in precedence order and the first matching
 * active binding wins, so overlapping triggers resolve
 * deterministically. `os`-gated triggers only match on their
 * platform; `status !== "active"` bindings never match.
 */
export function matchKeybind(
  event: KeyboardEvent,
  context: KeybindContext,
  leg: KeybindLeg = "electron",
): MatchedKeybind | null {
  const os = currentOs();
  const key = event.key.toLowerCase();
  for (const action of keybindActions(leg)) {
    if (action.context !== context) continue;
    for (const binding of action.bindings) {
      if (binding.status !== "active") continue;
      for (const trigger of binding.triggers) {
        if (trigger.os !== undefined && trigger.os !== os) continue;
        if (!modsMatch(trigger.mods, event)) continue;
        // A trigger either names its key explicitly or delegates the
        // key set to `keyArgs` (arrow -> direction style bindings).
        let arg: string | undefined;
        if (trigger.key !== undefined) {
          if (trigger.key.toLowerCase() !== key) continue;
        } else if (binding.keyArgs) {
          arg = binding.keyArgs[event.key] ?? binding.keyArgs[key];
          if (arg === undefined) continue;
        } else {
          continue;
        }
        return { action, binding, arg };
      }
    }
  }
  return null;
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
