#!/usr/bin/env python3
"""Pixel-diff Electron vs GPUI evidence captures (issue #802, program #801).

Pairs PNGs by filename across two capture dirs (Electron CDP captures
from scripts/evidence/capture.ts, GPUI window captures from
scripts/gpui/capture.sh), computes mean absolute difference and a
visual diff heatmap, and writes a side-by-side review sheet plus a
JSON manifest. Sizes are normalized to the smaller image so a
viewport mismatch shows up as border rather than crashing the diff.

Usage:
  python3 scripts/evidence/compare.py ELECTRON_DIR GPUI_DIR OUT_DIR

Initial tolerance baseline (recorded, not enforced — #802): the two
renderers differ legitimately in font rasterization, scrollbars and
compositing, so a nonzero mean diff is expected. Reviewers judge the
DIFF PNG regions, not the scalar. Suggested first-pass thresholds for
triage: meanAbsDiff < 8 and <2% of pixels with per-channel delta >32
counts as "visually equivalent pending review"; anything above goes to
a defect ticket under #801.
"""
import json
import os
import sys
from PIL import Image, ImageChops, ImageStat

ELECTRON_DIR = sys.argv[1]
GPUI_DIR = sys.argv[2]
OUT_DIR = sys.argv[3] if len(sys.argv) > 3 else "docs/design/evidence/diff"

MEAN_EQUIV = 8.0          # mean abs diff per channel, 0-255
PIXEL_HI = 32             # per-channel delta counted as "changed"
PIXEL_FRAC_OK = 0.02      # fraction of changed pixels tolerated

os.makedirs(OUT_DIR, exist_ok=True)

names = sorted(
    n for n in os.listdir(ELECTRON_DIR)
    if n.endswith(".png") and os.path.exists(os.path.join(GPUI_DIR, n))
)
if not names:
    sys.exit(f"compare-evidence: no matching PNG pairs in {ELECTRON_DIR} / {GPUI_DIR}")

manifest = []
for name in names:
    a = Image.open(os.path.join(ELECTRON_DIR, name)).convert("RGB")
    b = Image.open(os.path.join(GPUI_DIR, name)).convert("RGB")
    w, h = min(a.width, b.width), min(a.height, b.height)
    a, b = a.crop((0, 0, w, h)), b.crop((0, 0, w, h))

    diff = ImageChops.difference(a, b)
    stat = ImageStat.Stat(diff)
    mean = sum(stat.mean) / 3.0

    # Changed-pixel mask: any channel delta > PIXEL_HI.
    px_a, px_b = a.load(), b.load()
    changed = 0
    for y in range(0, h, 2):  # sample every other row for speed
        for x in range(0, w, 2):
            pa, pb = px_a[x, y], px_b[x, y]
            if max(abs(pa[0]-pb[0]), abs(pa[1]-pb[1]), abs(pa[2]-pb[2])) > PIXEL_HI:
                changed += 1
    sampled = (w // 2) * (h // 2)
    frac = changed / max(sampled, 1)

    # Heatmap: amplify the diff so changed regions are visible.
    heat = diff.point(lambda v: min(255, v * 4))
    heat.save(os.path.join(OUT_DIR, f"{name}.diff.png"))

    # Side-by-side: electron | gpui | diff.
    sheet = Image.new("RGB", (w * 3 + 16, h), (24, 24, 27))
    sheet.paste(a, (0, 0))
    sheet.paste(b, (w + 8, 0))
    sheet.paste(heat, (2 * w + 16, 0))
    sheet.save(os.path.join(OUT_DIR, f"{name}.side.png"))

    verdict = "equivalent" if mean <= MEAN_EQUIV and frac <= PIXEL_FRAC_OK else "review"
    manifest.append({
        "pair": name,
        "size": [w, h],
        "mean_abs_diff": round(mean, 3),
        "changed_pixel_frac": round(frac, 4),
        "verdict": verdict,
        "artifacts": {
            "diff": f"{name}.diff.png",
            "side": f"{name}.side.png",
        },
    })
    print(f"{name}: mean={mean:.2f} changed={frac:.2%} -> {verdict}")

with open(os.path.join(OUT_DIR, "manifest.json"), "w") as f:
    json.dump({"thresholds": {
        "mean_abs_diff_equiv": MEAN_EQUIV,
        "pixel_hi": PIXEL_HI,
        "pixel_frac_ok": PIXEL_FRAC_OK,
    }, "pairs": manifest}, f, indent=2)
print(f"manifest: {os.path.join(OUT_DIR, 'manifest.json')}")
