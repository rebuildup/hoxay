import { createHash } from "node:crypto";
import { execFileSync, spawnSync } from "node:child_process";

/**
 * CPUI freeze scope gate (issue #1071, program #908 / ADR-0041).
 *
 * Enforces the 2026-12-04 #908 revision as an executable contract: while
 * L1b is awaiting re-acceptance, plugin-specific surface implementation,
 * real-data surface wiring, upper integration and interim UI must not be
 * added to the CPUI product path. The machine contract lives in
 * `../../docs/migration/cpui/layer-state.json` (Git-trusted base state); this
 * script inspects the base..head diff and fail-closes on any protected
 * change that is not exactly covered by an approved hunk.
 *
 * Trust model (anti-self-approval):
 *  - Approvals are only read from the *trusted base* state, never from
 *    the candidate; a candidate cannot mint, edit or replay permissions
 *    for its own diff.
 *  - Each approval binds one exact hunk digest to one base blob and to
 *    hashed canonical-source content — canonical drift stales approvals.
 *  - Scope is not path-based alone: any file that is a direct or indirect
 *    input of the CPUI product (include_bytes!/include_str!/include!
 *    targets of protected sources, declared generation inputs) is a
 *    product input wherever it lives in the repo. New, changed, renamed
 *    or deleted product inputs — binary or text — require an exact
 *    base/head blob content approval; relocating an asset outside the
 *    protected paths is not an escape.
 *  - Layer acceptance cannot be changed by a candidate at all; it is a
 *    separately reviewed procedure against #908 evidence. Old PASS,
 *    ledger diffs and gate edits are not unfreeze grounds.
 *  - Introduced states (base has no state file) bootstrap with zero
 *    approvals and may not declare any L0–L1d layer accepted.
 *
 * Enforcement points: `.github/workflows/release-path.yml` runs THIS
 * script from the trusted base checkout on the PR's base/head SHAs;
 * `./check-cpui.test.ts` (wired into ci.sh) keeps the
 * validation logic itself honest, including #1071's counterexamples.
 *
 * Usage: bun scripts/scope/check-cpui.ts <trusted-base-sha> <candidate-head-sha>
 */

export const STATE_PATH = "docs/migration/cpui/layer-state.json";
const LAYERS = ["L0", "L1a", "L1b", "L1c", "L1d", "L2", "L3", "L4", "L5"] as const;
const STATUSES = ["partial", "reacceptance-required", "frozen", "accepted"];
const CATEGORIES = ["canonical-layout", "foundation", "frozen-removal"] as const;
type Category = (typeof CATEGORIES)[number];
type Evidence = { path: string; sha256: string };
/**
 * Which reviewed install produced an approval/input record (#1144).
 * `head` is the approved candidate head SHA; records without provenance
 * predate the merge contract and are treated as legacy (always kept).
 */
export type InstallProvenance = {
  base: string;
  head: string;
  mergeBase: string;
  /** Owning pull request number, when the install records one (#1144). */
  pr?: number;
  /** Reference to the independent review that authorized the install. */
  review?: string;
};
export type Approval = {
  path: string;
  baseBlob: string;
  hunkSha256: string;
  category: Category;
  canonical: Evidence[];
  reason: string;
  provenance?: InstallProvenance;
};
/**
 * Exact-content approval for a product input that cannot be judged as
 * text hunks (binary assets) or that lives outside the protected paths
 * (declared generation inputs, include_* targets). Binds the git blob
 * id of the file at the merge-base and at the candidate head; `null`
 * marks the absent side (added/deleted). Any byte change produces a
 * different blob id, so post-approval edits fail closed.
 */
export type ContentApproval = {
  path: string;
  baseBlob: string | null;
  headBlob: string | null;
  category: Category;
  canonical: Evidence[];
  reason: string;
  provenance?: InstallProvenance;
};
/**
 * An indirect product input declared in the trusted base contract:
 * generation sources/scripts whose output lands in protected product
 * code, vendored inputs, or fixtures consumed by the CPUI product.
 * Declared paths are scope targets even when no protected file
 * references them by an include_* macro.
 */
