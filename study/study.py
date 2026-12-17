#!/usr/bin/env python3
"""Corpus A driver for one container.
usage: study.py <container> <BIN> <STUDY> <OUT> <budget_min> [max_commits]
Walks corpus-ranked.json entries for <container>, qualifies, runs weak+strong per <=12-line chunk.
Live budget counts mutate request wall time only. Resumable: skips ids already in requests.jsonl."""
import json, subprocess, sys, os, time
C, BIN, S, OUT, BUDGET = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4], float(sys.argv[5])*60000
MAXC = int(sys.argv[6]) if len(sys.argv) > 6 else 5
HERE = os.path.dirname(os.path.abspath(__file__))
rank = json.load(open(os.path.join(HERE, "corpus-ranked.json")))
os.makedirs(OUT, exist_ok=True)
LOG = os.path.join(OUT, "commits.jsonl")
def sh(*a, check=True, **k): return subprocess.run(a, check=check, capture_output=True, text=True, **k)
def git(*a, **k): return sh("git", "-C", S, *a, **k)
def done_ids():
    p = os.path.join(OUT, "requests.jsonl")
    return {json.loads(l)["id"]: json.loads(l) for l in open(p)} if os.path.exists(p) else {}
def live_ms(): return sum(r["wallMs"] for r in done_ids().values() if r["op"] == "mutate")
def logc(rec):
    with open(LOG, "a") as f: f.write(json.dumps(rec) + "\n")
def strong(sha): git("checkout", "-qf", "--detach", sha); git("clean", "-fdq")
def weak(sha, crate):
    strong(sha)
    out = git("diff", "--no-renames", "--name-status", f"{sha}^", sha, "--", f"crates/{crate}/tests", "conformance/vectors").stdout
    for line in out.splitlines():
        st, path = line.split("\t", 1)
        if st == "A": os.remove(os.path.join(S, path)) if os.path.exists(os.path.join(S, path)) else None
        else: git("checkout", "-q", f"{sha}^", "--", path)
    assert git("diff", "--quiet", sha, "--", f"crates/{crate}/src", check=False).returncode == 0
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
    for l in open(LOG): r = json.loads(l); prior[r["sha"]] = r
kept = sum(1 for r in prior.values() if r.get("kept"))
for e in rank:
    if e["container"] != C: continue
    if kept >= MAXC: break
    if live_ms() >= BUDGET: print("budget reached", flush=True); break
    sha, crate = e["sha"], e["crate"]
    if sha in prior and not prior[sha].get("kept"): continue
    slow = {r["crate"] for r in prior.values() if r.get("passed") == [True, True] and r.get("rt2Ms", 0) > 20000}
    if crate in slow and sha not in prior:
        logc({"sha": sha, "crate": crate, "rank": e["rank"], "kept": False, "why": "crate warm baseline > 20 s on an earlier commit"}); continue
    s7 = sha[:9]; cmd = f"cargo test --offline -p {crate}"
    if sha not in prior:
        weak(sha, crate)
        sh("cargo", "fetch", "--locked", cwd=S, check=False)  # older commits pin other dependency versions (setup)
        t = time.time(); sh("cargo", "test", "--offline", "--no-run", "-p", crate, cwd=S, check=False); warm_build = time.time() - t
        r1 = run({"id": f"A-{s7}-weak-rt1", "repo": S, "testCommand": cmd})
        r2 = run({"id": f"A-{s7}-weak-rt2", "repo": S, "testCommand": cmd})
        p1, p2 = reply(r1["id"]), reply(r2["id"])
        ok = bool(p1 and p2 and p1.get("passed") and p2.get("passed") and r2["wallMs"] <= 20000)
        rec = {"sha": sha, "crate": crate, "rank": e["rank"], "warmBuildS": round(warm_build), "rt2Ms": r2["wallMs"],
               "passed": [bool(p1 and p1.get("passed")), bool(p2 and p2.get("passed"))], "kept": ok}
        if not ok: rec["why"] = "weak run-tests failed or warm baseline > 20 s"; logc(rec); prior[sha] = rec; continue
        logc(rec); prior[sha] = rec; kept += 1
    flat = [(f, l) for f, ls in e["changed"].items() for l in ls]
    chunks = [flat[i:i + 12] for i in range(0, len(flat), 12)]
    ids = done_ids()
    for ci, ch in enumerate(chunks):
        changed = {}
        for f, l in ch: changed.setdefault(f, []).append(l)
        base = {"repo": S, "pack": "rust", "testCommand": cmd, "switched": False, "coverage": False, "reuseBaselines": False,
                "changed": [{"file": f, "lines": ls} for f, ls in changed.items()]}
        for tree in ("weak", "strong"):
            rid = f"A-{s7}-c{ci}-{tree}"
            if rid in ids: continue
            if live_ms() >= BUDGET: print("budget reached mid-commit", flush=True); sys.exit(0)
            (weak(sha, crate) if tree == "weak" else strong(sha))
            run(dict(base, id=rid))
        w, s_ = reply(f"A-{s7}-c{ci}-weak"), reply(f"A-{s7}-c{ci}-strong")
        if w and s_:
            wi = sorted(m["id"] for m in w.get("mutants", [])); si = sorted(m["id"] for m in s_.get("mutants", []))
            if wi != si: logc({"sha": sha, "chunk": ci, "idMismatch": True, "weakN": len(wi), "strongN": len(si)})
    print(f"commit {s7} done; live min so far {live_ms()/60000:.1f}", flush=True)
print("finished", kept, "commits; live min", round(live_ms()/60000, 1), flush=True)
