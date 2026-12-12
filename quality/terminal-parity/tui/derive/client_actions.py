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

# Dispatch table derived from pinned herdr source. Every KeybindAction
# reaches ClientShellState::record_binding (src/client/shell/actions.rs:4)
# which dispatches in this order:
#   1. special-cased arms (actions.rs:10-179): mode transitions, overlays,
#      local chrome state, confirm requests, worktree flow
#   2. handle_endpoint_navigation (endpoint_navigation.rs:103-226) when
#      multi_endpoint_active: cross-endpoint workspace/agent cycling
#   3. endpoint_method_for_action (actions.rs:861-1119): snapshot-relative
#      Method::* RPC selection; None falls through to
#      ClientShellAction::Keybind(action) (actions.rs:179)
# Delivery paths into record_binding (src/client/shell/input.rs):
#   - Terminal mode: resolve_direct_binding -> record_binding (:674-676);
#     only fires for bindings configured WITHOUT the prefix dispatch
#     class. All upstream defaults are prefix-class, so Terminal delivery
#     requires user-configured direct bindings.
#   - Prefix mode: resolve_prefix_binding -> record_binding (:705-709).
#   - Navigate mode: route_navigate_key re-resolves prefix-dispatch
#     bindings (:897-929) after its own direct keys; FocusPane* variants
#     are filtered from that path (:902-910) but reachable through the
#     dedicated navigate pane bindings (:872-895). Digit keys synthesize
#     SwitchWorkspace (:811-832); Tab/BackTab synthesize CyclePane*
#     (:834-851); arrows synthesize FocusPaneLeft/Right (:852-867).
#   - Resize mode: hjkl/arrows synthesize ResizePane* -> record_binding
#     (:1058-1068); the mode exits on Esc/Enter/prefix (:1042-1056).
#   - Copy mode and overlays do NOT route KeybindAction; they own
#     separate key handlers (copy_mode.rs, overlay_input.rs).
#
# value: (handler, evidence, effect, classification)
DISPATCH = {
    "Detach": ("session_detach", "src/client/shell/actions.rs:10-12",
               "outcome.detach=true; client detaches from the endpoint",
               "SESSION_CONTROL"),
    "ToggleSidebar": ("chrome_toggle", "src/client/shell/actions.rs:13-21",
                      "flips sidebar_collapsed, marks manual, persists chrome prefs",
                      "CLIENT_STATE"),
    "NewWorktree": ("worktree_action", "src/client/shell/actions.rs:37-45",
                    "begin_worktree_action -> worktree overlay flow",
                    "OVERLAY_FLOW"),
    "OpenWorktree": ("worktree_action", "src/client/shell/actions.rs:37-45",
                     "begin_worktree_action -> worktree overlay flow",
                     "OVERLAY_FLOW"),
    "RemoveWorktree": ("worktree_action", "src/client/shell/actions.rs:37-45",
                       "begin_worktree_action -> worktree overlay flow",
                       "OVERLAY_FLOW"),
    "OpenNavigator": ("navigator_overlay", "src/client/shell/actions.rs:46-50",
                      "open_navigator_overlay()",
                      "OVERLAY_OPEN"),
    "Help": ("help_overlay", "src/client/shell/actions.rs:51-59",
             "installs ClientShellOverlay::Help with a TextEditor query",
             "OVERLAY_OPEN"),
    "Settings": ("settings_overlay", "src/client/shell/actions.rs:60-64",
                 "open_settings_overlay()",
                 "OVERLAY_OPEN"),
    "OpenNotificationTarget": ("notification_target", "src/client/shell/actions.rs:65-68",
                               "focus_visible_notification(outcome)",
                               "NAVIGATION"),
    "ReloadConfig": ("reload_config", "src/client/shell/actions.rs:69-82",
                     "ServerReloadConfig RPC + reload_client_config + repaint/resize",
                     "ENDPOINT_METHOD"),
    "NewWorkspace": ("new_workspace", "src/client/shell/actions.rs:83-102",
                     "open_new_workspace_overlay() when prompt_new_workspace_name, else WorkspaceCreate RPC",
                     "WORKSPACE_OP"),
    "RenameWorkspace": ("rename_workspace", "src/client/shell/actions.rs:23-36,103-107",
                        "open_rename_workspace_overlay(); rejected while workspace_preview_action_blocked",
                        "WORKSPACE_OP"),
    "CloseWorkspace": ("close_workspace_request", "src/client/shell/actions.rs:108-114",
                       "request_workspace_close(workspace_id) confirm flow",
                       "ENDPOINT_REQUEST"),
    "ClosePane": ("close_pane_request", "src/client/shell/actions.rs:115-124",
                  "request_pane_close(focused_pane_id) confirm flow",
                  "ENDPOINT_REQUEST"),
    "CloseTab": ("close_tab_request", "src/client/shell/actions.rs:125-134",
                 "request_tab_close(focused_tab_id) confirm flow",
                 "ENDPOINT_REQUEST"),
    "NewTab": ("new_tab", "src/client/shell/actions.rs:135-140,1021-1029",
               "open_new_tab_overlay() when prompt_new_tab_name, else TabCreate RPC",
               "TAB_OP"),
    "RenameTab": ("rename_tab", "src/client/shell/actions.rs:141-145",
                  "open_rename_tab_overlay()",
                  "OVERLAY_OPEN"),
    "RenamePane": ("rename_pane", "src/client/shell/actions.rs:146-150",
                   "open_rename_pane_overlay()",
                   "OVERLAY_OPEN"),
    "WorkspacePicker": ("workspace_picker_mode", "src/client/shell/actions.rs:151-160",
                        "mode=Navigate; navigate_workspace_id=focused target",
                        "MODE_TRANSITION"),
    "EnterResizeMode": ("resize_mode", "src/client/shell/actions.rs:161-165",
                        "mode=Resize",
                        "MODE_TRANSITION"),
    "CopyMode": ("copy_mode", "src/client/shell/actions.rs:166-171; src/client/shell/copy_mode.rs:12-100",
                 "enter_copy_mode() -> mode=Copy for the focused pane",
                 "MODE_TRANSITION"),
    "SwitchWorkspace": ("workspace_focus_indexed", "src/client/shell/actions.rs:933-942; src/client/shell/input.rs:811-832,973-984",
                        "WorkspaceFocus RPC on the indexed navigation entry; Navigate digits synthesize it",
                        "WORKSPACE_OP"),
    "PreviousWorkspace": ("workspace_cycle", "src/client/shell/endpoint_navigation.rs:112-165; src/client/shell/actions.rs:943-965",
                          "cross-endpoint workspace cycle when multi_endpoint_active, else WorkspaceFocus wrap",
                          "WORKSPACE_OP"),
    "NextWorkspace": ("workspace_cycle", "src/client/shell/endpoint_navigation.rs:112-165; src/client/shell/actions.rs:943-965",
                      "cross-endpoint workspace cycle when multi_endpoint_active, else WorkspaceFocus wrap",
                      "WORKSPACE_OP"),
    "SwitchTab": ("tab_focus_indexed", "src/client/shell/actions.rs:966-975; src/client/shell/input.rs:985-995",
                  "TabFocus RPC on the indexed tab of the focused workspace",
                  "TAB_OP"),
    "PreviousTab": ("tab_focus_relative", "src/client/shell/actions.rs:976-993",
                    "TabFocus wrap within the focused workspace",
                    "TAB_OP"),
    "NextTab": ("tab_focus_relative", "src/client/shell/actions.rs:976-993",
                "TabFocus wrap within the focused workspace",
                "TAB_OP"),
    "MoveTabPrevious": ("tab_move", "src/client/shell/actions.rs:994-1020",
                        "TabMove RPC reordering the focused tab",
                        "TAB_OP"),
    "MoveTabNext": ("tab_move", "src/client/shell/actions.rs:994-1020",
                    "TabMove RPC reordering the focused tab",
                    "TAB_OP"),
    "FocusAgent": ("agent_focus", "src/client/shell/endpoint_navigation.rs:166-224; src/client/shell/actions.rs:893-901",
                   "cross-endpoint agent cycle or PaneFocus on the indexed agent pane",
                   "PANE_OP"),
    "PreviousAgent": ("agent_cycle", "src/client/shell/endpoint_navigation.rs:166-224; src/client/shell/actions.rs:902-932",
                      "cross-endpoint or in-snapshot agent pane cycle via PaneFocus",
                      "PANE_OP"),
    "NextAgent": ("agent_cycle", "src/client/shell/endpoint_navigation.rs:166-224; src/client/shell/actions.rs:902-932",
                  "cross-endpoint or in-snapshot agent pane cycle via PaneFocus",
                  "PANE_OP"),
    "FocusPaneLeft": ("pane_focus_direction", "src/client/shell/actions.rs:1030-1038; src/client/shell/input.rs:852-895",
                      "PaneFocusDirection RPC; Navigate arrows/hjkl synthesize it",
                      "PANE_OP"),
    "FocusPaneDown": ("pane_focus_direction", "src/client/shell/actions.rs:1030-1038; src/client/shell/input.rs:872-895",
                      "PaneFocusDirection RPC; Navigate hjkl synthesize it",
                      "PANE_OP"),
    "FocusPaneUp": ("pane_focus_direction", "src/client/shell/actions.rs:1030-1038; src/client/shell/input.rs:872-895",
                    "PaneFocusDirection RPC; Navigate hjkl synthesize it",
                    "PANE_OP"),
    "FocusPaneRight": ("pane_focus_direction", "src/client/shell/actions.rs:1030-1038; src/client/shell/input.rs:852-895",
                       "PaneFocusDirection RPC; Navigate arrows/hjkl synthesize it",
                       "PANE_OP"),
    "SwapPaneLeft": ("pane_swap", "src/client/shell/actions.rs:1039-1047",
                     "PaneSwap RPC with direction=Left",
                     "PANE_OP"),
    "SwapPaneDown": ("pane_swap", "src/client/shell/actions.rs:1039-1047",
                     "PaneSwap RPC with direction=Down",
                     "PANE_OP"),
    "SwapPaneUp": ("pane_swap", "src/client/shell/actions.rs:1039-1047",
                   "PaneSwap RPC with direction=Up",
                   "PANE_OP"),
    "SwapPaneRight": ("pane_swap", "src/client/shell/actions.rs:1039-1047",
                      "PaneSwap RPC with direction=Right",
                      "PANE_OP"),
    "SplitVertical": ("pane_split", "src/client/shell/actions.rs:1048-1063",
                      "PaneSplit RPC direction=Right, focus=true",
                      "PANE_OP"),
    "SplitHorizontal": ("pane_split", "src/client/shell/actions.rs:1048-1063",
                        "PaneSplit RPC direction=Down, focus=true",
                        "PANE_OP"),
    "CyclePaneNext": ("pane_cycle", "src/client/shell/actions.rs:1064-1087; src/client/shell/input.rs:834-843",
                      "PaneFocus next pane in the focused tab; Navigate Tab synthesizes it",
                      "PANE_OP"),
    "CyclePanePrevious": ("pane_cycle", "src/client/shell/actions.rs:1064-1087; src/client/shell/input.rs:844-851",
                          "PaneFocus previous pane in the focused tab; Navigate BackTab synthesizes it",
                          "PANE_OP"),
    "LastPane": ("last_pane", "src/client/shell/actions.rs:1088-1098",
                 "PaneFocus on previous_pane_id when still valid",
                 "PANE_OP"),
    "Zoom": ("pane_zoom", "src/client/shell/actions.rs:1099-1102",
             "PaneZoom RPC mode=Toggle on the focused pane",
             "PANE_OP"),
    "ClearPane": ("pane_clear", "src/client/shell/actions.rs:1103-1105",
                  "PaneClear RPC on the focused pane",
                  "PANE_OP"),
    "EditScrollback": ("pane_edit_scrollback", "src/client/shell/actions.rs:1106-1108",
                       "PaneEditScrollback RPC on the focused pane",
                       "PANE_OP"),
    "ResizePaneLeft": ("pane_resize", "src/client/shell/actions.rs:1109-1116; src/client/shell/input.rs:1058-1068",
                       "PaneResize RPC direction=Left; Resize-mode hjkl/arrows synthesize it",
                       "PANE_OP"),
    "ResizePaneDown": ("pane_resize", "src/client/shell/actions.rs:1109-1116; src/client/shell/input.rs:1058-1068",
                       "PaneResize RPC direction=Down; Resize-mode hjkl/arrows synthesize it",
                       "PANE_OP"),
    "ResizePaneUp": ("pane_resize", "src/client/shell/actions.rs:1109-1116; src/client/shell/input.rs:1058-1068",
                     "PaneResize RPC direction=Up; Resize-mode hjkl/arrows synthesize it",
                     "PANE_OP"),
    "ResizePaneRight": ("pane_resize", "src/client/shell/actions.rs:1109-1116; src/client/shell/input.rs:1058-1068",
                        "PaneResize RPC direction=Right; Resize-mode hjkl/arrows synthesize it",
                        "PANE_OP"),
}

