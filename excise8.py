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
lines = open(sd).read().splitlines(keepends=True)
def del_range(start_pred, end_pred, label):
    global lines
    s = next(i for i,l in enumerate(lines) if start_pred(l))
    e = next(i for i,l in enumerate(lines) if i > s and end_pred(l))
    print("range", label, s+1, "-", e+1)
    lines = lines[:s] + lines[e:]
# usage lazy sections: comment to ensure_automations doc start
del_range(lambda l: "Lazy sections — `sections_due`" in l,
          lambda l: "fn ensure_automations" in l, "usage lazy")
# usage cap probe: comment to Store refresh comment
del_range(lambda l: "Surface capability probe — `usageCapability(machine)`" in l,
          lambda l: "Store refresh — canonical" in l, "usage cap")
# automations runs fetch: indent-8 comment to start_automations_refresh doc start
del_range(lambda l: l.startswith("        // issue `runs --task"),
          lambda l: "fn start_automations_refresh" in l, "auto runs")
# automations cap probe: comment to next fn start (find via next pub fn after)
del_range(lambda l: "Surface capability probe — `automationsCapability(machine)`" in l,
          lambda l: "Store refresh" in l, "auto cap probe")
open(sd, "w").write("".join(lines))
# variants restricted to enum region (lines < 700)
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
