import re
sd = "crates/ui-cpui/src/plugins/surface_data.rs"
lines = open(sd).read().splitlines(keepends=True)
def doc_start(lines, i):
    s = i
    while s-1 >= 0 and (lines[s-1].lstrip().startswith("///") or lines[s-1].lstrip().startswith("#[")):
        s -= 1
    return s
def find_fn(lines, name):
    return next(i for i,l in enumerate(lines) if re.search(rf'fn {name}\b', l))
def del_range(start_name, end_name, label):
    global lines
    s = doc_start(lines, find_fn(lines, start_name))
    e = doc_start(lines, find_fn(lines, end_name))
    print("range", label, s+1, "-", e+1)
    lines = lines[:s] + lines[e:]
# bottom-up order
del_range("ensure_automations", "ensure_context_card_data", "automations section")
del_range("ensure_usage", "ensure_context_card_data", "usage section")
del_range("ensure_mcp", "ensure_context_card_data", "mcp section")
text = "".join(lines)
for f in ["automations_dialogs","automations_notices","usage_dialogs"]:
    text = re.sub(rf'\n\s*(pub\s+)?{f}\s*:[^\n]*\n', "\n", text)
    text = re.sub(rf'\n\s*{f}\s*:[^\n]*\n', "\n", text)
open(sd, "w").write(text)
# variants in enum region only (before line 700 in current file)
lines = open(sd).read().splitlines(keepends=True)
def find_block(lines, start):
    depth = 0; started = False
    for i in range(start, len(lines)):
        for ch in lines[i]:
            if ch == '{': depth += 1; started = True
            elif ch == '}':
                depth -= 1
                if started and depth == 0: return i
    raise RuntimeError("no end")
for v in ["AutomationsPluginList","AutomationsCapability","AutomationsList","AutomationsSurfaceCapability","AutomationsRuns","AutomationsMutation",
 "UsagePluginList","UsageCapability","UsageQuota","UsageSurfaceCapability","UsageSection",
 "McpPluginList","McpCapability"]:
    for i, l in enumerate(lines):
        if i > 700: break
        if re.match(rf'\s*{v}\s*(\{{|,)', l):
            s = doc_start(lines, i)
            e = find_block(lines, i) if '{' in l else i
            lines = lines[:s] + lines[e+1:]; print("variant", v); break
    else: print("variant NOTFOUND", v)
t = "".join(lines)
for v in ["AutomationsPluginList","AutomationsCapability","AutomationsList","AutomationsSurfaceCapability","AutomationsRuns","AutomationsMutation",
 "UsagePluginList","UsageCapability","UsageQuota","UsageSurfaceCapability","UsageSection","McpPluginList","McpCapability"]:
    pat = rf'            PendingCall::{v} \{{.*?\n            \}}\n'
    t2 = re.sub(pat, "", t, flags=re.S); print(v, "arm" if t2 != t else "ARM NOTFOUND"); t = t2
open(sd, "w").write(t)
print("done")
