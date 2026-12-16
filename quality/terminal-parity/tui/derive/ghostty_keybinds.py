#!/usr/bin/env python3
"""Derive the Ghostty installed keybind inventory for issue #1250.

Input: output of `ghostty +list-keybinds` (effective bindings after
config resolution — the same resolution order Ghostty applies at
runtime). Output: `ghostty-keybinds.json` grouping bindings by action
with every trigger that reaches it.

`+list-keybinds` is preferred over parsing `Config.zig` defaults
because it reflects the *installed* binary's effective set: user
`keybind =`/`keybind = ...=unbind` overrides and include resolution
are already applied. The raw capture is kept verbatim in
`ghostty_keybinds_installed.txt` as the derivation input.
"""

import json
import re
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent.parent
INPUT = HERE / "ghostty_keybinds_installed.txt"
OUTPUT = HERE / "ghostty-keybinds.json"

# `keybind = <trigger>=<action>` — the trigger itself may contain `=`
# (e.g. `super+==increase_font_size:1`), so split on the LAST `=`.
LINE = re.compile(r"^keybind = (.*)=(\S+)\s*$")


def parse(text: str):
    bindings = []
    for lineno, raw in enumerate(text.splitlines(), 1):
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        m = LINE.match(line)
        if not m:
            raise SystemExit(f"unparseable keybind line {lineno}: {raw!r}")
        trigger, rest = m.group(1), m.group(2)
        action, _, arg = rest.partition(":")
        bindings.append(
            {
                "line": lineno,
                "trigger": trigger,
                "action": action,
                "argument": arg or None,
            }
        )
    return bindings


def group(bindings):
    # Group by action name; each entry keeps its (trigger, argument)
    # pairs so parameterized actions (goto_tab:1..8) stay distinct.
    actions = {}
    order = []
    for b in bindings:
        if b["action"] not in actions:
            actions[b["action"]] = {"action": b["action"], "bindings": []}
            order.append(b["action"])
        actions[b["action"]]["bindings"].append(
            {"trigger": b["trigger"], "argument": b["argument"]}
        )
    return [
        actions[a] | {"id": f"ghostty.action.{a}"} for a in order
    ]


def main():
    bindings = parse(INPUT.read_text())
    actions = group(bindings)
    doc = {
        "issue": 1250,
        "source": {
            "binary": "/Applications/Ghostty.app/Contents/MacOS/ghostty",
            "version": "1.4.0 stable",
            "command": "ghostty +list-keybinds",
            "input_path": INPUT.name,
            "semantics_path": "ghostty@83fb9562:src/input/Binding.zig",
        },
        "method": (
            "Parse the installed binary's effective keybind list. "
            "Trigging modifiers use Ghostty names (super = Cmd on "
            "macOS); `copy`/`paste` are the platform edit-menu "
            "triggers. Conformance statuses are adjudicated "
            "separately — this file is the denominator only."
        ),
        "binding_count": len(bindings),
        "action_count": len(actions),
        "actions": actions,
    }
    OUTPUT.write_text(json.dumps(doc, indent=2, ensure_ascii=False) + "\n")
    print(f"{len(bindings)} bindings -> {doc['action_count']} actions -> {OUTPUT.name}")


if __name__ == "__main__":
    sys.exit(main())