export type ProductInput = {
  path: string;
  reason: string;
  canonical: Evidence[];
  provenance?: InstallProvenance;
  /**
   * Install-batch-only marker (#1144): set by the independent reviewer
   * when a proposal intentionally changes a standing registration's
   * reason/canonical. Stripped before the record is stored; without it
   * a differing re-registration fails closed as INSTALL_CONFLICT.
   */
  replace?: boolean;
};
export type LayerState = {
  schemaVersion: number;
  authority: string;
  layers: Record<string, { status: string; issue: number; evidence: Evidence[] }>;
  scopeApprovals: Approval[];
  contentApprovals?: ContentApproval[];
  productInputs?: ProductInput[];
  quarantine: { issue: number; status: string; remainingSurfaces: number; preservedHeads: string[]; wipCheckpoint: string; integrationEvidence: boolean };
};
export type Change = { path: string; baseBlob: string; headBlob: string | null; hunks: string[]; binary: boolean; productInput?: boolean };
export const digest = (text: string) => createHash("sha256").update(text).digest("hex");
const protectedPath = (path: string) => /^(crates\/(?!herdr-ui\/)|vendor\/cpui(?:-render)?\/|spikes\/cpui\/)/.test(path)
  || /(^|\/)Cargo\.(toml|lock)$/.test(path) || path.startsWith(".cargo/")
  || (path.endsWith(".rs") && !path.startsWith("crates/herdr-ui/"));

