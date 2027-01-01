#!/usr/bin/env bun
/**
 * Bulk scope-approval procedure for the CPUI freeze ledger (#1071/#1074).
 *
 * 2026-12-18 contract revision: the gate no longer consults
 * scope/content approvals for ordinary diffs — `check-cpui.ts` enforces
 * layer-state integrity and the frozen surface guard. This legacy tool
 * cannot install #1789 feature grants.
 * This tool is retained so existing ledger records stay well-formed and
 * revocable; new ordinary changes do not need it. It remains the
 * reviewed procedure that produces approval records recorded in
 * `../../docs/migration/cpui/layer-state.json` when a change genuinely
 * needs ledger bookkeeping:
 *
 *   1. `propose <base> <head> <out.json>` enumerates the exact base/head
 *      diff, classifies every protected hunk and every product input
 *      (binary assets, declared generation inputs) against the canonical
 *      sources, and emits a proposal plus a readable review manifest.
 *      Anything the classifier cannot place is emitted as `REVIEW` and
 *      makes `install` fail — classification is evidence for review,
 *      never self-authorization.
 *   2. An independent reviewer inspects the manifest (per-file diff
 *      summary, frozen-surface scan, canonical references), corrects
 *      categories/reasons in the proposal JSON, and only then runs
 *   3. `install <proposal.json> <state-file>` which re-derives the diff,
 *      verifies every approval binds an exact hunk digest / blob pair,
 *      verifies every canonical evidence hash against the merge-base
 *      content, verifies complete coverage (no unapproved protected
 *      hunk, no unapproved product input, no stale approval), and only
 *      then merges the batch into the state file (#1144): approvals
 *      are stamped with the candidate provenance. An exact approval key
 *      (path/blob/digest, or path/blob pair for content approvals) that
 *      two candidates independently approved with identical reviewed
 *      content is ONE record carrying every reviewed usage basis
 *      (`uses`): revoking or refreshing one candidate removes only its
 *      own basis and the record is reclaimed when the last basis is
 *      gone, so parallel candidates sharing hunks never destroy each
 *      other's approvals. Differing reviewed content on a shared key
 *      still fails closed as INSTALL_CONFLICT. Records predating
 *      `uses` keep their single-`provenance` semantics and migrate by
 *      re-install, never by invented ownership.
 *      The read-merge-write runs under a lockfile with an atomic
 *      rename so concurrent installs cannot lost-update each other.
 *      The installed state reaches the trusted base exclusively
 *      through the normal reviewed PR path — candidates can never
 *      mint approvals for themselves.
 *
 *   Product-input registrations are persistent protection state, not
 *   candidate-owned approvals (#1144): re-presenting an identical
 *   registration is an idempotent no-op that preserves the standing
 *   record and its provenance. To intentionally change a standing
 *   registration's reason/canonical, the reviewer sets `"replace":
 *   true` on that proposal entry — anything else fails closed as
 *   INSTALL_CONFLICT.
 *
 * Usage:
 *   bun scripts/cpui/scope-approvals.ts propose <base> <head> <out.json>
 *   bun scripts/cpui/scope-approvals.ts install <proposal.json> <state-file>
 */
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdirSync, openSync, closeSync, readFileSync, renameSync, statSync, unlinkSync, writeFileSync } from "node:fs";
import { dirname } from "node:path";
import { inspectChanges, digest, validateState, mergeInstallations, revokeInstallations, type Change, type InstallProvenance, type LayerState, type Approval, type ContentApproval } from "../scope/check-cpui.ts";

const git = (...args: string[]) => execFileSync("git", args, { encoding: "utf8", maxBuffer: 64 * 1024 * 1024 });
const gitBytes = (...args: string[]) => execFileSync("git", args, { maxBuffer: 64 * 1024 * 1024 });
const sha256 = (b: Buffer | string) => createHash("sha256").update(b).digest("hex");
const ZERO = "0".repeat(40);

type Category = "canonical-layout" | "foundation" | "frozen-removal";
type Canon = { path: string; sha256: string };

/**
 * Canonical evidence for NEW proposals/installs must live in the
 * canonical product sources at their current paths (`web/src/` since
 * the #1646 root consolidation). The pre-consolidation `src/` spelling
 * is intentionally NOT accepted here: `verifyProposal` re-hashes every
 * canonical entry against the merge-base, so a stale `src/` path can
 * never bind current content — and this tool only ever produces new
 * records. `src/` remains a valid *recorded* spelling solely inside
 * `docs/migration/cpui/layer-state.json`, whose historical approvals
 * `check-cpui.ts` `validateState` still accepts verbatim.
 */
const CANON_ROOT = /^(web\/src\/|docs\/design\/)/;

/**
 * Visual/structural canonical for CPUI product-shell hunks (ADR-0043,
 * #1309/#1318): the Pen node/variant → implementation → acceptance map
 * plus the actual Pen source. `canonical-layout` approvals bind both:
 * the spec doc AND `hoxay-shell.pen` itself, so a Pen edit invalidates
 * the approval even when the map document is untouched (the .pen git
 * blob SHA is the content identity). Electron sources remain the
 * behavior contract where Pen is silent. Non-visual categories
 * (foundation etc.) never bind Pen evidence.
 */
const PEN_CANONICAL = "docs/design/cpui/pen-canonical.md";
const PEN_SOURCE = "docs/design/mockups/hoxay-shell.pen";
const PEN_DOCS = [PEN_CANONICAL, PEN_SOURCE];
const withPenCanonical = <T extends { category: Category; canonical: string[]; reason: string }>(cls: T): T =>
  cls.category === "canonical-layout"
    ? { ...cls, canonical: [...cls.canonical, ...PEN_DOCS.filter((p) => !cls.canonical.includes(p))] }
    : cls;

