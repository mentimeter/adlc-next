#!/usr/bin/env python3
"""TypeScript corpus candidates. usage: candidates_ts.py <repo> <out.json>
A commit qualifies when it changes 5-40 lines of non-test *.ts source in one package (.github/scripts,
adapters/<x>, apps/<x>) and also changes test files of that package."""
import subprocess, re, sys, json, fnmatch
R, OUT = sys.argv[1], sys.argv[2]
def g(*a): return subprocess.run(["git","-C",R,*a],capture_output=True,text=True).stdout
def pkg(f):
    p = f.split("/")
    if f.startswith(".github/scripts/"): return ".github/scripts"
    if p[0] in ("adapters","apps") and len(p) > 2: return "/".join(p[:2])
    return None
TEST = re.compile(r"(\.(test|spec)\.(ts|tsx|js|jsx|mjs|cjs)$)|(/__tests__/)|(^adapters/[^/]+/test/)")
shas = g("rev-list","--first-parent","origin/main").split()
out=[]
for sha in shas:
    ns = g("show","--numstat","--format=",sha).splitlines()
    src = {}; tests = {}; bad=None
    for l in ns:
        p=l.split("\t")
        if len(p)<3: continue
        a,d,f=p
        k = pkg(f)
        if not k: continue
        if TEST.search(f): tests.setdefault(k, []).append(f); continue
        if f.endswith((".ts",".tsx")) and not f.endswith(".d.ts"):
            if a=="-": bad="binary"; continue
            src.setdefault(k, []).append((f, int(a)+int(d)))
    for k, files in src.items():
        churn = sum(n for _, n in files)
        if not (5 <= churn <= 40 and k in tests) or bad: continue
        changed={}
        for f,_ in files:
            diff=g("diff","-U0",f"{sha}^",sha,"--",f)
            lines=[]
            for m in re.finditer(r"^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@",diff,re.M):
                s=int(m.group(3)); n=int(m.group(4)) if m.group(4) is not None else 1
                lines+=range(s,s+n)
            if lines: changed[f]=lines
        if not changed: continue
        out.append({"pkg":k,"sha":sha,"date":g("log","-1","--format=%ad","--date=short",sha).strip(),
                    "subject":g("log","-1","--format=%s",sha).strip(),"srcChurn":churn,
                    "added":sum(len(v) for v in changed.values()),"changed":changed,"tests":tests[k]})
json.dump(out,open(OUT,"w"),indent=1)
for o in out: print(o["pkg"],o["sha"][:9],o["date"],o["added"],o["subject"][:70])
