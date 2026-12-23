#!/usr/bin/env python3
"""Multi-axis story evaluator (issue #914, program #908).

Pairs `herdr-t3/story-evidence` v1 records produced by the Web runner
(`adapter: "web"`, quality/harness/story/evidence/web/) and the CPUI Native
Story Runner (`adapter: "cpui"`, quality/harness/story/evidence/cpui/) and
judges eight independent axes. No axis may pass silently: every axis
emits PASS / FAIL / UNVERIFIED with the evidence it used, and UNVERIFIED
is never collapsed into PASS.

Axes (docs/migration/story/evaluation.md):
  asset        icon/svg/img element counts parity
  token        resolved CSS custom properties vs CPUI tokens_json
  geometry     per-node bounds comparison (matched role+label pairs)
  structure    semantic (role,label) multiset equality
  pixel        PNG diff vs the #802 recorded thresholds
  semantic     manifest expect/then *_ok outcomes agreement
  interaction  scripted action result sequences agreement
  performance  per-leg frame-cost budgets (UNVERIFIED until both legs emit)

Usage:
  python3 scripts/story/evaluate-axes.py --web DIR --cpui DIR [--out DIR]
      [--story ID] [--labels LABELS]

Writes <out>/<tag>.axes.json per pair plus <out>/summary.json
(format herdr-t3/story-eval v1). PNG heatmaps land next to them.
"""
import argparse
import json
import os
import re
from collections import Counter

MEAN_EQUIV = 8.0   # mean abs diff per channel, 0-255 (#802 baseline)
PIXEL_HI = 32      # per-channel delta counted as "changed"
PIXEL_FRAC_OK = 0.02
COLOR_TOL = 3.0    # per-channel abs diff, 0-255
ALPHA_TOL = 0.01
# Geometry tolerances: different layout engines legitimately disagree on
# text metrics; these bounds are the recorded first-pass values, not a
# license to widen without a diff entry in docs/migration/cpui/components.md.
GEOM_POS_TOL = 4.0    # px, absolute
GEOM_POS_FRAC = 0.05  # or 5% of the Web measurement
GEOM_SIZE_TOL = 2.0
GEOM_SIZE_FRAC = 0.05
# Perf budgets (issue #936): the two legs cannot emit the same metric.
# Headless Chrome paces BeginFrames at the display interval and Chrome
# >=132 removed HeadlessExperimental.beginFrame, so the Web leg reports
# forced style+layout recalc cost (deterministic, DOM-only). The CPUI
# leg reports full ctx.frame wall time (layout+paint+raster+accessibility).
# A cross-leg ratio would compare different pipeline stages, so the axis
# gates each leg against its own budget instead. Budgets are derived
# from the measured baseline distribution (2026-12, macOS arm64,
# debug build). The original derivation used the 14 seed story runs
# (web max 0.010ms -> 0.1ms, cpui max 1.24ms -> 3ms), but the suite has
# since grown to 208 pairs whose heaviest surfaces reflow the whole
# story-root subtree: re-measured 2026-12-02 full-suite baseline is
# web median 0.021ms / max 0.186ms (surfaces.textgen__ready-full) ->
# 0.25ms, cpui median 0.115ms / max 2.29ms -> 3ms unchanged.
# 2026-12 re-baseline on --release: the debug rasterizer costs ~10x
# per damaged pixel (unoptimized per-pixel blends), which is not the
# shipping configuration; release full-suite baseline is cpui median
# 0.013ms / p95 0.27ms / max 1.13ms -> 2.0ms (~1.8x headroom over max,
# same convention as the web leg's ~1.35x). Tightening, not widening.
# Widening requires a diff entry in docs/migration/cpui/components.md.
WEB_PERF_BUDGET_MS = 0.25
CPUI_PERF_BUDGET_MS = 2.0

# Roles that carry semantic weight. Layout/text primitives (div, span,
# p, ...) are excluded on both legs so Structure compares meaning, not
# markup accidents.
SEMANTIC_ROLES = {
    "button", "link", "textbox", "combobox", "heading", "img",
    "navigation", "list", "listitem", "dialog", "table", "status",
    "alert", "checkbox", "radio", "switch", "slider", "tab",
    "tablist", "menu", "menubar", "menuitem", "option", "listbox",
    "progressbar", "tooltip", "form", "row", "cell", "columnheader",
    "rowheader", "tree", "treeitem", "toolbar", "meter", "timer",
    "log", "note", "term", "group", "scrollbar", "separator",
}