export function validateState(state: LayerState, options: { bootstrap?: boolean } = {}): string[] {
  const errors: string[] = [];
  if (!state || typeof state !== "object" || !state.layers || typeof state.layers !== "object") return ["STATE_SCHEMA: missing layer state object"];
  if (state.schemaVersion !== 1 || state.authority !== "#908:2026-12-04") errors.push("STATE_AUTHORITY: expected #908:2026-12-04 schema 1");
  if (Object.keys(state.layers).sort().join() !== [...LAYERS].sort().join()) errors.push("STATE_LAYERS: incomplete or unknown layer inventory");
  for (const layer of LAYERS) {
    const entry = state.layers[layer];
    if (!entry || !STATUSES.includes(entry.status) || !Number.isInteger(entry.issue) || !Array.isArray(entry.evidence)) {
      errors.push(`STATE_LAYER: invalid ${layer}`);
      continue;
    }
    if (entry.status === "accepted" && entry.evidence.length === 0) errors.push(`STATE_EVIDENCE: ${layer} has no acceptance evidence`);
    if (entry.evidence.some((e) => !e.path || !/^[a-f0-9]{64}$/.test(e.sha256))) errors.push(`STATE_EVIDENCE: invalid ${layer} evidence identity`);
    const predecessors = LAYERS.slice(0, LAYERS.indexOf(layer));
    if (entry.status === "accepted" && predecessors.some((p) => state.layers[p]?.status !== "accepted")) errors.push(`STATE_DEPENDENCY: ${layer} has unaccepted prerequisites`);
    // L2+ may not even start while the L1 foundation is unaccepted
    // (#908: L2–L5 wait for L1a–L1d).
    if (LAYERS.indexOf(layer) >= LAYERS.indexOf("L2") && entry.status !== "frozen"
      && predecessors.some((p) => state.layers[p]?.status !== "accepted")) {
      errors.push(`STATE_PREMATURE: ${layer} must stay frozen until L1a-L1d are accepted`);
    }
    // A state that introduces the contract (no trusted base state) cannot
    // declare acceptance — acceptance is issued by review, never by the
    // diff that ships the state file itself.
    if (options.bootstrap && LAYERS.indexOf(layer) < LAYERS.indexOf("L2") && entry.status === "accepted") {
      errors.push(`BOOTSTRAP_ACCEPTANCE: ${layer} cannot be accepted by the state-introducing diff`);
    }
  }
  if (!Array.isArray(state.scopeApprovals)) errors.push("STATE_SCOPE: missing scope approvals");
  else for (const a of state.scopeApprovals) {
    if (!protectedPath(a.path) || !/^[a-f0-9]{40}$/.test(a.baseBlob) || !/^[a-f0-9]{64}$/.test(a.hunkSha256)
      || !CATEGORIES.includes(a.category) || !a.reason?.trim() || !a.canonical?.length
      || a.canonical.some((e) => !/^(src\/|docs\/design\/)/.test(e.path) || !/^[a-f0-9]{64}$/.test(e.sha256))) errors.push(`STATE_SCOPE: invalid approval for ${a.path}`);
  }
  const blobOrNull = (b: unknown) => b === null || (typeof b === "string" && /^[a-f0-9]{40}$/.test(b));
  const validCanonical = (c: unknown) => Array.isArray(c) && c.length > 0
    && c.every((e) => e && /^(src\/|docs\/design\/)/.test(e.path) && /^[a-f0-9]{64}$/.test(e.sha256));
  if (state.contentApprovals !== undefined) {
    if (!Array.isArray(state.contentApprovals)) errors.push("STATE_CONTENT: contentApprovals must be an array");
    else for (const a of state.contentApprovals) {
      if (!a.path || !blobOrNull(a.baseBlob) || !blobOrNull(a.headBlob) || a.baseBlob === null && a.headBlob === null
        || !CATEGORIES.includes(a.category) || !a.reason?.trim() || !validCanonical(a.canonical)) errors.push(`STATE_CONTENT: invalid content approval for ${a?.path}`);
    }
  }
  if (state.productInputs !== undefined) {
    if (!Array.isArray(state.productInputs)) errors.push("STATE_INPUTS: productInputs must be an array");
    else for (const p of state.productInputs) {
      if (!p.path || protectedPath(p.path) || !p.reason?.trim() || !validCanonical(p.canonical)
        || (p as { replace?: unknown }).replace !== undefined) errors.push(`STATE_INPUTS: invalid product input ${p?.path}`);
    }
  }
  if (state.quarantine?.issue !== 1006 || state.quarantine.status !== "blocked" || state.quarantine.integrationEvidence !== false) errors.push("STATE_QUARANTINE: #1006 is blocked, not integration evidence");
  if (state.quarantine && (!Array.isArray(state.quarantine.preservedHeads) || state.quarantine.preservedHeads.some((h) => !/^[a-f0-9]{40}$/.test(h)))) errors.push("STATE_QUARANTINE: preserved heads must be full commit SHAs");
  const validProvenance = (p: unknown) => {
    const v = p as InstallProvenance | undefined;
    return v === undefined
      || (v && [v.base, v.head, v.mergeBase].every((s) => typeof s === "string" && /^[a-f0-9]{40}$/.test(s))
        && (v.pr === undefined || (Number.isInteger(v.pr) && v.pr > 0))
        && (v.review === undefined || (typeof v.review === "string" && v.review.trim().length > 0 && v.review.length <= 500)));
  };
  for (const a of state.scopeApprovals) if (!validProvenance(a.provenance)) errors.push(`STATE_SCOPE: invalid provenance for ${a.path}`);
  for (const a of state.contentApprovals ?? []) if (!validProvenance(a.provenance)) errors.push(`STATE_CONTENT: invalid provenance for ${a?.path}`);
  for (const p of state.productInputs ?? []) if (!validProvenance(p.provenance)) errors.push(`STATE_INPUTS: invalid provenance for ${p?.path}`);
  return errors;
}

