import argparse
import hashlib
import json
import pathlib
import re
import subprocess


SOURCES = {
    "herdr": {
        "version": "0.9.5",
        "commit": "2ecf19a92fc3a7fff75b6ce3655ef04f4625ec01",
        "declarations": [
            ("src/config/keybinds.rs", "pub struct Keybinds {", "binding", r"    pub (\w+):"),
            ("src/config/keybinds.rs", "pub struct NavigateKeybinds {", "navigation", r"    pub (\w+):"),
            ("src/config/keybinds.rs", "pub enum CustomCommandAction {", "custom-command", r"    (\w+),"),
            ("src/client/shell/state.rs", "pub(super) enum ClientShellMode {", "mode", r"    (\w+),"),
            ("src/client/shell/state.rs", "pub(super) enum ClientShellOverlayKind {", "overlay", r"    (\w+),"),
        ],
        "families": {
            "bindings-config-help": ["src/config/", "src/client/shell/help"],
            "copy-search-selection": ["src/copy_mode", "src/client/shell/copy", "src/client/shell/selection"],
            "client-operations-lifecycle-render": ["src/client/"],
            "shared-actions-state": ["src/app/", "src/workspace", "src/layout"],
            "terminal-input-render": ["src/input", "src/raw_input", "src/terminal", "src/render", "src/ui/"],
            "cli-rpc-attach-remote": ["src/api/", "src/cli", "src/server/", "src/remote/", "src/protocol/"],
        },
    },
    "ghostty": {
        "version": "1.4.0",
        "commit": "83fb95624b0439ee660c2679b43b38c8b63769cd",
        "declarations": [
            ("src/input/Binding.zig", "pub const Action = union(enum) {", "action", r"    ([a-z][a-z0-9_]*)(?:[:,])"),
        ],
        "families": {
            "bindings-input": ["src/input/"],
            "configuration": ["src/config/"],
            "terminal-semantics": ["src/terminal/"],
            "surface-runtime": ["src/Surface.zig", "src/App.zig", "src/termio/"],
            "macos-window-menu-ime-clipboard": ["macos/", "src/apprt/embedded"],
        },
    },
}


def git(repo, *args):
    return subprocess.run(
        ["git", "-C", str(repo), *args], check=True, capture_output=True,
        timeout=60,
    ).stdout


def declarations(text, header, pattern):
    lines = text.splitlines()
    starts = [i for i, line in enumerate(lines) if line == header]
    if len(starts) != 1:
        raise ValueError(f"expected one declaration: {header}")
    start = starts[0]
    end = next(i for i in range(start + 1, len(lines)) if lines[i] in ("}", "};"))
    entries = []
    for i in range(start + 1, end):
        match = re.fullmatch(pattern + r".*", lines[i])
        if match:
            entries.append({"name": match[1], "line": i + 1})
    names = [entry["name"] for entry in entries]
    if not entries or len(names) != len(set(names)):
        raise ValueError(f"empty or duplicate declaration members: {header}")
    return entries


def inventory(repos):
    result = {
        "issue": 1250,
        "scope_status": "PARTIAL",
        "acceptance": "NOT_ESTABLISHED",
        "method": "Enumerate pinned upstream declarations and tracked source families before examining client coverage. Declaration membership is not transition coverage or product acceptance.",
        "sources": {},
        "members": [],
        "conformance_records": "source-findings.json",
        "unassessed_member_status": "UNKNOWN",
        "unexecuted_member_verdict": "NOT_RUN",
        "remaining_derivation": [
            "Dispatch branches, mouse gestures, transitions, cancellation and asynchronous completion within every source family",
            "Ghostty configuration defaults, macOS menus and effective installed bindings",
            "herdr CLI/RPC user-visible operations, plugin action manifests and effective configuration",
            "Cross-state interactions, negative controls and independent source/configuration review",
        ],
    }
    for provider, spec in SOURCES.items():
        repo = repos[provider]
        commit = spec["commit"]
        resolved = git(repo, "rev-parse", commit + "^{commit}").decode().strip()
        if resolved != commit:
            raise ValueError(f"source identity mismatch: {provider}")
        paths = git(repo, "ls-tree", "-r", "--name-only", commit).decode().splitlines()
        families = {}
        assigned = set()
        for family, prefixes in spec["families"].items():
            members = [p for p in paths if p not in assigned and any(p.startswith(s) for s in prefixes)]
            assigned.update(members)
            families[family] = {"status": "NOT_DERIVED", "file_count": len(members), "paths": members}
        remaining = [p for p in paths if p.startswith(("src/", "macos/")) and p not in assigned]
        families["remaining-source-review"] = {"status": "NOT_DERIVED", "file_count": len(remaining), "paths": remaining}
        source = {"version": spec["version"], "commit": commit, "declarations": [], "families": families}
        for path, header, category, pattern in spec["declarations"]:
            raw = git(repo, "show", f"{commit}:{path}")
            entries = declarations(raw.decode(), header, pattern)
            source["declarations"].append({
                "path": path, "header": header, "sha256": hashlib.sha256(raw).hexdigest(),
                "member_count": len(entries), "status": "MEMBERS_ENUMERATED_TRANSITIONS_PENDING",
            })
            for entry in entries:
                result["members"].append({
                    "id": f"{provider}.{category}.{entry['name']}",
                    "provider": provider, "source": {"path": path, "line": entry["line"]},
                    "semantic_classification": "PENDING",
                })
        result["sources"][provider] = source
    return result


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--herdr-source", type=pathlib.Path, required=True)
    parser.add_argument("--ghostty-source", type=pathlib.Path, required=True)
    parser.add_argument("--out", type=pathlib.Path, required=True)
    args = parser.parse_args()
    result = inventory({"herdr": args.herdr_source, "ghostty": args.ghostty_source})
    args.out.write_text(json.dumps(result, indent=2) + "\n")
    print(f"{len(result['members'])} upstream members; transitions and CPUI acceptance remain pending")


if __name__ == "__main__":
    main()