/**
 * Per-path classification reviewed against the #908 2026-12-04 contract
 * and the canonical sources (Electron semantics + Pen visuals,
 * ADR-0043). `null` category means the file
 * needs explicit reviewer classification — install refuses REVIEW rows.
 * The fifth element is the admission layer (#1071 2026-12-16 P0):
 * which layer contract admits the change, judged separately from the
 * hunk's canonical provenance. `REVIEW` forces the reviewer to assign
 * admission per record on mixed-layer files.
 */
type Admission = "L0" | "L1a" | "L1b" | "L1c" | "L1d" | "L2" | "L3" | "L4" | "L5" | "foundation" | "REVIEW";
const CLASSIFICATION: [RegExp, Category, string[], string, Admission][] = [
  // --- frozen L4/L5 scope: surface components and plugin data paths.
  //     Install refuses these while the owning layer is frozen; after
  //     a formal unfreeze the same admission tag admits the work.
  [/crates\/ui-cpui\/src\/components\/surfaces\//, "canonical-layout",
    ["docs/design/cpui/pen-canonical.md"],
    "Ported plugin surface component — frozen L4 scope until the L4 unfreeze", "L4"],
  [/crates\/ui-cpui\/src\/components\/worktrees_surface\.rs$/, "canonical-layout",
    ["docs/design/cpui/pen-canonical.md"],
    "Ported worktrees surface component — frozen L4 scope until the L4 unfreeze", "L4"],
  // --- canonical product shell (L1b re-acceptance, #1015) ---
  [/crates\/ui-cpui\/src\/chrome\/shell.rs$/, "canonical-layout",
    ["web/src/AppShell.tsx", "web/src/shell/chrome/WorkspaceSidebar.tsx", "web/src/shell/canvas/workspace.tsx", "web/src/shell/chrome/WorkspaceHeader.tsx", "web/src/shell/chrome/TabStrip.tsx"],
    "Canonical app shell regions: sidebar/list, workspace header + tab strip, multi-pane canvas", "L1b"],
  [/crates\/ui-cpui\/src\/chrome\/sidebar.rs$/, "canonical-layout",
    ["web/src/shell/chrome/WorkspaceSidebar.tsx", "web/src/shell/chrome/sidebarFrame.tsx"],
    "Canonical workspace sidebar structure and rows", "L1b"],
  [/crates\/ui-cpui\/src\/components\/nav\/shell_rows.rs$/, "canonical-layout",
    ["web/src/shell/chrome/WorkspaceRow.tsx", "web/src/shell/chrome/AgentRow.tsx"],
    "Canonical workspace/agent row metrics and content", "L1b"],
  [/crates\/ui-cpui\/src\/components\/nav\/workspace_sidebar.rs$/, "canonical-layout",
    ["web/src/shell/chrome/WorkspaceSidebar.tsx"],
    "Canonical workspace sidebar composition", "L1b"],
  [/crates\/ui-cpui\/src\/chrome\/right_panel.rs$/, "canonical-layout",
    ["web/src/shell/panels/RightPanel.tsx"],
    "Canonical right-panel surface registry, dock/resize/overlay structure", "L1b"],
  [/crates\/ui-cpui\/src\/app\/product.rs$/, "canonical-layout",
    ["web/src/AppShell.tsx"],
    "Canonical product shell composition and shell-grain parity", "L1b"],
  [/crates\/ui-cpui\/src\/state\/pane_duplicate.rs$/, "canonical-layout",
    ["web/src/components/dialogs/PaneDuplicateDialog.tsx"],
    "Canonical pane-copy dialog data path (conversations history + agent.read fallback + agent.prompt submit)", "L1b"],
  [/crates\/ui-cpui\/src\/theme\/palette.rs$/, "canonical-layout",
    ["web/src/shell/overlays/CommandMenu.tsx"],
    "Canonical command palette structure", "L1b"],
  [/crates\/ui-cpui\/src\/plugins\/agent\/controls.rs$/, "canonical-layout",
    ["web/src/shell/plugins/agent/controls.ts"],
    "Canonical controls helpers", "L1b"],
  [/crates\/ui-cpui\/src\/infra\/mount.rs$/, "canonical-layout",
    ["web/src/AppShell.tsx"],
    "Canonical shell mount composition", "L1b"],
  [/crates\/ui-cpui\/src\/theme\/tokens.rs$/, "canonical-layout",
    ["web/src/index.css"],
    "Canonical design tokens parity with web/src/index.css", "L1b"],
  [/crates\/ui-cpui\/src\/theme\/grain.rs$/, "canonical-layout",
    ["web/src/index.css"],
    "Canonical --surface-grain parity (web/src/index.css surface-grain utility)", "L1b"],
  [/crates\/ui-cpui\/src\/theme\/lucide.rs$/, "canonical-layout",
    ["web/src/shell/panels/RightPanel.tsx", "web/src/components/ui/overlays/menu.tsx"],
    "Canonical lucide glyph tables generated from lucide-react by scripts/icons/gen-lucide.ts", "L1b"],
  [/crates\/ui-cpui\/src\/components\/feedback\/agent_status.rs$/, "canonical-layout",
    ["web/src/components/agent/statusBadge.tsx", "web/src/shell/chrome/AgentRow.tsx"],
    "Canonical agent status badge parity", "L1b"],
  [/crates\/ui-cpui\/src\/components\/overlays\/menu.rs$/, "canonical-layout",
    ["web/src/components/ui/overlays/menu.tsx", "web/src/components/ui/overlays/context-menu.tsx"],
    "Canonical MenuItem sm spec parity", "L1b"],
  [/crates\/ui-cpui\/src\/components\/overlays\/popover.rs$/, "canonical-layout",
    ["web/src/components/ui/overlays/popover.tsx"],
    "Canonical popover surface contract", "L1b"],
  [/crates\/ui-cpui\/src\/components\/overlays\/tooltip.rs$/, "canonical-layout",
    ["web/src/components/ui/overlays/tooltip.tsx"],
    "Canonical tooltip parity", "L1b"],
  [/crates\/ui-cpui\/src\/components\/feedback\/toast.rs$/, "canonical-layout",
    ["web/src/components/ui/feedback/toast.tsx", "web/src/shell/overlays/NoticeToasts.tsx"],
    "Canonical toast parity", "L1b"],
  [/crates\/ui-cpui\/src\/components\/overlays\/settings_modal.rs$/, "canonical-layout",
    ["web/src/shell/overlays/SettingsModal.tsx"],
    "Canonical settings modal token/metric parity", "L1b"],
  // --- foundation: engine, bridge, terminal, build ---
  [/crates\/terminal-(?:core|view)\/src\/awaiting_input\.rs$/, "foundation",
    ["web/src/lib/ghostty/input/awaiting.ts"],
    "Shared awaiting-input detector shared by the terminal legs (awaiting.ts parity, #1248)"],
  [/crates\/terminal-(?:core|view)\//, "foundation",
    ["docs/design/terminal-io.md"],
    "Shared terminal engine/view crate — foundation plumbing for the CPUI product"],
  [/crates\/ui-cpui\/src\/host\/bridge.rs$/, "foundation",
    ["docs/design/parity/herdr.md"],
    "Bridge host plumbing for the CPUI shell (foundation, not surface work)", "foundation"],
  [/crates\/ui-cpui\/src\/terminal\//, "foundation",
    ["docs/design/terminal-io.md"],
    "Terminal attach/metrics/surface foundation (canonical terminal-io contract)", "L1d"],
  [/crates\/terminal-surface\//, "foundation",
    ["docs/design/terminal-io.md"],
    "Shared DOM-free terminal surface state machine — the differential-tested core every UI leg consumes (canonical terminal-io contract)", "L1d"],
  [/crates\/terminal-view\//, "foundation",
    ["docs/design/terminal-io.md"],
    "GPUI terminal view/surface foundation wrapping the shared terminal-surface core (canonical terminal-io contract)", "L1d"],
  [/crates\/ui-cpui\/src\/host\/terminal\.rs$/, "foundation",
    ["docs/design/terminal-io.md", "docs/design/cpui/window.md"],
    "Terminal host foundation: font metrics ink-box parity, resize propagation, IME lifecycle forensics (#938)", "L1d"],
  [/crates\/ui-cpui\/src\/infra\/forensics\.rs$/, "foundation",
    ["web/src/lib/client/diagProbe.ts"],
    "Forensics/diag event foundation: IME lifecycle event recording (#938 device verification)", "L1d"],
  [/crates\/ui-cpui\/src\/lib\.rs$/, "foundation",
    ["docs/design/cpui/app-shell-layout.md"],
    "Crate surface/module wiring for the CPUI product", "foundation"],
  [/crates\/ui-cpui\/src\/bin\//, "foundation",
    ["docs/design/cpui/window.md"],
    "CPUI binary targets (product entry, paint repro diagnostic)", "L1a"],
  [/crates\/ui-cpui\/tests\//, "foundation",
    ["docs/design/terminal-io.md"],
    "CPUI test targets (font probe)", "foundation"],
  [/crates\/state-projections\//, "foundation",
    ["docs/design/parity/herdr.md", "docs/design/ux/report-copy.md"],
    "State projection foundation shared by UI surfaces (report_copy move + conversations history doc port)", "foundation"],
  [/crates\/herdr-bridge\//, "foundation",
    ["docs/design/parity/herdr.md"],
    "Bridge foundation fixes required by the CPUI shell", "foundation"],
  [/vendor\/cpui(?:-render)?\//, "foundation",
    ["docs/design/cpui/rendering-input.md"],
    "Vendored cpui engine patches recorded in PATCH.md (icon_strokes, ink_box, damage, text shaping)", "foundation"],
  [/^Cargo\.(toml|lock)$|^\.cargo\//, "foundation",
    ["docs/design/cpui/app-shell-layout.md"],
    "Workspace manifest changes for the CPUI product crate", "foundation"],
];