export function checkChanges(trusted: LayerState, candidate: LayerState, changes: Change[], readBase: (path: string) => string, options: { bootstrap?: boolean } = {}): string[] {
  const errors = [...validateState(trusted, options), ...validateState(candidate, options)];
  if (JSON.stringify(trusted.layers) !== JSON.stringify(candidate.layers) || trusted.authority !== candidate.authority) errors.push("SELF_ACCEPTANCE: candidate cannot change layer acceptance; use an independently reviewed acceptance procedure, never scope diffs or old PASS");
  // In bootstrap mode the trusted contract does not exist yet, so no
  // approval can be trusted — every protected hunk fails closed until
  // the state file itself is accepted into the base.
  const approvals = options.bootstrap ? [] : trusted.scopeApprovals;
  const contentApprovals = options.bootstrap ? [] : trusted.contentApprovals ?? [];
  const productInputs = options.bootstrap ? [] : trusted.productInputs ?? [];
  const declaredInputs = new Set(productInputs.map((p) => p.path));
  // Canonical evidence binds lazily (#1071 2026-12-07 repair contract):
  // only approvals and product inputs actually consulted by THIS diff
  // get their canonical hashes verified. Superseded approvals whose
  // hunks can no longer appear in a merge-base diff are dead weight —
  // their stale canonical must not fail closed every unrelated PR,
  // while an approval that DOES match a changed hunk still fails on
  // canonical drift.
  const usedScope = new Set<Approval>();
  const usedContent = new Set<ContentApproval>();
  const usedInputs = new Set<string>();
  const ZERO = "0".repeat(40);
  const contentApproved = (change: Change) => {
    const baseBlob = change.baseBlob === ZERO ? null : change.baseBlob;
    const approval = contentApprovals.find((a) => a.path === change.path && a.baseBlob === baseBlob && a.headBlob === change.headBlob);
    if (!approval) return false;
    usedContent.add(approval);
    if (declaredInputs.has(change.path)) usedInputs.add(change.path);
    if (approval.category === "frozen-removal" && change.headBlob !== null) {
      errors.push(`NOT_REMOVAL: ${change.path}`);
      return true;
    }
    return true;
  };
  for (const change of changes) {
    const isProtected = protectedPath(change.path);
    const isProductInput = !isProtected && (change.productInput === true || declaredInputs.has(change.path));
    if (!isProtected && !isProductInput) continue;
    if (change.binary || !change.hunks.length) {
      // Binary assets, mode-only and empty patches cannot be judged as
      // text hunks; they pass only via an exact base/head blob content
      // approval in the trusted base (#1074 counterexample: relocating
      // an unapproved binary outside the protected paths is not an
      // escape).
      if (contentApproved(change)) continue;
      errors.push(`UNCLASSIFIED: ${change.path}: binary, mode-only or empty patch; product inputs require an exact base/head blob content approval in the trusted base state`);
      continue;
    }
    if (!isProtected) {
      // A text product input outside the protected paths (declared
      // generation input or include_* target) changes as a whole —
      // hunk-level scope approval does not apply; exact content
      // approval is required.
      if (contentApproved(change)) continue;
      errors.push(`PRODUCT_INPUT_UNCLASSIFIED: ${change.path}: product input outside protected paths requires an exact base/head blob content approval in the trusted base state`);
      continue;
    }
    for (const hunk of change.hunks) {
      const approval = approvals.find((a) => a.path === change.path && a.baseBlob === change.baseBlob && a.hunkSha256 === digest(hunk));
      if (!approval) {
        errors.push(`FROZEN_UNCLASSIFIED: ${change.path} hunk=${digest(hunk)} baseBlob=${change.baseBlob}; #908 requires accepted L0-L4 before plugin/surface/application work; canonical L1b/foundation/removal changes need independently reviewed exact-hunk scope in the base contract`);
      } else {
        usedScope.add(approval);
        if (approval.category === "frozen-removal" && hunk.split("\n").some((line) => line.startsWith("+") && !line.startsWith("+++"))) {
          errors.push(`NOT_REMOVAL: ${change.path}`);
        }
      }
    }
  }
  const seenCanonical = new Set<string>();
  const checkCanonical = (entries: Evidence[]) => {
    for (const evidence of entries) {
      const key = `${evidence.path}${evidence.sha256}`;
      if (seenCanonical.has(key)) continue;
      seenCanonical.add(key);
      if (digest(readBase(evidence.path)) !== evidence.sha256) errors.push(`STALE_CANONICAL: ${evidence.path}`);
    }
  };
  checkCanonical([...usedScope].flatMap((a) => a.canonical));
  checkCanonical([...usedContent].flatMap((a) => a.canonical));
  checkCanonical(productInputs.filter((p) => usedInputs.has(p.path)).flatMap((p) => p.canonical));
  return errors;
}