def norm_label(s):
    return re.sub(r"\s+", " ", (s or "")).strip()[:120]


def norm_ws(s):
    return re.sub(r"\s+", " ", (s or "")).strip()


def parse_color(v):
    """'#rrggbb' | '#rgb' | 'rgb(a)(...)' | 'rgba(r, g, b, a)' -> (r,g,b,a)
    in 0-255 / 0-1, or None when unparseable (e.g. 'unresolved:...')."""
    if not isinstance(v, str):
        return None
    v = v.strip()
    m = re.fullmatch(r"#([0-9a-fA-F]{6})([0-9a-fA-F]{2})?", v)
    if m:
        h = m.group(1)
        r, g, b = (int(h[i:i + 2], 16) for i in (0, 2, 4))
        a = int(m.group(2), 16) / 255.0 if m.group(2) else 1.0
        return (r, g, b, a)
    m = re.fullmatch(r"#([0-9a-fA-F]{3})", v)
    if m:
        h = m.group(1)
        r, g, b = (int(c * 2, 16) for c in h)
        return (r, g, b, 1.0)
    m = re.fullmatch(
        r"rgba?\(\s*([\d.]+)[\s,]+([\d.]+)[\s,]+([\d.]+)"
        r"(?:[\s,/]+([\d.]+%?))?\s*\)", v)
    if m:
        r, g, b = (float(m.group(i)) for i in (1, 2, 3))
        a = m.group(4)
        if a is None:
            alpha = 1.0
        elif a.endswith("%"):
            alpha = float(a[:-1]) / 100.0
        else:
            alpha = float(a)
        return (r, g, b, alpha)
    return None


def parse_length_px(v):
    """'8px' | '0.5rem' | '12pt' -> px (16px root, 96dpi pt), or None."""
    if not isinstance(v, str):
        return None
    m = re.fullmatch(r"\s*([\d.]+)\s*(px|rem|em|pt)?\s*", v)
    if not m:
        return None
    n = float(m.group(1))
    unit = m.group(2) or "px"
    return n * {"px": 1.0, "rem": 16.0, "em": 16.0, "pt": 96.0 / 72.0}[unit]


def axis(status, detail=None):
    out = {"status": status}
    if detail is not None:
        out["detail"] = detail
    return out


# Canonical measurement keys every leg must emit for the asset axis
# (evaluation.md evidence schema). An empty dict {} means "observed
# zero assets" only when the keys are present; absent keys mean the
# measurement never ran (#1454).
ASSET_KEYS = ("icon", "svg", "img")

# Per-adapter perf.method contract strings (evaluation.md): the Web leg
# times forced style+layout recalc, the CPUI leg times ctx.frame. A
# missing method means the metric's provenance is unknown; a different
# method means the number is not the contracted measurement (#1454).
PERF_METHOD = {
    "web": "forced-reflow-blockmedian-of-5x300",
    "cpui": "ctx.frame-median-of-7",
}


def _is_number(v):
    return isinstance(v, (int, float)) and not isinstance(v, bool)


def eval_asset(w, c):
    wa, ca = w.get("assets"), c.get("assets")
    if not isinstance(wa, dict) or not isinstance(ca, dict):
        return axis("UNVERIFIED", "assets field missing on one or both legs")
    missing = {leg: [k for k in ASSET_KEYS if k not in assets]
               for leg, assets in (("web", wa), ("cpui", ca))}
    missing = {leg: keys for leg, keys in missing.items() if keys}
    if missing:
        return axis("UNVERIFIED",
                    {"reason": "canonical asset keys not measured",
                     "missing": missing, "web": wa, "cpui": ca})
    unmeasured = {leg: [k for k in ASSET_KEYS
                        if not _is_number(assets.get(k))]
                  for leg, assets in (("web", wa), ("cpui", ca))}
    unmeasured = {leg: keys for leg, keys in unmeasured.items() if keys}
    if unmeasured:
        return axis("UNVERIFIED",
                    {"reason": "canonical asset keys present but unmeasured",
                     "unmeasured": unmeasured, "web": wa, "cpui": ca})
    keys = sorted(set(wa) | set(ca))
    diffs = {k: {"web": wa.get(k, 0), "cpui": ca.get(k, 0)}
             for k in keys if wa.get(k, 0) != ca.get(k, 0)}
    detail = {"web": wa, "cpui": ca,
              "diffs": {k: diffs[k] for k in diffs}}
    if diffs:
        return axis("FAIL", detail)
    return axis("PASS", detail)


