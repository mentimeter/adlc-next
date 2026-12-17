#!/usr/bin/env python3
"""Live checks after Corpus A: B1-checks (narrow command, strong tree), switched trials, B3-plain.
usage: extras_ts.py <BIN> <STUDY> <OUT>"""
import json, subprocess, sys, os
BIN, S, OUT = sys.argv[1:4]
HERE = os.path.dirname(os.path.abspath(__file__))
rank = {e["sha"][:9]: e for e in json.load(open(os.path.join(HERE, "corpus-ranked.json")))}
rankN = {e["sha"][:9]: e for e in json.load(open(os.path.join(HERE, "corpus-nullish.json")))}
def sh(*a, **k): return subprocess.run(a, capture_output=True, text=True, **k)
def git(*a): return sh("git", "-C", S, *a)
def strong(sha): git("checkout", "-qf", "--detach", sha); git("clean", "-fdq")
def weak(e):
    strong(e["sha"])
    for p in e["tests"]:
        if git("cat-file", "-e", f"{e['sha']}^:{p}").returncode: os.path.exists(os.path.join(S, p)) and os.remove(os.path.join(S, p))
        else: git("checkout", "-q", f"{e['sha']}^", "--", p)
def run(req, cwd=None):
    p = os.path.join(OUT, req["id"] + ".tmpreq.json"); json.dump(req, open(p, "w"))
    r = sh(sys.executable, os.path.join(HERE, "runreq.py"), BIN, OUT, p, cwd=cwd); os.remove(p); print(r.stdout.strip(), flush=True)
def done(rid): return os.path.exists(os.path.join(OUT, rid + ".reply.json"))
def req0(rid): return json.load(open(os.path.join(OUT, rid + ".req.json")))
# B1-checks: strong tree, narrow command = the commit's own changed test files
for s7, narrow in [("e375e4bb8", "adapters/opencode/test/nonce-forward.test.mjs"),
                   ("a178a2c15", "adapters/opencode/test/judge-dispatch.test.mjs"),
                   ("dae76a491", "apps/site/scripts/build.test.ts"),
                   ("ae783bcfe", "adapters/opencode/test/phased-budget.test.mjs")]:
    strong(rank[s7]["sha"]); ci = 0
    while os.path.exists(os.path.join(OUT, f"A-{s7}-c{ci}-strong.req.json")):
        base = req0(f"A-{s7}-c{ci}-strong"); rid = f"B1-{s7}-c{ci}-strong-narrow"
        if not done(rid): run(dict(base, id=rid, testCommand=f"node --test {narrow}"))
        ci += 1
# Switched trials from inside the clone, then the fixture
for rid, e, src in [("SW-dae76a491-c0-weak", rank["dae76a491"], "A-dae76a491-c0-weak"),
                    ("SW-55a3f198d-c0-weak", rankN["55a3f198d"], "N-55a3f198d-c0-weak")]:
    if done(rid): continue
    weak(e); run(dict(req0(src), id=rid, switched=True), cwd=S)
fx = "/home/user/study/fixture-ts"
if not done("SW-fixture-ts-weak"): run(dict(req0("S-ts-weak"), id="SW-fixture-ts-weak", switched=True), cwd=fx)
# B3-plain: weak tree, changed narrowed to the C2a kept lines
kept = json.load(open(os.path.join(os.path.dirname(OUT), "c2a-kept.json")))
for s7 in ("a178a2c15", "dae76a491"):
    rid = f"B3-{s7}-weak"
    if done(rid): continue
    ch = {}
    for f, l in kept[f"A-{s7}"]: ch.setdefault(f, []).append(l)
    weak(rank[s7]); base = req0(f"A-{s7}-c0-weak")
    run(dict(base, id=rid, changed=[{"file": f, "lines": ls} for f, ls in ch.items()]))
print("extras finished", flush=True)
