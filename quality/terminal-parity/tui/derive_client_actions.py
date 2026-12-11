#!/usr/bin/env python3
"""Derive herdr's client-shell action surface from pinned source.

Issue #1250. The audit denominator must come from upstream source, not
hoxay's implementation or Issues. This script enumerates:

- every ``KeybindAction`` variant in ``src/input/keybindings.rs``
- the default binding label for each configurable field in
  ``src/config/model.rs`` (``BindingConfig::one("...")`` /
  ``BindingConfig::empty()`` / ``BindingConfig::default()``)
- parameterized variants (``SwitchTab(usize)`` etc.) kept verbatim

It deliberately does NOT decide whether hoxay implements an action;
that is recorded separately in ``source-findings.json`` / CPUI mapping
artifacts with evidence pointers. Declaration membership here is not
transition coverage.
"""
import argparse
import hashlib
import json
import pathlib
import re
import subprocess

HERDR_COMMIT = "2ecf19a92fc3a7fff75b6ce3655ef04f4625ec01"

ENUM_PATH = "src/input/keybindings.rs"
ENUM_HEADER = "pub(crate) enum KeybindAction {"
MODEL_PATH = "src/config/model.rs"
DEFAULTS_HEADER = "impl Default for KeysConfig {"

# KeysConfig field -> KeybindAction, mirroring resolve_non_indexed_action
# in src/input/keybindings.rs (lines ~93-160). Indexed/parameterized
# variants are listed separately.
FIELD_TO_ACTION = {
    "help": "Help",
    "settings": "Settings",
    "workspace_picker": "WorkspacePicker",
    "new_workspace": "NewWorkspace",
    "new_worktree": "NewWorktree",
    "open_worktree": "OpenWorktree",
    "remove_worktree": "RemoveWorktree",
    "rename_workspace": "RenameWorkspace",
    "close_workspace": "CloseWorkspace",
    "previous_workspace": "PreviousWorkspace",
    "next_workspace": "NextWorkspace",
    "previous_agent": "PreviousAgent",
    "next_agent": "NextAgent",
    "new_tab": "NewTab",
    "rename_tab": "RenameTab",
    "previous_tab": "PreviousTab",
    "next_tab": "NextTab",
    "move_tab_previous": "MoveTabPrevious",
    "move_tab_next": "MoveTabNext",
    "close_tab": "CloseTab",
    "rename_pane": "RenamePane",
    "edit_scrollback": "EditScrollback",
    "clear_pane": "ClearPane",
    "copy_mode": "CopyMode",
    "focus_pane_left": "FocusPaneLeft",
    "focus_pane_down": "FocusPaneDown",
    "focus_pane_up": "FocusPaneUp",
    "focus_pane_right": "FocusPaneRight",
    "swap_pane_left": "SwapPaneLeft",
    "swap_pane_down": "SwapPaneDown",
    "swap_pane_up": "SwapPaneUp",
    "swap_pane_right": "SwapPaneRight",
    "split_vertical": "SplitVertical",
    "split_horizontal": "SplitHorizontal",
    "close_pane": "ClosePane",
    "zoom": "Zoom",
    "resize_mode": "EnterResizeMode",
    "resize_pane_left": "ResizePaneLeft",
    "resize_pane_down": "ResizePaneDown",
    "resize_pane_up": "ResizePaneUp",
    "resize_pane_right": "ResizePaneRight",
    "toggle_sidebar": "ToggleSidebar",
    "cycle_pane_next": "CyclePaneNext",
    "cycle_pane_previous": "CyclePanePrevious",
    "last_pane": "LastPane",
    "reload_config": "ReloadConfig",
    "open_notification_target": "OpenNotificationTarget",
    "detach": "Detach",
    "goto": "OpenNavigator",
}

# NavigateKeybinds fields. Navigate mode binds unprefixed keys directly
# to focus operations; these are NOT KeybindAction variants, so they are
# reported separately rather than forced into the action list.
NAVIGATE_FIELDS = {
    "navigate_workspace_up": "workspace_up",
    "navigate_workspace_down": "workspace_down",
    "navigate_pane_left": "pane_left",
    "navigate_pane_down": "pane_down",
    "navigate_pane_up": "pane_up",
    "navigate_pane_right": "pane_right",
}

PARAMETERIZED = ["SwitchWorkspace", "SwitchTab", "FocusAgent"]


def git(repo, *args):
    return subprocess.run(
        ["git", "-C", str(repo), *args], check=True, capture_output=True,
        timeout=60,
    ).stdout