def eval_token(w, c):
    wt, ct = w.get("tokens"), c.get("tokens")
    if not isinstance(wt, dict) or not isinstance(ct, dict):
        return axis("UNVERIFIED", "tokens field missing on one or both legs")
    keys = sorted(set(wt) | set(ct))
    diffs, unresolved, compared = [], [], 0
    for k in keys:
        wv, cv = wt.get(k), ct.get(k)
        if wv is None or cv is None:
            diffs.append({"key": k, "web": wv, "cpui": cv, "why": "missing on one leg"})
            continue
        if k == "radius":
            wp, cp = parse_length_px(wv), parse_length_px(cv)
            if wp is None or cp is None:
                unresolved.append({"key": k, "web": wv, "cpui": cv})
                continue
            compared += 1
            if abs(wp - cp) > 0.5:
                diffs.append({"key": k, "web": wv, "cpui": cv,
                              "web_px": wp, "cpui_px": cp})
            continue
        wc, cc = parse_color(wv), parse_color(cv)
        if wc is None or cc is None:
            unresolved.append({"key": k, "web": wv, "cpui": cv})
            continue
        compared += 1
        da = abs(wc[3] - cc[3])
        # Low-alpha colors go through the canvas's premultiplied-u8
        # round-trip, which amplifies per-channel quantization; compare
        # premultiplied channels there so the tolerance stays honest.
        if wc[3] < 0.99 or cc[3] < 0.99:
            wp = [wc[i] * wc[3] for i in range(3)]
            cp = [cc[i] * cc[3] for i in range(3)]
            d = max(abs(wp[i] - cp[i]) for i in range(3))
        else:
            d = max(abs(wc[i] - cc[i]) for i in range(3))
        if d > COLOR_TOL or da > ALPHA_TOL:
            diffs.append({"key": k, "web": wv, "cpui": cv,
                          "delta": round(d, 2), "alpha_delta": round(da, 3),
                          "premultiplied": wc[3] < 0.99 or cc[3] < 0.99})
    detail = {"compared": compared, "diffs": diffs[:20],
              "unresolved": unresolved[:20]}
    if diffs:
        return axis("FAIL", detail)
    if compared == 0 or unresolved:
        return axis("UNVERIFIED", detail)
    return axis("PASS", detail)


def node_key(n):
    # Web labelOf truncates at 120 chars; normalize both legs the same.
    return (n.get("role", ""), norm_label(n.get("label", "")))


def semantic_nodes(rec):
    return [n for n in (rec.get("observed", {}).get("nodes") or [])
            if n.get("role") in SEMANTIC_ROLES]


def eval_structure(w, c):
    wn = Counter(node_key(n) for n in semantic_nodes(w))
    cn = Counter(node_key(n) for n in semantic_nodes(c))
    if not wn and not cn:
        return axis("UNVERIFIED", "no semantic nodes observed on either leg")
    only_web = list((wn - cn).elements())
    only_cpui = list((cn - wn).elements())
    detail = {
        "web_nodes": sum(wn.values()), "cpui_nodes": sum(cn.values()),
        "only_web": [{"role": r, "label": l} for r, l in only_web[:20]],
        "only_cpui": [{"role": r, "label": l} for r, l in only_cpui[:20]],
        "only_web_count": len(only_web), "only_cpui_count": len(only_cpui),
    }
    if only_web or only_cpui:
        return axis("FAIL", detail)
    return axis("PASS", detail)


