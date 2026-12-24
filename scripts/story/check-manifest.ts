#!/usr/bin/env bun
/**
 * Story manifest validator (issue #911, program #908). Checks the
 * herdr-t3/story-manifest v1 contract documented in
 * docs/migration/story/contract.md: format/version, unique ids, real
 * product component references under src/, closed node/action/expect
 * vocabularies, fixture/theme/viewport declarations.
 */
import { existsSync, readFileSync, readdirSync, statSync } from "node:fs";
import { join } from "node:path";

const ROOT = join(import.meta.dir, "../..");
const STORIES_DIR = join(ROOT, "quality/harness/story/stories");

const LEVELS = new Set(["primitive", "component", "surface", "application"]);
const LAYOUTS = new Set(["row", "column"]);
const ALIGN = new Set(["start", "center", "end", "baseline"]);
const SPACING = new Set(["none", "xs", "sm", "md", "lg", "xl"]);
const ACTIONS = new Set(["click", "hover", "type", "key", "scroll"]);
const THEMES = new Set(["light", "dark"]);
// Same fixture names as quality/harness/ui scenarios (scripts/electron/ui.sh
// seeds them); named fixtures are application-level only in v1.
const FIXTURES = new Set([
  "empty",
  "single-workspace",
  "two-workspaces-two-panes",
  "two-workspaces-with-scrollback",
  "goto-picker",
  "default-settings",
]);

interface Node {
  text?: string;
  layout?: string;
  gap?: string;
  align?: string;
  component?: string;
  props?: Record<string, unknown>;
  children?: Node[];
}
interface Match {
  role?: string;
  label?: string;
  text?: string;
}
interface Expect {
  text?: string[];
  absent_text?: string[];
  role?: ({ role: string } & Match & { count?: number })[];
  geometry?: ({ match: Match } & Record<string, unknown>)[];
}
interface Action {
  action?: string;
  target?: Match;
  params?: Record<string, unknown>;
  then?: Expect;
}
interface Case {
  id?: string;
  root?: Node;
  expect?: Expect;
  actions?: Action[];
}
interface Story {
  format?: string;
  version?: number;
  id?: string;
  title?: string;
  level?: string;
  component?: string;
  fixture?: string;
  theme?: string[];
  viewport?: { width?: number; height?: number; scale?: number };
  cases?: Case[];
}

const errors: string[] = [];
const fail = (msg: string) => errors.push(msg);

function* storyFiles(dir: string): Generator<string> {
  for (const e of readdirSync(dir)) {
    const p = join(dir, e);
    if (statSync(p).isDirectory()) yield* storyFiles(p);
    else if (e.endsWith(".json")) yield p;
  }
}

function checkComponentRef(ref: string | undefined, where: string) {
  if (typeof ref !== "string" || !ref.includes("#")) {
    fail(`${where}: component must be "<path>#<export>"`);
    return;
  }
  const [path, name] = ref.split("#");
  if (!name) {
    fail(`${where}: component export name missing in "${ref}"`);
    return;
  }
  const abs = join(ROOT, "web", path);
  if (!path.startsWith("src/") || !existsSync(abs)) {
    fail(`${where}: component path does not exist under src/: ${path}`);
    return;
  }
  const src = readFileSync(abs, "utf8");
  const re = new RegExp(`export\\s+(?:async\\s+)?(?:function|const|class|let|type|interface)\\s+${name}\\b|export\\s*\\{[^}]*\\b${name}\\b`);
  if (!re.test(src)) {
    fail(`${where}: ${path} does not export "${name}"`);
  }
}

function checkMatch(m: Match | undefined, where: string) {
  if (!m || typeof m !== "object") {
    fail(`${where}: match object required`);
    return;
  }
  const keys = ["role", "label", "text"].filter((k) => m[k as keyof Match] !== undefined);
  if (keys.length === 0) fail(`${where}: match needs role, label or text`);
}

function checkExpect(e: Expect | undefined, where: string) {
  if (e === undefined) return;
  if (typeof e !== "object") {
    fail(`${where}: expect must be an object`);
    return;
  }
  for (const key of Object.keys(e)) {
    if (!["text", "absent_text", "role", "geometry"].includes(key)) {
      fail(`${where}: unknown expect key "${key}"`);
    }
  }
  if (e.text !== undefined && (!Array.isArray(e.text) || e.text.some((t) => typeof t !== "string"))) {
    fail(`${where}: expect.text must be string[]`);
  }
  if (e.absent_text !== undefined && (!Array.isArray(e.absent_text) || e.absent_text.some((t) => typeof t !== "string"))) {
    fail(`${where}: expect.absent_text must be string[]`);
  }
  if (e.role !== undefined) {
    if (!Array.isArray(e.role)) fail(`${where}: expect.role must be an array`);
    else
      for (const [i, r] of e.role.entries()) {
        if (typeof r?.role !== "string") fail(`${where}.role[${i}]: role string required`);
        if (r?.count !== undefined && (!Number.isInteger(r.count) || r.count < 0)) {
          fail(`${where}.role[${i}]: count must be a non-negative integer`);
        }
      }
  }
  if (e.geometry !== undefined) {
    if (!Array.isArray(e.geometry)) fail(`${where}: expect.geometry must be an array`);
    else
      for (const [i, g] of e.geometry.entries()) {
        checkMatch(g?.match, `${where}.geometry[${i}]`);
      }
  }
}

