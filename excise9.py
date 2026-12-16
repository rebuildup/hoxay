import re
sd = "crates/ui-cpui/src/plugins/surface_data.rs"
def find_block(lines, start):
    depth = 0; started = False
    for i in range(start, len(lines)):
        for ch in lines[i]:
            if ch == '{': depth += 1; started = True
            elif ch == '}':
                depth -= 1
                if started and depth == 0: return i
    raise RuntimeError("no end")
def doc_start(lines, i):
    s = i
    while s-1 >= 0 and (lines[s-1].lstrip().startswith("///") or lines[s-1].lstrip().startswith("#[")):
        s -= 1
    return s
def next_item(lines, i):
    for j in range(i+1, len(lines)):
        l = lines[j]
        if re.match(r'\s{0,4}(pub\s+)?(fn|struct|enum|impl|trait|type)\b', l) or l.lstrip().startswith("/* ---") or l.rstrip() == "}":
            return doc_start(lines, j)
    return len(lines)
def delete_fn(name):
    global lines
    for i, l in enumerate(lines):
        if re.search(rf'fn {name}\b', l):
            s = doc_start(lines, i); e = next_item(lines, i)
            print("deleted fn", name, s+1, "-", e)
            lines = lines[:s] + lines[e:]
            return True
    print("NOTFOUND fn", name); return False
def del_range(start_pred, end_pred, label):
    global lines
    s = next(i for i,l in enumerate(lines) if start_pred(l))
    e = next(i for i,l in enumerate(lines) if i > s and end_pred(l))
    print("range", label, s+1, "-", e+1)
    lines = lines[:s] + lines[e:]

lines = open(sd).read().splitlines(keepends=True)
# usage lazy sections -> ensure_automations doc start
del_range(lambda l: "Lazy sections — `sections_due`" in l,
          lambda l: "fn ensure_automations" in l, "usage lazy")
# usage cap probe -> Store refresh comment
del_range(lambda l: "Surface capability probe — `usageCapability(machine)`" in l,
          lambda l: "Store refresh — canonical" in l, "usage cap")
# automations runs fetch -> start_automations_refresh (doc-aware end via next_item style anchor)
del_range(lambda l: l.startswith("        // Lazy runs — expanded tasks"),
          lambda l: "fn start_automations_refresh" in l, "auto runs")
# automations cap probe -> Lazy runs comment (now deleted anchor gone; use next fn doc) -> use start_automations_refresh as end, but runs block already gone so cap probe ends right before it
# (runs block deleted above only from Lazy runs comment; cap probe still present ending where Lazy runs was)
# find cap probe comment and delete until start_automations_refresh doc
s = next(i for i,l in enumerate(lines) if "Surface capability probe — `automationsCapability(machine)`" in l)
e = next(i for i,l in enumerate(lines) if i > s and "fn start_automations_refresh" in l)
e = doc_start(lines, e)
print("range auto cap", s+1, "-", e+1)
lines = lines[:s] + lines[e:]
for n in ["usage_section_result","usage_surface_capability_result","automations_runs_result","automations_mutation_result"]:
    delete_fn(n)
open(sd, "w").write("".join(lines))
# variants restricted to enum region (<700 lines at time of enum; search only before line 700)
lines = open(sd).read().splitlines(keepends=True)
for v in ["AutomationsRuns","AutomationsMutation","AutomationsSurfaceCapability","UsageSection","UsageSurfaceCapability","CardScriptRun"]:
    for i, l in enumerate(lines):
        if i > 700: break
        if re.match(rf'\s*{v}\s*(\{{|,)', l):
            s = doc_start(lines, i)
            e = find_block(lines, i) if '{' in l else i
            lines = lines[:s] + lines[e+1:]; print("variant", v); break
    else: print("variant NOTFOUND", v)
t = "".join(lines)
for v in ["AutomationsRuns","AutomationsMutation","AutomationsSurfaceCapability","UsageSection","UsageSurfaceCapability","CardScriptRun"]:
    pat = rf'            PendingCall::{v} \{{.*?\n            \}}\n'
    t2 = re.sub(pat, "", t, flags=re.S); print(v, "arm" if t2 != t else "ARM NOTFOUND"); t = t2
open(sd, "w").write(t)
# test fn
lines = open(sd).read().splitlines(keepends=True)
for i, l in enumerate(lines):
    if re.search(r'fn card_script_run_clears_busy_and_queues_notice\b', l):
        s = i
        while s-1 >= 0 and lines[s-1].lstrip().startswith("#["):
            s -= 1
        e = find_block(lines, i); print("test deleted", s+1, e+1); del lines[s:e+1]; break
open(sd, "w").write("".join(lines))
print("done")
