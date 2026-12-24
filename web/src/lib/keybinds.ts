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

import registryJson from "../../../shared/keybinds.json";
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
  /**
   * Key -> handler argument map for keyless triggers (arrow ->
   * direction). Lives on the trigger — not the binding — so a
   * directional unbind removes the argument only from the trigger
   * shells it names (#1360 review: the shared binding-level map made
   * a macOS-only unbind kill the chord on every platform).
   */
  keyArgs?: Record<string, string>;
}

interface BindingSend {
  /** Literal UTF-8 text delivered to the pane's PTY input once. */
  text: string;
}

interface Binding {
  status: string;
  triggers: Trigger[];
  /**
   * Compat metadata only (#1360 review): display chords are always
   * derived from the effective triggers + args + reachability, so a
   * stale or contradictory hint can never advertise a chord that
   * does not fire. Kept parseable for patch compatibility.
   */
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

/** Every `keyArgs` key an action declares across its triggers,
 *  lowercased -> the set of handler args it maps to. Decided from the
 *  *default* registry so unbinding every trigger cannot make an
 *  explicit-key bind look arg-free. */
function actionArgTable(
  defaults: KeybindAction[],
  actionId: string,
): Map<string, Set<string>> {
  const table = new Map<string, Set<string>>();
  const action = defaults.find((a) => a.id === actionId);
  for (const binding of action?.bindings ?? []) {
    for (const trigger of binding.triggers) {
      for (const [key, arg] of Object.entries(trigger.keyArgs ?? {})) {
        const k = key.toLowerCase();
        const args = table.get(k) ?? new Set<string>();
        args.add(arg);
        table.set(k, args);
      }
    }
  }
  return table;
}

/** A trigger is dispatchable when it names an explicit key or
 *  carries a populated `keyArgs` map (keyless trigger + args). */
function triggerLive(trigger: Trigger): boolean {
  if (trigger.key !== undefined) return true;
  return trigger.keyArgs !== undefined && Object.keys(trigger.keyArgs).length > 0;
}

/**
 * Remove `key` (case-insensitive) from a trigger's `keyArgs` when its
 * os+mods shell matches `shell`. Returns the updated trigger, or
 * `null` when nothing was removed / the trigger died.
 */
function stripTriggerArg(
  trigger: Trigger,
  keyLower: string,
  shell: string,
): Trigger | null {
  if (trigger.keyArgs === undefined) return trigger;
  if (triggerShellKey(trigger) !== shell) return trigger;
  if (!Object.keys(trigger.keyArgs).some((k) => k.toLowerCase() === keyLower)) {
    return trigger;
  }
  const keyArgs = { ...trigger.keyArgs };
  for (const k of Object.keys(keyArgs)) {
    if (k.toLowerCase() === keyLower) delete keyArgs[k];
  }
  if (Object.keys(keyArgs).length === 0) return null;
  return { ...trigger, keyArgs };
}

/**
 * Whether `a`'s matching trigger may be stripped outright for `bind`
 * (#1360/#1279): same dispatch context AND every leg `a` serves is
 * also served by the target — wherever `a` could fire the chord the
 * target's user binding wins by precedence, so removal loses
 * nothing. A leg-partial overlap keeps the victim's trigger: the
 * per-leg resolver arbitrates the shared legs (the user binding
 * beats the default there) while the victim's own legs retain the
 * chord — an herdr-ui-only bind must not delete an all-leg action's
 * trigger on electron/ui-cpui.
 */
function stealStrips(target: KeybindAction) {
  return (a: KeybindAction): boolean =>
    a.context === target.context &&
    a.legs.every((l) => target.legs.includes(l));
}

/**
 * Apply override ops to a copy of the default actions. Pure — the
 * input (including every `keyArgs` map) is not mutated; repeated
 * application and reset are regression-tested on both legs.
 * `seq` records the op index so dispatch can apply user-bind
 * priority (any user binding beats a default; among user bindings
 * the later op wins).
 */
export function applyKeybindOverrides(
  actions: KeybindAction[],
  ops: KeybindOverrideOp[],
): { actions: KeybindAction[]; warnings: string[] } {
  const out = actions.map((a) => ({
    ...a,
    bindings: a.bindings.map((b) => ({
      ...b,
      triggers: b.triggers.map((t) => ({
        ...t,
        ...(t.keyArgs ? { keyArgs: { ...t.keyArgs } } : {}),
      })),
    })),
  }));
  const warnings: string[] = [];
  ops.forEach((o, i) => {
    const at = `bindings[${i}]`;
    const target = out.find((a) => a.id === o.action);
    if (!target) {
      warnings.push(`keybinds.json: ${at} unknown action "${o.action}" — skipped`);
      return;
    }
    const tk = triggerKey(o.trigger);
    const argKey = o.trigger.key.toLowerCase();
    const shell = triggerShellKey(o.trigger);
    if (o.op === "unbind") {
      // Directional unbind (#1360): the trigger key names a `keyArgs`
      // entry and its os+mods shell matches a keyless trigger — that
      // argument alone is removed from *that trigger only*, so the
      // chord dies on the platforms the op names and survives
      // elsewhere (per-trigger `keyArgs` is what makes this
      // expressible).
      for (const binding of target.bindings) {
        binding.triggers = binding.triggers.flatMap((t) => {
          if (triggerKey(t) === tk) return [];
          if (t.key === undefined) {
            const stripped = stripTriggerArg(t, argKey, shell);
            if (stripped === null) return [];
            if (stripped !== t) return [stripped];
          }
          return [t];
        });
      }
      target.bindings = target.bindings.filter((b) => b.triggers.length > 0);
      return;
    }
    // bind guards (#1360): `send` is only meaningful — and required —
    // for `terminal.send_text`.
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
    // Arg'd actions take a bind only when the trigger key names a
    // declared `keyArgs` entry — the handler argument is fixed by the
    // action's typed contract, never invented (#1360 review: the
    // original blanket rejection left "bind/remap arg'd actions"
    // unimplemented).
    const argTable = actionArgTable(actions, o.action);
    let argBind: { key: string; arg: string } | null = null;
    if (argTable.size > 0) {
      const args = argTable.get(argKey);
      if (args === undefined) {
        warnings.push(
          `keybinds.json: ${at} action "${o.action}" has no key argument "${o.trigger.key}" — skipped`,
        );
        return;
      }
      if (args.size > 1) {
        warnings.push(
          `keybinds.json: ${at} key argument "${o.trigger.key}" maps to multiple args — skipped`,
        );
        return;
      }
      // Canonical `keyArgs` spelling comes from the defaults.
      const canonicalKey =
        actions
          .find((a) => a.id === o.action)
          ?.bindings.flatMap((b) => b.triggers)
          .flatMap((t) => Object.keys(t.keyArgs ?? {}))
          .find((k) => k.toLowerCase() === argKey) ?? o.trigger.key;
      argBind = { key: canonicalKey, arg: [...args][0]! };
    }
    // bind: the chord is claimed exclusively where the steal is
    // total — strip it from every fully-covered in-scope action
    // (defaults and earlier user binds alike), then prepend a fresh
    // binding so the override wins within the action's own order.
    // Leg-partial victims keep their trigger; per-leg dispatch
    // precedence resolves the shared legs (#1279).
    const strips = stealStrips(target);
    for (const a of out) {
      if (!strips(a)) continue;
      for (const binding of a.bindings) {
        binding.triggers = binding.triggers.flatMap((t) => {
          if (triggerKey(t) === tk) return [];
          if (t.key === undefined) {
            // A keyless trigger loses the claimed (shell, key) pair —
            // the new binding owns that chord outright.
            const stripped = stripTriggerArg(t, argKey, shell);
            if (stripped === null) return [];
            if (stripped !== t) return [stripped];
          }
          return [t];
        });
      }
      a.bindings = a.bindings.filter((b) => b.triggers.some(triggerLive));
    }
    target.bindings.unshift({
      status: "active",
      triggers: [
        argBind
          ? {
              ...(o.trigger.os !== undefined ? { os: o.trigger.os } : {}),
              ...(o.trigger.mods !== undefined ? { mods: o.trigger.mods } : {}),
              keyArgs: { [argBind.key]: argBind.arg },
            }
          : {
              key: o.trigger.key,
              ...(o.trigger.os !== undefined ? { os: o.trigger.os } : {}),
              ...(o.trigger.mods !== undefined ? { mods: o.trigger.mods } : {}),
            },
      ],
      ...(o.hint ? { hint: o.hint } : {}),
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
        // key set to its own `keyArgs` (arrow -> direction style
        // bindings) — the map lives on the trigger so os-gated
        // siblings can carry different argument sets.
        let arg: string | undefined;
        if (trigger.key !== undefined) {
          if (trigger.key.toLowerCase() !== lowered) continue;
        } else if (trigger.keyArgs) {
          arg = trigger.keyArgs[key] ?? trigger.keyArgs[lowered];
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

/**
 * Minimal concrete modifier set satisfying a `ModsSpec` on `os` —
 * absent fields mean "do not press", `mod`/`ctrlOrMeta` resolve to the
 * platform key. The result is only a probe: reachability is decided
 * by an actual `matchKeybindStroke`, so contradictory specs simply
 * produce no chord.
 */
function concreteMods(spec: ModsSpec | undefined, os: "macos" | "other"): KeyModsLike {
  const mods: KeyModsLike = { meta: false, ctrl: false, alt: false, shift: false };
  if (!spec) return mods;
  mods.ctrl = spec.ctrl ?? false;
  mods.alt = spec.alt ?? false;
  mods.shift = spec.shift ?? false;
  mods.meta = spec.meta ?? false;
  if (spec.ctrlOrMeta !== undefined) {
    if (spec.ctrlOrMeta) {
      if (os === "macos") mods.meta = true;
      else mods.ctrl = true;
    } else {
      mods.ctrl = false;
      mods.meta = false;
    }
  }
  if (spec.mod !== undefined) {
    if (os === "macos") mods.meta = spec.mod;
    else mods.ctrl = spec.mod;
  }
  return mods;
}

/** One chord unit — `⌥⌘B` on macOS, `Ctrl+Alt+B` elsewhere. */
function renderChordUnit(key: string, mods: KeyModsLike, os: "macos" | "other"): string {
  const k = displayKey(key);
  if (os === "macos") {
    return (
      (mods.ctrl ? "⌃" : "") +
      (mods.alt ? "⌥" : "") +
      (mods.shift ? "⇧" : "") +
      (mods.meta ? "⌘" : "") +
      k
    );
  }
  const parts: string[] = [];
  if (mods.ctrl) parts.push("Ctrl");
  if (mods.alt) parts.push("Alt");
  if (mods.shift) parts.push("Shift");
  if (mods.meta) parts.push("Meta");
  return (parts.length > 0 ? parts.join("+") + "+" : "") + k;
}

/**
 * Display chord for one binding, derived from the *effective*
 * registry (#1360 review): every trigger reachable on `os` is
 * rendered, and a `keyArgs` entry is advertised only when dispatching
 * that exact keystroke in the action's context/leg actually resolves
 * back to this binding — so help can never show a chord a higher-
 * precedence binding stole, nor a platform-gated trigger that cannot
 * fire. The stored `binding.hint` is compat metadata and is ignored.
 */
export function keybindChord(
  action: KeybindAction,
  binding: Binding,
  leg: KeybindLeg = "electron",
  osOverride?: "macos" | "other",
): string {
  const os = osOverride ?? currentOs();
  const units = new Set<string>();
  for (const trigger of binding.triggers) {
    if (trigger.os !== undefined && trigger.os !== os) continue;
    const mods = concreteMods(trigger.mods, os);
    const candidates: [string, string | undefined][] =
      trigger.key !== undefined
        ? [[trigger.key, undefined]]
        : Object.entries(trigger.keyArgs ?? {});
    for (const [key, arg] of candidates) {
      const match = matchKeybindStroke(key, mods, action.context, leg, os);
      if (match?.action !== action || match.binding !== binding) continue;
      if (arg !== undefined && match.arg !== arg) continue;
      units.add(renderChordUnit(key, mods, os));
    }
  }
  return [...units].join(" ");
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
    // One row per action: an action may carry several bindings (e.g.
    // `terminal.send_text` has one payload per Ghostty-default chord),
    // and the help overlay lists actions, not bindings.
    const chords = new Set<string>();
    for (const binding of action.bindings) {
      if (binding.status !== "active") continue;
      const chord = keybindChord(action, binding, leg);
      if (chord) chords.add(chord);
    }
    if (chords.size === 0) continue;
    const chord = [...chords].join(" ");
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
  return rows;
}

export { isEditableTarget };