def eval_geometry(w, c):
    wn = semantic_nodes(w)
    cn = semantic_nodes(c)
    # Greedy pairing on (role,label); unmatched nodes are Structure's
    # concern, Geometry only compares what pairs.
    pool = Counter(node_key(n) for n in cn)
    pairs, unmatched_web = [], 0
    for n in wn:
        k = node_key(n)
        if pool.get(k, 0) > 0:
            pool[k] -= 1
            # pair with the first cpui node carrying the same key
            for m in cn:
                if node_key(m) == k and not m.get("_used"):
                    m["_used"] = True
                    pairs.append((n, m))
                    break
        else:
            unmatched_web += 1
    for n in cn:
        n.pop("_used", None)
    if not pairs:
        return axis("UNVERIFIED", {"reason": "no pairable semantic nodes",
                                   "web_semantic": len(wn), "cpui_semantic": len(cn)})
    bad, worst = [], 0.0
    measured = 0
    for nw, nc in pairs:
        wb, cb = nw.get("bounds") or {}, nc.get("bounds") or {}
        pair_measured = False
        for axis_name, tol_abs, tol_frac in (
            ("x", GEOM_POS_TOL, GEOM_POS_FRAC),
            ("y", GEOM_POS_TOL, GEOM_POS_FRAC),
            ("w", GEOM_SIZE_TOL, GEOM_SIZE_FRAC),
            ("h", GEOM_SIZE_TOL, GEOM_SIZE_FRAC),
        ):
            wv, cv = wb.get(axis_name), cb.get(axis_name)
            if wv is None or cv is None:
                continue
            pair_measured = True
            d = abs(wv - cv)
            tol = max(tol_abs, abs(wv) * tol_frac)
            worst = max(worst, d / tol if tol else 0)
            if d > tol:
                bad.append({"role": nw.get("role"), "label": norm_label(nw.get("label", ""))[:40],
                            "field": axis_name, "web": wv, "cpui": cv,
                            "delta": round(d, 2), "tol": round(tol, 2)})
        measured += pair_measured
    detail = {"pairs": len(pairs), "measured_pairs": measured,
              "unmatched_web": unmatched_web,
              "violations": bad[:20], "violation_count": len(bad)}
    if bad:
        return axis("FAIL", detail)
    if measured == 0:
        return axis("UNVERIFIED",
                    {**detail, "reason": "no pair carried bounds on both legs"})
    return axis("PASS", detail)