function checkNode(n: Node | undefined, where: string, depth = 0) {
  if (depth > 8) {
    fail(`${where}: node tree deeper than 8 levels`);
    return;
  }
  if (!n || typeof n !== "object") {
    fail(`${where}: node must be an object`);
    return;
  }
  const kinds = ["text", "layout", "component"].filter((k) => n[k as keyof Node] !== undefined);
  if (kinds.length !== 1) {
    fail(`${where}: node must have exactly one of text/layout/component (got ${kinds.join(",") || "none"})`);
    return;
  }
  if (n.text !== undefined && typeof n.text !== "string") {
    fail(`${where}: text must be a string`);
  }
  if (n.layout !== undefined) {
    if (!LAYOUTS.has(n.layout)) fail(`${where}: unknown layout "${n.layout}"`);
    if (n.gap !== undefined && !SPACING.has(n.gap)) fail(`${where}: unknown gap "${n.gap}"`);
    if (n.align !== undefined && !ALIGN.has(n.align)) fail(`${where}: unknown align "${n.align}"`);
  }
  if (n.component !== undefined) {
    checkComponentRef(n.component, where);
    if (n.props !== undefined) {
      if (typeof n.props !== "object" || n.props === null || Array.isArray(n.props)) {
        fail(`${where}: props must be an object`);
      } else if ("children" in n.props) {
        fail(`${where}: props.children is not allowed — use children nodes`);
      }
    }
  }
  if (n.children !== undefined) {
    if (!Array.isArray(n.children)) {
      fail(`${where}: children must be an array`);
    } else {
      for (const [i, c] of n.children.entries()) checkNode(c, `${where}.children[${i}]`, depth + 1);
    }
  }
}

const ids = new Set<string>();
let count = 0;
if (!existsSync(STORIES_DIR)) {
  fail(`stories dir missing: ${STORIES_DIR}`);
} else {
  for (const file of storyFiles(STORIES_DIR)) {
    const rel = file.slice(ROOT.length + 1);
    let story: Story;
    try {
      story = JSON.parse(readFileSync(file, "utf8"));
    } catch (e) {
      fail(`${rel}: invalid JSON — ${(e as Error).message}`);
      continue;
    }
    count++;
    if (story.format !== "herdr-t3/story-manifest") fail(`${rel}: bad format`);
    if (story.version !== 1) fail(`${rel}: unsupported version ${story.version}`);
    if (!story.id || typeof story.id !== "string") fail(`${rel}: id required`);
    else if (ids.has(story.id)) fail(`${rel}: duplicate id "${story.id}"`);
    else ids.add(story.id);
    if (!story.title) fail(`${rel}: title required`);
    if (!LEVELS.has(story.level ?? "")) fail(`${rel}: level must be one of ${[...LEVELS].join("/")}`);
    checkComponentRef(story.component, rel);
    const fixture = story.fixture ?? "none";
    if (fixture !== "none" && !FIXTURES.has(fixture)) {
      fail(`${rel}: unknown fixture "${fixture}"`);
    }
    if (fixture !== "none" && story.level !== "application") {
      fail(`${rel}: named fixtures are application-level only in v1`);
    }
    const theme = story.theme ?? ["dark", "light"];
    if (!Array.isArray(theme) || theme.length === 0 || theme.some((t) => !THEMES.has(t))) {
      fail(`${rel}: theme must be a non-empty subset of light/dark`);
    }
    if (story.viewport !== undefined) {
      const v = story.viewport;
      for (const k of ["width", "height", "scale"] as const) {
        if (v[k] !== undefined && (typeof v[k] !== "number" || (v[k] as number) <= 0)) {
          fail(`${rel}: viewport.${k} must be a positive number`);
        }
      }
    }
    if (!Array.isArray(story.cases) || story.cases.length === 0) {
      fail(`${rel}: cases must be a non-empty array`);
      continue;
    }
    const caseIds = new Set<string>();
    for (const [i, c] of story.cases.entries()) {
      const where = `${rel} case[${i}]${c?.id ? ` (${c.id})` : ""}`;
      if (!c?.id || typeof c.id !== "string") fail(`${where}: case id required`);
      else if (caseIds.has(c.id)) fail(`${where}: duplicate case id`);
      else caseIds.add(c.id);
      checkNode(c?.root, `${where}.root`);
      checkExpect(c?.expect, `${where}.expect`);
      if (c?.expect === undefined && c?.actions === undefined) {
        fail(`${where}: case needs expect and/or actions`);
      }
      for (const [j, a] of (c?.actions ?? []).entries()) {
        const aw = `${where}.actions[${j}]`;
        if (!ACTIONS.has(a?.action ?? "")) fail(`${aw}: unknown action "${a?.action}"`);
        if (a?.target !== undefined) checkMatch(a.target, `${aw}.target`);
        if (a?.action === "type" && typeof a?.params?.text !== "string") {
          fail(`${aw}: type action requires params.text`);
        }
        if (a?.action === "key" && typeof a?.params?.key !== "string") {
          fail(`${aw}: key action requires params.key`);
        }
        checkExpect(a?.then, `${aw}.then`);
      }
    }
  }
}

if (errors.length) {
  for (const e of errors) console.error(`FAIL ${e}`);
  console.error(`\n${errors.length} story manifest error(s)`);
  process.exit(1);
}
console.log(`ok      story manifests valid (${count} stories, ${ids.size} ids)`);