/**
 * Mixed-layer files that carry both admitted L1b work and frozen
 * L4/L5 surface/plugin hunks (#1071 2026-12-16 P0: `shell.rs`,
 * `surface_data.rs`, `product.rs`, `sidebar.rs`, `right_panel.rs`,
 * `mount.rs`, `controls.rs` all did). Path-level auto-classification
 * cannot see inside a hunk, so proposals on these paths emit
 * `admission: "REVIEW"` — install refuses until the reviewer assigns
 * the admitting layer per record. Single-domain files keep their
 * table admission.
 */
const MIXED_PATHS: RegExp[] = [
  /crates\/ui-cpui\/src\/chrome\/shell\.rs$/,
  /crates\/ui-cpui\/src\/chrome\/sidebar\.rs$/,
  /crates\/ui-cpui\/src\/chrome\/right_panel\.rs$/,
  /crates\/ui-cpui\/src\/app\/product\.rs$/,
  /crates\/ui-cpui\/src\/infra\/mount\.rs$/,
  /crates\/ui-cpui\/src\/plugins\/agent\/controls\.rs$/,
];
const isMixedPath = (path: string) => MIXED_PATHS.some((re) => re.test(path));

/** Declared indirect product inputs (trusted-base contract content). */
const DECLARED_INPUTS: { path: string; reason: string; canonical: string[] }[] = [
  {
    path: "scripts/icons/gen-lucide.ts",
    reason: "Generation source for crates/ui-cpui/src/theme/lucide.rs — changes to the glyph pipeline must be reviewed like product code",
    canonical: ["web/src/shell/panels/RightPanel.tsx", "web/src/components/ui/overlays/menu.tsx"],
  },
];

