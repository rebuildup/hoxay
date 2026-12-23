#!/usr/bin/env bun
/**
 * Stable-identifier preservation check (issue #663, ADR-0038).
 *
 * The hoxay brand migration renames product surfaces only. Persisted and
 * wire identifiers intentionally keep `herdr-t3`/`herdr-plugins` names —
 * renaming them would break existing installs, fixtures and tooling.
 * This check fails if a preserved identifier disappears from its
 * canonical location, catching accidental "brand sweep" edits.
 *
 * Canonical inventory: docs/migration/brand.md §1.
 */
import { readFileSync } from "node:fs";
import { join } from "node:path";

const ROOT = join(import.meta.dir, "../..");

interface Check {
  id: string;
  file: string;
  pattern: RegExp;
  note: string;
}

const CHECKS: Check[] = [
  {
    id: "oxlint-rule-namespace",
    file: ".oxlintrc.json",
    pattern: /"herdr-t3\/no-raw-control"/,
    note: "oxlint rule prefix herdr-t3/* (lint-plugin meta + suppressions)",
  },
  {
    id: "lint-plugin-meta",
    file: "quality/lint-plugin/index.ts",
    pattern: /name:\s*"herdr-t3"/,
    note: "lint plugin meta name defines the herdr-t3/* rule namespace",
  },
  {
    id: "app-id",
    file: "package.json",
    pattern: /"appId":\s*"com\.github\.rebuildup\.herdr-t3"/,
    note: "appId keeps the install/upgrade identity (ADR-0038 §3)",
  },
  {
    id: "ssh-control-dir",
    file: "web/server/machine/ssh.ts",
    pattern: /"herdr-t3",\s*"ssh"/,
    note: "SSH ControlMaster dir ~/.cache/herdr-t3/ssh (persisted path)",
  },
  {
    id: "localstorage-keys",
    file: "web/src/lib/prefs/settings.ts",
    pattern: /"herdr-t3:settings:/,
    note: "renderer localStorage keys herdr-t3:* (user settings)",
  },
  {
    id: "ipc-channels",
    file: "web/desktop/main.ts",
    pattern: /"herdr-t3:frame"/,
    note: "Electron IPC channels herdr-t3:* (main/preload/renderer wire)",
  },
  {
    id: "env-vars",
    file: "web/desktop/main.ts",
    pattern: /HERDR_T3_PROFILE/,
    note: "HERDR_T3_* environment contract (dev/test/ops)",
  },
  {
    id: "ui-scenario-format",
    file: "quality/harness/ui/lib/types.ts",
    pattern: /"herdr-t3\/ui-scenario"/,
    note: "harness scenario/evidence format ids herdr-t3/*",
  },
  {
    id: "plugin-contract-names",
    file: "docs/migration/contracts/boundary/plugins.md",
    pattern: /herdr-plugins\./,
    note: "plugin contract names herdr-plugins.*/vN (wire identifiers)",
  },
];

let failures = 0;
for (const check of CHECKS) {
  const path = join(ROOT, check.file);
  let text: string;
  try {
    text = readFileSync(path, "utf8");
  } catch {
    console.error(`FAIL    ${check.id}: cannot read ${check.file}`);
    failures++;
    continue;
  }
  if (check.pattern.test(text)) {
    console.log(`ok      ${check.id}: ${check.note}`);
  } else {
    console.error(`FAIL    ${check.id}: ${check.note} — expected ${check.pattern} in ${check.file}`);
    failures++;
  }
}

if (failures > 0) {
  console.error(`\n${failures} stable identifier(s) missing — see docs/migration/brand.md §1 (ADR-0038)`);
  process.exit(1);
}
console.log(`\nall ${CHECKS.length} stable identifiers preserved`);
