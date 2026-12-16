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
 *  - Layer acceptance changes only through `acceptance` records already
 *    trusted at the base: a record pins one (layer, from -> to)
 *    transition plus content-hashed contract/evidence, installed by an
 *    independently reviewed PR; the transition PR then declares the
 *    reviewed evidence. Old PASS, ledger diffs and gate edits are not
 *    unfreeze grounds, and candidates cannot mint records that
 *    authorize their own diff (only trusted records are consulted).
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
/**
 * Which layer contract admits an approved change (#1071 2026-12-16
 * P0). Provenance binds *what* was reviewed; admission binds *whether*
 * the reviewed scope is permitted while its owning layer is not
 * frozen — an exact-hunk `canonical-layout` approval alone never
 * admits frozen L4/L5 surface content or plugin command/mutation
 * wiring. `layer` is a layer id (`L0`–`L5`) or `foundation` for
 * cross-cutting engine/bridge/test work no single product layer
 * owns. Records installed before this contract carry no tag; they
 * stay valid only outside frozen-scope paths (see
 * `FROZEN_SCOPE_PATH`), and every new install must carry one.
 */
export type Admission = { layer: string; issue?: number };
const ADMISSION_LAYERS = [...LAYERS, "foundation"] as const;
export type Approval = {
  path: string;
  baseBlob: string;
  hunkSha256: string;
  category: Category;
  canonical: Evidence[];
  reason: string;
  provenance?: InstallProvenance;
  admission?: Admission;
  /**
   * Every reviewed install whose candidate legitimately consumes this
   * exact approval key (#1144 2026-12-13). A shared hunk/blob approved
   * independently by candidates A and B keeps both usage bases: the
   * record is reclaimed only when the last basis is revoked. Records
   * predating `uses` have an implicit single basis — their
   * `provenance` — and are migrated by re-install, never by inventing
   * ownership. Absent `uses` with a `provenance` means exactly that
   * one basis; absent both means legacy/unowned (always kept).
   */
  uses?: InstallProvenance[];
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
  admission?: Admission;
  /** Same shared-usage contract as `Approval.uses` (#1144). */
  uses?: InstallProvenance[];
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
/**
 * One independently reviewed layer-acceptance decision (#1071). A
 * record is installed into the trusted base state by an ordinary
 * reviewed PR; a later candidate may then move the named layer from
 * `fromStatus` to `toStatus` — and only that transition — because the
 * trusted record authorizes it. `contract` pins the applicable
 * contract document and `evidence` the review artifacts by content
 * hash at the trusted base; `review` records who accepted the
 * transition and on what basis. `review.pr` names the pull request
 * that installed the record — the reviewable artifact an independent
 * reviewer must have examined — and `review.reviewer` names the actual
 * reviewing session or person, never the candidate implementer and
 * never falsified as human (#1453). Records are append-only audit: a
 * re-review replaces the (layer, fromStatus, toStatus) record rather
 * than adding a conflicting duplicate. A candidate can never silently
 * modify or remove a trusted record — the single permitted mutation is
 * a same-(layer, fromStatus, toStatus) re-review replacement (#1453).
 */
export type AcceptanceRecord = {
  layer: string;
  fromStatus: string;
  toStatus: string;
  contract: Evidence;
  evidence: Evidence[];
  review: {
    reviewer: string;
    /** ISO 8601 date (YYYY-MM-DD). */
    date: string;
    /** Install PR number. Optional only on records trusted before the
     * #1453 requirement; every candidate-installed record must carry it
     * (enforced in checkChanges, not the state schema). */
    pr?: number;
    note?: string;
  };
};
export type LayerState = {
  schemaVersion: number;
  authority: string;
  layers: Record<string, { status: string; issue: number; evidence: Evidence[] }>;
  scopeApprovals: Approval[];
  contentApprovals?: ContentApproval[];
  productInputs?: ProductInput[];
  acceptance?: AcceptanceRecord[];
  quarantine: { issue: number; status: string; remainingSurfaces: number; preservedHeads: string[]; wipCheckpoint: string; integrationEvidence: boolean };
};
export type Change = { path: string; baseBlob: string; headBlob: string | null; hunks: string[]; binary: boolean; productInput?: boolean };
export const digest = (text: string) => createHash("sha256").update(text).digest("hex");
const protectedPath = (path: string) => /^(crates\/(?!herdr-ui\/)|vendor\/cpui(?:-render)?\/|spikes\/cpui\/)/.test(path)
  || /(^|\/)Cargo\.(toml|lock)$/.test(path) || path.startsWith(".cargo/")
  || (path.endsWith(".rs") && !path.startsWith("crates/herdr-ui/"));
/**
 * Paths whose entire purpose is frozen L4/L5 scope: ported surface
 * components and per-plugin surface data stores (#908 2026-12-15/16 —
 * surface content and plugin command/mutation wiring wait for the
 * owning layer's formal unfreeze). `plugins/surface_data.rs` is
 * included even though it also hosts the L1b-adjudicated
 * agent-details path: untagged legacy records there fail closed, and
 * legitimate agent-details work re-earns admission-tagged approvals.
 * Mixed files that also carry admitted L1b work (`chrome/shell.rs`,
 * primitives, …) are deliberately NOT listed: their per-hunk
 * admission tag is the classification, and untagged legacy records
 * there keep pre-contract semantics.
 */
export const FROZEN_SCOPE_PATH = /^crates\/ui-cpui\/src\/(components\/surfaces\/|components\/worktrees_surface\.rs$|plugins\/)/;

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
  if (state.acceptance !== undefined) {
    if (!Array.isArray(state.acceptance)) errors.push("STATE_ACCEPTANCE: acceptance must be an array");
    else {
      const validEvidence = (e: unknown) => e && typeof e === "object"
        && typeof (e as Evidence).path === "string" && (e as Evidence).path.length > 0
        && /^[a-f0-9]{64}$/.test((e as Evidence).sha256);
      const seenTransition = new Set<string>();
      for (const r of state.acceptance) {
        const key = `${r?.layer} ${r?.fromStatus} ${r?.toStatus}`;
        if (!r || !LAYERS.includes(r.layer as (typeof LAYERS)[number])
          || !STATUSES.includes(r.fromStatus as (typeof STATUSES)[number])
          || !STATUSES.includes(r.toStatus as (typeof STATUSES)[number])
          || r.fromStatus === r.toStatus
          || !validEvidence(r.contract) || !Array.isArray(r.evidence) || r.evidence.length === 0 || r.evidence.some((e) => !validEvidence(e))
          || typeof r.review?.reviewer !== "string" || !r.review.reviewer.trim()
          || typeof r.review?.date !== "string" || !/^\d{4}-\d{2}-\d{2}/.test(r.review.date)
          || (r.review.pr !== undefined && (!Number.isInteger(r.review.pr) || r.review.pr <= 0))
          || (r.review.note !== undefined && (typeof r.review.note !== "string" || r.review.note.length > 500))) {
          errors.push(`STATE_ACCEPTANCE: invalid acceptance record for ${r?.layer}`);
          continue;
        }
        // One authoritative decision per (layer, from, to): a re-review
        // replaces the record instead of leaving ambiguous duplicates.
        if (seenTransition.has(key)) errors.push(`STATE_ACCEPTANCE: duplicate transition record ${key}`);
        seenTransition.add(key);
      }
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
  // Shared usage bases (#1144 2026-12-13): `uses`, when present, must be
  // a non-empty list of valid provenances whose first entry is exactly
  // `provenance` — the two fields can never disagree about the oldest
  // surviving basis.
  const validUses = (a: { provenance?: InstallProvenance; uses?: InstallProvenance[] }, label: string) => {
    if (a.uses === undefined) return;
    const heads = new Set((a.uses ?? []).map((u) => u?.head));
    if (!Array.isArray(a.uses) || a.uses.length === 0 || a.uses.some((u) => !validProvenance(u))
      || heads.size !== a.uses.length
      || JSON.stringify(a.provenance) !== JSON.stringify(a.uses[0])) {
      errors.push(`${label}: invalid uses bases`);
    }
  };
  for (const a of state.scopeApprovals) validUses(a, `STATE_SCOPE: ${a.path}`);
  for (const a of state.contentApprovals ?? []) validUses(a, `STATE_CONTENT: ${a?.path}`);
  // Admission tags (#1071 2026-12-16): optional on legacy records,
  // schema-checked when present. `layer` names the contract that
  // admits the change; `foundation` covers engine/bridge/test work no
  // single product layer owns.
  const validAdmission = (a: { admission?: Admission }, label: string) => {
    if (a.admission === undefined) return;
    const adm = a.admission;
    if (!adm || typeof adm !== "object" || !ADMISSION_LAYERS.includes(adm.layer as (typeof ADMISSION_LAYERS)[number])
      || (adm.issue !== undefined && (!Number.isInteger(adm.issue) || adm.issue <= 0))) {
      errors.push(`${label}: invalid admission`);
    }
  };
  for (const a of state.scopeApprovals) validAdmission(a, `STATE_SCOPE: ${a.path}`);
  for (const a of state.contentApprovals ?? []) validAdmission(a, `STATE_CONTENT: ${a?.path}`);
  return errors;
}

/**
 * Layer transitions are authorized only by acceptance records already
 * trusted at the base (#1071): the candidate may move exactly the
 * recorded (layer, fromStatus -> toStatus) pair, keep the layer's
 * owning issue, and declare the reviewed evidence. The review basis —
 * the contract document and every evidence artifact — is re-verified
 * against trusted-base content so post-review drift stales the
 * record, the contract is additionally re-verified against
 * candidate-head content so the transition PR cannot swap the
 * reviewed contract for an unreviewed revision (#1453), and the
 * layer's declared evidence is re-verified against candidate-head
 * content so an accepted state cannot point at artifacts the diff
 * does not contain. A status-preserving evidence update is a
 * legitimate state edit (#1071: 正当な更新/撤回も通せる) and passes
 * when every declared artifact verifies at the head — except on an
 * `accepted` layer, where every artifact trusted at the base must
 * remain declared with identical content: the acceptance basis cannot
 * be swapped for unrelated files without a new acceptance record
 * (#1453). Issue ownership never moves without a record.
 */
function checkLayerTransitions(trusted: LayerState, candidate: LayerState, options: { readTrusted?: (path: string) => string; readHead?: (path: string) => string }): string[] {
  const errors: string[] = [];
  const verify = (evidence: Evidence, read: ((path: string) => string) | undefined, label: string) => {
    if (read === undefined) return;
    let content: string;
    try {
      content = read(evidence.path);
    } catch {
      errors.push(`${label}: ${evidence.path}: absent`);
      return;
    }
    if (digest(content) !== evidence.sha256) errors.push(`${label}: ${evidence.path}: content hash mismatch`);
  };
  for (const layer of LAYERS) {
    const t = trusted.layers[layer];
    const c = candidate.layers[layer];
    if (JSON.stringify(t) === JSON.stringify(c)) continue;
    if (t === undefined || c === undefined) {
      errors.push(`SELF_ACCEPTANCE: ${layer} entry cannot be added or removed`);
      continue;
    }
    if (t.issue !== c.issue) {
      errors.push(`SELF_ACCEPTANCE: ${layer} owning issue cannot change (${t.issue} -> ${c.issue})`);
      continue;
    }
    if (t.status === c.status) {
      // Evidence-only update: every declared artifact must exist with
      // the claimed content at the candidate head.
      for (const e of c.evidence) verify(e, options.readHead, `STATE_EVIDENCE: ${layer}`);
      if (t.status === "accepted") {
        // An accepted layer's review basis is not editable state:
        // every artifact trusted at the base must remain declared
        // with identical content. Additions are fine; removal or
        // replacement requires a new acceptance record (#1453).
        for (const e of t.evidence) {
          if (!c.evidence.some((x) => x.path === e.path && x.sha256 === e.sha256)) {
            errors.push(`ACCEPTANCE_EVIDENCE: ${layer} is accepted; trusted evidence ${e.path} cannot be removed or replaced without a new acceptance record (#1071)`);
          }
        }
      }
      continue;
    }
    const record = (trusted.acceptance ?? []).find((r) => r.layer === layer && r.fromStatus === t.status && r.toStatus === c.status);
    if (record === undefined) {
      errors.push(`SELF_ACCEPTANCE: ${layer} ${t.status} -> ${c.status} has no trusted acceptance record; layer transitions require an independently reviewed record installed in the base state (#1071), never scope diffs or old PASS`);
      continue;
    }
    verify(record.contract, options.readTrusted, `ACCEPTANCE_CONTRACT_DRIFT: ${layer}`);
    verify(record.contract, options.readHead, `ACCEPTANCE_CONTRACT_DRIFT: ${layer}`);
    for (const e of record.evidence) verify(e, options.readTrusted, `ACCEPTANCE_EVIDENCE_DRIFT: ${layer}`);
    for (const e of record.evidence) {
      if (!c.evidence.some((x) => x.path === e.path && x.sha256 === e.sha256)) {
        errors.push(`ACCEPTANCE_EVIDENCE: ${layer} does not declare reviewed evidence ${e.path}`);
      }
    }
    for (const e of c.evidence) verify(e, options.readHead, `ACCEPTANCE_EVIDENCE: ${layer}`);
  }
  return errors;
}

export function checkChanges(trusted: LayerState, candidate: LayerState, changes: Change[], readBase: (path: string) => string, options: { bootstrap?: boolean; readTrusted?: (path: string) => string; readHead?: (path: string) => string } = {}): string[] {
  const errors = [...validateState(trusted, options), ...validateState(candidate, options)];
  if (trusted.authority !== candidate.authority) errors.push("SELF_ACCEPTANCE: candidate cannot change the state authority");
  if (JSON.stringify(trusted.layers) !== JSON.stringify(candidate.layers)) errors.push(...checkLayerTransitions(trusted, candidate, options));
  // Acceptance records are append-only audit (#1071, #1453): a
  // candidate may propose new records but cannot silently modify or
  // remove a trusted one — rewriting a trusted record would silently
  // change the review basis that authorized earlier transitions. The
  // single permitted mutation is a same-(layer, fromStatus, toStatus)
  // replacement: the documented re-review path, which carries its own
  // independently reviewed install PR like any other record proposal.
  // Trusted records otherwise appear verbatim (serialization is the
  // comparison, so even key reordering fails closed).
  for (const r of trusted.acceptance ?? []) {
    const serialized = JSON.stringify(r);
    const replaced = (candidate.acceptance ?? []).some((x) =>
      x.layer === r.layer && x.fromStatus === r.fromStatus && x.toStatus === r.toStatus);
    if (!(candidate.acceptance ?? []).some((x) => JSON.stringify(x) === serialized) && !replaced) {
      errors.push(`ACCEPTANCE_TAMPER: ${r.layer} ${r.fromStatus} -> ${r.toStatus} trusted record is missing or altered; records are append-only — only a same-transition re-review replacement or an independently reviewed install may change them`);
    }
  }
  // Acceptance records a candidate installs are proposals until a
  // later trusted base carries them; verify their pinned contract and
  // evidence content at the candidate head so a record cannot cite
  // artifacts the diff does not actually contain (#1071). Records
  // identical to a trusted record are inherited state, not proposals.
  if (options.readHead !== undefined) {
    const trustedRecords = new Set((trusted.acceptance ?? []).map((r) => JSON.stringify(r)));
    for (const r of candidate.acceptance ?? []) {
      if (trustedRecords.has(JSON.stringify(r))) continue;
      // Malformed records are already reported by validateState; skip
      // them here rather than failing on missing fields twice. New
      // installs must name their install PR — trusted records predating
      // the requirement are exempt only while inherited verbatim (#1453).
      if (r.review !== undefined
        && (!Number.isInteger(r.review.pr) || (r.review.pr as number) <= 0)) {
        errors.push(`ACCEPTANCE_REVIEW_PR: ${r.layer} candidate record must name its install PR in review.pr`);
      }
      for (const e of [r.contract, ...(Array.isArray(r.evidence) ? r.evidence : [])]) {
        if (!e || typeof e.path !== "string" || typeof e.sha256 !== "string") continue;
        let content: string;
        try {
          content = options.readHead(e.path);
        } catch {
          errors.push(`ACCEPTANCE_EVIDENCE: ${r.layer} record cites absent ${e.path}`);
          continue;
        }
        if (digest(content) !== e.sha256) errors.push(`ACCEPTANCE_EVIDENCE: ${r.layer} record cites mismatched content ${e.path}`);
      }
    }
  }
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
  /**
   * Admission is judged separately from provenance (#1071 2026-12-16
   * P0): a matching exact-hunk/content approval proves the change was
   * reviewed, but only an admission tag proves the reviewed scope is
   * permitted. A tag naming a frozen layer fails; frozen-scope paths
   * (`FROZEN_SCOPE_PATH`) additionally reject untagged legacy records
   * — surface content and plugin command/mutation wiring cannot ride
   * pre-contract `canonical-layout` approvals. Untagged records on
   * mixed files keep legacy semantics until re-installed with a tag.
   */
  const admissionViolation = (a: { admission?: Admission }, path: string): string | null => {
    if (a.admission !== undefined) {
      const layer = a.admission.layer;
      if (layer !== "foundation" && (LAYERS as readonly string[]).includes(layer)
        && trusted.layers[layer]?.status === "frozen") {
        return `ADMISSION_FROZEN: ${path} admission=${layer} but ${layer} is frozen in the trusted state`;
      }
      return null;
    }
    if (FROZEN_SCOPE_PATH.test(path)) {
      return `ADMISSION_REQUIRED: ${path} is frozen-scope (L4/L5 surface/plugin); an approval without an admission tag cannot admit it — install an admission-classified approval or wait for the owning layer's unfreeze`;
    }
    return null;
  };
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
    const violation = admissionViolation(approval, change.path);
    if (violation !== null) errors.push(violation);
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
        const violation = admissionViolation(approval, change.path);
        if (violation !== null) errors.push(violation);
      }
    }
  }
  const seenCanonical = new Set<string>();
  const checkCanonical = (entries: Evidence[]) => {
    for (const evidence of entries) {
      const key = `${evidence.path}${evidence.sha256}`;
      if (seenCanonical.has(key)) continue;
      seenCanonical.add(key);
      const mergeBaseContent = readBase(evidence.path);
      if (digest(mergeBaseContent) !== evidence.sha256) {
        errors.push(`STALE_CANONICAL: ${evidence.path}`);
        continue;
      }
      // The trusted contract lives at the PR base, but canonical content
      // is read at the merge-base (#1071): an approval verified only
      // against merge-base content stays valid even when the trusted
      // base's canonical doc has since changed — a stale design basis
      // silently passing the gate. When the caller can also serve the
      // trusted-base content, any drift between merge-base and trusted
      // base fails closed for consulted approvals only.
      if (options.readTrusted !== undefined) {
        let trustedContent: string;
        try {
          trustedContent = options.readTrusted(evidence.path);
        } catch {
          errors.push(`CANONICAL_BASE_DRIFT: ${evidence.path}: absent at trusted base`);
          continue;
        }
        if (trustedContent !== mergeBaseContent) {
          errors.push(`CANONICAL_BASE_DRIFT: ${evidence.path}: canonical content differs between merge-base and trusted base`);
        }
      }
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
type UsageRecord = { provenance?: InstallProvenance; uses?: InstallProvenance[] };

/**
 * Every reviewed usage basis of a record: explicit `uses` when present,
 * otherwise the implicit single basis `provenance` (legacy records),
 * otherwise none (unowned legacy — always kept).
 */
const effectiveUses = (a: UsageRecord): InstallProvenance[] =>
  a.uses ?? (a.provenance === undefined ? [] : [a.provenance]);

/** Re-point `provenance` at the oldest surviving basis so the two
 * fields can never disagree about which install created the record. */
const withUses = <T extends UsageRecord>(a: T, uses: InstallProvenance[]): T =>
  ({ ...a, uses, provenance: uses[0] });

export function mergeInstallations(
  state: LayerState,
  batch: { scopeApprovals: Approval[]; contentApprovals: ContentApproval[]; productInputs: ProductInput[] },
  provenance: InstallProvenance,
): { state: LayerState; errors: string[] } {
  const errors: string[] = [];
  // A reinstall refreshes this candidate's usage bases everywhere: uses
  // it no longer presents are stale and reclaimed, records left with no
  // basis at all are dropped, and records still consumed by other
  // candidates keep their surviving bases (#1144 2026-12-13). The
  // installing candidate is identified by head AND, when stamped, PR
  // number: a rebase produces a new head for the same PR, so bases
  // recorded under an older head of the same PR are just as stale and
  // must not leak — otherwise an abandoned rebase leaves the record
  // alive forever unless someone remembers `revoke --pr`. Unowned
  // legacy records (no provenance, no uses) are never touched.
  const sameCandidate = (u: InstallProvenance) =>
    u.head === provenance.head || (provenance.pr !== undefined && u.pr === provenance.pr);
  const refreshOwned = <T extends UsageRecord>(a: T): T | null => {
    if (a.uses === undefined && a.provenance === undefined) return a;
    const eff = effectiveUses(a);
    const remaining = eff.filter((u) => !sameCandidate(u));
    if (remaining.length === eff.length) return a;
    if (remaining.length === 0) return null;
    return withUses(a, remaining);
  };
  const mergeKeyed = <T extends UsageRecord>(
    kept: T[],
    incoming: T[],
    keyOf: (a: T) => string,
    contentOf: (a: T) => unknown,
    label: string,
  ): T[] => {
    const byKey = new Map<string, T>();
    for (const raw of kept) {
      const a = refreshOwned(raw);
      if (a === null) continue;
      const key = keyOf(a);
      const prev = byKey.get(key);
      if (prev === undefined) { byKey.set(key, a); continue; }
      if (JSON.stringify(contentOf(prev)) !== JSON.stringify(contentOf(a))) {
        errors.push(`INSTALL_CONFLICT: duplicate ${label} ${key} with differing content`);
        continue;
      }
      // Unowned legacy approvals carry an independent review basis that
      // no candidate revoke may consume (#1144 2026-12-13 review): when
      // either duplicate is unowned the merged record stays unowned —
      // stamping uses/provenance onto it would let the last tracked
      // basis' revoke delete an approval the legacy review still
      // justifies. Owned duplicates' bases are redundant once the
      // unowned record survives every revoke.
      if (a.uses === undefined && a.provenance === undefined) { byKey.set(key, a); continue; }
      if (prev.uses === undefined && prev.provenance === undefined) continue;
      // Duplicate kept keys with identical content union their bases.
      const uses = [...effectiveUses(prev)];
      for (const u of effectiveUses(a)) if (!uses.some((x) => x.head === u.head)) uses.push(u);
      byKey.set(key, uses.length ? withUses(prev, uses) : prev);
    }
    for (const raw of incoming) {
      const a = { ...raw, provenance } as T;
      const key = keyOf(a);
      const prev = byKey.get(key);
      if (prev === undefined) {
        byKey.set(key, { ...a, uses: [provenance], provenance });
        continue;
      }
      if (JSON.stringify(contentOf(prev)) !== JSON.stringify(contentOf(a))) {
        errors.push(`INSTALL_CONFLICT: ${label} ${key} approved with differing content`);
        continue;
      }
      // Admission is reviewed metadata, not hunk content (#1071
      // 2026-12-16 P0): on identical reviewed content a re-install may
      // correct the admitting layer — including upgrading an untagged
      // legacy record — so越境 fixes need one reviewed PR, not a
      // revoke-then-install pair. The record stays unowned when the
      // standing record is unowned: stamping uses/provenance onto it
      // would let the last tracked basis' revoke delete an approval
      // the legacy review still justifies.
      const upgraded = { ...prev, admission: a.admission ?? prev.admission } as T;
      if (prev.uses === undefined && prev.provenance === undefined) { byKey.set(key, upgraded); continue; }
      // Identical reviewed content: union the usage bases — the shared
      // exact key now belongs to every candidate that independently
      // approved it, and survives until the last basis is revoked.
      // Same-candidate bases under other heads were already reclaimed
      // by refreshOwned; filter again defensively so a basis is never
      // recorded twice for one candidate.
      const uses = effectiveUses(prev).filter((u) => !sameCandidate(u));
      uses.push(provenance);
      byKey.set(key, withUses(upgraded, uses));
    }
    return [...byKey.values()];
  };
  const next: LayerState = {
    ...state,
    scopeApprovals: mergeKeyed(
      state.scopeApprovals,
      batch.scopeApprovals,
      (a) => `${a.path} ${a.baseBlob} ${a.hunkSha256}`,
      (a) => ({ path: a.path, baseBlob: a.baseBlob, hunkSha256: a.hunkSha256, category: a.category, canonical: a.canonical, reason: a.reason }),
      "scope approval",
    ),
    contentApprovals: mergeKeyed(
      state.contentApprovals ?? [],
      batch.contentApprovals,
      (a) => `${a.path} ${a.baseBlob ?? "-"} ${a.headBlob ?? "-"}`,
      (a) => ({ path: a.path, baseBlob: a.baseBlob, headBlob: a.headBlob, category: a.category, canonical: a.canonical, reason: a.reason }),
      "content approval",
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
  const useHit = (u: InstallProvenance) =>
    (match.head === undefined || u.head === match.head)
    && (match.pr === undefined || u.pr === match.pr);
  // Records track every reviewed usage basis (#1144 2026-12-13): revoke
  // removes only the matched bases. A record shared by candidates A and
  // B loses A's basis but survives for B; it is reclaimed only when its
  // last basis is revoked. Legacy records without `uses` keep the old
  // single-`provenance` semantics, and unowned records are always kept.
  const reclaim = <T extends UsageRecord>(a: T): T | null => {
    if (a.uses !== undefined) {
      const remaining = a.uses.filter((u) => !useHit(u));
      if (remaining.length === a.uses.length) return a;
      if (remaining.length === 0) return null;
      return withUses(a, remaining);
    }
    return a.provenance !== undefined && useHit(a.provenance) ? null : a;
  };
  const scopeApprovals = state.scopeApprovals.map(reclaim).filter((a): a is Approval => a !== null);
  const contentApprovals = (state.contentApprovals ?? []).map(reclaim).filter((a): a is ContentApproval => a !== null);
  const productInputs = options.includeInputs
    ? (state.productInputs ?? []).filter((p) => {
        const u = p.provenance;
        return u === undefined || !useHit(u);
      })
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
    trusted = { ...candidate, scopeApprovals: [], contentApprovals: [], productInputs: [], acceptance: [] };
  }
  const mergeBase = (() => {
    ensureCompleteHistory();
    return git("merge-base", baseSha, headSha).trim();
  })();
  console.log(`cpui-scope: authority=${trusted.authority} base=${baseSha} head=${headSha} mergeBase=${mergeBase}${bootstrap ? " (bootstrap: base has no state; approvals inert)" : ""}`);
  // Canonical evidence is content-addressed at the merge-base, but the
  // trusted contract is the base tip: serve both so consulted approvals
  // fail closed when the canonical doc drifted between merge-base and
  // base (#1071 double-rebase root cause — a stale merge-base canonical
  // must not silently pass against a newer trusted design).
  return checkChanges(trusted, candidate, inspectChanges(baseSha, headSha), (path) => git("show", `${mergeBase}:${path}`), {
    bootstrap,
    readTrusted: (path) => git("show", `${baseSha}:${path}`),
    readHead: (path) => git("show", `${headSha}:${path}`),
  });
}

if (import.meta.main) {
  const args = process.argv.slice(2);
  if (args.length !== 2 || args.some((arg) => arg.startsWith("-"))) throw new Error("Usage: bun scripts/scope/check-cpui.ts <trusted-base-sha> <candidate-head-sha>");
  const errors = run(args[0]!, args[1]!);
  for (const error of errors) console.error(`cpui-scope: ${error}`);
  console.log(`cpui-scope: ${errors.length ? "FAIL" : "PASS"}`);
  process.exitCode = errors.length ? 1 : 0;
}