/** Product inputs needing exact content approval (proposed categories). */
const CONTENT_CLASSIFICATION: [RegExp, Category, string[], string][] = [
  [/^crates\/ui-cpui\/src\/theme\/surface-grain\.png$/, "canonical-layout",
    ["web/src/index.css"],
    "Canonical --surface-grain tile consumed via include_bytes! in crates/ui-cpui/src/theme/grain.rs"],
  [/^scripts\/icons\/gen-lucide\.ts$/, "foundation",
    ["web/src/shell/panels/RightPanel.tsx"],
    "Generation source for crates/ui-cpui/src/theme/lucide.rs (declared product input)"],
];

/** Admission ids a proposal record may carry; install maps them onto
 * the trusted state's `{layer, issue}` shape (#1071). `REVIEW` is a
 * proposal-only sentinel — install and the gate both refuse it. */
const ADMISSION_IDS = ["L0", "L1a", "L1b", "L1c", "L1d", "L2", "L3", "L4", "L5", "foundation"] as const;

function canonicalAt(rev: string, paths: string[]): Canon[] {
  return paths.map((path) => {
    if (!CANON_ROOT.test(path)) throw new Error(`canonical evidence outside web/src//src//docs/design/: ${path}`);
    return { path, sha256: sha256(gitBytes("show", `${rev}:${path}`)) };
  });
}

function classify(path: string): { category: Category; canonical: string[]; reason: string; admission: Admission } | null {
  for (const [re, category, canonical, reason, admission] of CLASSIFICATION) {
    if (re.test(path)) {
      const cls = withPenCanonical({ category, canonical, reason });
      // Mixed-layer files cannot be admitted by path alone (#1071 P0):
      // every record on them requires the reviewer's per-hunk layer.
      return { ...cls, admission: isMixedPath(path) ? "REVIEW" : admission };
    }
  }
  return null;
}

function contentClassify(path: string): { category: Category; canonical: string[]; reason: string; admission: Admission } | null {
  for (const [re, category, canonical, reason] of CONTENT_CLASSIFICATION) {
    if (re.test(path)) return { ...withPenCanonical({ category, canonical, reason }), admission: "foundation" };
  }
  return null;
}

const protectedPath = (path: string) => /^(crates\/(?!herdr-ui\/)|vendor\/cpui(?:-render)?\/|spikes\/cpui\/)/.test(path)
  || /(^|\/)Cargo\.(toml|lock)$/.test(path) || path.startsWith(".cargo/")
  || (path.endsWith(".rs") && !path.startsWith("crates/herdr-ui/"));

type Proposal = {
  base: string;
  head: string;
  mergeBase: string;
  /** Owning PR number and review proof stamped onto every installed record (#1144). */
  pr?: number;
  reviewRef?: string;
  scopeApprovals: { path: string; baseBlob: string; hunkSha256: string; category: Category | "REVIEW"; canonical: Canon[]; reason: string; admission: Admission }[];
  contentApprovals: { path: string; baseBlob: string | null; headBlob: string | null; category: Category | "REVIEW"; canonical: Canon[]; reason: string; admission: Admission }[];
  productInputs: { path: string; reason: string; canonical: Canon[]; replace?: boolean }[];
  review: string[];
};

function propose(base: string, head: string, meta: { pr?: number; reviewRef?: string } = {}): Proposal {
  const mergeBase = git("merge-base", base, head).trim();
  const changes = inspectChanges(base, head);
  const proposal: Proposal = { base, head, mergeBase, ...meta, scopeApprovals: [], contentApprovals: [], productInputs: [], review: [] };

  const declaredPaths = new Set(DECLARED_INPUTS.map((d) => d.path));
  for (const change of changes) {
    const prot = protectedPath(change.path);
    const isInput = !prot && (change.productInput === true || declaredPaths.has(change.path));
    if (!prot && !isInput) continue;
    if (prot) {
      if (change.binary || !change.hunks.length) {
        // Protected binary/mode-only/empty changes are product inputs
        // too — they need exact content approval, never hunk approval.
        const cls = contentClassify(change.path) ?? classify(change.path);
        if (!cls) {
          proposal.review.push(`${change.path}: protected binary/mode-only/empty change needs content approval classification`);
          continue;
        }
        proposal.contentApprovals.push({
          path: change.path,
          baseBlob: change.baseBlob === ZERO ? null : change.baseBlob,
          headBlob: change.headBlob,
          category: cls.category,
          canonical: canonicalAt(mergeBase, cls.canonical),
          reason: `${cls.reason} (#1015 L1b re-acceptance)`,
          admission: cls.admission,
        });
        continue;
      }
      const cls = classify(change.path);
      if (!cls) {
        proposal.review.push(`${change.path}: no classification rule — reviewer must assign category/canonical/reason/admission`);
        for (const h of change.hunks) {
          proposal.scopeApprovals.push({ path: change.path, baseBlob: change.baseBlob, hunkSha256: digest(h), category: "REVIEW", canonical: [], reason: "UNCLASSIFIED PATH", admission: "REVIEW" });
        }
        continue;
      }
      const canonical = canonicalAt(mergeBase, cls.canonical);
      for (const h of change.hunks) {
        proposal.scopeApprovals.push({ path: change.path, baseBlob: change.baseBlob, hunkSha256: digest(h), category: cls.category, canonical, reason: `${cls.reason} (#1015 L1b re-acceptance)`, admission: cls.admission });
      }
      continue;
    }
    // Non-protected product input (include_* target).
    const cls = contentClassify(change.path);
    if (!cls) {
      proposal.review.push(`${change.path}: product input without content classification — reviewer must assign`);
      proposal.contentApprovals.push({
        path: change.path,
        baseBlob: change.baseBlob === ZERO ? null : change.baseBlob,
        headBlob: change.headBlob,
        category: "REVIEW", canonical: [], reason: "UNCLASSIFIED PRODUCT INPUT", admission: "REVIEW",
      });
      continue;
    }
    proposal.contentApprovals.push({
      path: change.path,
      baseBlob: change.baseBlob === ZERO ? null : change.baseBlob,
      headBlob: change.headBlob,
      category: cls.category,
      canonical: canonicalAt(mergeBase, cls.canonical),
      reason: `${cls.reason} (#1015 L1b re-acceptance)`,
      admission: cls.admission,
    });
  }

  // Declared indirect inputs are contract content, not diff content.
  for (const input of DECLARED_INPUTS) {
    proposal.productInputs.push({ path: input.path, reason: input.reason, canonical: canonicalAt(mergeBase, input.canonical) });
  }
  return proposal;
}

