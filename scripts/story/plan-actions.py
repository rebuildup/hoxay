#!/usr/bin/env python3
"""Plan + insert interaction actions for story manifests.

For every manifest case without `actions`, pick targets from the observed
node sets of the current web+cpui evidence (dark theme), requiring the
role+label match count to be identical on both legs. `--write` inserts
the actions into the manifest files textually, matching each file's
indent style.
"""
import json
import os
import sys
import glob
import re

ROOT = os.environ.get(
    "HOXAY_STORY_ROOT",
    os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__)))),
)
STORIES = os.path.join(ROOT, "quality/harness/story/stories")
EVID = os.path.join(ROOT, "quality/harness/story/evidence")

CLICK_ROLES = ["button", "combobox", "switch", "link", "menuitem", "option", "tab", "checkbox"]


def label_match(node_label: str, want: str) -> bool:
    l = node_label or ""
    return l == want or want in l or l in want


def match_count(nodes, role, label):
    return sum(
        1
        for n in nodes
        if n.get("role") == role
        and (label is None or label_match(n.get("label") or "", label))
    )


def load(tag):
    out = {}
    for leg in ("web", "cpui"):
        p = os.path.join(EVID, leg, tag + ".json")
        if os.path.exists(p):
            out[leg] = json.load(open(p))
    return out


def ordered(nodes, roles):
    cands = [n for n in nodes if n.get("role") in roles and (n.get("label") or "")]
    cands.sort(key=lambda n: (n["bounds"]["y"], n["bounds"]["x"]))
    return cands


def plan():
    plans = {}
    for path in sorted(glob.glob(os.path.join(STORIES, "**/*.json"), recursive=True)):
        manifest = json.load(open(path))
        sid = manifest["id"]
        for case in manifest.get("cases", []):
            if case.get("actions"):
                continue
            cid = case["id"]
            ev = load(f"{sid}__{cid}__dark")
            if "web" not in ev or "cpui" not in ev:
                continue
            wn = ev["web"]["observed"]["nodes"]
            cn = ev["cpui"]["observed"]["nodes"]
            actions = []

            # 1) type into the topmost labeled, non-surrogate textbox
            tbs = [
                n
                for n in ordered(cn, ["textbox"])
                if n["bounds"]["w"] > 2 and n["bounds"]["h"] > 2
            ]
            if tbs:
                label = tbs[0].get("label") or ""
                if (
                    match_count(wn, "textbox", label) == match_count(cn, "textbox", label) > 0
                    and match_count(wn, "textbox", None) == match_count(cn, "textbox", None)
                ):
                    total = match_count(cn, "textbox", None)
                    actions.append(
                        {
                            "action": "type",
                            "target": {"role": "textbox", "label": label},
                            "params": {"text": "story-typed"},
                            "then": {"role": [{"role": "textbox", "count": total}]},
                        }
                    )

            # 2) one click, last (web leg is live; earlier actions must not
            #    mutate the node set — `type` does not)
            for role in CLICK_ROLES:
                done = False
                for n in ordered(cn, [role]):
                    label = n.get("label") or ""
                    if match_count(wn, role, label) == match_count(cn, role, label) > 0:
                        actions.append(
                            {"action": "click", "target": {"role": role, "label": label}}
                        )
                        done = True
                        break
                if done:
                    break

            if actions:
                plans.setdefault(path, []).append((cid, actions))
    return plans


def render_actions(actions, ki, u):
    """ki = case-key indent, u = indent unit."""
    i1 = ki + u          # action object indent
    i2 = ki + u + u      # action keys indent
    out = [ki + '"actions": [']
    for ai, a in enumerate(actions):
        out.append(i1 + "{")
        out.append(i2 + f'"action": "{a["action"]}",')
        t = a.get("target") or {}
        out.append(
            i2
            + '"target": { "role": '
            + json.dumps(t.get("role"))
            + ", \"label\": "
            + json.dumps(t.get("label"))
            + " },"
        )
        if a.get("params"):
            params = ", ".join(
                f'{json.dumps(k)}: {json.dumps(v)}' for k, v in a["params"].items()
            )
            out.append(i2 + f'"params": {{ {params} }},')
        if a.get("then"):
            role = a["then"]["role"][0]
            out.append(
                i2
                + '"then": { "role": [{ "role": '
                + json.dumps(role["role"])
                + ", \"count\": "
                + str(role["count"])
                + " }] }"
            )
        else:
            out[-1] = out[-1].rstrip(",")
        out.append(i1 + "}" + ("," if ai < len(actions) - 1 else ""))
    out.append(ki + "]")
    return "\n".join(out)


def case_chunk(text, cid):
    marker = f'"id": "{cid}"'
    idx = 0
    while idx < len(text):
        idx = text.find(marker, idx)
        if idx < 0:
            return None
        line_start = text.rfind("\n", 0, idx) + 1
        ki = text[line_start:idx]
        if ki.strip() != "" or set(ki) - {" "}:
            idx += 1
            continue
        open_idx = text.rfind("{", 0, idx)
        # the case '{' sits alone on its line; find its line indent
        ol_start = text.rfind("\n", 0, open_idx) + 1
        ci = text[ol_start:open_idx]
        if ci.strip() != "":
            idx += 1
            continue
        depth = 0
        i = open_idx
        in_str = False
        esc = False
        while i < len(text):
            ch = text[i]
            if in_str:
                if esc:
                    esc = False
                elif ch == "\\":
                    esc = True
                elif ch == '"':
                    in_str = False
            else:
                if ch == '"':
                    in_str = True
                elif ch == "{":
                    depth += 1
                elif ch == "}":
                    depth -= 1
                    if depth == 0:
                        return open_idx, i + 1, ki, ci
            i += 1
        idx += 1


def insert_all(plans):
    for path, items in plans.items():
        text = open(path).read()
        for cid, actions in items:
            found = case_chunk(text, cid)
            if not found:
                print(f"MISS {path} {cid}")
                continue
            s, e, ki, ci = found
            chunk = text[s:e]
            if '"actions"' in chunk:
                continue
            head = chunk[:-1].rstrip()
            u = ki[len(ci):] if ki.startswith(ci) else "  "
            new_chunk = head + ",\n" + render_actions(actions, ki, u) + "\n" + ci + "}"
            text = text[:s] + new_chunk + text[e:]
        open(path, "w").write(text)
        print(f"WROTE {os.path.relpath(path, ROOT)}")


def main():
    write = "--write" in sys.argv
    plans = plan()
    n_cases = 0
    for path, items in plans.items():
        rel = os.path.relpath(path, ROOT)
        print(f"== {rel}")
        for cid, actions in items:
            n_cases += 1
            desc = "; ".join(
                f"{a['action']}:{(a.get('target') or {}).get('role')}:{((a.get('target') or {}).get('label') or '')[:40]}"
                for a in actions
            )
            print(f"  {cid}: {desc}")
    print(f"\n{n_cases} cases across {len(plans)} files")
    if write:
        insert_all(plans)


if __name__ == "__main__":
    main()
