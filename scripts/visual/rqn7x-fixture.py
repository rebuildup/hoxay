"""Sample rQn7x's pane layout, tabs and workspace state from disposable herdr.

Usage: python3 scripts/visual/rqn7x-fixture.py <empty evidence directory>
The seed and server lifetime helpers can be reused by native capture harnesses.
This executable records a headless fixture observation.
"""
from contextlib import contextmanager
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile
import time

WORKSPACES = (
    ("ui-a", "main", 1, 0, 3),
    ("ui-b", "main", 0, 0, 2),
    ("hoxay-release", "release-0.9.0", 2, 0, 4),
    ("docs-site", "main", 0, 3, 0),
)
TABS = ("dev", "tests", "git", "shell")
PANE_TITLES = ("bun run dev", "cargo test --workspace", "git status")
WINDOWS = sys.platform == "win32"

def command(env, cwd, *argv, timeout=8):
    completed = subprocess.run(argv, cwd=cwd, env=env, check=True, timeout=timeout,
                               capture_output=True, encoding="utf-8")
    return completed.stdout

def git_fixture(root, env, label, branch, ahead, behind, dirty):
    repo = root / label
    repo.mkdir()
    def git(*args):
        return command(env, repo, "git", "-c", "user.name=Pen fixture", "-c",
                       "user.email=fixture@example.invalid", "-c", f"core.hooksPath={root / 'no-hooks'}",
                       "-c", "commit.gpgsign=false", *args).strip()
    git("init", "--quiet", "--initial-branch", branch)
    for index in range(4):
        (repo / f"fixture-{index}.txt").write_text("base\n")
    git("add", ".")
    git("commit", "--quiet", "-m", "Seed fixture")
    upstream = head = git("rev-parse", "HEAD")
    if behind:
        git("checkout", "--quiet", "--detach", head)
        for index in range(behind):
            git("commit", "--quiet", "--allow-empty", "-m", f"Upstream change {index}")
        upstream = git("rev-parse", "HEAD")
        git("checkout", "--quiet", branch)
    for index in range(ahead):
        git("commit", "--quiet", "--allow-empty", "-m", f"Local change {index}")
    git("remote", "add", "origin", str(root / f"{label}-offline-origin.git"))
    git("update-ref", f"refs/remotes/origin/{branch}", upstream)
    git("branch", "--set-upstream-to", f"origin/{branch}", branch)
    for index in range(dirty):
        (repo / f"fixture-{index}.txt").write_text("modified\n")
    actual = (git("branch", "--show-current"),
              *map(int, git("rev-list", "--left-right", "--count", "HEAD...@{upstream}").split()),
              len(git("status", "--porcelain").splitlines()))
    if actual != (branch, ahead, behind, dirty):
        raise RuntimeError(f"{label}: unexpected Git state {actual}")
    return repo

