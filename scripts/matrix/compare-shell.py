#!/usr/bin/env python3
"""Same-state Electron/CPUI shell-matrix comparator (issue #1015 §2.6).

Authority note (ADR-0043, #1309): Electron↔CPUI deltas are regression
evidence only — visual acceptance is CPUI capture vs the applicable
Pen frame (docs/design/cpui/pen-canonical.md §10), so a delta that only
reflects the superseded Electron appearance is not an acceptance FAIL.

Walks an output tree produced by scripts/matrix/capture-shell.sh
(<scenario>/electron.png + <scenario>/cpui/0N-<scenario>-settled.png)
and reports per-scenario parity metrics as a Markdown table:

  - mean-abs RGB diff between the settled CPUI capture and the Electron
    capture (whole frame, sampled)
  - sidebar-band mean luminance on each leg (left ~17% of frame) — the
    chrome surface-token check that caught the #111-vs-#000 sidebar
    divergence
  - lit-pixel fraction (sum RGB > 120) per leg

PNGs are the raw local captures; committed evidence is the WebP set +
manifest.json. This script is the quantitative read behind the
"luminance profiles, not eyeball review" notes in
docs/design/cpui/shell-inventory.md.

Usage:
  python3 scripts/matrix/compare-shell.py [MATRIX_DIR]
  default MATRIX_DIR: docs/design/evidence/shell-matrix
"""
import json
import os
import sys

from PIL import Image

ROOT = sys.argv[1] if len(sys.argv) > 1 else "docs/design/evidence/shell-matrix"
SAMPLE = 4          # pixel stride for whole-frame stats
LIT_SUM = 120       # r+g+b above this counts as "lit"

# Pair verdicts from <scenario>/pair.json (fail-closed same-state
# classification, #1015 2026-12-08 review §1). `static` pairs carry no
# surface contract; `valid-*` pairs are acceptance-eligible;
# `invalid-*` pairs are reported but excluded from the tally — a
# loading/mismatched/unobserved leg must never count as parity
# evidence.
ACCEPTED = {"static", "valid-content", "valid-error"}

# Native window chrome the two capture paths can never share: the
# Electron leg is a CDP Page.captureScreenshot (web contents only —
# macOS traffic lights are invisible to it), while the CPUI leg is
# `screencapture -l` of the whole NSWindow (traffic lights included).
# Both products render the same buttons at the same position
# (TitleBarStyle::HiddenInset, traffic_light_position (16, 19) css —
# see crates/ui-cpui/src/bin/hoxay-cpui.rs and desktop/main.ts), so the
# only difference is capture coverage. Mask the button strip (group
# ends ~x80 css, y~35 css; captures are 2x) on both legs. Product UI
# starts right of the ~90 css titlebar-content-left inset, outside it.
MASK = (0, 0, 176, 88)  # device px: x < 88 css, y < 44 css


def stats(path):
    im = Image.open(path).convert("RGB")
    w, h = im.size
    px = im.load()
    band_x1 = int(w * 0.17)
    band_y1 = h - 100
    n = lit = 0
    sr = sg = sb = 0
    band_sum = band_n = 0
    mx, my = MASK[2], MASK[3]
    for y in range(0, h, SAMPLE):
        for x in range(0, w, SAMPLE):
            if x < mx and y < my:
                continue
            r, g, b = px[x, y]
            sr += r; sg += g; sb += b; n += 1
            if r + g + b > LIT_SUM:
                lit += 1
            if x < band_x1 and y < band_y1:
                band_sum += (r * 299 + g * 587 + b * 114) // 1000
                band_n += 1
    return {
        "mean": (sr / n, sg / n, sb / n),
        "lit": lit / n,
        "band": band_sum / band_n,
        "size": (w, h),
    }


def pair_dirs(root):
    for name in sorted(os.listdir(root)):
        sc = os.path.join(root, name)
        cpui_dir = os.path.join(sc, "cpui")
        elec = os.path.join(sc, "electron.png")
        if not os.path.isdir(cpui_dir) or not os.path.exists(elec):
            continue
        settled = sorted(
            f for f in os.listdir(cpui_dir)
            if f.endswith("-settled.png")
        )
        if not settled:
            continue
        yield name, os.path.join(cpui_dir, settled[0]), elec


def pair_verdict(sc_dir):
    """Read <scenario>/pair.json written by capture-shell.sh; scenarios
    captured before the classifier existed have no file — treat as
    unclassified (reported, not silently accepted)."""
    try:
        return json.load(open(os.path.join(sc_dir, "pair.json"))).get("verdict", "unclassified")
    except Exception:
        return "unclassified"


def main():
    if not os.path.isdir(ROOT):
        sys.exit(f"compare-shell-matrix: no such dir: {ROOT}")
    pairs = list(pair_dirs(ROOT))
    if not pairs:
        sys.exit(f"compare-shell-matrix: no scenario pairs under {ROOT}")

    # Whole-frame mean-abs diff needs aligned sizes; capture sizes are
    # scenario-fixed so pairs match, but guard anyway.
    rows = []
    for name, cpui_png, elec_png in pairs:
        verdict = pair_verdict(os.path.join(ROOT, name))
        c = stats(cpui_png)
        e = stats(elec_png)
        if c["size"] != e["size"]:
            rows.append((name, None, c, e, "size mismatch", verdict))
            continue
        # Second pass for mean-abs diff on the same stride.
        ca = Image.open(cpui_png).convert("RGB")
        ea = Image.open(elec_png).convert("RGB")
        cp, ep = ca.load(), ea.load()
        w, h = ca.size
        acc = n = 0
        mx, my = MASK[2], MASK[3]
        for y in range(0, h, SAMPLE):
            for x in range(0, w, SAMPLE):
                if x < mx and y < my:
                    continue
                a, b = cp[x, y], ep[x, y]
                acc += abs(a[0] - b[0]) + abs(a[1] - b[1]) + abs(a[2] - b[2])
                n += 1
        rows.append((name, acc / n / 3.0, c, e, "", verdict))

    print("| scenario | verdict | mean-abs diff | cpui band lum | elec band lum | cpui lit% | elec lit% |")
    print("| --- | --- | ---: | ---: | ---: | ---: | ---: |")
    accepted = rejected = 0
    for name, mad, c, e, note, verdict in rows:
        eligible = verdict in ACCEPTED
        accepted += eligible
        rejected += not eligible
        mark = "" if eligible else " **EXCLUDED**"
        if mad is None:
            print(f"| {name} | {verdict}{mark} | — | {c['band']:.2f} | {e['band']:.2f} | {c['lit']*100:.1f} | {e['lit']*100:.1f} | {note}")
        else:
            print(f"| {name} | {verdict}{mark} | {mad:.2f} | {c['band']:.2f} | {e['band']:.2f} | {c['lit']*100:.1f} | {e['lit']*100:.1f} |")
    print(f"\nacceptance tally: {accepted} eligible, {rejected} excluded (invalid/unclassified)")


if __name__ == "__main__":
    main()
