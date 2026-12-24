#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

printf 'Checking TypeScript...\n'
bun run typecheck

printf 'Running tests...\n'
bun run test

# CI_SKIP_RUST=1 (set by ci.yml for docs-only diffs, issue #1599) skips
# the native build, cargo build/test and the rust differential harness —
# the dominant CI cost — while every bun/python contract check below
# still runs. Local runs leave it unset and are unchanged.
if [ "${CI_SKIP_RUST:-}" = "1" ]; then
  printf 'Skipping Rust build/test/harness (CI_SKIP_RUST=1, docs-only diff).\n'
else
  printf 'Running differential harness (rust adapter)...\n'
  ./scripts/ghostty-vt/ensure-native.sh
  cargo build -p diff-adapter -p protocol-codec -p state-projections -p terminal-core -p terminal-input -p terminal-render -p terminal-surface -p terminal-view -p herdr-bridge -p herdr-ui -p herdr-parity-host -p ui-kit -p ui-test-host -p ui-cpui
  cargo test -p protocol-codec -p state-projections -p terminal-core -p terminal-input -p terminal-render -p terminal-surface -p terminal-view -p herdr-bridge -p herdr-ui -p herdr-parity-host -p ui-kit -p ui-test-host -p ui-cpui
  bun quality/harness/run.ts quality/harness/scenarios --adapters rust
fi

printf 'UI lint...\n'
bun run lint:ui

printf 'Stable identifiers (hoxay brand migration)...\n'
bun scripts/check/stable-ids.ts

printf 'Brand icon pipeline...\n'
bun scripts/icons/check-brand.ts
bun scripts/icons/check-brand.ts --self-test

printf 'Checking ADR index...\n'
python3 - <<'PY'
import re
from pathlib import Path

adr_dir = Path("docs/adr")
index = Path("docs/adr-index.md").read_text(encoding="utf-8")
indexed = set(re.findall(r"\((?:\./)?(?:adr/)?(ADR-\d{4})\.md\)", index))
present = {path.stem for path in adr_dir.glob("ADR-*.md")}
missing = present - indexed
if missing:
    raise SystemExit(f"ADRs missing from index: {sorted(missing)}")
print("ok      ADR index covers all ADR files")
PY

printf 'Checking migration registry...\n'
bun scripts/check/migration-registry.ts
bun scripts/check/migration-registry.ts --self-test

printf 'Checking UI conformance scenarios...\n'
bun scripts/ui/check-scenarios.ts

printf 'Checking story manifests...\n'
bun scripts/story/check-manifest.ts

printf 'Checking migration readiness...\n'
bun scripts/readiness/check-migration.ts
bun scripts/readiness/check-migration.ts --self-test

printf 'Checking performance contract...\n'
bun scripts/check/perf-contract.ts
bun scripts/check/perf-contract.ts --self-test

printf 'Verifying Pen canonical reference (issue #1318)...\n'
bun scripts/visual/pen-manifest.ts verify docs/design/evidence/1303/reference.json

printf 'Checking plugin upstream contract (issue #555)...\n'
bun scripts/check/plugin-contract.ts
bun scripts/check/plugin-contract.ts --self-test

printf 'Checking port-source ledger (issue #803)...\n'
bun scripts/ledger/check-port.ts
bun scripts/ledger/check-port.ts --self-test

printf 'Checking icon parity ledger (issue #874)...\n'
bun scripts/ledger/check-icon.ts
bun scripts/ledger/check-icon.ts --self-test

printf 'Checking CPUI layer-gate ledger (issue #1017)...\n'
bun scripts/check/layer-gates.ts
bun scripts/check/layer-gates.ts --self-test
# The freeze scope gate itself (issue #1071) is NOT executed here on the
# candidate checkout: it must run from the trusted base (workflow
# release-path.yml) so a candidate cannot approve its own diff. ci.sh
# keeps its self-contained validator suite.
bun test scripts/scope/check-cpui.test.ts

printf 'Lifecycle contract test (rebuildup/hoxay#1666)...\n'
# macOS-only: the POSIX lifecycle needs ditto/PlistBuddy/lsregister.
# The script self-skips on other platforms so Linux CI stays green.
bash lifecycle/tests/contract-test.sh

printf 'Windows lifecycle contract test (rebuildup/hoxay#1682)...\n'
# pwsh-only: runs wherever PowerShell 7 exists (macOS dev hosts, the
# Windows CI leg, uuu). Skipped silently when pwsh is absent.
if command -v pwsh >/dev/null 2>&1; then
  pwsh -NoProfile -File lifecycle/tests/contract-test.ps1
else
  printf 'pwsh not found; skipping Windows lifecycle contract test\n'
fi

printf 'All repository checks passed.\n'