def enum_variants(text):
    lines = text.splitlines()
    starts = [i for i, line in enumerate(lines) if line == ENUM_HEADER]
    if len(starts) != 1:
        raise ValueError("KeybindAction enum header not found exactly once")
    start = starts[0]
    end = next(i for i in range(start + 1, len(lines)) if lines[i] == "}")
    variants = []
    for i in range(start + 1, end):
        m = re.match(r"    (\w+)(?:\(([^)]*)\))?,", lines[i])
        if m:
            variants.append({"name": m.group(1), "parameter": m.group(2),
                             "line": i + 1})
    return variants


def default_bindings(text):
    """Extract `field: BindingConfig::one("x")` / empty / default from
    the KeysConfig Default impl."""
    lines = text.splitlines()
    starts = [i for i, line in enumerate(lines) if line == DEFAULTS_HEADER]
    if len(starts) != 1:
        raise ValueError("KeysConfig Default impl header not found")
    start = starts[0]
    end = next(i for i in range(start + 1, len(lines))
               if lines[i].startswith("impl Default for") or lines[i] == "}")
    fields = {}
    for i in range(start + 1, end):
        m = re.match(r"\s+(\w+):\s*BindingConfig::(one|empty|default)\((.*)\),", lines[i])
        if not m:
            continue
        field, kind, rest = m.groups()
        label = None
        if kind == "one":
            lm = re.match(r'"(.*)"\s*$', rest)
            label = lm.group(1) if lm else rest
        fields[field] = {"binding": label, "kind": kind, "line": i + 1}
    return fields


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--herdr-source", type=pathlib.Path, required=True)
    parser.add_argument("--out", type=pathlib.Path, required=True)
    args = parser.parse_args()
    repo = args.herdr_source

    resolved = git(repo, "rev-parse", HERDR_COMMIT + "^{commit}").decode().strip()
    if resolved != HERDR_COMMIT:
        raise ValueError(f"herdr commit mismatch: {resolved}")

    enum_raw = git(repo, "show", f"{HERDR_COMMIT}:{ENUM_PATH}")
    model_raw = git(repo, "show", f"{HERDR_COMMIT}:{MODEL_PATH}")
    variants = enum_variants(enum_raw.decode())
    defaults = default_bindings(model_raw.decode())

    actions = []
    for v in variants:
        name = v["name"]
        base = re.sub(r"\(.*", "", name)
        entry = {
            "id": f"herdr.action.{name}",
            "variant": name,
            "parameter": v["parameter"],
            "source": {"path": ENUM_PATH, "line": v["line"]},
            "dispatch_evidence": "NOT_DERIVED",
            "default_binding": None,
            "binding_field": None,
            "semantic_classification": "PENDING",
            "cpui_conformance": "NOT_ASSESSED",
        }
        # Match parameterized variants to their indexed config fields.
        if base in PARAMETERIZED:
            entry["binding_field"] = {
                "SwitchWorkspace": "switch_workspace",
                "SwitchTab": "switch_tab",
                "FocusAgent": "focus_agent",
            }[base]
            entry["default_binding"] = defaults.get(entry["binding_field"], {}).get("binding")
        else:
            field = next((f for f, a in FIELD_TO_ACTION.items() if a == base), None)
            if field:
                entry["binding_field"] = field
                entry["default_binding"] = defaults.get(field, {}).get("binding")
        actions.append(entry)

    result = {
        "issue": 1250,
        "source": {"repo": "herdr", "version": "0.9.5", "commit": HERDR_COMMIT,
                   "enum_path": ENUM_PATH,
                   "enum_sha256": hashlib.sha256(enum_raw).hexdigest(),
                   "model_path": MODEL_PATH,
                   "model_sha256": hashlib.sha256(model_raw).hexdigest()},
        "method": "Enumerate KeybindAction variants and KeysConfig default bindings from pinned herdr source. Default labels describe upstream defaults; effective bindings additionally depend on user config and binding-conflict resolution.",
        "action_count": len(actions),
        "unmapped_fields": sorted(set(FIELD_TO_ACTION) - {a.get("binding_field")
                                                         for a in actions
                                                         if a.get("binding_field")}),
        "navigate_bindings": {
            "note": "Navigate-mode direct key bindings (unprefixed); not KeybindAction variants. Left/right arrows always focus the adjacent pane per the mode contract.",
            "fields": {f: defaults.get(f, {}).get("binding") for f in NAVIGATE_FIELDS},
        },
        "actions": actions,
    }
    args.out.write_text(json.dumps(result, indent=2) + "\n")
    print(f"{len(actions)} client actions derived; dispatch and CPUI conformance remain pending")


if __name__ == "__main__":
    main()
