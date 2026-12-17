#!/usr/bin/env python3
"""Run one conformance request with the study's hard cap and log it.
usage: runreq.py <BIN> <outdir> <request.json>   (op inferred: run-tests if no 'changed')"""
import json, subprocess, sys, time, os, shutil
BIN, OUT, REQ = sys.argv[1:4]
req = json.load(open(REQ)); rid = req["id"]
op = "mutate" if "changed" in req else "run-tests"
os.makedirs(OUT, exist_ok=True)
t0 = time.time()
p = subprocess.run(["timeout","-k","10","900",BIN,"conformance",op], input=json.dumps(req)+"\n",
                   capture_output=True, text=True)
wall = round((time.time()-t0)*1000)
rec = {"id": rid, "op": op, "wallMs": wall, "exit": p.returncode, "host": os.uname().nodename,
       "nproc": os.cpu_count(), "started": t0}
reply = None
try: reply = json.loads(p.stdout.strip().splitlines()[-1])
except Exception: pass
if reply is None and op == "mutate":
    rec["status"] = "cut"
    rj = os.path.join(req["repo"], ".adlc/mutation-conformance/result.json")
    if os.path.exists(rj):
        shutil.copy(rj, os.path.join(OUT, rid + ".partial.json"))
    subprocess.run(["git","-C",req["repo"],"checkout","-f","."])
elif reply is None:
    rec["status"] = "error"; rec["stderr"] = p.stderr[-2000:]
else:
    rec["status"] = "error" if "error" in reply else "ok"
    json.dump(reply, open(os.path.join(OUT, rid + ".reply.json"), "w"))
json.dump(req, open(os.path.join(OUT, rid + ".req.json"), "w"))
with open(os.path.join(OUT, "requests.jsonl"), "a") as f: f.write(json.dumps(rec)+"\n")
print(json.dumps(rec))
