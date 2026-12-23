#!/usr/bin/env bun
/**
 * Web story runner (issue #912, program #908).
 *
 * Drives harness/story manifests against the REAL product components
 * through the dev server + story.html mount and headless Chrome over
 * CDP. For every story × case × theme it records a herdr-t3/story-evidence
 * v1 JSON plus PNG captures, evaluates the manifest's expect blocks
 * (text/absent_text/role/geometry) and delivers declared actions.
 *
 *   bun harness/story/run-web.ts [--story ui.button] [--out DIR]
 *     [--inject-fault drop-first-role-node] [--keep-chrome]
 *
 * Requires no herdr session and never touches the live one (the mount
 * renders isolated components only; application-level fixtures arrive
 * with later tickets).
 */
import { existsSync, mkdirSync, readdirSync, statSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { connectCdp, waitFor, type CdpClient } from "./lib_cdp.ts";

const ROOT = join(import.meta.dir, "..", "..", "..");
const STORIES_DIR = join(import.meta.dir, "stories");
const EVIDENCE_DIR = join(import.meta.dir, "evidence", "web");

interface ManifestNode {
  text?: string;
  layout?: string;
  gap?: string;
  align?: string;
  component?: string;
  props?: Record<string, unknown>;
  children?: ManifestNode[];
}
interface ExpectRole {
  role: string;
  label?: string;
  text?: string;
  count?: number;
}
interface Expect {
  text?: string[];
  absent_text?: string[];
  role?: ExpectRole[];
  geometry?: { match: ExpectRole; width?: Bound; height?: Bound }[];
}
interface Bound {
  eq?: number;
  min?: number;
  max?: number;
}
interface Action {
  action: string;
  target?: ExpectRole;
  params?: Record<string, unknown>;
  then?: Expect;
}
interface Case {
  id: string;
  root?: ManifestNode;
  expect?: Expect;
  actions?: Action[];
}
interface Story {
  id: string;
  title?: string;
  level?: string;
  theme?: string[];
  viewport?: { width: number; height: number; scale: number };
  cases: Case[];
}
interface Observed {
  text: string;
  nodes: { role: string; label: string; bounds: { x: number; y: number; w: number; h: number } }[];
}

const args = process.argv.slice(2);
const arg = (name: string) => {
  const i = args.indexOf(`--${name}`);
  return i >= 0 ? args[i + 1] : undefined;
};
const ONLY_STORY = arg("story");
const OUT_DIR = arg("out") ?? EVIDENCE_DIR;
const INJECT_FAULT = arg("inject-fault");
const VITE_PORT = Number(process.env.STORY_VITE_PORT ?? 0) || 5199;
const CDP_PORT = Number(process.env.STORY_CDP_PORT ?? 0) || 9223;

function* storyFiles(dir: string): Generator<string> {
  for (const e of readdirSync(dir)) {
    const p = join(dir, e);
    if (statSync(p).isDirectory()) yield* storyFiles(p);
    else if (e.endsWith(".json")) yield p;
  }
}

async function startVite(): Promise<{ proc: ReturnType<typeof Bun.spawn>; url: string }> {
  const proc = Bun.spawn(["bun", "--bun", "vite", "--port", String(VITE_PORT), "--strictPort", "--host", "127.0.0.1"], {
    cwd: join(ROOT, "web"),
    stdout: "ignore",
    stderr: "inherit",
    // Stories mount isolated components only — the vite /api + /ws
    // proxy must never reach a live bridge, or store-connected
    // components (CommandMenu's useRouteWorkspace → ensureMachine)
    // render ambient session data and the evidence stops being
    // deterministic. HERDR_T3_PORT=1 makes the proxy target refuse
    // connections, so bridge stores stay empty on every run.
    env: { ...process.env, HERDR_T3_PORT: "1" },
  });
  const url = `http://127.0.0.1:${VITE_PORT}`;
  await waitFor(
    async () => {
      try {
        const r = await fetch(`${url}/story.html`);
        return r.ok;
      } catch {
        return false;
      }
    },
    120_000,
    "vite dev server (cold transform included)",
  );
  return { proc, url };
}

function matchNode(n: Observed["nodes"][number], m: ExpectRole): boolean {
  if (m.role && n.role !== m.role) return false;
  if (m.label !== undefined) {
    const l = n.label;
    if (!(l === m.label || l.includes(m.label) || m.label.includes(l))) return false;
  }
  if (m.text && !n.label.includes(m.text)) return false;
  return true;
}

function evalBound(b: Bound | undefined, v: number): boolean {
  if (!b) return true;
  if (b.eq !== undefined && v !== b.eq) return false;
  if (b.min !== undefined && v < b.min) return false;
  if (b.max !== undefined && v > b.max) return false;
  return true;
}

function evaluateExpect(exp: Expect | undefined, obs: Observed): Record<string, unknown> {
  const result: Record<string, unknown> = {};
  if (!exp) return result;
  if (exp.text) {
    result.text = exp.text.map((t) => ({ want: t, ok: obs.text.includes(t) }));
    result.text_ok = (result.text as { ok: boolean }[]).every((r) => r.ok);
  }
  if (exp.absent_text) {
    result.absent_text = exp.absent_text.map((t) => ({ want: t, ok: !obs.text.includes(t) }));
    result.absent_text_ok = (result.absent_text as { ok: boolean }[]).every((r) => r.ok);
  }
  if (exp.role) {
    result.role = exp.role.map((r) => {
      const hits = obs.nodes.filter((n) => matchNode(n, r));
      const ok = r.count !== undefined ? hits.length === r.count : hits.length >= 1;
      return { ...r, matched: hits.length, ok };
    });
    result.role_ok = (result.role as { ok: boolean }[]).every((r) => r.ok);
  }
  if (exp.geometry) {
    result.geometry = exp.geometry.map((g) => {
      const hits = obs.nodes.filter((n) => matchNode(n, g.match));
      const ok =
        hits.length >= 1 &&
        hits.every(
          (n) =>
            evalBound(g.width, n.bounds.w) && evalBound(g.height, n.bounds.h),
        );
      return { match: g.match, matched: hits.length, ok };
    });
    result.geometry_ok = (result.geometry as { ok: boolean }[]).every((r) => r.ok);
  }
  return result;
}

function verdict(expectResult: Record<string, unknown>): "PASS" | "FAIL" {
  const keys = Object.keys(expectResult).filter((k) => k.endsWith("_ok"));
  if (keys.length === 0) return "PASS";
  return keys.every((k) => expectResult[k] === true) ? "PASS" : "FAIL";
}

async function run() {
  const vite = await startVite();
  const profile = join(tmpdir(), `hoxay-story-cdp-${process.pid}`);
  const cdp: CdpClient = await connectCdp({ port: CDP_PORT, profileDir: profile });
  // Case isolation: components persist UI settings in localStorage
  // (e.g. PaneCopyDialog pattern fields via setTerminalSettings), and
  // manifest `type` actions legitimately mutate them. Without a reset,
  // state leaks from a case into later cases/themes — the CPUI leg
  // mounts every case fresh, so the Web leg must match.
  await cdp.addInitScript(
    "try{localStorage.clear()}catch(e){}try{sessionStorage.clear()}catch(e){}",
  );
  mkdirSync(OUT_DIR, { recursive: true });

  const stories: Story[] = [];
  for (const f of storyFiles(STORIES_DIR)) {
    const s = JSON.parse(await Bun.file(f).text()) as Story;
    if (!ONLY_STORY || s.id === ONLY_STORY) stories.push(s);
  }
  if (stories.length === 0) throw new Error(`no stories matched ${ONLY_STORY ?? "*"}`);

  const gitSha = Bun.spawnSync(["git", "rev-parse", "--short", "HEAD"], { cwd: ROOT })
    .stdout.toString()
    .trim();

  let pass = 0;
  let failCount = 0;
  const results: Record<string, unknown>[] = [];

  try {
    for (const story of stories) {
      const themes = story.theme ?? ["dark", "light"];
      const vp = story.viewport ?? { width: 1440, height: 900, scale: 2 };
      for (const c of story.cases) {
        for (const theme of themes) {
          const tag = `${story.id}__${c.id}__${theme}`;
          const pngBase = join(OUT_DIR, `${tag}.png`);
          const jsonPath = join(OUT_DIR, `${tag}.json`);

          await cdp.setViewport(vp.width, vp.height, vp.scale);
          await cdp.navigate(
            `${vite.url}/story.html?story=${encodeURIComponent(story.id)}&case=${encodeURIComponent(c.id)}&theme=${theme}`,
          );
          await waitFor(
            async () =>
              (await cdp.evaluate(`window.__storyRunner?.ready === true`)) === true,
            20_000,
            `story ready ${tag}`,
          );

          if (INJECT_FAULT === "drop-first-role-node") {
            // Self-proof fault: remove the first element matching the
            // first declared role expectation before observing. The
            // structure/text axes must then FAIL.
            const firstRole = c.expect?.role?.[0];
            if (firstRole) {
              await cdp.evaluate(
                `window.__storyRunner.drop(${JSON.stringify(firstRole)})`,
              );
            }
          } else if (INJECT_FAULT === "drop-first-asset") {
            await cdp.evaluate(`window.__storyRunner.dropAsset()`);
          } else if (INJECT_FAULT === "inflate-first-node") {
            const firstRole = c.expect?.role?.[0] ?? { role: "button" };
            await cdp.evaluate(
              `window.__storyRunner.inflate(${JSON.stringify(firstRole)})`,
            );
          }

          // Freeze infinite animations and let finite enter transitions
          // finish before capture so PNGs and bounds reflect the settled
          // layout, not a random animation phase.
          await cdp.evaluate(`window.__storyRunner.settle?.()`);
          const shot1 = await cdp.screenshot();
          writeFileSync(pngBase, shot1);
          const obs = (await cdp.evaluate(`window.__storyRunner.observe()`)) as Observed;
          const expectResult = evaluateExpect(c.expect, obs);
          // Perf probe before actions, matching the CPUI runner which
          // times ctx.frame on the freshly mounted story.
          const perf = (await cdp.evaluate(`window.__storyRunner.perf()`)) as {
            frame_ms: number;
            method: string;
            raf_median_ms: number;
          };

          const actionResults: Record<string, unknown>[] = [];
          for (const a of c.actions ?? []) {
            const r = INJECT_FAULT === "drop-first-action"
              ? { ok: false, matched: 0 }
              : ((await cdp.evaluate(
                  `window.__storyRunner.act(${JSON.stringify(a.action)}, ${JSON.stringify(a.target ?? null)}, ${JSON.stringify(a.params ?? {})})`,
                )) as { ok: boolean; matched: number });
            let post: Record<string, unknown> | undefined;
            let postShot: string | undefined;
            if (a.then) {
              const obs2 = (await cdp.evaluate(`window.__storyRunner.observe()`)) as Observed;
              post = evaluateExpect(a.then, obs2);
              const shot2 = await cdp.screenshot();
              postShot = `${tag}__post-${actionResults.length}.png`;
              writeFileSync(join(OUT_DIR, postShot), shot2);
            }
            actionResults.push({
              action: a.action,
              target: a.target ?? null,
              delivered: r.ok && r.matched > 0,
              matched: r.matched,
              then: post,
              then_ok: post ? verdict(post) : undefined,
              capture: postShot,
            });
          }

          const actionsOk = actionResults.every((a) => a.delivered !== false && a.then_ok !== "FAIL");
          const v = verdict(expectResult);
          const final = v === "FAIL" || !actionsOk ? "FAIL" : "PASS";
          if (final === "PASS") pass++;
          else failCount++;

          const record = {
            format: "herdr-t3/story-evidence",
            version: 1,
            adapter: "web",
            story: story.id,
            level: story.level ?? null,
            case: c.id,
            theme,
            viewport: vp,
            git_sha: gitSha,
            inject_fault: INJECT_FAULT ?? null,
            verdict: final,
            expect: expectResult,
            actions: actionResults,
            observed: {
              text: obs.text,
              text_chars: obs.text.length,
              node_count: obs.nodes.length,
              nodes: obs.nodes,
            },
            tokens: (await cdp.evaluate(`window.__storyRunner.tokens()`)) as Record<string, string>,
            assets: (await cdp.evaluate(`window.__storyRunner.assets()`)) as { icon: number; svg: number; img: number },
            perf,
            captures: { initial: `${tag}.png` },
          };
          writeFileSync(jsonPath, JSON.stringify(record, null, 2) + "\n");
          results.push({ tag, verdict: final });
          console.log(`${final === "PASS" ? "PASS" : "FAIL"} ${tag}`);
        }
      }
    }
  } finally {
    cdp.close();
    vite.proc.kill();
  }

  console.log(`\n${pass} PASS, ${failCount} FAIL (${results.length} runs) -> ${OUT_DIR}`);
  if (failCount > 0) process.exit(1);
}

if (existsSync(STORIES_DIR)) {
  run().catch((e) => {
    console.error(e);
    process.exit(1);
  });
} else {
  console.error(`stories dir missing: ${STORIES_DIR}`);
  process.exit(1);
}