function verifyProposal(proposal: Proposal): string[] {
  const errors: string[] = [];
  if (proposal.pr !== undefined && (!Number.isInteger(proposal.pr) || proposal.pr <= 0)) errors.push(`PROPOSAL_PR: invalid pr ${proposal.pr}`);
  if (proposal.reviewRef !== undefined && (typeof proposal.reviewRef !== "string" || !proposal.reviewRef.trim() || proposal.reviewRef.length > 500)) errors.push("PROPOSAL_REVIEW: reviewRef must be a non-empty reference of at most 500 chars");
  const baseSha = git("rev-parse", "--verify", `${proposal.base}^{commit}`).trim();
  const headSha = git("rev-parse", "--verify", `${proposal.head}^{commit}`).trim();
  const mergeBase = git("merge-base", baseSha, headSha).trim();
  if (mergeBase !== proposal.mergeBase) errors.push(`STALE_BASE: proposal mergeBase ${proposal.mergeBase} != current ${mergeBase}`);
  const changes = inspectChanges(baseSha, headSha);
  const prot = (p: string) => protectedPath(p);

  // Exact coverage: every protected hunk and every product input must
  // have exactly one matching approval; no approval may outlive its hunk.
  const hunkKey = (a: { path: string; baseBlob: string; hunkSha256: string }) => `${a.path}${a.baseBlob}${a.hunkSha256}`;
  const actualHunks = new Map<string, Change>();
  for (const c of changes) {
    if (!prot(c.path)) continue;
    if (c.binary || !c.hunks.length) continue; // covered via contentApprovals below
    for (const h of c.hunks) actualHunks.set(hunkKey({ path: c.path, baseBlob: c.baseBlob, hunkSha256: digest(h) }), c);
  }
  const seen = new Set<string>();
  for (const a of proposal.scopeApprovals) {
    const key = hunkKey(a);
    if (a.category === "REVIEW") errors.push(`REVIEW_REQUIRED: ${a.path} hunk=${a.hunkSha256}`);
    if (a.admission === "REVIEW" || !(ADMISSION_IDS as readonly string[]).includes(a.admission)) {
      errors.push(`ADMISSION_REQUIRED: ${a.path} hunk=${a.hunkSha256} needs an installable admission layer (L0-L5/foundation)`);
    }
    if (!actualHunks.has(key)) errors.push(`STALE_APPROVAL: ${a.path} hunk=${a.hunkSha256} baseBlob=${a.baseBlob} matches no diff hunk`);
    if (seen.has(key)) errors.push(`DUPLICATE_APPROVAL: ${a.path} hunk=${a.hunkSha256}`);
    seen.add(key);
    for (const e of a.canonical) {
      if (!CANON_ROOT.test(e.path)) errors.push(`CANONICAL_SCOPE: ${e.path}`);
      else {
        let actual = "";
        try { actual = sha256(gitBytes("show", `${mergeBase}:${e.path}`)); } catch { errors.push(`CANONICAL_MISSING: ${e.path}`); }
        if (actual && actual !== e.sha256) errors.push(`STALE_CANONICAL: ${e.path}`);
      }
    }
    if (a.category === "frozen-removal") {
      const hunk = actualHunks.get(key)?.hunks.find((h) => digest(h) === a.hunkSha256);
      if (hunk?.split("\n").some((l) => l.startsWith("+") && !l.startsWith("+++"))) {
        errors.push(`NOT_REMOVAL: ${a.path} hunk=${a.hunkSha256} adds lines under frozen-removal`);
      }
    }
  }
  for (const key of actualHunks.keys()) {
    if (!seen.has(key)) errors.push(`UNCOVERED_HUNK: ${key}`);
  }

  // Content approvals: exact blob-pair coverage for product inputs.
  const contentKey = (a: { path: string; baseBlob: string | null; headBlob: string | null }) => `${a.path}${a.baseBlob ?? "-"}${a.headBlob ?? "-"}`;
  const actualInputs = new Map<string, Change>();
  const declared = new Set(proposal.productInputs.map((p) => p.path));
  for (const c of changes) {
    const isInput = (prot(c.path) && (c.binary || !c.hunks.length))
      || (!prot(c.path) && (c.productInput === true || declared.has(c.path)));
    if (!isInput) continue;
    actualInputs.set(contentKey({ path: c.path, baseBlob: c.baseBlob === ZERO ? null : c.baseBlob, headBlob: c.headBlob }), c);
  }
  const seenContent = new Set<string>();
  for (const a of proposal.contentApprovals) {
    const key = contentKey(a);
    if (a.category === "REVIEW") errors.push(`REVIEW_REQUIRED: content ${a.path}`);
    if (a.admission === "REVIEW" || !(ADMISSION_IDS as readonly string[]).includes(a.admission)) {
      errors.push(`ADMISSION_REQUIRED: content ${a.path} needs an installable admission layer (L0-L5/foundation)`);
    }
    if (!actualInputs.has(key)) errors.push(`STALE_CONTENT_APPROVAL: ${a.path} base=${a.baseBlob} head=${a.headBlob}`);
    if (seenContent.has(key)) errors.push(`DUPLICATE_CONTENT_APPROVAL: ${a.path}`);
    seenContent.add(key);
    for (const e of a.canonical) {
      if (!CANON_ROOT.test(e.path)) errors.push(`CANONICAL_SCOPE: ${e.path}`);
      else {
        let actual = "";
        try { actual = sha256(gitBytes("show", `${mergeBase}:${e.path}`)); } catch { errors.push(`CANONICAL_MISSING: ${e.path}`); }
        if (actual && actual !== e.sha256) errors.push(`STALE_CANONICAL: ${e.path}`);
      }
    }
  }
  for (const key of actualInputs.keys()) {
    if (!seenContent.has(key)) errors.push(`UNCOVERED_PRODUCT_INPUT: ${key}`);
  }
  for (const p of proposal.productInputs) {
    if (prot(p.path)) errors.push(`PRODUCT_INPUT_PROTECTED: ${p.path} is already scope-covered`);
    if (p.replace !== undefined && typeof p.replace !== "boolean") errors.push(`PRODUCT_INPUT_REPLACE: ${p.path} replace must be a boolean`);
    for (const e of p.canonical) {
      if (!CANON_ROOT.test(e.path)) errors.push(`CANONICAL_SCOPE: ${e.path}`);
      else {
        let actual = "";
        try { actual = sha256(gitBytes("show", `${mergeBase}:${e.path}`)); } catch { errors.push(`CANONICAL_MISSING: ${e.path}`); }
        if (actual && actual !== e.sha256) errors.push(`STALE_CANONICAL: ${e.path}`);
      }
    }
  }
  return errors;
}

