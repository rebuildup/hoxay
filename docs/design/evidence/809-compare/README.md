# Electron↔GPUI state-matched comparison — #809 leg 2

Program #801. Second full-matrix run: both legs now capture the same
isolated `ht3gpui` fixture (two workspaces `ui-a`/`ui-b`, scrollback
panes) at 1440x900@2x, dark-pinned where applicable.

> **r2/r3/r4 regeneration (three fixture/capture fixes).** Round 1:
> the first Electron leg ran with the maintainer's real
> `XDG_STATE_HOME`, so `endpoints.json` exposed three saved SSH
> machines (Windows / Ubuntu WSL / Lab Windows) that the GPUI leg
> (isolated `XDG_STATE_HOME=/tmp/hoxay-gpui-states-state`) never saw —
> Pass-A round 1 flagged the asymmetric sidebar machine tree. Round 2
> fixed that (`XDG_STATE_HOME` + fresh `HERDR_T3_CDP_PROFILE`) but
> exposed a second asymmetry: the Electron leg does not reseed the
> fixture, so it captured the `ht3gpui` session *after* the GPUI leg's
> own state sequence had mutated it (extra split panes, changed
> focus). Round 3 reseeds before each leg (`UI_RESEED=1` in
> `capture-evidence.ts`, self-seed in `capture-gpui-states.ts`). Round
> 4 fixed the capture method itself: `screencapture -R` grabs whatever
> is on screen — an Adobe After Effects floating panel occluded the
> canvas mid-run — so both GPUI legs now capture the window directly
> (`screencapture -l<windowid>` via `scripts/window/gpui-id.swift`,
> resolved by owner PID). All pairs + `manifest.json` regenerated.
> Prior rounds preserved under `reviews-r1-contaminated/`
> (machine-list asymmetry), `reviews-r2-session-drift/`
> (post-mutation session state) and `reviews-r3-occluded/` (screen-
> region occlusion); `reviews-r4/` holds the clean r4 pass (Pass A
> complete, see "Review status").
>
> **r4 metric note.** Changed-pixel fractions dropped from ~17–19%
> to 0.5–5.5% once chrome aligned — the residual is now dominated by
> the known GPUI terminal-canvas defect (#853: attach/data flow but
> no glyphs paint) plus renderer-inherent text rasterization.

- Electron leg: `scripts/evidence/capture.ts` (extended this leg) →
  `docs/design/evidence/809-electron/` — 20 PNGs, every state DOM-
  or session-asserted before capture.
- GPUI leg: `scripts/gpui/capture-states.ts` via `HOXAY_UI_RPC` →
  `docs/design/evidence/gpui-states/` — 28 states, zero skips
  (see its README for method and baseline groups).
- Pairing: `scripts/evidence/compare.py` → this dir's diff heatmaps,
  side-by-sides and `manifest.json` (committed; PNGs gitignored).

## Pair inventory (20 pairs)

01-shell-default, 02-workspace-b, 03-workspace-a, 04-sidebar-collapsed,
05-sidebar-restored, 06-command-palette, 08-goto-picker,
10-settings-general, 11-settings-appearance, 12-settings-closed,
13-pane-split-right, 14-pane-zoomed, 15-pane-unzoomed, 16-theme-light,
17-theme-dark, 18-theme-system, 19-context-menu-workspace,
20-context-menu-pane, 26-narrow-viewport, 28-right-panel-usage.

## Metrics (mean abs diff per channel / changed-pixel fraction)

All pairs verdict `review` — expected: two different renderers
(Chromium vs GPUI/ghostty) never reach pixel equality; triage judges
diff regions, not scalars. r4 range: mean 4.1–19.4, changed 0.6–5.5%
(r3 contaminated range was mean 15.9–26.2, changed 5.2–18.7%).

Region analysis (per-channel mean abs diff, sampled grid):

| region | typical range | reading |
|--------|---------------|---------|
| sidebar (x<19%) | 3–19 | chrome closest to parity; spike at 04-sidebar-collapsed (18.9) — collapsed-rail glyphs/width differ |
| topbar (y<6%) | 7–14 | moderate — font metrics + cluster layout |
| canvas_mid | 30–37 | dominant diff source across ALL states — terminal glyph rasterization (ghostty vs Chromium canvas), cursor phase, scroll position |
| right (x>78%) | 8–23 | context-menu pairs highest (menu anchor approximation + item metrics); panel pair lowest-ish (11.3) |

## Findings for triage

