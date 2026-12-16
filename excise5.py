import re
def next_item(lines, i):
    for j in range(i+1, len(lines)):
        l = lines[j]
        if re.match(r'\s{0,4}(pub\s+)?(fn|struct|enum|impl|trait|type)\b', l) or l.lstrip().startswith("/* ---") or l.rstrip() == "}":
            s = j
            while s-1 >= 0 and (lines[s-1].lstrip().startswith("///") or lines[s-1].lstrip().startswith("#[")):
                s -= 1
            return s
    return len(lines)
def doc_start(lines, i):
    s = i
    while s-1 >= 0 and (lines[s-1].lstrip().startswith("///") or lines[s-1].lstrip().startswith("#[")):
        s -= 1
    return s
def delete_fn(path, name):
    lines = open(path).read().splitlines(keepends=True)
    for i, l in enumerate(lines):
        if re.search(rf'fn {name}\b', l):
            s = doc_start(lines, i); e = next_item(lines, i)
            print("deleted fn", name, s+1, "-", e)
            del lines[s:e]
            open(path, "w").write("".join(lines))
            return True
    print("NOTFOUND fn", name); return False

sd = "crates/ui-cpui/src/plugins/surface_data.rs"
for n in ["automations_row_action","automations_dispatch_pending","automations_begin_mutation",
 "automations_mutation_result","automations_runs_result","usage_section_result",
 "usage_surface_capability_result","card_script_run","card_script_run_result","mcp_capability_json",
 "take_automations_notices"]:
    delete_fn(sd, n)
# *_json free builders: iterate until none left (automations_/usage_/conversations_ prefixes, free fns indent 0)
while True:
    lines = open(sd).read().splitlines(keepends=True)
    hit = None
    for i, l in enumerate(lines):
        m = re.match(r'fn ((automations|usage|conversations)_[a-z_]*_json)\b', l)
        if m: hit = (i, m.group(1)); break
    if not hit: break
    i, name = hit
    s = doc_start(lines, i); e = next_item(lines, i)
    print("deleted json fn", name, s+1, "-", e)
    del lines[s:e]
    open(sd, "w").write("".join(lines))
# structs/enums by name (line-range)
for n in ["SecretsPending","ProjectsCap","ProjectsDetailState","ScriptsEffectSig","ScriptsMutationOp","ProjectsMutationOp"]:
    delete_fn(sd, n)  # works for struct/enum lines too via fn pattern? no - handle below
print("done fns")
