import re
path = "crates/ui-cpui/src/plugins/surface_data.rs"
lines = open(path).read().splitlines(keepends=True)
def find_block(lines, start):
    depth = 0; started = False
    for i in range(start, len(lines)):
        for ch in lines[i]:
            if ch == '{': depth += 1; started = True
            elif ch == '}':
                depth -= 1
                if started and depth == 0: return i
    raise RuntimeError("no end")
def delete_named(lines, pattern, label):
    for i, l in enumerate(lines):
        if re.search(pattern, l):
            s = i
            while s-1 >= 0 and (lines[s-1].lstrip().startswith("///") or lines[s-1].lstrip().startswith("#[")):
                s -= 1
            e = find_block(lines, i)
            print("deleted", label, s+1, "-", e+1)
            return lines[:s] + lines[e+1:], True
    print("NOT FOUND", label); return lines, False
for n in ["worktrees_request","ensure_worktrees","worktrees_retain_scope","worktrees_action","worktrees_props"]:
    lines, _ = delete_named(lines, rf'fn {n}\b', n)
lines, _ = delete_named(lines, r'struct WorktreesUiState\b', "struct WorktreesUiState")
lines, _ = delete_named(lines, r'impl WorktreesUiState\b', "impl WorktreesUiState")
text = "".join(lines)
# host field
text = re.sub(r'\n\s*worktrees_ui:[^\n]*\n', "\n", text)
# PendingCall variants
lines = text.splitlines(keepends=True)
for v in ["WorktreesList", "WorktreesMutation"]:
    for i, l in enumerate(lines):
        if re.match(rf'\s*{v}\s*(\{{|,)', l):
            s = i
            while s-1 >= 0 and lines[s-1].lstrip().startswith("///"): s -= 1
            e = find_block(lines, i) if '{' in l else i
            lines = lines[:s] + lines[e+1:]; print("variant", v); break
open(path, "w").write("".join(lines))
print("done")
