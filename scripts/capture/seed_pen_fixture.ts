#!/usr/bin/env bun
/*
 * seed-pen-fixture.ts — deterministic canonical shell fixture for the
 * L1b Pen-verdict evidence program (#1474, contract
 * docs/migration/cpui/l1b-acceptance.md C3).
 *
 * Builds the herdr session state the Pen `Pages` frame `rQn7x`
 * depicts: four labeled workspaces (ui-a active on tab "dev" with a
 * 3-pane L layout and three more tabs, ui-b, hoxay-release,
 * docs-site) and an agent dock matching the Pen shelf census —
 * Attention 1, Done 3, Working 1, Idle 5, Settled 1.
 *
 * Every shelf state is staged through herdr's own agent-state
 * channel (`pane report-agent`), the same interface real agent
 * integrations use. Reported states are authoritative and need no
 * agent process, so fixture panes keep their scrollback content and
 * the session digest stays stable (no spinners, no auth, no credits):
 *   - working/idle/blocked: a single report.
 *   - done: report working then idle while the pane is unseen —
 *     herdr records the completion, matching real-agent semantics.
 *   - blocked carries `--message "Allow 3 edits?"` so the expanded
 *     attention row shows the Pen prompt text.
 * The settled shelf comes from the `rebuildup.inbox` plugin's
 * organize map (ADR-0011): the seed runs the plugin CLI's `settle`
 * command on a fourth done pane, exactly what the shelf's settle
 * action does in production. The plugin must be installed and
 * enabled for the session (it is user-level herdr config).
 *
 * Usage:
 *   bun scripts/capture/seed-pen-fixture.ts [session]
 *     session default: ht3pen
 *   env HERDR_SOCKET: reuse a running session socket (must resolve
 *     under sessions/<session>/); otherwise the script starts
 *     `herdr --session <session> server` and waits for the socket.
 *
 * Output: JSON summary on stdout ({session, workspaces, agents}) —
 * the capture driver records it beside the fixture digest.
 *
 * Determinism notes:
 *   - workspace/pane/tab ids are server-assigned; labels match the
 *     Pen rows (ui-a, ui-b, hoxay-release, docs-site; tabs
 *     dev/tests/git/shell).
 *   - reported agents have no process name; the dock keys rows by
 *     machine:pane and falls back to the agent kind for display.
 *   - shelf composition mirrors rQn7x: attention 1 (ui-b), done 3
 *     + settled 1 (hoxay-release), working 1 (ui-a/dev pane 1),
 *     idle 5 (docs-site, generic-kind agents). Agent kinds mirror
 *     the Pen workspace-row marks: claude on ui-a/ui-b, codex +
 *     claude on hoxay-release, generic on docs-site.
 *   - the settled mark lives in the inbox plugin's state file, which
 *     resolves under XDG_STATE_HOME. The seed writes it into the
 *     fixture state dir (.tmp/pen-fixture/xdg-state) and the capture
 *     must run with CPUI_XDG_STATE_HOME pointed at the same dir —
 *     cpui.sh's default mktemp isolation would hide the mark.
 */
