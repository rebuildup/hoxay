#!/usr/bin/env python3
"""Region-level residual localization for shell-matrix evidence pairs.

For each scenario, computes mean-abs RGB diff between the settled CPUI
WebP and the Electron WebP, broken into semantic regions so residuals
can be classified as localized defects vs uniform renderer floor.

Regions are fractions of frame (device px, 2x captures):
  chrome-top   : titlebar/header band (y < 0.075)
  sidebar      : left 17%, below header
  canvas       : center region between sidebar and right panel
  right-panel  : right ~22% when present (panel scenarios only mark it)

Usage: python3 scripts/matrix/region-diff.py [MATRIX_DIR]
"""
import os
import sys

from PIL import Image

ROOT = sys.argv[1] if len(sys.argv) > 1 else "docs/design/evidence/shell-matrix"
SAMPLE = 4
MASK = (0, 0, 176, 88)


def load_regions(path):
    im = Image.open(path).convert("RGB")
    w, h = im.size
    px = im.load()
    return im, px, w, h


def region_of(x, y, w, h):
    if y < int(h * 0.075):
        return "chrome-top"
    if x < int(w * 0.17):
        return "sidebar"
    if x > int(w * 0.78):
        return "right-panel"
    return "canvas"


def main():
    rows = []
    for name in sorted(os.listdir(ROOT)):
        sc = os.path.join(ROOT, name)
        cpui_dir = os.path.join(sc, "cpui")
        elec = os.path.join(sc, "electron.webp")
        if not os.path.isdir(cpui_dir) or not os.path.exists(elec):
            continue
        settled = sorted(f for f in os.listdir(cpui_dir) if f.endswith("_settled.webp"))
        if not settled:
            continue
        cpui_path = os.path.join(cpui_dir, settled[0])
        ca, cp, w, h = load_regions(cpui_path)
        ea, ep, ew, eh = load_regions(elec)
        if (w, h) != (ew, eh):
            rows.append((name, None))
            continue
        acc = {}
        cnt = {}
        mx, my = MASK[2], MASK[3]
        for y in range(0, h, SAMPLE):
            for x in range(0, w, SAMPLE):
                if x < mx and y < my:
                    continue
                a, b = cp[x, y], ep[x, y]
                d = abs(a[0]-b[0]) + abs(a[1]-b[1]) + abs(a[2]-b[2])
                r = region_of(x, y, w, h)
                acc[r] = acc.get(r, 0) + d
                cnt[r] = cnt.get(r, 0) + 1
        tot = sum(acc.values()); n = sum(cnt.values())
        parts = " ".join(f"{r}={acc[r]/cnt[r]/3:.2f}" for r in sorted(acc))
        rows.append((name, (tot/n/3.0, parts)))

    print("| scenario | mean-abs | region diffs (mean-abs per region) |")
    print("| --- | ---: | --- |")
    for name, res in rows:
        if res is None:
            print(f"| {name} | — | size mismatch |")
        else:
            mad, parts = res
            print(f"| {name} | {mad:.2f} | {parts} |")


if __name__ == "__main__":
    main()