/**
 * Merge one reviewed install batch into the trusted state (#1144).
 *
 * Approvals and content approvals belong to the candidate head that
 * produced them: an install replaces only records carrying the same
 * `provenance.head` (explicit update/revocation for that candidate) and
 * preserves every other candidate's records, including legacy records
 * without provenance. Product inputs are persistent protection
 * registrations managed independently of candidate ownership:
 * identical re-registration is an idempotent no-op preserving the
 * standing record, new paths register, and content changes require an
 * explicitly reviewed `replace` marker — nothing is removed or
 * re-owned implicitly (#1144 2026-12-12).
 *
 * Duplicate keys (same path/blob/digest binding) are deduplicated
 * deterministically; a key collision whose reviewed content differs is
 * a conflict and fails closed rather than silently picking a winner.
 */
export function mergeInstallations(
  state: LayerState,
  batch: { scopeApprovals: Approval[]; contentApprovals: ContentApproval[]; productInputs: ProductInput[] },
  provenance: InstallProvenance,
): { state: LayerState; errors: string[] } {
  const errors: string[] = [];
  const sameCandidate = (p?: InstallProvenance) => p !== undefined && p.head === provenance.head;
  const dedupe = <T extends { provenance?: InstallProvenance }>(kept: T[], incoming: T[], keyOf: (a: T) => string, label: string, contentOf: (a: T) => unknown): T[] => {
    const merged = [...kept.filter((a) => !sameCandidate(a.provenance)), ...incoming.map((a) => ({ ...a, provenance }))];
    const byKey = new Map<string, T>();
    for (const a of merged) {
      const key = keyOf(a);
      const prev = byKey.get(key);
      if (prev === undefined) { byKey.set(key, a); continue; }
      if (JSON.stringify(contentOf(prev)) !== JSON.stringify(contentOf(a))) {
        errors.push(`INSTALL_CONFLICT: ${label} ${key} approved with differing content`);
      }
    }
    return [...byKey.values()];
  };
  const next: LayerState = {
    ...state,
    scopeApprovals: dedupe(
      state.scopeApprovals,
      batch.scopeApprovals,
      (a) => `${a.path} ${a.baseBlob} ${a.hunkSha256}`,
      "scope approval",
      (a) => ({ path: a.path, baseBlob: a.baseBlob, hunkSha256: a.hunkSha256, category: a.category, canonical: a.canonical, reason: a.reason }),
    ),
    contentApprovals: dedupe(
      state.contentApprovals ?? [],
      batch.contentApprovals,
      (a) => `${a.path} ${a.baseBlob ?? "-"} ${a.headBlob ?? "-"}`,
      "content approval",
      (a) => ({ path: a.path, baseBlob: a.baseBlob, headBlob: a.headBlob, category: a.category, canonical: a.canonical, reason: a.reason }),
    ),
    productInputs: (() => {
      // Persistent protection registrations are not candidate-owned
      // (#1144 2026-12-12): re-presenting an identical registration is
      // an idempotent no-op that preserves the standing record —
      // including the provenance of the install that created it —
      // so an unrelated candidate never inherits or overwrites it.
      // A new path registers with this install's provenance. Any
      // content change to a standing registration fails closed unless
      // the reviewed batch explicitly marks it `replace`; approval
      // refresh/revocation can never silently drop or transfer a
      // registration.
      const byPath = new Map((state.productInputs ?? []).map((p) => [p.path, p]));
      for (const p of batch.productInputs) {
        const { replace: _replace, ...content } = p;
        const incoming: ProductInput = { ...content, provenance };
        const existing = byPath.get(p.path);
        if (existing === undefined) {
          byPath.set(p.path, incoming);
          continue;
        }
        const sameRegistration = existing.reason === incoming.reason
          && JSON.stringify(existing.canonical) === JSON.stringify(incoming.canonical);
        if (sameRegistration) continue;
        if (p.replace === true) {
          byPath.set(p.path, incoming);
          continue;
        }
        errors.push(`INSTALL_CONFLICT: product input ${p.path} re-registered with differing content; a standing registration changes only via an explicitly reviewed replace`);
      }
      return [...byPath.values()];
    })(),
  };
  return { state: next, errors };
}