/**
 * Serialize read-merge-write on the state file (#1144). The lockfile
 * is created with O_EXCL; a lock older than STALE_MS is treated as
 * crashed and reclaimed. The state write itself is tmp+rename so a
 * reader never observes a partial file.
 */
const LOCK_STALE_MS = 120_000;
const LOCK_TIMEOUT_MS = 30_000;

function withStateLock<T>(statePath: string, fn: () => T): T {
  const lockPath = `${statePath}.lock`;
  mkdirSync(dirname(statePath), { recursive: true });
  const deadline = Date.now() + LOCK_TIMEOUT_MS;
  let fd = -1;
  for (;;) {
    try {
      fd = openSync(lockPath, "wx");
      writeFileSync(fd, `${process.pid} ${new Date().toISOString()}\n`);
      break;
    } catch (e) {
      if ((e as NodeJS.ErrnoException).code !== "EEXIST") throw e;
      try {
        if (Date.now() - statSync(lockPath).mtimeMs > LOCK_STALE_MS) unlinkSync(lockPath);
      } catch { /* lock vanished or unreadable — retry */ }
      if (Date.now() > deadline) {
        console.error(`cpui-approvals: state lock ${lockPath} held beyond ${LOCK_TIMEOUT_MS}ms; remove it if the holder crashed`);
        process.exit(1);
      }
      Bun.sleepSync(100);
    }
  }
  try {
    return fn();
  } finally {
    closeSync(fd);
    try { unlinkSync(lockPath); } catch { /* already gone */ }
  }
}

function install(proposalPath: string, statePath: string): void {
  const proposal = JSON.parse(readFileSync(proposalPath, "utf8")) as Proposal;
  const errors = verifyProposal(proposal);
  if (errors.length) {
    for (const e of errors) console.error(`cpui-approvals: ${e}`);
    console.error(`cpui-approvals: FAIL (${errors.length} problem(s))`);
    process.exit(1);
  }
  const baseSha = git("rev-parse", "--verify", `${proposal.base}^{commit}`).trim();
  const headSha = git("rev-parse", "--verify", `${proposal.head}^{commit}`).trim();
  const provenance: InstallProvenance = {
    base: baseSha, head: headSha, mergeBase: proposal.mergeBase,
    ...(proposal.pr !== undefined ? { pr: proposal.pr } : {}),
    ...(proposal.reviewRef !== undefined ? { review: proposal.reviewRef } : {}),
  };
  withStateLock(statePath, () => {
    const state = JSON.parse(readFileSync(statePath, "utf8")) as LayerState;
    const preErrors = validateState(state);
    if (preErrors.length) {
      for (const e of preErrors) console.error(`cpui-approvals: ${e}`);
      console.error("cpui-approvals: FAIL (existing state invalid; refusing to merge)");
      process.exitCode = 1;
      return;
    }
    // `canonical-layout` approvals must bind the Pen source (#1318,
    // ADR-0043, #1071): the auto-classifier always appends it, so a
    // reviewer-classified REVIEW row that omits it is incomplete
    // evidence, not an alternative canonical. Enforce at install —
    // records predating the binding are untouched because this check
    // only inspects the incoming reviewed batch, and reviewed content
    // is never silently rewritten. Records stored before the binding
    // existed keep their old canonical until a candidate naturally
    // re-installs; nothing is retro-fitted in bulk (#1144).
    const missingPen = [...proposal.scopeApprovals, ...proposal.contentApprovals]
      .filter((a) => a.category === "canonical-layout"
        && PEN_DOCS.some((doc) => !a.canonical.some((c) => c.path === doc)));
    if (missingPen.length) {
      for (const a of missingPen) {
        console.error(`cpui-approvals: ${a.path}: canonical-layout approval lacks the Pen source binding; add ${PEN_DOCS.join(" + ")} (hashes at mergeBase ${proposal.mergeBase}) to canonical`);
      }
      console.error(`cpui-approvals: FAIL (${missingPen.length} canonical-layout approval(s) missing Pen source binding)`);
      process.exitCode = 1;
      return;
    }
    // Admission (#1071 2026-12-16 P0): every installed record carries
    // the layer contract that admits it, resolved against the trusted
    // state's layer inventory. An admission naming a frozen layer is
    // refused — frozen scope stays frozen until the layer-state
    // transition itself is accepted; provenance can never outrank it.
    const resolveAdmission = (a: { path: string; admission: Admission }, kind: string): { layer: string; issue?: number } | null => {
      if (!(ADMISSION_IDS as readonly string[]).includes(a.admission)) {
        console.error(`cpui-approvals: ${kind} ${a.path}: admission must be one of ${ADMISSION_IDS.join("/")} (got ${a.admission})`);
        return null;
      }
      if (a.admission === "foundation") return { layer: "foundation" };
      const entry = state.layers[a.admission];
      if (entry === undefined) {
        console.error(`cpui-approvals: ${kind} ${a.path}: admission layer ${a.admission} is not in the trusted layer inventory`);
        return null;
      }
      if (entry.status === "frozen") {
        console.error(`cpui-approvals: ${kind} ${a.path}: admission ${a.admission} is frozen in the trusted state — wait for the layer's formal unfreeze (#1071)`);
        return null;
      }
      return { layer: a.admission, issue: entry.issue };
    };
    const scopeBatch: Approval[] = [];
    const contentBatch: ContentApproval[] = [];
    let admissionErrors = 0;
    for (const a of proposal.scopeApprovals) {
      const admission = resolveAdmission(a, "scope approval");
      if (admission === null) { admissionErrors++; continue; }
      scopeBatch.push({
        path: a.path, baseBlob: a.baseBlob, hunkSha256: a.hunkSha256,
        category: a.category as Category, canonical: a.canonical, reason: a.reason, admission,
      });
    }
    for (const a of proposal.contentApprovals) {
      const admission = resolveAdmission(a, "content approval");
      if (admission === null) { admissionErrors++; continue; }
      contentBatch.push({
        path: a.path, baseBlob: a.baseBlob, headBlob: a.headBlob,
        category: a.category as Category, canonical: a.canonical, reason: a.reason, admission,
      });
    }
    if (admissionErrors) {
      console.error(`cpui-approvals: FAIL (${admissionErrors} admission problem(s))`);
      process.exitCode = 1;
      return;
    }
    const merged = mergeInstallations(state, {
      scopeApprovals: scopeBatch,
      contentApprovals: contentBatch,
      productInputs: proposal.productInputs.map((p) => ({
        path: p.path, reason: p.reason, canonical: p.canonical,
        ...(p.replace === true ? { replace: true } : {}),
      })),
    }, provenance);
    const stateErrors = [...merged.errors, ...validateState(merged.state)];
    if (stateErrors.length) {
      for (const e of stateErrors) console.error(`cpui-approvals: ${e}`);
      console.error(`cpui-approvals: FAIL (${stateErrors.length} problem(s))`);
      process.exitCode = 1;
      return;
    }
    const tmp = `${statePath}.tmp-${process.pid}`;
    writeFileSync(tmp, JSON.stringify(merged.state, null, 2) + "\n");
    renameSync(tmp, statePath);
    console.log(`cpui-approvals: installed ${proposal.scopeApprovals.length} hunk approvals, ${proposal.contentApprovals.length} content approvals, ${proposal.productInputs.length} product inputs (candidate ${provenance.head.slice(0, 12)}; preserved other candidates' records) -> ${statePath}`);
  });
}

