import subprocess, re, sys, json
R = sys.argv[1]
def g(*a): return subprocess.run(["git","-C",R,*a],capture_output=True,text=True).stdout
crates = ["adlc-mutator","adlc-ticket","adlc-gate","adlc-models","adlc-review","adlc-lint"]
shas = g("rev-list","--first-parent","origin/main","-n","1500").split()
out=[]
for c in crates:
    for sha in shas:
        ns = g("show","--numstat","--format=",sha).splitlines()
        src=0; tests=False; srcfiles=[]; bad=None
        for l in ns:
            p=l.split("\t")
            if len(p)<3: continue
            a,d,f=p
            if f.startswith(f"crates/{c}/src/") and f.endswith(".rs"):
                if a=="-": bad="binary"; continue
                src+=int(a)+int(d); srcfiles.append(f)
                if "tests" in f.rsplit("/",1)[-1]: bad="tests-named src"
            if f.startswith(f"crates/{c}/tests/"): tests=True
        if not (5<=src<=40 and tests and not bad): continue
        # added lines per file + cfg(test) check
        changed={}; ok=True
        for f in srcfiles:
            diff=g("diff","-U0",f"{sha}^",sha,"--",f)
            content=g("show",f"{sha}:{f}").splitlines()
            cfg=next((i+1 for i,x in enumerate(content) if "#[cfg(test)]" in x),None)
            lines=[]
            for m in re.finditer(r"^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@",diff,re.M):
                s=int(m.group(3)); n=int(m.group(4)) if m.group(4) is not None else 1
                lines+=range(s,s+n)
                if cfg and s>=cfg: ok=False
            if lines: changed[f]=lines
        if not ok or not changed: continue
        n=sum(len(v) for v in changed.values())
        if n==0: continue
        out.append({"crate":c,"sha":sha,"subject":g("log","-1","--format=%s",sha).strip(),"srcChurn":src,"added":n,"changed":changed})
json.dump(out,open("/home/user/work/candidates.json","w"),indent=1)
for o in out: print(o["crate"],o["sha"][:9],o["added"],o["subject"][:70])
