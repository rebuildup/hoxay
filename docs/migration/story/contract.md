# Shared story contract (issue #911, program #908)

Framework-neutral story definitions shared by the Web client (React
Storybook / Playwright leg) and the CPUI Native Story Runner. A story is
**data**: a real product component reference, declarative composition,
input fixtures, and semantic acceptance expectations. It must never
contain DOM selectors, React component names as behavior hooks, or
CPUI-internal types — adapters translate the contract to each
framework's reality.

Canonical behavior contracts remain `docs/migration/contracts/*` and
`docs/migration/capabilities.json`; app-level interaction semantics stay
with `docs/migration/ui/conformance.md` scenarios. This contract covers
**component-level render/input/state equivalence**; the two layers
complement each other and neither substitutes for the other.

## Files

```
quality/harness/story/
  stories/<group>/<name>.json   versioned story manifests
scripts/story/check-manifest.ts  validator (CI)
docs/migration/story/contract.md this document
```

## Manifest format v1

```json
{
  "format": "herdr-t3/story-manifest",
  "version": 1,
  "id": "ui.button",
  "title": "UI/Button",
  "level": "primitive",
  "component": "web/src/components/ui/actions/button.tsx#Button",
  "fixture": "none",
  "theme": ["dark", "light"],
  "viewport": { "width": 1440, "height": 900, "scale": 2 },
  "cases": [
    {
      "id": "primary",
      "root": { "props": { "variant": "default" }, "children": [{ "text": "Save" }] },
      "expect": {
        "role": [{ "role": "button", "label": "Save", "count": 1 }],
        "text": ["Save"]
      },
      "actions": [
        { "action": "click", "target": { "role": "button", "label": "Save" } }
      ]
    }
  ]
}
```

### Fields

- `id`: stable kebab/dot id, unique across all manifests. Story id is the
  join key for Web and CPUI evidence; it must not encode framework
  details.
- `title`: human label (matches Storybook `title` when a CSF counterpart
  exists).
- `level`: `primitive` | `component` | `surface` | `application`.
  Reports coverage per hierarchy level; application-level stories are
  expected to declare a named `fixture`.