/**
 * Surgical revocation for individually mis-admitted approvals (#1071
 * 2026-12-16 P0): removes exactly the records named in a keys file —
 * JSONL of `{"path","baseBlob","hunkSha256"}` for scope approvals or
 * `{"path","baseBlob","headBlob"}` for content approvals — and leaves
 * every other record, including approvals owned by the same candidate,
 * untouched. This is the corrective path for越境 approvals admitted
 * under pre-contract provenance; it never rewrites hunk content.
 */
function revokeByKeys(statePath: string, keysPath: string): void {
  const keys = readFileSync(keysPath, "utf8").split("\n").filter((l) => l.trim()).map((l, i) => {
    try { return JSON.parse(l) as Record<string, unknown>; }
    catch { console.error(`cpui-approvals: keys file line ${i + 1} is not JSON`); process.exit(2); }
  });
  const scopeKeys = new Set(keys.filter((k) => typeof k.hunkSha256 === "string").map((k) => `${k.path} ${k.baseBlob} ${k.hunkSha256}`));
  const contentKeys = new Set(keys.filter((k) => "headBlob" in k).map((k) => `${k.path} ${k.baseBlob ?? "-"} ${k.headBlob ?? "-"}`));
  if (!scopeKeys.size && !contentKeys.size) {
    console.error("cpui-approvals: keys file names no scope or content approval keys");
    process.exit(2);
  }
  withStateLock(statePath, () => {
    const state = JSON.parse(readFileSync(statePath, "utf8")) as LayerState;
    const preErrors = validateState(state);
    if (preErrors.length) {
      for (const e of preErrors) console.error(`cpui-approvals: ${e}`);
      console.error("cpui-approvals: FAIL (existing state invalid; refusing to revoke)");
      process.exitCode = 1;
      return;
    }
    const before = state.scopeApprovals.length + (state.contentApprovals ?? []).length;
    state.scopeApprovals = state.scopeApprovals.filter((a) => !scopeKeys.has(`${a.path} ${a.baseBlob} ${a.hunkSha256}`));
    state.contentApprovals = (state.contentApprovals ?? []).filter((a) => !contentKeys.has(`${a.path} ${a.baseBlob ?? "-"} ${a.headBlob ?? "-"}`));
    const removed = before - state.scopeApprovals.length - (state.contentApprovals ?? []).length;
    const unmatched = keys.length - removed;
    if (unmatched > 0) console.error(`cpui-approvals: warning: ${unmatched} key(s) matched no record`);
    const stateErrors = validateState(state);
    if (stateErrors.length) {
      for (const e of stateErrors) console.error(`cpui-approvals: ${e}`);
      console.error(`cpui-approvals: FAIL (${stateErrors.length} problem(s))`);
      process.exitCode = 1;
      return;
    }
    const tmp = `${statePath}.tmp-${process.pid}`;
    writeFileSync(tmp, JSON.stringify(state, null, 2) + "\n");
    renameSync(tmp, statePath);
    console.log(`cpui-approvals: revoked ${removed} approval record(s) by exact key -> ${statePath}`);
  });
}