@contextmanager
def isolated_server(root, herdr, env):
    name = "pen-rqn7x"
    socket = root / "config" / "herdr" / "sessions" / name / "herdr.sock"
    if socket.exists() or (not WINDOWS and len(os.fsencode(socket)) >= 104):
        raise RuntimeError(f"unsafe fixture socket {socket}")
    config = root / "fixture.toml"
    shell = shutil.which("powershell.exe") if WINDOWS else "/bin/sh"
    if not shell:
        raise RuntimeError("fixture shell is unavailable")
    config.write_text(f'[terminal]\ndefault_shell = {json.dumps(shell)}\nshell_mode = "non_login"\n')
    env = {**env, "XDG_CONFIG_HOME": str(root / "config"), "XDG_STATE_HOME": str(root / "state"),
           "XDG_CACHE_HOME": str(root / "cache"), "XDG_DATA_HOME": str(root / "data"),
           "HERDR_CONFIG_PATH": str(config), "HERDR_SOCKET_PATH": str(socket),
           "HERDR_SOCKET": str(socket), "HERDR_SESSION": name}
    if WINDOWS:
        env["APPDATA"] = str(root / "roaming")
        env["LOCALAPPDATA"] = str(root / "local")

    def rpc(*args):
        output = command(env, root, herdr, "--session", name, *args)
        if args[:2] in (("pane", "run"), ("pane", "wait-output"), ("pane", "report-agent"), ("server", "stop")):
            return output
        response = json.loads(output)
        if response.get("error") is not None:
            raise RuntimeError(f"fixture RPC {args}: {response['error']}")
        return response

    with (root / "herdr.log").open("wb") as log:
        process_options = {"creationflags": subprocess.CREATE_NO_WINDOW | subprocess.CREATE_NEW_PROCESS_GROUP} if WINDOWS else {"start_new_session": True}
        server = subprocess.Popen([herdr, "--session", name, "server"], cwd=root, env=env,
                                  stdin=subprocess.DEVNULL, stdout=log, stderr=subprocess.STDOUT,
                                  **process_options)
        try:
            deadline = time.monotonic() + 12
            is_fixture_endpoint = socket.is_file if WINDOWS else socket.is_socket
            while not is_fixture_endpoint():
                if server.poll() is not None or time.monotonic() >= deadline:
                    raise RuntimeError("isolated herdr did not create its fixture socket")
                time.sleep(0.06)
            (socket.parent / ".hoxay-live-fixture").touch(exist_ok=False)
            yield rpc, name, socket
        finally:
            if server.poll() is None:
                try:
                    rpc("server", "stop")
                    server.wait(timeout=5)
                except (subprocess.SubprocessError, RuntimeError, ValueError):
                    if server.poll() is None:
                        if WINDOWS:
                            subprocess.run(["taskkill.exe", "/PID", str(server.pid), "/T", "/F"],
                                           capture_output=True, timeout=5, check=True)
                            server.wait(timeout=4)
                        else:
                            os.killpg(server.pid, signal.SIGTERM)
                            try:
                                server.wait(timeout=4)
                            except subprocess.TimeoutExpired:
                                os.killpg(server.pid, signal.SIGKILL)
                                server.wait(timeout=4)
            if socket.exists():
                raise RuntimeError("fixture socket remained after the owned server exited")

def seed(rpc, repos):
    initial = rpc("api", "snapshot")["result"]["snapshot"]
    if initial["workspaces"] or initial["panes"]:
        raise RuntimeError("expected a fresh named fixture")
    workspace = {}
    for label, *_ in WORKSPACES:
        result = rpc("workspace", "create", "--label", label, "--cwd", str(repos[label]), "--no-focus")["result"]
        workspace[label] = (result["workspace"]["workspace_id"], result["root_pane"]["pane_id"])
    active_workspace, left = workspace["ui-a"]
    active = rpc("api", "snapshot")["result"]["snapshot"]
    dev = next(t["tab_id"] for t in active["tabs"] if t["workspace_id"] == active_workspace)
    rpc("tab", "rename", dev, TABS[0])
    right = rpc("pane", "split", left, "--direction", "right", "--ratio", "0.6", "--no-focus")["result"]["pane"]["pane_id"]
    bottom = rpc("pane", "split", right, "--direction", "down", "--ratio", "0.5",
                 "--cwd", str(repos["terminal-clean"]), "--no-focus")["result"]["pane"]["pane_id"]
    for label in TABS[1:]:
        rpc("tab", "create", "--workspace", active_workspace, "--cwd", str(repos["ui-a"]),
            "--label", label, "--no-focus")
    rpc("tab", "focus", dev)
    for pane, title in zip((left, right, bottom), PANE_TITLES):
        rpc("pane", "rename", pane, title)
    messages = ("hoxay fixture: development pane", "hoxay fixture: test pane")
    commands = [f"Write-Output '{message}'" if WINDOWS else f"printf '%s\\n' '{message}'"
                for message in messages] + ["git status"]
    for pane, action in zip((left, right, bottom), commands):
        rpc("pane", "run", pane, action)
    for pane, marker in zip((left, right, bottom), ("development pane", "test pane", "working tree clean")):
        rpc("pane", "wait-output", pane, "--match", marker, "--timeout", "1600")
    for label, provider, state, message in (
        ("ui-a", "claude", "working", "Implementing sidebar fixture"),
        ("ui-b", "claude", "blocked", "Allow 3 edits?"),
        ("hoxay-release", "codex", "idle", "Release checks complete"),
        ("docs-site", "codex", "idle", "Ready"),
    ):
        pane = workspace[label][1]
        if label == "hoxay-release":
            rpc("pane", "report-agent", pane, "--source", "pen-fixture", "--agent", provider,
                "--state", "working", "--seq", "1")
        rpc("pane", "report-agent", pane, "--source", "pen-fixture", "--agent", provider,
            "--state", state, "--message", message, "--seq", "2")
    return active_workspace, dev, (left, right, bottom)