1. **[spec-mismatch — accepted] Terminal canvas dominance.** The
   mid-canvas region carries ~3–5x the chrome diff in every pair.
   Attribution: font rasterization, cell metrics, cursor blink phase
   and scroll position are renderer-inherent; NOT a layout defect.
   Follow-up: semantic assertions (#810 scenarios) cover terminal
   state where pixels cannot.
2. **[spec-mismatch — recorded] Right-panel body.** GPUI
   `28-right-panel-usage` renders the #806 placeholder ("opens as a
   dialog…") inside the real docked container; Electron renders the
   live Usage surface. Container chrome is the comparable layer;
   body parity is the #716 surface-body boundary, not a #806 defect.
3. **[spec-mismatch — recorded] Context-menu anchors.** GPUI menus
   open at fixed region anchors (no pointer in `HOXAY_UI_RPC`);
   Electron menus open at real click points. Item lists are the same
   handlers; position delta is a transport approximation, documented
   in `gpui-states/README.md`.
4. **[gap — Electron leg] notices-toast.** No deterministic
   notice-injection path exists on the Electron side (attention
   notices need a real agent status transition the fixture does not
   produce). GPUI `24-notices-toast` stands alone this leg.
5. **[gap — GPUI leg] plugins docked surface.** GPUI
   `22-right-panel-plugins` has no Electron counterpart (Electron's
   docked surfaces exclude `plugins`); unpaired by design.
6. **[spec-mismatch — recorded] Narrow viewport.** Electron 480px
   leg renders the mobile sheet; GPUI floors at 640px min-size and
   has no sheet-sidebar port — the paired `26-narrow-viewport`
   (680px) still shows the sidebar-vs-sheet layout delta. Candidate
   fix ticket if sheet parity is in scope for a later ticket.
7. **[watch → measured] Collapsed-sidebar rail.** `04-sidebar-collapsed`
   is the highest sidebar-region diff. Column-luminance measurement:
   expanded sidebar content edge lands at x≈520–560 (2x px ≈ 260–280
   CSS px) on BOTH legs — widths agree; the residual diff is glyph/
   icon metrics inside the rail, not geometry. Still worth a Pass-B
   look but downgraded from structural suspect to cosmetic.
8. **[defect → #853] Terminal canvas blank.** Every r4 GPUI capture
   shows a uniform `(17,17,17)` canvas — attach + `terminal_data`
   frames flow (diag.jsonl) and panes hold scrollback, but no glyphs
   paint. Electron shows live `seq` scrollback. Filed as #853; it
   dominates the canvas-region diff in all 20 pairs and must be fixed
   before canvas pixels are meaningful evidence.
9. **[defect → #859/#860] Sidebar/topbar/footer chrome deltas.**
   Confirmed in code + r4 Pass-A: workspace-row meta format
   (`{} tab(s) · {} pane(s)` at app_view.rs vs Electron `1t · 1p`),
   persistent × close (Electron: context-menu only — removable now
   that #805 landed workspace menus), agent-status badge vs Electron
   presentation, breadcrumb separator/prefix (`« Plugins local >` vs
   `Local /`), extra "Plugins" topbar toggle, sidebar footer status
   pill vs Electron's settings utility row, `+` button placement.
   Filed as #859 (sidebar) and #860 (topbar).
10. **[defect → #861] Command palette / goto picker.** r4 Pass-A HIGH:
    palette actions lack icons and the action list diverges (Electron
    "Source Control"/"Projects" missing; GPUI adds "New tab"/"Split
    pane"); input field border; footer hint `Select`→`Jump`; goto
    picker type indicators are text labels not icons. Filed as #861.
11. **[defect → #862] Settings dialog.** r4 Pass-A HIGH: notification
    position is a button grid not a dropdown; theme selection is text
    buttons not preview cards; missing `Settings /` breadcrumb +
    close ✕ + restore-defaults icon. Filed as #862.
12. **[defect → #863] Context menus.** r4 Pass-A: all items lack
    icons; the pane menu item set diverges — GPUI emits the #805
    ⋯-menu parity set while Electron's pane right-click menu is a
    different composition; needs TS menu-definition cross-check.
    Filed as #863.
13. **[defect → #864] Narrow viewport.** r4 Pass-A HIGH: at 680px the
    Electron leg hides the sidebar (sheet); GPUI keeps it visible —
    no sheet-sidebar port exists. Filed as #864.
14. **[watch → harness] Pane zoom/split states (13/14/15).** r4
    Pass-A reports layout mismatches. Manifest analysis: `pane.zoom`
    replies `ok` both times, but `state.zoomed` observes read
    `false`→`true` — inverted because the steps have no `wait_ms`
    between the async `bridge_rpc` act and the observe (stale-read
    artifact, not a product defect; captures are covered by
    `settle_ms`). Reviewer layout claims also conflict with the
    Electron leg's session-API asserts (`zoomed===true/false`
    verified). Action: add `wait_ms` + observe-gating to the zoom
    steps and re-shoot 13–15; treat reviewer layout claims as
    unverified until then.
15. **[watch — pending #853] Terminal canvas chrome.** r4 Pass-A
    flags pane headers (`w1A:p1`/`w1A:p2`) above the canvas and a
    missing line-number gutter. The blank-canvas defect (#853, fix in
    PR #858) may account for the content half; re-verify after the
    fix lands before filing.

## Unpaired GPUI states (baselines by design)

07/09/12/21/23/25/27 resolve to earlier frames (md5-verified in the
GPUI README); 22/24 are the gaps above; 11-narrow/12-narrow-sheet
are Electron-only extras kept for the mobile-sheet record.

## Review status

**Pass A r4 — complete.** 20 state pairs reviewed independently by
gemma-4-31b-it via `omp.requesty` (vision-capable route that worked
when `codex exec` was usage-limited and `claude` was
billing-blocked). Raw outputs: `reviews-r4/pass-a-*.txt`. Findings
triaged above → #853 (fixed, PR #858), #859–#864 (filed), plus two
watch items (14/15) pending investigation or #853 re-verification.

**Pass B — pending.** Still needs the prescribed independent reviewer
(codex route or equivalent); single-reviewer Pass A + pixel/region
analysis is recorded as such, not treated as the full Pass A/B gate.

## Next

Pass B visual review per `docs/design/conformance/verification.md` on the
side-by-side sheets; fix tickets #859–#864 proceed under #801
independently of Pass B. RC retains the comprehensive final visual
evaluation.