/**
 * Explicitly reclaim records owned by one install (#1144): consumed,
 * closed, revoked or stale candidates are removed by matching their
 * provenance — `head` and `pr` are ANDed when both are given. Records
 * without provenance (legacy) and records owned by other candidates
 * are always kept. Product-input registrations are persistent
 * protection state and are only removed when `includeInputs` is set;
 * approval revocation alone never silently drops coverage.
 */
export function revokeInstallations(
  state: LayerState,
  match: { head?: string; pr?: number },
  options: { includeInputs?: boolean } = {},
): { state: LayerState; removed: { scopeApprovals: number; contentApprovals: number; productInputs: number } } {
  const hits = (p?: InstallProvenance) =>
    p !== undefined
    && (match.head === undefined || p.head === match.head)
    && (match.pr === undefined || p.pr === match.pr);
  const scopeApprovals = state.scopeApprovals.filter((a) => !hits(a.provenance));
  const contentApprovals = (state.contentApprovals ?? []).filter((a) => !hits(a.provenance));
  const productInputs = options.includeInputs
    ? (state.productInputs ?? []).filter((p) => !hits(p.provenance))
    : state.productInputs;
  return {
    state: { ...state, scopeApprovals, contentApprovals, productInputs },
    removed: {
      scopeApprovals: state.scopeApprovals.length - scopeApprovals.length,
      contentApprovals: (state.contentApprovals ?? []).length - contentApprovals.length,
      productInputs: options.includeInputs ? (state.productInputs ?? []).length - (productInputs?.length ?? 0) : 0,
    },
  };
}

function git(...args: string[]): string {
  return execFileSync("git", args, { encoding: "utf8", maxBuffer: 32 * 1024 * 1024 });
}

/**
 * The trusted workflow checks out the PR base with a shallow fetch and
 * then fetches the head as FETCH_HEAD, so `git merge-base` fails whenever
 * the real merge-base is not the shallow boundary (#1321 — stacked or
 * retargeted candidates). Complete the object graph before diffing:
 * `--unshallow` restores branch history but does not backfill objects
 * reachable only through FETCH_HEAD, so the PR head is re-fetched under
 * a real ref when the workflow provides PR_NUMBER. Fail-closed is
 * unchanged: when a fetch cannot run, merge-base still errors and the
 * gate reports failure rather than guessing.
 */
function ensureCompleteHistory(): void {
  if (git("rev-parse", "--is-shallow-repository").trim() === "true") {
    git("fetch", "--unshallow", "--no-tags", "origin");
  }
  const pr = process.env.PR_NUMBER;
  if (pr) {
    git("fetch", "--no-tags", "origin", `+refs/pull/${pr}/head:refs/remotes/pr/${pr}/head`);
  }
}

const ZERO_BLOB = "0".repeat(40);
const blobAt = (rev: string, path: string): string | null => {
  const out = spawnSync("git", ["rev-parse", "--verify", `${rev}:${path}`], { encoding: "utf8" });
  return out.status === 0 ? out.stdout.trim() : null;
};
const treePaths = (rev: string): Set<string> => new Set(
  git("ls-tree", "-r", "--name-only", "-z", rev).split("\0").filter(Boolean),
);

/**
 * Repo paths referenced by protected sources through include_* macros.
 * Scanned at both the merge-base and the candidate head so that added,
 * changed and *removed* reference targets are all scope-visible —
 * a changed include_bytes! target is a changed product input even when
 * the referencing hunk itself is approved.
 */
function referencedProductInputs(rev: string, tree: Set<string>): Set<string> {
  const out = new Set<string>();
  // One git grep per rev keeps this to a single spawn; candidates are
  // filtered through protectedPath so herdr-ui and non-Rust files drop out.
  const grep = spawnSync("git", [
    "grep", "-l", "-E", "include_(bytes|str)!|include!", rev,
  ], { encoding: "utf8", maxBuffer: 32 * 1024 * 1024 });
  if (grep.status !== 0 && grep.status !== 1) return out;
  const candidates = (grep.stdout ?? "").split("\n").map((l) => l.replace(/^[^:]*:/, "")).filter((p) => protectedPath(p));
  for (const file of candidates) {
    let content: string;
    try { content = git("show", `${rev}:${file}`); } catch { continue; }
    const dir = file.split("/").slice(0, -1);
    for (const m of content.matchAll(/(?:include_(?:bytes|str)?|include)!\s*\(\s*"([^"]+)"/g)) {
      const parts = [...dir];
      for (const seg of m[1]!.split("/")) {
        if (seg === "" || seg === ".") continue;
        if (seg === "..") parts.pop();
        else parts.push(seg);
      }
      const resolved = parts.join("/");
      if (tree.has(resolved)) out.add(resolved);
    }
  }
  return out;
}