import { spawn, spawnSync } from "node:child_process";
import { appendFileSync, existsSync, mkdirSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const SESSION = process.argv[2] ?? "ht3pen";
// Persistent XDG state dir shared with the capture leg
// (CPUI_XDG_STATE_HOME): the inbox plugin resolves its organize
// state file under $XDG_STATE_HOME/herdr/plugins/, so settle marks
// must be written where the captured app will read them.
const STATE_DIR =
  process.env.PEN_FIXTURE_STATE_DIR ??
  fileURLToPath(new URL("../../.tmp/pen-fixture/xdg-state", import.meta.url));
const HERDR = process.env.HERDR_BIN_PATH ?? "herdr";
const GIT = process.env.GIT_BIN_PATH ?? "git";
const SOCK =
  process.env.HERDR_SOCKET ??
  join(homedir(), ".config", "herdr", "sessions", SESSION, "herdr.sock");
const RUN_ID = Date.now().toString(36).slice(-5);
const WORK_LABELS = ["ui-a", "ui-b", "hoxay-release", "docs-site"];
const UIA_TABS = ["dev", "tests", "git", "shell"];
// rQn7x dock census: attention 1, done 3, working 1, idle 5,
// settled 1. Shelf header icons take the first three entries' agent
// kinds WITH repeats (Pen done = codex×3, idle = claude/codex/claude),
// while workspace-row marks dedupe to distinct kinds. Mirroring both:
// hoxay-release carries codex done×3 + settled codex + idle
// claude/codex/claude (row marks → codex+claude), docs-site carries
// two generic idle agents (row mark → generic). The fourth done agent
// is settled through the inbox plugin after staging.
const SHELF_PLAN: Record<
  string,
  { ws: number; kind: string; pane?: number; settle?: boolean }[]
> = {
  attention: [{ ws: 1, kind: "claude" }],
  done: [
    { ws: 2, kind: "codex" },
    { ws: 2, kind: "codex" },
    { ws: 2, kind: "codex" },
    { ws: 2, kind: "codex", settle: true },
  ],
  working: [{ ws: 0, kind: "claude", pane: 0 }],
  // Idle shelf marks read the section's first three entries, and
  // compare_agents sorts by state seq DESC — i.e. reverse staging
  // order. Stage the two hermes agents first so the displayed order
  // is claude/codex/claude, matching the Pen shelf-idle overrides.
  idle: [
    // "generic" is not a report-agent label — herdr rejects it and the
    // pane falls back to detection (unknown). "hermes" normalizes to
    // the same Bot mark the Pen "generic" slot renders.
    { ws: 3, kind: "hermes", pane: 0 },
    { ws: 3, kind: "hermes", pane: 1 },
    { ws: 2, kind: "claude", pane: 4 },
    { ws: 2, kind: "codex", pane: 5 },
    { ws: 2, kind: "claude", pane: 6 },
  ],
};

interface PaneInfo {
  pane_id?: string;
  workspace_id?: string;
  tab_id?: string;
  scroll?: {
    max_offset_from_bottom?: number;
    viewport_rows?: number;
  };
}

interface TabInfo {
  tab_id?: string;
  label?: string;
}

interface WorkspaceRef {
  workspace_id?: string;
}

interface PanesResult {
  result?: { panes?: PaneInfo[] };
}

interface TabsResult {
  result?: { tabs?: TabInfo[] };
}

interface PaneResult {
  result?: { pane?: PaneInfo };
}

interface WorkspaceCreateResult {
  result?: { workspace?: WorkspaceRef; root_pane?: PaneInfo };
}

interface WorkspaceListResult {
  result?: { workspaces?: WorkspaceRef[] };
}

function herdr(args: string[], timeoutMs = 120_000): string {
  const res = spawnSync(HERDR, ["--session", SESSION, ...args], {
    env: { ...process.env, HERDR_SOCKET: SOCK },
    encoding: "utf8",
    timeout: timeoutMs,
  });
  if (res.error) throw res.error;
  if (res.status !== 0) {
    throw new Error(`herdr ${args.join(" ")} exited ${res.status}: ${res.stderr?.trim()}`);
  }
  return res.stdout;
}

function herdrJson<T>(args: string[]): T {
  return JSON.parse(herdr(args)) as T;
}

function sleep(ms: number): Promise<void> {
  return new Promise((r) => setTimeout(r, ms));
}

async function waitFor<T>(
  fn: () => T,
  ok: (v: T) => boolean,
  timeoutMs: number,
  label: string,
): Promise<T> {
  const deadline = Date.now() + timeoutMs;
  for (;;) {
    const v = fn();
    if (ok(v)) return v;
    if (Date.now() > deadline) throw new Error(`timeout waiting for ${label}`);
    await sleep(500);
  }
}

function panesOf(workspaceId: string): string[] {
  const res = herdrJson<PanesResult>(["pane", "list", "--workspace", workspaceId]);
  return (res.result?.panes ?? [])
    .filter((p) => p.workspace_id === workspaceId)
    .map((p) => p.pane_id ?? "")
    .filter(Boolean);
}

function tabsOf(workspaceId: string): TabInfo[] {
  const res = herdrJson<TabsResult>(["tab", "list", "--workspace", workspaceId]);
  return res.result?.tabs ?? [];
}

function paneInfo(paneId: string): PaneInfo | undefined {
  return herdrJson<PaneResult>(["pane", "get", paneId]).result?.pane;
}

function createWorkspace(label: string, cwd?: string): { id: string; pane: string } {
  const res = herdrJson<WorkspaceCreateResult>([
    "workspace", "create", "--label", label, "--no-focus",
    ...(cwd ? ["--cwd", cwd] : []),
  ]);
  const id = res.result?.workspace?.workspace_id;
  const pane = res.result?.root_pane?.pane_id;
  if (!id || !pane) throw new Error(`workspace create ${label} returned no ids`);
  return { id, pane };
}

function splitPane(pane: string, direction: "right" | "down"): void {
  herdr(["pane", "split", pane, "--direction", direction]);
}

// --- fixture git repos ---------------------------------------------------
// Pen rQn7x workspace rows carry branch + ahead/behind/dirty counts
// (ui-a main ↑1 →0 ±3, ui-b main 0/0 ±2, hoxay-release
// release-0.9.0 ↑2 →0 ±4, docs-site main ↑0 ↓3 ±0). Each workspace
// gets a real repo under .tmp/pen-fixture/repos/<label> with an
// origin/* ref fabricated via update-ref (no network).
interface GitSpec {
  branch: string;
  ahead: number;
  behind: number;
  dirty: number;
}

const GIT_SPEC: GitSpec[] = [
  { branch: "main", ahead: 1, behind: 0, dirty: 3 },
  { branch: "main", ahead: 0, behind: 0, dirty: 2 },
  { branch: "release-0.9.0", ahead: 2, behind: 0, dirty: 4 },
  { branch: "main", ahead: 0, behind: 3, dirty: 0 },
];

const REPO_ROOT = join(
  import.meta.dir, "..", "..", ".tmp", "pen-fixture", "repos",
);

// Fixture repos are throwaway seed data, not project commits: a global
// core.hooksPath (e.g. guard's hook shim) must not gate them — on hosts
// where the hook's tools resolve through untrusted shims it fails the
// commit outright. Point hooksPath at an empty dir for every git call.
const EMPTY_HOOKS = join(tmpdir(), `pen-fixture-hooks-${process.pid}`);
mkdirSync(EMPTY_HOOKS, { recursive: true });

function git(dir: string, args: string[]): string {
  const res = spawnSync(GIT, ["-c", `core.hooksPath=${EMPTY_HOOKS}`, "-C", dir, ...args], {
    env: {
      ...process.env,
      GIT_AUTHOR_NAME: "pen-fixture",
      GIT_AUTHOR_EMAIL: "pen-fixture@localhost",
      GIT_COMMITTER_NAME: "pen-fixture",
      GIT_COMMITTER_EMAIL: "pen-fixture@localhost",
    },
    encoding: "utf8",
  });
  if (res.status !== 0) {
    throw new Error(`git ${args.join(" ")} in ${dir}: ${res.stderr?.trim()}`);
  }
  return res.stdout.trim();
}

function commitPaths(dir: string, paths: string[], msg: string): string {
  git(dir, ["add", ...paths]);
  git(dir, ["commit", "-qm", msg]);
  return git(dir, ["rev-parse", "HEAD"]);
}

/**
 * Build a repo whose HEAD vs refs/remotes/origin/<branch> yields the
 * spec. Commit 1 carries f0 plus every dirty-decoy file (so later
 * edits stay uncommitted and never move the ahead/behind count);
 * commits 2..N carry f1..fN-1.
 */
function makeRepo(label: string, spec: GitSpec): string {
  const dir = join(REPO_ROOT, label);
  rmSync(dir, { recursive: true, force: true });
  mkdirSync(dir, { recursive: true });
  git(dir, ["init", "-qb", spec.branch]);
  const total = Math.max(spec.ahead, spec.behind) + 1;
  const decoys = Array.from({ length: spec.dirty }, (_, d) => `d${d}.txt`);
  for (const d of decoys) writeFileSync(join(dir, d), `${label}-${d}\n`);
  const shas: string[] = [];
  for (let i = 0; i < total; i++) {
    writeFileSync(join(dir, `f${i}.txt`), `${label}-${i}\n`);
    const paths = i === 0 ? [`f${i}.txt`, ...decoys] : [`f${i}.txt`];
    shas.push(commitPaths(dir, paths, `seed ${label} ${i}`));
  }
  if (spec.ahead > 0) {
    // origin at the base commit, HEAD `ahead` commits later.
    git(dir, ["update-ref", `refs/remotes/origin/${spec.branch}`, shas[0]]);
  } else {
    // Local back at the base commit, origin `behind` commits ahead.
    git(dir, ["reset", "-q", "--hard", shas[0]]);
    git(dir, ["update-ref", `refs/remotes/origin/${spec.branch}`, shas[total - 1]]);
  }
  // A named remote must exist for git to report ahead/behind; a
  // self-referential path is enough (no fetch ever runs).
  git(dir, ["remote", "add", "origin", dir]);
  git(dir, ["config", `branch.${spec.branch}.remote`, "origin"]);
  git(dir, ["config", `branch.${spec.branch}.merge`, `refs/heads/${spec.branch}`]);
  for (const d of decoys) appendFileSync(join(dir, d), `dirty\n`);
  return dir;
}

// Fill each pane's viewport exactly: content beyond viewport_rows
// creates scrollback, which paints the pane scrollbar (issue #1398) —
// chrome the Pen frame does not depict. `pane run` adds ~5 lines of
// command/prompt overhead on top of the emitted count, so `rows - 8`
// keeps total content inside the viewport with margin.
function scrollback(pane: string, tag: string, title?: string): void {
  const rows = paneInfo(pane)?.scroll?.viewport_rows ?? 30;
  const lines = Math.max(4, rows - 8);
  // `title` publishes an OSC-2 window title — the same channel a real
  // CLI sets — so the pane header shows the command name like the Pen
  // frame ("bun run dev") instead of falling back to the pane id.
  const titleCmd = title ? `printf "\\033]2;${title}\\007"; ` : "";
  herdr([
    "pane",
    "run",
    pane,
    `sh -c '${titleCmd}echo ${tag}-TOP; i=1; while [ $i -le ${lines} ]; do echo ${tag}-$i; i=$((i+1)); done; exec cat'`,
  ]);
}

async function waitScrollback(): Promise<void> {
  // The run is fire-and-forget; the capture's ready-file gate waits for
  // the first terminal paint, so a short settle is enough here.
  await sleep(1_200);
}

function reportAgent(
  pane: string,
  kind: string,
  state: "idle" | "working" | "blocked",
  message?: string,
): void {
  herdr([
    "pane", "report-agent", pane,
    "--source", "seed-pen-fixture",
    "--agent", kind,
    "--state", state,
    ...(message ? ["--message", message] : []),
  ]);
}

/** Done = working→idle while unseen; herdr records the completion. */
async function stageDone(pane: string, kind: string): Promise<void> {
  reportAgent(pane, kind, "working");
  await sleep(800);
  reportAgent(pane, kind, "idle");
}

// --- inbox plugin (settled shelf) ---------------------------------------
// The `rebuildup.inbox` plugin owns settle/snooze/restore state
// (ADR-0011). Its CLI accepts an explicit pane id and --socket; the
// checkout lives under the herdr plugins dir, versioned by install.
function inboxPluginDir(): string {
  // Plugin checkouts live under <herdr config dir>/plugins — on Windows
  // that is %APPDATA%\herdr (HERDR_CONFIG_PATH's parent), on Unix
  // ~/.config/herdr. Check both so the seed runs on either host.
  const roots = [
    ...(process.env.HERDR_CONFIG_PATH
      ? [join(dirname(process.env.HERDR_CONFIG_PATH), "plugins", "github-installations")]
      : []),
    join(homedir(), ".config", "herdr", "plugins", "github-installations"),
    ...(process.env.APPDATA
      ? [join(process.env.APPDATA, "herdr", "plugins", "github-installations")]
      : []),
  ];
  const candidates: string[] = [];
  for (const root of roots) {
    if (!existsSync(root)) continue;
    for (const inst of readdirSync(root)) {
      if (!inst.startsWith("rebuildup.inbox-")) continue;
      const instDir = join(root, inst);
      for (const rev of readdirSync(instDir)) {
        const p = join(instDir, rev, "checkout", "plugins", "inbox");
        // Two shipped layouts: the TypeScript CLI (src/cli.ts, run via
        // bun) and the native binary (bin/inbox[.exe], ADR-0035) used on
        // Windows installs.
        if (
          existsSync(join(p, "src", "cli.ts")) ||
          existsSync(join(p, "bin", "inbox.exe")) ||
          existsSync(join(p, "bin", "inbox"))
        ) {
          candidates.push(p);
        }
      }
    }
  }
  if (candidates.length === 0) {
    throw new Error("rebuildup.inbox plugin checkout not found");
  }
  // Newest install dir wins (revision dirs sort lexically by port).
  candidates.sort();
  return candidates[candidates.length - 1];
}

function inboxSettle(pane: string): void {
  const dir = inboxPluginDir();
  const tsCli = join(dir, "src", "cli.ts");
  const nativeBin = ["inbox.exe", "inbox"].find((b) =>
    existsSync(join(dir, "bin", b)),
  );
  const env = {
    ...process.env,
    XDG_STATE_HOME: STATE_DIR,
    HERDR_SOCKET_PATH: SOCK,
  };
  const [cmd, args] = existsSync(tsCli)
    ? [process.env.BUN_BIN_PATH ?? "bun", ["run", tsCli, "settle", pane, "--socket", SOCK]]
    : [join(dir, "bin", nativeBin!), ["settle", pane, "--session", SESSION]];
  const res = spawnSync(cmd, args, {
    cwd: dir,
    encoding: "utf8",
    timeout: 60_000,
    env,
  });
  if (res.error) throw res.error;
  if (res.status !== 0) {
    throw new Error(
      `inbox settle ${pane} exited ${res.status}: ${res.stderr?.trim()}`,
    );
  }
}

async function main(): Promise<void> {
  // Session server: reuse a live socket or start one (same pattern as
  // capture/cpui.sh — the server is a foreground process). The
  // server env must not leak the caller's herdr session context:
  // plugin subprocesses (inbox settle/list) resolve their socket
  // from HERDR_SOCKET_PATH, so an inherited live-session value makes
  // plugin_call hit the wrong session (#1474 rQn7x forensics).
  if (!existsSync(SOCK)) {
    const env = { ...process.env };
    for (const key of Object.keys(env)) {
      if (key.startsWith("HERDR_") && key !== "HERDR_BIN_PATH") delete env[key];
    }
    const server = spawn(HERDR, ["--session", SESSION, "server"], {
      detached: true,
      stdio: "ignore",
      env,
    });
    server.unref();
  }
  await waitFor(
    () => existsSync(SOCK),
    Boolean,
    30_000,
    `herdr session socket ${SOCK}`,
  );

  // Deterministic re-seed: close every existing workspace first.
  const listed = herdrJson<WorkspaceListResult>(["workspace", "list"]);
  for (const w of listed.result?.workspaces ?? []) {
    if (w.workspace_id) herdr(["workspace", "close", w.workspace_id]);
  }

  // --- workspaces -------------------------------------------------------
  // Pane budgets follow SHELF_PLAN: ui-a dev tab needs 3 panes (L
  // layout, pane 1 = working agent) + 3 single-pane tabs; ui-b 1
  // (attention); hoxay-release 7 (done×3 + settled + idle×3);
  // docs-site 2 (generic idle).
  // Fixture git repos carry the Pen row branch/ahead/behind/dirty
  // counts; workspaces are created inside them via --cwd.
  const repoDirs = WORK_LABELS.map((label, i) =>
    makeRepo(label, GIT_SPEC[i]),
  );
  const uiA = createWorkspace(WORK_LABELS[0], repoDirs[0]);
  const uiB = createWorkspace(WORK_LABELS[1], repoDirs[1]);
  const hox = createWorkspace(WORK_LABELS[2], repoDirs[2]);
  const docs = createWorkspace(WORK_LABELS[3], repoDirs[3]);
  const ws = [uiA, uiB, hox, docs];

  // ui-a/dev: rename the first tab, then build the L layout —
  // root pane left (full height, hosts the working agent), right
  // column split top/bottom.
  const devTab = tabsOf(uiA.id)[0]?.tab_id;
  if (devTab) herdr(["tab", "rename", devTab, UIA_TABS[0]]);
  // Pen pane grid: left pane 696 vs right column 464 of ~1160 → 0.6.
  herdr(["pane", "split", uiA.pane, "--direction", "right", "--ratio", "0.6"]);
  const aPanes = panesOf(uiA.id);
  const aRight = aPanes.find((p) => p !== uiA.pane) ?? "";
  if (aRight) splitPane(aRight, "down");
  // Three more single-pane tabs: tests, git, shell. ui-b gets the same
  // tab labels (its first tab keeps the default workspace-name label):
  // Pen B1BIYI's tab strip reads ui-b/tests/git/shell.
  for (const label of UIA_TABS.slice(1)) {
    herdr(["tab", "create", "--workspace", uiA.id, "--label", label]);
    herdr(["tab", "create", "--workspace", uiB.id, "--label", label]);
  }

  // ui-b: single pane (attention agent).
  // hoxay-release: 7 panes — 3 visible done agents + 1 settled +
  // 3 idle agents carrying the Pen idle-shelf icon kinds.
  splitPane(hox.pane, "right");
  const hoxPanes = panesOf(hox.id);
  const hoxRight = hoxPanes.find((p) => p !== hox.pane) ?? "";
  if (hoxRight) splitPane(hoxRight, "down");
  const hoxExtra = panesOf(hox.id).find(
    (p) => ![hox.pane, hoxRight].includes(p),
  );
  if (hoxExtra) splitPane(hoxExtra, "right");
  // Three more splits reach 7 panes; only the count matters — this
  // workspace is never the captured canvas.
  for (const p of panesOf(hox.id).slice(0, 3)) {
    if (panesOf(hox.id).length >= 7) break;
    splitPane(p, "right");
  }
  // docs-site: 2 panes for the generic idle agents.
  splitPane(docs.pane, "right");

  // --- terminal content -------------------------------------------------
  // Scrollback only on ui-a's visible dev-tab panes. The working
  // agent shares pane 1 with scrollback — report-agent does not
  // need a shell prompt, so the pane keeps its terminal content
  // while carrying the agent status glyph (matching the Pen pane).
  const uiADevPanes = panesOf(uiA.id).filter(
    (p) => paneInfo(p)?.tab_id === devTab,
  );
  // Pen pane titles are the running command names (pane · 1 "bun run
  // dev", · 2 "cargo test --workspace", · 3 "git status").
  const PANE_TITLES = ["bun run dev", "cargo test --workspace", "git status"];
  for (const [i, p] of uiADevPanes.entries()) {
    scrollback(p, `ui-a-p${i + 1}`, PANE_TITLES[i]);
  }
  await Promise.all(uiADevPanes.map(() => waitScrollback()));

  // --- agents ------------------------------------------------------------
  // Stage every shelf state via `pane report-agent`. Reported states
  // are authoritative; done additionally requires the working→idle
  // transition on an unseen pane. The working agent lives on ui-a's
  // root pane (the left pane of the dev-tab L layout).
  const staged: Record<string, { pane: string; kind: string; shelf: string; status?: string }> = {};
  const allPanes: Record<string, string[]> = {
    "0": [uiA.pane, ...uiADevPanes.filter((p) => p !== uiA.pane)],
    "1": panesOf(uiB.id),
    "2": panesOf(hox.id),
    "3": panesOf(docs.id),
  };

  for (const [shelf, entries] of Object.entries(SHELF_PLAN)) {
    for (const [i, e] of entries.entries()) {
      const pane = allPanes[String(e.ws)]?.[e.pane ?? i];
      if (!pane) {
        console.error(`seed: no pane for ${shelf}[${i}] ws${e.ws}`);
        continue;
      }
      const key = `${shelf}-${i}`;
      if (shelf === "done") {
        await stageDone(pane, e.kind);
        if (e.settle) {
          // Fourth done agent → Settled shelf via the inbox plugin's
          // own organize channel (same write the shelf action uses).
          inboxSettle(pane);
          staged[key] = { pane, kind: e.kind, shelf: "settled", status: "done" };
        } else {
          staged[key] = { pane, kind: e.kind, shelf, status: "done" };
        }
      } else if (shelf === "attention") {
        reportAgent(pane, e.kind, "blocked", "Allow 3 edits?");
        // The expanded row's prompt line reads pane.terminal_title_stripped
        // (agent_work_target); `pane rename` only sets the label. A real
        // blocked agent publishes its prompt as the terminal title over
        // OSC — stage the same channel from the pane's own shell.
        herdr(["pane", "rename", pane, "Allow 3 edits?"]);
        herdr([
          "pane", "send-text", pane,
          "printf '\\033]2;Allow 3 edits?\\007'",
        ]);
        herdr(["pane", "send-keys", pane, "Enter"]);
        await sleep(300);
        staged[key] = { pane, kind: e.kind, shelf, status: "blocked" };
      } else {
        reportAgent(pane, e.kind, shelf === "working" ? "working" : "idle");
        staged[key] = { pane, kind: e.kind, shelf, status: shelf };
      }
    }
  }

  // Active workspace for the capture: default ui-a (the canonical
  // dev-tab view used by rQn7x); PEN_FOCUS_WS overrides the label for
  // frames that depict another workspace (B1BIYI shows ui-b). Done
  // staging already happened on unseen panes, so the final focus
  // cannot flip their status.
  const focusLabel = process.env.PEN_FOCUS_WS ?? WORK_LABELS[0];
  const focusId =
    ({ [WORK_LABELS[0]]: uiA.id, [WORK_LABELS[1]]: uiB.id,
       [WORK_LABELS[2]]: hox.id, [WORK_LABELS[3]]: docs.id } as Record<string, string>)[focusLabel] ??
    uiA.id;
  herdr(["workspace", "focus", focusId]);

  const summary = {
    session: SESSION,
    socket: SOCK,
    runId: RUN_ID,
    stateSource: "pane report-agent",
    workspaces: ws.map((w, i) => ({
      label: WORK_LABELS[i],
      id: w.id,
      panes: panesOf(w.id),
    })),
    uiATabLabels: UIA_TABS,
    stagedAgents: staged,
  };
  console.log(JSON.stringify(summary, null, 2));
}

await main();
