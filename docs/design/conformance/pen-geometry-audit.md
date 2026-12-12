# Pen geometry audit (issue #1015, ADR-0043 / #1309)

> **Authority:** Pen node geometry is the CPUI shell's visual/structural
> canonical (`../cpui/pen-canonical.md` §5, ADR-0043). This audit
> extracts the measured geometry of the accepted `.pen` and
> dispositions it against the Electron-derived metrics in
> `../cpui/app-shell-layout.md`. It is evidence for #1015's region
> contract, not a design proposal: every value below is read from the
> Pen document; nothing is inferred.
>
> Where a Pen dimension differs from `app-shell-layout.md`, **Pen
> wins** and the contract's metric is updated by the owning ticket
> (the doc's own authority note). Semantic/behavioral contract
> (region roles, ordering, persistence, herdr-owned geometry) is
> unchanged.

## 1. Extraction record

- Source: `docs/design/mockups/hoxay-shell.pen`
- Git blob: `2145a83733c93029e6a9d749f31ba17ea1f2e6b8`
- File sha256: `03c25f97dd31977c56affea87f90be281f714b398ecc125c89c56fd971f8ecbd`
- Extracted: 2026-12-12 via `Get(id, {depth})` (pencil MCP `execute`,
  read-only; `.pen` sha256 verified unchanged)
- Design canvas: window frame `mHqsz` = 1440×900; page frames
  (`rQn7x`, `oEOh5`, `u67fpV`, `aP21x`, `kFTd7`, overlay frames) =
  1440×924; Windows frames `B1BIYI` 1480×940 / `IvaOi` 1440×948;
  macOS fullscreen `rN8DH` 1440×900. `undefined` = hug/fill (no fixed
  extent in the spec).

## 2. Shell regions (`Pages` frame `rQn7x` tree)

| Region / node | Pen geometry | vs `app-shell-layout.md` | Disposition |
| --- | --- | --- | --- |
| Window `mHqsz` | 1440×900 frame | n/a (design canvas) | reference |
| Sidebar `k8KEr`→`g9rctj` | **256** w × fill h | default 256px | match |
| Sidebar Header `kid2G`→`ESIWs` variants | macOS windowed/hover **52** h; Windows WCO/hover **40** h; fullscreen hidden **0** h; pad `[0,8]` gap 6; capsule `O5yrr` h **32** pad `[0,12,0,8]` gap 10 | 52px rows; WCO inset rules in §5 | match (macOS); Windows 40px variant now explicit |
| Sidebar Body `r2nrh` | vertical, fill | — | structural |
| Search Row `tm7l7`→`pUQkZ` | inner row w **240**, pad 8; outer gap 12; inner `OAZYQ` gap 6 | — | new metric |
| Workspace List `s8B29R` | pad **8**, gap **1**, vertical | — | new metric |
| Workspace Row `sciDW`→`KGigE` variants | w **240**; flat pad `[6,10]` gap 8; folder pad `[6,10,6,28]` gap 8; height hugs content | row height not fixed in Electron contract | new metric |
| Dock Float `iDdds` | pad `[0,8,8,8]` | — | new metric |
| Agents Dock `ZbYJS`→`l82vJ1` | w **256** (full/attention) / **296** (working); pad `[4,8,8,8]` gap 2 | — | new metric |
| Shelf Header `fs2Wu` | h **32**, pad `[0,8,0,10]`, gap 6 | — | new metric |
| Agent Row `WSxli` | w **240**, pad `[6,10]` gap 6; Agent Icon **14×14**; Prompt Box **144×16** | — | new metric |
| Sidebar Footer `x1VmV`→`r7BCX` | w **240**, pad `[4,8,8,8]` gap 4; Usage `akicH` **28×28** | — | new metric |
| Workspace Header `ObqcY`→`QNJRq` | h **52**; `aNN60` Header Left gap **12** | 52px fixed | match |
| Breadcrumb `TdUiN`→`Mesd1` | h **32**, pad `[0,12]`, gap 8 | — | new metric |
| Tab Switch `oYxBP` | h **32**, pad 3, gap 2 | — | new metric |
| Panel Controls `CL31v` | h **32**, pad 3, gap 2 | — | new metric |
| Tabs Viewport `bhOGx` | h **26**, gap 2; Tabs Row gap 2; Tabs Fade **24×26** | — | new metric |
| Tab `qFaAN` | h **26**, pad `[0,10]`, gap 6 | — | new metric |
| New Tab `iNmHW`, history `Y8M4v`/`c1dUw` | `oN5L3` Icon Button | — | see controls |
| Canvas `g9PFIi` | fill × fill | flex-1, clips | structural |
| Pane Grid `LnHSA`→`VkInI` | variants single/split-right/split-down/three/zoomed, all pad `"$pane-grid-inset"` (=**8**) gap **8** | canvas padding 8px (`p-2`) | match (8px) — gap 8 is the pane separation, distinct from padding |
| Right Column `Q245r` | vertical, gap **8** | — | new metric |
| Pane `aszdI`/`BlcOG`/`DmH9Q`→`Q4slM` | demo 420×180; states focused/unfocused/hover; vertical gap 12 | pane frames fixed-px child | demo size is spec sample, not contract |
| Pane Title Bar `gZ4Yj` | h **28**, pad `[0,6,0,10]`, gap 6; Title Spacer h 1 | — | new metric |
| Pane Body `g9a7eS` | pad `[0,10,10,10]` | — | new metric |
| Right Panel `N69q2W`→`zGpFe` family | **540** w × fill h (all 5 surface variants + `JoPwB`) | default 540px | match |
| Panel Tab Bar `goOMN`→`oXyGA` | h **52**, pad `[0,6,0,8]`, gap 4; Tab Switch h 32; Tabs Fade **24×24**; Caption Cluster pad `[0,0,0,8]` | — | new metric — same 52px chrome row as workspace header |
| Surface Float `Cu42k` / Surface Host `cMhrY` | fill; host h **848** (of 900), pad `[8,11,0,6]`, vertical | — | new metric |

## 3. Overlay / panel / control specs (`Components` + `Panels`)

| Spec | Pen geometry | Notes |
| --- | --- | --- |
| Icon Button `oN5L3` | sm **28×28**, xs **24×24**, micro **20×20** | three sizes |
| Panel Control `e8gUpQ` | **26×26** (thread/panel × default/hover/active) | header panel toggles |
| Tab Icon `lQR6N` | **16×16** single / **20×16** double / **24×16** triple (terminal & agent) | pane-count glyph widths |
| Context Menu Item `NVin4` | **180×28**, pad `[0,8]`, gap 8 (rest/highlighted/disabled/destructive) | unified item grammar |
| Context Menus `HC7QF`/`Sno6l`/`mN2PG`/`ijNkL` | **216** w, pad 4 | four anchor variants |
| Machine Row Menu `h9AjQ` | **640** w, pad 12 | open-state composite |
| Command Palette `yHkZz`/`Y9sYb4` | **576×500** (default/query), **576×420** (empty), gap 24 | — |
| Agent Hover Card `sokjy` | **238** w, pad 12, gap 8 | `FO9PY` frame context |
| Pane Context Card `R4K01` | **280** w | — |
| Toast Viewport `aiOPH`/`hu2Do` | **424** w; expanded pad 32 gap 12; collapsed pad `[84,32,32,32]` | — |
| Thread Details Items Menu `dxn3s` | **240** w, pad 6, gap 2 | — |
| Usage Modal `tEKTU`/`I4Yayl` | **1152×820** | frozen surface |
| SCM rows (`JoPwB` tree) | Message **523×32** pad `[4,4,0,18]` gap 4; Commit **523×35** pad `[7,4,0,18]` gap 4; Changes Tree **523×78** | frozen surface; `JoPwB` contradiction stays #1315 |
| System Menu Bar `IAByr` | 720×24 variants | OS-context reference only |

## 4. Contract deltas vs `app-shell-layout.md`

Confirmed matches: sidebar 256, workspace header 52, right panel
540, canvas padding 8 (`pane-grid-inset`). New Pen-explicit metrics the
Electron contract did not fix: panel tab bar 52 (unified chrome row),
tab height 26 / tabs viewport 26, pane title bar 28, pane body inset
`[0,10,10,10]`, breadcrumb/tab-switch/panel-controls 32, icon button
tri-size (28/24/20), panel control 26, context menu item 180×28 /
menu 216, command palette 576×500|420, agent hover card 238, toast
424, pane context card 280, workspace/agent row pads, agents dock
256|296, sidebar footer/search row 240.

Open items for #1015:

- Row heights (`Workspace Row`, `Agent Row`, search row, footer) are
  content-hugging in Pen (`h=undefined`); the contract must state the
  resulting fixed heights or the hug rule, not invent px values.
- `Pane Grid` gap 8 vs `pane-grid-inset` 8: padding and gap are equal
  here — confirm whether the Electron `p-2`-only model maps gap to the
  same 8px or whether pane separation is a distinct metric.
- `Surface Host` h=848 inside a 900 frame implies a 52px tab bar —
  consistent; docked/overlay variants need the same check per frame.
- Windows header variants are 40px (WCO) vs macOS 52px — the L1a
  window-chrome contract owns which applies when.

## 5. Owner & acceptance

- Owner: **#1015** (L1b region contract + shell implementation).
- Status: audit landed via PR #1323; the `app-shell-layout.md` §2
  metric update it feeds is #1015's contract work.
- Acceptance: region metrics above feed the contract update in
  `app-shell-layout.md` §2; visual conformance is judged per
  `pen-canonical.md` §10 / `scripts/visual/verdict.ts` (geometry axis
  evidence bound to the Pen frame node).