export function inspectChanges(base: string, head: string): Change[] {
  ensureCompleteHistory();
  // PR diffs are three-dot: judge the candidate against the common
  // ancestor, so unrelated base-side advancement never enters the check.
  const mergeBase = git("merge-base", base, head).trim();
  const paths = git("diff", "--no-ext-diff", "--no-textconv", "--no-renames", "--name-only", "-z", mergeBase, head).split("\0").filter(Boolean);
  const baseTree = treePaths(mergeBase);
  const headTree = treePaths(head);
  const inputs = new Set<string>([
    ...referencedProductInputs(mergeBase, baseTree),
    ...referencedProductInputs(head, headTree),
  ]);
  return paths.map((path) => {
    const patch = git("diff", "--no-ext-diff", "--no-textconv", "--no-renames", "--unified=3", mergeBase, head, "--", path);
    const hunks = patch.split(/(?=^@@ )/m).slice(1).map((h) => h.replace(/^@@ -\d+(?:,\d+)? \+\d+(?:,\d+)? @@/, "@@"));
    const listing = git("ls-tree", mergeBase, "--", path);
    const baseBlob = listing.match(/^[0-9]+ blob ([a-f0-9]{40})\t/)?.[1] ?? ZERO_BLOB;
    return {
      path,
      baseBlob,
      headBlob: blobAt(head, path),
      hunks,
      binary: /^(Binary files|GIT binary patch)/m.test(patch),
      productInput: inputs.has(path),
    };
  });
}

export function run(base: string, head: string): string[] {
  const baseSha = git("rev-parse", "--verify", `${base}^{commit}`).trim();
  const headSha = git("rev-parse", "--verify", `${head}^{commit}`).trim();
  const candidate = JSON.parse(git("show", `${headSha}:${STATE_PATH}`)) as LayerState;
  let trusted: LayerState;
  let bootstrap = false;
  // Probe quietly: a base predating the contract is the bootstrap case,
  // not an error to print.
  const baseHasState = spawnSync("git", ["cat-file", "-e", `${baseSha}:${STATE_PATH}`], { stdio: "ignore" }).status === 0;
  if (baseHasState) {
    trusted = JSON.parse(git("show", `${baseSha}:${STATE_PATH}`)) as LayerState;
  } else {
    // Bootstrap: the base predates the contract. The candidate state is
    // the only state, but its approvals are inert and it may not declare
    // acceptance (see validateState bootstrap rules) — fail closed.
    bootstrap = true;
    trusted = { ...candidate, scopeApprovals: [], contentApprovals: [], productInputs: [] };
  }
  const mergeBase = (() => {
    ensureCompleteHistory();
    return git("merge-base", baseSha, headSha).trim();
  })();
  console.log(`cpui-scope: authority=${trusted.authority} base=${baseSha} head=${headSha} mergeBase=${mergeBase}${bootstrap ? " (bootstrap: base has no state; approvals inert)" : ""}`);
  return checkChanges(trusted, candidate, inspectChanges(baseSha, headSha), (path) => git("show", `${mergeBase}:${path}`), { bootstrap });
}

if (import.meta.main) {
  const args = process.argv.slice(2);
  if (args.length !== 2 || args.some((arg) => arg.startsWith("-"))) throw new Error("Usage: bun scripts/scope/check-cpui.ts <trusted-base-sha> <candidate-head-sha>");
  const errors = run(args[0]!, args[1]!);
  for (const error of errors) console.error(`cpui-scope: ${error}`);
  console.log(`cpui-scope: ${errors.length ? "FAIL" : "PASS"}`);
  process.exitCode = errors.length ? 1 : 0;
}