/**
 * Explicit reclamation for consumed/closed/revoked installs (#1144).
 * Removes the matched usage bases (`--head` and/or `--pr`, ANDed) from
 * every approval record: a record shared by several candidates loses
 * only the matched bases and is reclaimed when its last basis is
 * gone; legacy single-`provenance` records keep their old semantics.
 * Product-input registrations additionally require --include-inputs so
 * a routine approval revoke never silently drops protection coverage.
 * The change reaches the trusted base only through the normal reviewed
 * PR path, same as install.
 */
function revoke(args: string[]): void {
  const [statePath, ...rest] = args;
  let head: string | undefined;
  let pr: number | undefined;
  let keysPath: string | undefined;
  let includeInputs = false;
  for (let i = 0; i < rest.length; i++) {
    const arg = rest[i]!;
    if (arg === "--head" && rest[i + 1] !== undefined) head = rest[++i];
    else if (arg === "--pr" && rest[i + 1] !== undefined) pr = Number(rest[++i]);
    else if (arg === "--keys" && rest[i + 1] !== undefined) keysPath = rest[++i];
    else if (arg === "--include-inputs") includeInputs = true;
    else {
      console.error(`cpui-approvals: unknown revoke argument ${arg}`);
      process.exit(2);
    }
  }
  if (statePath === undefined || (keysPath === undefined && head === undefined && pr === undefined)) {
    console.error("usage: bun scripts/cpui/scope-approvals.ts revoke <state-file> (--head <40-hex-sha> [--pr <n>] | --keys <keys.jsonl>) [--include-inputs]");
    process.exit(2);
  }
  if (keysPath !== undefined && (head !== undefined || pr !== undefined)) {
    console.error("cpui-approvals: --keys is mutually exclusive with --head/--pr");
    process.exit(2);
  }
  if (keysPath !== undefined) { revokeByKeys(statePath, keysPath); return; }
  if (head !== undefined && !/^[0-9a-f]{40}$/.test(head)) {
    console.error(`cpui-approvals: --head must be a full 40-char SHA (got: ${head})`);
    process.exit(2);
  }
  if (pr !== undefined && (!Number.isInteger(pr) || pr <= 0)) {
    console.error(`cpui-approvals: --pr must be a positive integer (got: ${pr})`);
    process.exit(2);
  }
  withStateLock(statePath, () => {
    const state = JSON.parse(readFileSync(statePath, "utf8")) as LayerState;
    const preErrors = validateState(state);
    if (preErrors.length) {
      for (const e of preErrors) console.error(`cpui-approvals: ${e}`);
      console.error("cpui-approvals: FAIL (existing state invalid; refusing to revoke)");
      process.exitCode = 1;
      return;
    }
    const { state: next, removed } = revokeInstallations(state, { head, pr }, { includeInputs });
    const stateErrors = validateState(next);
    if (stateErrors.length) {
      for (const e of stateErrors) console.error(`cpui-approvals: ${e}`);
      console.error(`cpui-approvals: FAIL (${stateErrors.length} problem(s))`);
      process.exitCode = 1;
      return;
    }
    const tmp = `${statePath}.tmp-${process.pid}`;
    writeFileSync(tmp, JSON.stringify(next, null, 2) + "\n");
    renameSync(tmp, statePath);
    console.log(`cpui-approvals: revoked ${removed.scopeApprovals} scope / ${removed.contentApprovals} content / ${removed.productInputs} product-input records (head=${head ?? "*"} pr=${pr ?? "*"}) -> ${statePath}`);
  });
}

const [cmd, ...args] = process.argv.slice(2);
if (cmd === "propose" && args.length >= 3) {
  const meta: { pr?: number; reviewRef?: string } = {};
  for (let i = 3; i < args.length; i++) {
    if (args[i] === "--pr" && args[i + 1] !== undefined) meta.pr = Number(args[++i]);
    else if (args[i] === "--review" && args[i + 1] !== undefined) meta.reviewRef = args[++i];
    else {
      console.error(`cpui-approvals: unknown propose argument ${args[i]}`);
      process.exit(2);
    }
  }
  const proposal = propose(args[0]!, args[1]!, meta);
  writeFileSync(args[2]!, JSON.stringify(proposal, null, 2) + "\n");
  const manifest = [
    `# scope approval proposal`,
    ``,
    `base=${proposal.base} head=${proposal.head} mergeBase=${proposal.mergeBase}`,
    `pr=${proposal.pr ?? "-"} review=${proposal.reviewRef ?? "-"}`,
    `scopeApprovals=${proposal.scopeApprovals.length} contentApprovals=${proposal.contentApprovals.length} productInputs=${proposal.productInputs.length}`,
    ``,
    `## review items`,
    ...(proposal.review.length ? proposal.review.map((r) => `- ${r}`) : ["- none"]),
    ``,
    `note: reviewer-classified canonical-layout entries must bind the Pen source`,
    `(${PEN_CANONICAL} + ${PEN_SOURCE} at mergeBase) same as auto-classified ones (#1318/ADR-0043); install warns when absent.`,
    ``,
    `## per-file summary`,
    ...Object.entries(
      proposal.scopeApprovals.reduce<Record<string, { n: number; category: string }>>((acc, a) => {
        acc[a.path] ??= { n: 0, category: String(a.category) };
        acc[a.path]!.n += 1;
        return acc;
      }, {}),
    ).map(([p, v]) => `- ${p}: ${v.n} hunks [${v.category}]`),
  ].join("\n");
  writeFileSync(args[2]!.replace(/\.json$/, ".manifest.md"), manifest + "\n");
  console.log(manifest);
} else if (cmd === "install" && args.length === 2) {
  install(args[0]!, args[1]!);
} else if (cmd === "revoke") {
  revoke(args);
} else {
  console.error("usage: bun scripts/cpui/scope-approvals.ts propose <base> <head> <out.json> [--pr <n>] [--review <ref>] | install <proposal.json> <state-file> | revoke <state-file> (--head <sha> [--pr <n>] | --keys <keys.jsonl>) [--include-inputs]");
  process.exit(2);
}