- `component`: `"<repo-relative path>#<export>"` pointing at the **real
  product component** in `src/`. The validator rejects missing files,
  missing export names, and paths outside `src/`. CPUI adapters map the
  same story id to their ported component — never to a story-only
  re-implementation (no double implementation, program #908).
- `fixture`: `"none"` for isolated component stories, or a named fixture
  from the runner fixture registry (same seeding mechanism as
  `quality/harness/ui` fixtures: isolated herdr session / persisted-state
  fixtures). Named fixtures are only valid for `application`-level
  stories in v1.
- `theme`: non-empty subset of `["light", "dark"]`; each listed theme is
  a required run.
- `viewport`: logical size + device scale factor. Defaults documented
  below; fixed values are part of the contract (pixel comparison is
  meaningless without them).
- `cases[]`: independent render scenarios. Each case gets its own
  capture/state/evidence record.

### Node tree (`root`, `children`)

A node is one of:

- `{"text": "..."}` — literal text child.
- `{"layout": "row"|"column", "gap"?: <spacing>, "align"?: "start"|"center"|"end"|"baseline", "children": [...]}`
  — framework-neutral wrapper. `gap` uses the closed spacing vocabulary
  `none|xs|sm|md|lg|xl`; each adapter resolves it to its canonical token
  (this is the Token axis hook — the *name* is contract, the px value is
  adapter-resolved from `web/src/index.css` tokens / CPUI theme).
- `{"component": "<path>#<export>", "props": {...}, "children": [...]}`
  — a real product component. `props` is a JSON object of the
  component's public props; `children` may be omitted.

`props.children` must not be used — composition is expressed only via
`children` nodes so both adapters see the same tree.

### Expectations (`expect`, and `then.expect` after an action)

All keys optional; absent keys are not asserted (recorded as
`UNVERIFIED` by evaluators, never silently passed).

- `text`: `[string]` — every string must appear in the rendered text
  content. Whether visually-hidden-but-present text (e.g. `sr-only`)
  counts is adapter-declared in evidence; prefer `role[].label` for
  accessibility-name assertions.
- `absent_text`: `[string]` — none may appear in the rendered text
  content (same visibility rule as `text`).
- `role`: `[{ "role": string, "label"?: string, "count"?: int }]` —
  semantic nodes (accesskit role on CPUI, ARIA role on Web). Omitted
  `count` means "at least one matching node"; an integer `count` is an
  exact-cardinality assertion.
- `geometry`: `[{ "match": {"role"|"label"...}, "width"|"height":
  {"eq"|"min"|"max": number} }]` — logical-pixel bounds. Tolerances are
  adapter-declared in evidence, never baked into the manifest without
  justification (program rule: no unfounded tolerance widening).

### Actions

Closed vocabulary for v1: `click`, `hover`, `type`, `key`, `scroll`.
`target` is a match object (`role`/`label`/`text`, same shape as
`role[]` entries minus `count`). `params` carries action-specific data
(`text` for type, `key` for key, `delta` for scroll). An action may carry
`then: <expect>` for post-action assertions. Actions are semantic — the
adapter decides how to deliver them (CDP input vs injected `Input`).

## Running the Web leg (issue #912)

```bash
bun quality/harness/story/run-web.ts [--story ui.button] [--out DIR]
    [--inject-fault drop-first-role-node]
```

The runner spawns `vite` (serves `story.html`, dev-only — it is not a
build input) and headless Chrome over CDP, renders each case per
declared theme/viewport, captures PNG + semantic state, delivers
declared actions, evaluates `expect`/`then` blocks and writes
`herdr-t3/story-evidence` v1 JSON under `quality/harness/story/evidence/web/`.
PNGs are regenerable artifacts and gitignored; committed JSON is the
evidence. `--inject-fault drop-first-role-node` removes the first
element matching the first declared role expectation — every affected
case must FAIL (self-proof, see `evidence/web-fault/`).

## Adapter obligations

- **Web runner** (#912): mounts the manifest tree with the real
  components from `src/` (a thin manifest→React resolver — plumbing,
  not a second component catalog), runs each case per declared
  theme/viewport, captures pixels + DOM/a11y state + interaction
  results. Observation (`observe`, `findMatches`, asset counting)
  scopes to `document.body`, not `#story-root`: Base UI portals mount
  on `body`, so popup content would otherwise be invisible to every
  axis. This also means `expect`/asset counts include portaled nodes —
  manifests must not double-declare portal content.
- **CPUI runner** (#913): maps story id → ported CPUI component, same
  cases/themes/viewports, `Offscreen` + `Context` + injected input
  (spike-verified in #910), accesskit tree for `role` assertions.
- Both emit the shared evidence record: story id, case id, adapter,
  theme, viewport, per-axis results (Asset/Token/Geometry/Structure/
  Pixel/Semantic/Interaction/Performance are evaluated independently by
  #914 — a story PASS requires every declared axis, and `UNVERIFIED`
  axes are reported, not passed).
- Fault-injection: deliberate icon omission, dimension change, and
  missing interaction must each produce FAIL evidence on the relevant
  axis (#914).

## Relationship to existing assets

- `*.stories.tsx` (Storybook) stays the design-review surface; it is
  **not** mechanically converted (CSF render functions are arbitrary
  compositions). Manifest entries are authored against the same real
  components; where a CSF counterpart exists the manifest `title`
  matches its Storybook title for traceability.
- `quality/harness/ui` scenarios remain the application-level semantic contract
  driven against running apps. Stories never duplicate them; a story
  may be referenced by a scenario's evidence but not vice versa.
- `docs/migration/ledger/port.json` tracks per-surface port source SHAs;
  story manifests are the per-component acceptance contract that ledger
  entries can cite.

## Defaults

- `viewport` default: `{"width": 1440, "height": 900, "scale": 2}`
  (matches the existing Electron↔GPUI capture convention).
- `theme` default when omitted: both `dark` and `light`.
- `fixture` default: `"none"`.