def eval_pixel(w, c, web_dir, cpui_dir, out_dir, tag):
    wcap = (w.get("captures") or {}).get("initial")
    ccap = (c.get("captures") or {}).get("initial")
    if not wcap or not ccap:
        return axis("UNVERIFIED", "missing capture reference")
    wp, cp = os.path.join(web_dir, wcap), os.path.join(cpui_dir, ccap)
    if not (os.path.exists(wp) and os.path.exists(cp)):
        return axis("UNVERIFIED", f"capture missing: {wcap} / {ccap}")
    try:
        from PIL import Image, ImageChops
    except ImportError:
        return axis("UNVERIFIED", "PIL unavailable")
    a = Image.open(wp).convert("RGB")
    b = Image.open(cp).convert("RGB")
    if a.size != b.size:
        return axis("FAIL", {"reason": "capture size mismatch",
                             "web_size": list(a.size), "cpui_size": list(b.size),
                             "web_capture": wcap, "cpui_capture": ccap})
    size_note = f"{a.width}x{a.height}"
    diff = ImageChops.difference(a, b)
    stat = diff.resize((max(1, a.width // 4), max(1, a.height // 4)))
    mean = sum(__import__("PIL.ImageStat", fromlist=["Stat"]).Stat(stat).mean) / 3.0
    px_a, px_b = a.load(), b.load()
    changed = total = 0
    for y in range(0, a.height, 2):
        for x in range(0, a.width, 2):
            total += 1
            pa, pb = px_a[x, y], px_b[x, y]
            if max(abs(pa[0] - pb[0]), abs(pa[1] - pb[1]), abs(pa[2] - pb[2])) > PIXEL_HI:
                changed += 1
    frac = changed / total if total else 0.0
    heat = os.path.join(out_dir, f"{tag}.diff.png")
    os.makedirs(os.path.dirname(heat), exist_ok=True)
    diff.resize((a.width // 2, a.height // 2)).save(heat)
    detail = {"mean_abs_diff": round(mean, 3), "changed_fraction": round(frac, 4),
              "size": size_note, "heatmap": os.path.basename(heat),
              "thresholds": {"mean": MEAN_EQUIV, "changed_fraction": PIXEL_FRAC_OK,
                             "source": "compare-evidence.py (#802 baseline)"}}
    if mean <= MEAN_EQUIV and frac <= PIXEL_FRAC_OK:
        return axis("PASS", detail)
    return axis("FAIL", detail)


def ok_leaves(obj, prefix=""):
    """All boolean leaves named 'ok' or '*_ok', keyed by path."""
    out = {}
    if isinstance(obj, dict):
        for k, v in obj.items():
            p = f"{prefix}.{k}" if prefix else k
            if isinstance(v, bool) and (k == "ok" or k.endswith("_ok")):
                out[p] = v
            else:
                out.update(ok_leaves(v, p))
    elif isinstance(obj, list):
        for i, v in enumerate(obj):
            out.update(ok_leaves(v, f"{prefix}[{i}]"))
    return out


def eval_semantic(w, c):
    we, ce = w.get("expect") or {}, c.get("expect") or {}
    wj, cj = ok_leaves(we), ok_leaves(ce)
    if not wj and not cj:
        return axis("UNVERIFIED", "no expect block on either leg")
    diffs = []
    for k in sorted(set(wj) | set(cj)):
        wv, cv = wj.get(k), cj.get(k)
        if wv != cv:
            diffs.append({"path": k, "web": wv, "cpui": cv})
    any_false = [k for k, v in {**wj, **cj}.items() if v is False]
    detail = {"web_checks": len(wj), "cpui_checks": len(cj),
              "mismatches": diffs[:20], "false_checks": any_false[:20]}
    if diffs or any_false:
        return axis("FAIL", detail)
    return axis("PASS", detail)


def action_succeeded(a):
    """Absolute success gate for one action record: the legs agreeing on
    a failure is still a failure (#1454). `delivered` must be true,
    `matched` must be a non-zero hit count (or true), and a declared
    `then` postcondition must have evaluated to PASS — `then_ok` FAIL,
    or a declared `then` with no evaluated `then_ok`, both fail."""
    if a.get("delivered") is not True:
        return False
    if not a.get("matched"):
        return False
    then_ok = a.get("then_ok")
    if then_ok == "FAIL" or then_ok is False:
        return False
    if a.get("then") is not None and then_ok != "PASS":
        return False
    return True


def eval_interaction(w, c):
    wa, ca = w.get("actions") or [], c.get("actions") or []
    if not wa and not ca:
        return axis("UNVERIFIED", "no actions declared")

    def sig(a):
        return {
            "action": a.get("action"),
            "delivered": a.get("delivered"),
            "matched": a.get("matched"),
            "then_ok": a.get("then_ok"),
        }

    ws, cs = [sig(a) for a in wa], [sig(a) for a in ca]
    failed = [i for i, a in enumerate(wa) if not action_succeeded(a)]
    detail = {"web": ws, "cpui": cs}
    if failed:
        detail["failed_actions"] = failed
        detail["reason"] = ("legs agree but action(s) did not succeed: "
                            + ", ".join(str(i) for i in failed))
    if ws == cs and not failed:
        return axis("PASS", detail)
    return axis("FAIL", detail)


def eval_performance(w, c):
    wp, cp = w.get("perf") or {}, c.get("perf") or {}
    wf, cf = wp.get("frame_ms"), cp.get("frame_ms")
    detail = {"web": wp, "cpui": cp}
    # frame_ms is only meaningful under the contracted measurement
    # method for each adapter; a missing method leaves the metric's
    # provenance unknown and a different method measures something
    # else entirely (#1454).
    methods = {}
    for leg, perf, rec in (("web", wp, w), ("cpui", cp, c)):
        method = perf.get("method")
        # The contract binds the directory the record was scanned from,
        # not the record's self-declared adapter: a record without a
        # known adapter, or one misplaced into the other leg's tree,
        # cannot pick its own measurement contract (#1454 review).
        expected = PERF_METHOD[leg]
        methods[leg] = {"method": method, "expected": expected,
                        "adapter": rec.get("adapter")}
        if not method:
            return axis("UNVERIFIED",
                        {**detail, "reason": f"{leg} perf.method missing"})
        if method != expected:
            return axis("UNVERIFIED",
                        {**detail, "methods": methods,
                         "reason": f"{leg} perf.method {method!r} is not "
                                   f"the contracted {expected!r}"})
    detail["methods"] = methods
    if wf is None or cf is None:
        return axis("UNVERIFIED",
                    {**detail, "reason": "frame_ms not emitted by both legs"})
    # Different pipeline stages per leg (see budget comment above): gate
    # each on its own measured-baseline budget, record the ratio for
    # information only.
    ratio = max(wf, cf) / max(min(wf, cf), 1e-6)
    detail["ratio"] = round(ratio, 3)
    detail["budgets"] = {"web_ms": WEB_PERF_BUDGET_MS,
                        "cpui_ms": CPUI_PERF_BUDGET_MS}
    over = []
    if wf > WEB_PERF_BUDGET_MS:
        over.append(f"web {wf:.3f}ms > {WEB_PERF_BUDGET_MS}ms")
    if cf > CPUI_PERF_BUDGET_MS:
        over.append(f"cpui {cf:.3f}ms > {CPUI_PERF_BUDGET_MS}ms")
    if over:
        detail["reason"] = "; ".join(over)
        return axis("FAIL", detail)
    return axis("PASS", detail)


AXES = {
    "asset": lambda w, c, wd, cd, out, tag: eval_asset(w, c),
    "token": lambda w, c, wd, cd, out, tag: eval_token(w, c),
    "geometry": lambda w, c, wd, cd, out, tag: eval_geometry(w, c),
    "structure": lambda w, c, wd, cd, out, tag: eval_structure(w, c),
    "pixel": eval_pixel,
    "semantic": lambda w, c, wd, cd, out, tag: eval_semantic(w, c),
    "interaction": lambda w, c, wd, cd, out, tag: eval_interaction(w, c),
    "performance": lambda w, c, wd, cd, out, tag: eval_performance(w, c),
}

ORDER = ["asset", "token", "geometry", "structure", "pixel",
         "semantic", "interaction", "performance"]
RANK = {"PASS": 0, "UNVERIFIED": 1, "FAIL": 2}


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--web", required=True)
    ap.add_argument("--cpui", required=True)
    ap.add_argument("--out", default=None)
    ap.add_argument("--story", default=None)
    ap.add_argument("--labels", default=None,
                    help="comma-separated evidence dir labels for the manifest")
    args = ap.parse_args()

    out_dir = args.out or os.path.join(args.cpui, "..", "eval")
    out_dir = os.path.abspath(out_dir)
    os.makedirs(out_dir, exist_ok=True)

    # Evidence trees may be flat (fault-injection dirs, legacy
    # story__case__theme filenames) or nested by story path (the
    # committed corpus). Pairing keys on the record's identity fields —
    # the canonical case identity — so the on-disk naming scheme never
    # matters and same-named files in different subtrees cannot
    # collide. The denominator is the union of both legs' identities:
    # a missing leg, an unparseable file, a missing identity field, or
    # a duplicate identity stays in the summary as UNVERIFIED instead
    # of dropping out silently (#1454).
    IDENT_FIELDS = ("story", "level", "case", "theme")

    def scan(root):
        found, bad, bad_idents = {}, [], set()
        for r, _dirs, files in os.walk(root):
            for name in sorted(files):
                if not name.endswith(".json"):
                    continue
                path = os.path.join(r, name)
                rel = os.path.relpath(path, root).replace(os.sep, "/")
                try:
                    with open(path) as f:
                        rec = json.load(f)
                except (OSError, ValueError) as e:
                    bad.append((rel, f"unparseable evidence: {e}"))
                    continue
                if not isinstance(rec, dict):
                    bad.append((rel, "non-object evidence"))
                    continue
                ident = tuple(rec.get(k) for k in IDENT_FIELDS)
                if any(v is None for v in ident):
                    bad.append((rel, "missing identity fields"))
                    continue
                if not all(isinstance(v, (str, int, float, bool))
                           for v in ident):
                    bad.append((rel, "non-scalar identity fields"))
                    continue
                if ident in bad_idents:
                    bad.append((rel, f"duplicate identity {ident}"))
                    continue
                if ident in found:
                    bad.append((found[ident][0], f"duplicate identity {ident}"))
                    bad.append((rel, f"duplicate identity {ident}"))
                    bad_idents.add(ident)
                    del found[ident]
                    continue
                found[ident] = (rel, rec)
        return found, bad

    legs = {leg: scan(d) for leg, d in (("web", args.web), ("cpui", args.cpui))}
    pairs = []

    def emit(tag, rec):
        path = os.path.join(out_dir, tag + ".axes.json")
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path, "w") as f:
            json.dump(rec, f, indent=2)
            f.write("\n")
        pairs.append(rec)
        print(f"{rec['overall']:11} {tag}  " +
              " ".join(f"{a}={rec['axes'][a]['status']}" for a in ORDER))

    def all_unverified(reason):
        return {a: axis("UNVERIFIED", reason) for a in ORDER}

    # Files that cannot take part in pairing at all still count.
    for leg, (_found, bad) in legs.items():
        for rel, reason in bad:
            emit(os.path.join(leg, rel[:-5]), {
                "format": "herdr-t3/story-eval",
                "version": 1,
                "web_evidence": rel if leg == "web" else None,
                "cpui_evidence": rel if leg == "cpui" else None,
                "axes": all_unverified(reason),
                "overall": "UNVERIFIED",
            })

    used_tags = {}
    for ident in sorted(set(legs["web"][0]) | set(legs["cpui"][0]),
                        key=repr):
        story, level, case, theme = (str(v) for v in ident)
        if args.story and story != args.story:
            continue
        # Identity fields are corpus-controlled: strip path separators so
        # a crafted value cannot escape --out, and dedupe sanitized
        # collisions instead of overwriting another pair's record.
        tag = "__".join(re.sub(r"[\\/]+", "_", v)
                        for v in (story, level, case, theme))
        if tag in used_tags and used_tags[tag] != ident:
            n = 2
            while f"{tag}~{n}" in used_tags:
                n += 1
            tag = f"{tag}~{n}"
        used_tags[tag] = ident
        w_entry = legs["web"][0].get(ident)
        c_entry = legs["cpui"][0].get(ident)
        rec = {
            "format": "herdr-t3/story-eval",
            "version": 1,
            "story": story, "level": level, "case": case, "theme": theme,
            "web_evidence": w_entry[0] if w_entry else None,
            "cpui_evidence": c_entry[0] if c_entry else None,
        }
        if w_entry is None or c_entry is None:
            missing = "web" if w_entry is None else "cpui"
            rec.update({
                "axes": all_unverified(f"missing {missing} leg for {tag}"),
                "overall": "UNVERIFIED",
            })
            emit(tag, rec)
            continue
        w, c = w_entry[1], c_entry[1]
        axes = {}
        for ax in ORDER:
            axes[ax] = AXES[ax](w, c, args.web, args.cpui, out_dir, tag)
        rec["axes"] = axes
        rec["overall"] = max(axes.values(), key=lambda a: RANK[a["status"]])["status"]
        emit(tag, rec)

    # Provenance (#1451 C4): bind the aggregate to the generating
    # commit and the as-passed (repo-relative) leg dirs — absolute
    # machine paths in committed evidence are not reproducible.
    git_sha = None
    try:
        import subprocess
        r = subprocess.run(["git", "rev-parse", "HEAD"], capture_output=True, text=True)
        if r.returncode == 0:
            git_sha = r.stdout.strip() or None
    except Exception:
        git_sha = None
    summary = {
        "format": "herdr-t3/story-eval",
        "version": 1,
        "generated_by": "scripts/story/evaluate-axes.py",
        "git_sha": git_sha,
        "web_dir": args.web,
        "cpui_dir": args.cpui,
        "labels": args.labels,
        "pairs": len(pairs),
        "axis_totals": {
            ax: dict(Counter(p["axes"][ax]["status"] for p in pairs))
            for ax in ORDER
        },
        "results": [
            {"tag": (f"{p.get('story')}__{p.get('case')}__{p.get('theme')}"
                     if p.get("story") else
                     (p["web_evidence"] or p["cpui_evidence"])[:-5]),
             "overall": p["overall"],
             "axes": {a: p["axes"][a]["status"] for a in ORDER}}
            for p in pairs
        ],
    }
    with open(os.path.join(out_dir, "summary.json"), "w") as f:
        json.dump(summary, f, indent=2)
        f.write("\n")
    print(f"\n{len(pairs)} pairs -> {out_dir}")
    for ax in ORDER:
        print(f"  {ax:12} {summary['axis_totals'][ax]}")


if __name__ == "__main__":
    main()