def verify(response, active, dev, pane_ids):
    snap = response["result"]["snapshot"]
    workspaces = [(w["label"], w["agent_status"]) for w in snap["workspaces"]]
    expected = [(label, state) for (label, *_), state in zip(WORKSPACES, ("working","blocked","done","idle"))]
    tabs = [tab["label"] for tab in snap["tabs"] if tab["workspace_id"] == active]
    layout = next(layout for layout in snap["layouts"] if layout["tab_id"] == dev)
    splits = [(split["direction"], round(split["ratio"], 2)) for split in layout["splits"]]
    active_panes = [pane for pane in snap["panes"] if pane["tab_id"] == dev]
    titles = [pane.get("label") or pane.get("title") for pane in active_panes]
    geometry = [pane["pane_id"] for pane in layout["panes"]]
    agents = [(a.get("agent"), a.get("agent_status")) for a in snap["agents"]]
    expected_agents = [("claude", "working"), ("claude", "blocked"), ("codex", "done"), ("codex", "idle")]
    if (sorted(agents) != sorted(expected_agents) or workspaces != expected or tabs != list(TABS) or titles != list(PANE_TITLES) or
        splits != [("right", 0.6), ("down", 0.5)] or geometry != list(pane_ids) or
        snap["focused_workspace_id"] != active or snap["focused_tab_id"] != dev or
        snap["focused_pane_id"] != pane_ids[0] or layout["zoomed"]):
        raise RuntimeError(f"unexpected Pen fixture: {workspaces=}, {tabs=}, {titles=}, {splits=}, {geometry=}, "
                           f"focused_pane={snap['focused_pane_id']}, {agents=}")
    return {"workspaces": workspaces, "agents": agents, "tabs": tabs, "paneTitles": titles, "splits": splits,
            "focusedPane": pane_ids[0], "visiblePanes": list(pane_ids)}

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("--herdr", default="herdr", help="herdr executable or name on PATH")
    args = parser.parse_args()
    output = args.output.resolve()
    if not output.is_dir() or any(output.iterdir()):
        parser.error("provide an existing, empty evidence directory")
    if sys.platform not in ("darwin", "linux", "win32"):
        raise RuntimeError("unsupported fixture platform")
    herdr = shutil.which(args.herdr)
    if not herdr:
        raise RuntimeError("herdr CLI is unavailable")
    herdr = os.path.abspath(herdr)
    env = {k: v for k, v in os.environ.items() if not k.startswith(("HERDR_", "GIT_CONFIG_"))}
    for name in ("GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"):
        env.pop(name, None)
    with tempfile.TemporaryDirectory(dir=None if WINDOWS else "/tmp", prefix="hxpen-") as tmp:
        root = Path(tmp).resolve()
        empty_config = root / "git-config"
        empty_config.touch()
        env.update(GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL=str(empty_config), GIT_TERMINAL_PROMPT="0")
        try:
            repos = {label: git_fixture(root, env, label, branch, ahead, behind, dirty)
                     for label, branch, ahead, behind, dirty in WORKSPACES}
            repos["terminal-clean"] = git_fixture(root, env, "terminal-clean", "main", 0, 0, 0)
            with isolated_server(root, herdr, env) as (rpc, name, endpoint):
                layout = seed(rpc, repos)
                before = rpc("api", "snapshot")
                proof = verify(before, *layout)
                after = rpc("api", "snapshot")
                if before["result"]["snapshot"] != after["result"]["snapshot"]:
                    raise RuntimeError("fixture changed during snapshot verification")
                (output / "snapshot.json").write_text(json.dumps(before, ensure_ascii=False) + "\n", encoding="utf-8")
                proof.update(session=name, captured=False, endpoint="namedPipeMarker" if WINDOWS else "unixSocket",
                             git=[list(row) for row in WORKSPACES],
                             herdr=command(env, root, herdr, "--version").strip(),
                             snapshotFileSha256=hashlib.sha256((output/"snapshot.json").read_bytes()).hexdigest())
        finally:
            if (root / "herdr.log").is_file():
                shutil.copyfile(root / "herdr.log", output / "herdr.log")
    proof["isolatedRuntimeRemoved"] = not root.exists()
    (output / "result.json").write_text(json.dumps(proof, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    print(json.dumps(proof, ensure_ascii=False))

if __name__ == "__main__":
    main()
