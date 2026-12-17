#!/usr/bin/env python3
"""Corpus A driver for the TypeScript study (adapted from the #1913 study.py).
usage: study_ts.py <BIN> <STUDY> <OUT> <budget_min> [max_commits]
Walks corpus-ranked.json, qualifies each commit (weak run-tests twice, warm <= 20 s), runs weak+strong per
<=12-line chunk. Live budget counts mutate request wall time only. Resumable: skips ids already in requests.jsonl."""
import json, subprocess, sys, os, time
BIN, S, OUT, BUDGET = sys.argv[1], sys.argv[2], sys.argv[3], float(sys.argv[4])*60000
MAXC = int(sys.argv[5]) if len(sys.argv) > 5 else 99
HERE = os.path.dirname(os.path.abspath(__file__))
rank = json.load(open(os.environ.get("CORPUS", os.path.join(HERE, "corpus-ranked.json"))))
PFX = os.environ.get("PREFIX", "A")
os.makedirs(OUT, exist_ok=True)
LOG = os.path.join(OUT, "commits.jsonl" if PFX == "A" else f"commits-{PFX}.jsonl")
CMD = {".github/scripts": "node .github/scripts/run-tests.ts",
       "apps/site": "node --test 'apps/site/scripts/*.test.ts'",
       "adapters/opencode": "node " + os.path.join(HERE, "oc-run.mjs")}
def sh(*a, check=True, **k): return subprocess.run(a, check=check, capture_output=True, text=True, **k)
def git(*a, **k): return sh("git", "-C", S, *a, **k)
def done_ids():
    p = os.path.join(OUT, "requests.jsonl")
    return {json.loads(l)["id"]: json.loads(l) for l in open(p)} if os.path.exists(p) else {}
def live_ms(): return sum(r["wallMs"] for r in done_ids().values() if r["op"] == "mutate")
def logc(rec):
    with open(LOG, "a") as f: f.write(json.dumps(rec) + "\n")
def strong(sha): git("checkout", "-qf", "--detach", sha); git("clean", "-fdq")
def weak(e):
    sha = e["sha"]; strong(sha)
    for path in e["tests"]:
        if git("cat-file", "-e", f"{sha}^:{path}", check=False).returncode != 0:
            p = os.path.join(S, path); os.path.exists(p) and os.remove(p)
        else: git("checkout", "-q", f"{sha}^", "--", path)
    assert git("diff", "--quiet", sha, "--", *e["changed"].keys(), check=False).returncode == 0
def run(req):
    p = os.path.join(OUT, req["id"] + ".tmpreq.json"); json.dump(req, open(p, "w"))
    r = sh(sys.executable, os.path.join(HERE, "runreq.py"), BIN, OUT, p, check=False)
    os.remove(p)
    print(r.stdout.strip(), flush=True)
    return json.loads(r.stdout.strip().splitlines()[-1])
def reply(rid):
    p = os.path.join(OUT, rid + ".reply.json")
    return json.load(open(p)) if os.path.exists(p) else None
prior = {}
if os.path.exists(LOG):
    for l in open(LOG):
        r = json.loads(l)
        if "kept" in r: prior[r["sha"]] = r
kept = sum(1 for r in prior.values() if r.get("kept"))
for e in rank:
    if kept >= MAXC and e["sha"] not in prior: break
    if live_ms() >= BUDGET: print("budget reached", flush=True); break
    sha, pkg = e["sha"], e["pkg"]
    if sha in prior and not prior[sha].get("kept"): continue
    s7 = sha[:9]; cmd = CMD[pkg]
    if sha not in prior:
        weak(e)
        r1 = run({"id": f"{PFX}-{s7}-weak-rt1", "repo": S, "testCommand": cmd})
        r2 = run({"id": f"{PFX}-{s7}-weak-rt2", "repo": S, "testCommand": cmd})
        p1, p2 = reply(r1["id"]), reply(r2["id"])
        ok = bool(p1 and p2 and p1.get("passed") and p2.get("passed") and r2["wallMs"] <= 20000)
        rec = {"sha": sha, "pkg": pkg, "rank": e["rank"], "rt2Ms": r2["wallMs"],
               "passed": [bool(p1 and p1.get("passed")), bool(p2 and p2.get("passed"))], "kept": ok}
        if not ok: rec["why"] = "weak run-tests failed or warm baseline > 20 s"; logc(rec); prior[sha] = rec; continue
        logc(rec); prior[sha] = rec; kept += 1
    flat = [(f, l) for f, ls in e["changed"].items() for l in ls]
    chunks = [flat[i:i + 12] for i in range(0, len(flat), 12)]
    ids = done_ids()
    for ci, ch in enumerate(chunks):
        changed = {}
        for f, l in ch: changed.setdefault(f, []).append(l)
        base = {"repo": S, "pack": "typescript", "testCommand": cmd, "switched": False, "coverage": False,
                "reuseBaselines": False, "changed": [{"file": f, "lines": ls} for f, ls in changed.items()]}
        for tree in ("weak", "strong"):
            rid = f"{PFX}-{s7}-c{ci}-{tree}"
            if rid in ids: continue
            if live_ms() >= BUDGET: print("budget reached mid-commit", flush=True); sys.exit(0)
            (weak(e) if tree == "weak" else strong(sha))
            run(dict(base, id=rid))
        w, s_ = reply(f"{PFX}-{s7}-c{ci}-weak"), reply(f"{PFX}-{s7}-c{ci}-strong")
        if w and s_:
            wi = sorted(m["id"] for m in w.get("mutants", [])); si = sorted(m["id"] for m in s_.get("mutants", []))
            if wi != si: logc({"sha": sha, "chunk": ci, "idMismatch": True, "weakN": len(wi), "strongN": len(si)})
    print(f"commit {s7} done; live min so far {live_ms()/60000:.1f}", flush=True)
print("finished", kept, "commits; live min", round(live_ms()/60000, 1), flush=True)