# Modes whose input routers can deliver a KeybindAction to
# record_binding. Terminal delivery requires a configured direct
# (non-prefix) binding; all upstream defaults are prefix-class.
# Copy mode and overlays own separate key handlers and never reach
# record_binding.
BASE_MODES = ["Terminal", "Prefix", "Navigate"]
MODE_EXTRAS = {
    "ResizePaneLeft": ["Resize"], "ResizePaneDown": ["Resize"],
    "ResizePaneUp": ["Resize"], "ResizePaneRight": ["Resize"],
}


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
        dispatch = DISPATCH.get(base)
        if dispatch is None:
            raise ValueError(f"no dispatch evidence for KeybindAction::{base}")
        handler, evidence, effect, classification = dispatch
        entry = {
            "id": f"herdr.action.{name}",
            "variant": name,
            "parameter": v["parameter"],
            "source": {"path": ENUM_PATH, "line": v["line"]},
            "dispatch": {
                "handler": handler,
                "evidence": evidence,
                "effect": effect,
                "classification": classification,
                "reachable_modes": BASE_MODES + MODE_EXTRAS.get(base, []),
            },
            "default_binding": None,
            "binding_field": None,
            "semantic_classification": classification,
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
        "method": "Enumerate KeybindAction variants and KeysConfig default bindings from pinned herdr source, then attach per-variant dispatch evidence (record_binding handler, effect, reachable modes) derived from src/client/shell/actions.rs, endpoint_navigation.rs and input.rs at the same commit. Default labels describe upstream defaults; effective bindings additionally depend on user config and binding-conflict resolution. Copy-mode keys, overlay keys, custom commands (KeybindMatch::Command) and mouse input are separate surfaces not covered by this action list.",
        "dispatch_model": {
            "entry_point": "ClientShellState::record_binding (src/client/shell/actions.rs:4)",
            "order": [
                "special-cased arms actions.rs:10-179",
                "handle_endpoint_navigation endpoint_navigation.rs:103-226 (multi_endpoint_active only)",
                "endpoint_method_for_action actions.rs:861-1119 -> Method::* RPC",
                "fallback ClientShellAction::Keybind(actions.rs:179) when the method map returns None",
            ],
            "delivery": "Terminal=direct bindings (user-configured; defaults are prefix-class), Prefix=prefix bindings, Navigate=prefix-dispatch re-resolution + synthesized keys, Resize=hjkl/arrows -> ResizePane* only; Copy mode and overlays never reach record_binding",
        },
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
