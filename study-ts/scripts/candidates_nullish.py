#!/usr/bin/env python3
"""Corpus N: merged commits that add `??` on non-test TypeScript lines of one package and change that package's tests.
`changed` holds only the added lines that contain `??`. usage: candidates_nullish.py <repo> <out.json> <exclude.json>"""
import subprocess, re, sys, json
R, OUT, EXC = sys.argv[1:4]
excl = {e["sha"] for e in json.load(open(EXC))}
def g(*a): return subprocess.run(["git","-C",R,*a],capture_output=True,text=True).stdout
def pkg(f):
    p = f.split("/")
    if f.startswith(".github/scripts/"): return ".github/scripts"
    if p[0] in ("adapters","apps") and len(p) > 2: return "/".join(p[:2])
TEST = re.compile(r"(\.(test|spec)\.(ts|tsx|js|jsx|mjs|cjs)$)|(/__tests__/)|(^adapters/[^/]+/test/)")
out = []
for sha in g("rev-list","--first-parent","origin/main").split():
    if sha in excl: continue
    files = [l.split("\t") for l in g("show","--name-status","--format=",sha).splitlines()]
    tests, src = {}, {}
    for st, f in [(x[0], x[-1]) for x in files if len(x) >= 2]:
        k = pkg(f)
        if not k: continue
        if TEST.search(f): tests.setdefault(k, []).append(f)
        elif f.endswith((".ts",".tsx")) and not f.endswith(".d.ts") and st != "D": src.setdefault(k, []).append(f)
    for k, fs in src.items():
        if k not in tests: continue
        changed = {}
        for f in fs:
            body = g("show", f"{sha}:{f}").splitlines()
            diff = g("diff","-U0",f"{sha}^",sha,"--",f)
            for m in re.finditer(r"^@@ -\d+(?:,\d+)? \+(\d+)(?:,(\d+))? @@",diff,re.M):
                s = int(m.group(1)); n = int(m.group(2)) if m.group(2) is not None else 1
                ls = [l for l in range(s, s+n) if l <= len(body) and "??" in body[l-1]]
                if ls: changed.setdefault(f, []).extend(ls)
        if changed:
            out.append({"pkg":k,"sha":sha,"subject":g("log","-1","--format=%s",sha).strip(),
                        "added":sum(map(len,changed.values())),"changed":changed,"tests":tests[k]})
json.dump(out, open(OUT,"w"), indent=1)
for o in out: print(o["pkg"], o["sha"][:9], o["added"], o["subject"][:60])
