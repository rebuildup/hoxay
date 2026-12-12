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

/** Actions whose dispatch exists on this leg, in registry order. */
export function keybindActions(leg: KeybindLeg = "electron"): KeybindAction[] {
  return REGISTRY.actions.filter((a) => a.legs.includes(leg));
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
