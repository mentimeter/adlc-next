#!/usr/bin/env python3
"""Offline analysis for #1913. usage: analyze.py <outjson> <resultsdir>..."""
import json, sys, os, glob, hashlib, math, statistics
from collections import Counter, defaultdict
OUTJ, DIRS = sys.argv[1], sys.argv[2:]
SETUP = os.environ.get("SETUP", "run")  # run: one setup per commit (mean of its chunks); chunk: as measured
TIERS = [["lt-to-lte","lte-to-lt","gt-to-gte","gte-to-gt"],
 ["eq-to-ne","ne-to-eq","strict-eq-to-ne","strict-ne-to-eq","and-to-or","or-to-and","nullish-to-or"],
 ["negate-condition","negate-identifier-condition","remove-not","remove-early-return","remove-statement","true-to-false","false-to-true"],
 ["lt-to-gte","lte-to-gt","gt-to-lte","gte-to-lt"],["lt-to-gt","lte-to-gte","gt-to-lt","gte-to-lte"],
 ["add-to-subtract","subtract-to-add","multiply-to-add","multiply-to-divide","divide-to-multiply","remainder-to-multiply","add-assign-to-subtract","subtract-assign-to-add","multiply-assign-to-divide"],
 ["integer-plus-one","integer-minus-one","integer-to-zero"],["return-default","return-zero","return-undefined"]]
TIER = {r: i+1 for i, t in enumerate(TIERS) for r in t}
assert len(TIER) == 41
def sha(s): return hashlib.sha256(s.encode()).hexdigest()
def tier(m):
    if m["rule"] not in TIER: raise SystemExit(f"unseen rule {m['rule']}")
    return TIER[m["rule"]]
def pkey(m): return (tier(m), m["column"], sha(m["id"]))
def wilson_lb(k, n, z=1.96):
    if n == 0: return None
    p = k/n; d = 1+z*z/n; c = p+z*z/(2*n); a = z*math.sqrt(p*(1-p)/n+z*z/(4*n*n))
    return (c-a)/d
def pct(xs, q):
    xs = sorted(xs);  return xs[max(0, math.ceil(q*len(xs))-1)] if xs else None
# ---------- load
reqs, replies = {}, {}
for d in DIRS:
    p = os.path.join(d, "requests.jsonl")
    if os.path.exists(p):
        for l in open(p):
            r = json.loads(l); r["container"] = os.path.basename(d.rstrip("/")); reqs[r["id"]] = r
    for f in glob.glob(os.path.join(d, "*.reply.json")):
        rid = os.path.basename(f)[:-11]; replies[rid] = json.load(open(f))
def usable(rid):
    r = replies.get(rid)
    if not r or "error" in r: return None
    if any(m.get("outcome") in (None, "pending") for m in r.get("mutants", [])): return None
    return r
# ---------- pairs: A-<sha>-c<k>-weak/strong and S-<name>-weak/strong
pairs = defaultdict(dict)   # run -> list of (weakreply, strongreply)
excluded = []
for rid in sorted(reqs):
    if reqs[rid]["op"] != "mutate" or not rid.endswith("-weak") or rid.startswith(("SW-", "B1-", "B3-")): continue
    sid = rid[:-5] + "-strong"
    w, s = usable(rid), usable(sid)
    if not (w and s): excluded.append(rid); continue
    run = rid.split("-c")[0] if rid.startswith(("A-", "N-")) else rid[:-5]
    pairs[run][rid] = (w, s, reqs[rid], reqs.get(sid))
# ---------- classify
cls = {}; runs = {}; mismatch = []
for run, chunks in pairs.items():
    ms = []; setup = 0; ref_mut = 0; wall = 0; setups = []
    for rid, (w, s, rw, rs) in chunks.items():
        so = {m["id"]: m for m in s["mutants"]}
        if set(so) != {m["id"] for m in w["mutants"]}: mismatch.append(rid); continue
        st = w["stages"]; setups.append(st["syntaxMs"] + st["baselineMs"] + st["relatedMs"]); wall += rw["wallMs"]
        for m in w["mutants"]:
            o_w, o_s = m["outcome"], so[m["id"]]["outcome"]
            if o_w == "survived" and o_s == "killed": c = "real-gap"
            elif o_w == "survived" and o_s == "timeout": c = "gap-timeout"
            elif o_w == "survived" and o_s == "survived": c = "residual"
            elif o_w == "killed" and o_s == "survived": c = "anomaly"
            elif o_w == "killed": c = "killed"
            else: c = o_w
            m = dict(m, cls=c, strong=o_s, run=run); ms.append(m); cls[m["id"] + "@" + run] = c
            ref_mut += m["ms"]
    setup = sum(setups) if SETUP == "chunk" else (statistics.mean(setups) if setups else 0)
    runs[run] = {"mutants": ms, "setupMs": setup, "wallMs": wall, "corpus": run[0]}
# ---------- variants
def gen_ok(ms): return [m for m in ms if m["outcome"] != "invalid"]
def a3(ms, drop_nullish=False):
    drop = set(TIERS[3]+TIERS[4]+["integer-minus-one", "integer-to-zero"]) | ({"nullish-to-or"} if drop_nullish else set())
    return [m for m in ms if m["rule"] not in drop]
def a4(ms, drop_nullish=False):
    return [m for m in ms if tier(m) <= 3 and not (drop_nullish and m["rule"] == "nullish-to-or")]
def depth0_ok(orig, off):
    d = 0; ok_at = None; logic = False
    for i, ch in enumerate(orig):
        if ch in "([{": d += 1
        elif ch in ")]}": d -= 1
        if i == off: ok_at = (d == 0)
        if d == 0 and orig[i:i+2] in ("&&", "||"): logic = True
    return bool(ok_at) and not logic
pairs_a0 = []
def a0(ms):
    byline = defaultdict(list)
    for m in ms: byline[(m["file"], m["line"])].append(m)
    keep = []
    for m in ms:
        if m["rule"] == "negate-condition":
            twin = None
            for t in byline[(m["file"], m["line"])]:
                if t is m: continue
                if t["rule"] == "remove-not" and t["column"] == m["column"] and t["original"] == m["original"]: twin = t
                elif (tier(t) == 4 or t["rule"] in ("eq-to-ne", "ne-to-eq")) and 0 <= t["column"]-m["column"] < len(m["original"]) \
                        and depth0_ok(m["original"], t["column"]-m["column"]): twin = t
                if twin: break
            if twin:
                pairs_a0.append((m, twin)); continue
        keep.append(m)
    return keep
def per_line(ms, key=lambda m: (m["file"], m["line"])):
    g = defaultdict(list)
    for m in ms: g[key(m)].append(m)
    return sorted((min(v, key=pkey) for v in g.values()), key=pkey)
def cap(ms, n): return sorted(ms, key=pkey)[:n]
def stop(ms, K=None, B=None):
    out = []; lines = set(); t = 0
    for m in per_line(ms):
        if (K and len(lines) >= K) or (B and t >= B*1000): break
        out.append(m); t += m["ms"]
        if m["outcome"] == "survived": lines.add((m["file"], m["line"]))
    return out
V = {"reference": lambda ms: ms}
V["A0"] = a0
for n in (5, 10, 20): V[f"A1-rand-N{n}"] = ("rand", n)
V["A1-rand-25pct"] = ("rand", "25%")
V["A1-line"] = per_line
for n in (5, 10, 20): V[f"A1-line-N{n}"] = (lambda n: lambda ms: cap(per_line(ms), n))(n)
V["A2-site"] = lambda ms: per_line(ms, key=lambda m: (m["file"], m["line"], m["column"], m["original"]))
V["A3-ror"] = a3; V["A3-ror-nonullish"] = lambda ms: a3(ms, True)
V["A4-min"] = a4; V["A4-min-nonullish"] = lambda ms: a4(ms, True)
for K in (1, 3, 5): V[f"A5-stop-K{K}"] = (lambda K: lambda ms: stop(ms, K=K))(K)
for B in (60, 180, 300): V[f"A5-stop-B{B}"] = (lambda B: lambda ms: stop(ms, B=B))(B)
V["C1"] = lambda ms: per_line(a0(a3(ms)))
V["C2a"] = lambda ms: cap(per_line(a0(a3(ms))), 10)
V["C2b"] = lambda ms: stop(a0(a3(ms)), K=5)
def gap_lines(ms): return {(m["file"], m["line"]) for m in ms if m["cls"] == "real-gap"}
def evaluate(sel_runs):
    total = set(); res = {}
    for r, d in sel_runs.items(): total |= {(r,)+x for x in gap_lines(d["mutants"])}
    for name, f in V.items():
        kept_lines = set(); times = []; ref_times = []; n_run = 0; undecided = 0; per_seed = []
        if isinstance(f, tuple):
            for seed in range(30):
                kl = set(); tt = 0; rt = 0
                for r, d in sel_runs.items():
                    ms = gen_ok(d["mutants"]); k = f[1] if f[1] != "25%" else math.ceil(0.25*len(ms))
                    sel = sorted(ms, key=lambda m: sha(f"{seed}\0{m['id']}"))[:min(k, len(ms))]
                    kl |= {(r,)+x for x in gap_lines(sel)}
                    tt += d["setupMs"] + sum(m["ms"] for m in sel); rt += d["setupMs"] + sum(m["ms"] for m in ms)
                per_seed.append((len(kl), tt, rt))
            ks = sorted(x[0] for x in per_seed)
            res[name] = {"k_median": statistics.median(ks), "k_min": ks[0], "k_max": ks[-1], "n": len(total),
                         "timeSavedMedian": statistics.median(1 - x[1]/x[2] for x in per_seed) if per_seed[0][2] else None}
            continue
        for r, d in sel_runs.items():
            ms = gen_ok(d["mutants"]); sel = f(ms); n_run += len(sel); undecided += len(ms) - len(sel)
            kept_lines |= {(r,)+x for x in gap_lines(sel)}
            times.append(d["setupMs"] + sum(m["ms"] for m in sel)); ref_times.append(d["setupMs"] + sum(m["ms"] for m in ms))
        k, n = len(kept_lines), len(total)
        res[name] = {"k": k, "n": n, "retention": k/n if n else None, "wilsonLB": wilson_lb(k, n), "mutantsRun": n_run,
                     "notRun": undecided, "estMs": sum(times), "refMs": sum(ref_times),
                     "timeSaved": 1 - sum(times)/sum(ref_times) if sum(ref_times) else None,
                     "p50": pct(times, .5), "p90": pct(times, .9), "refP50": pct(ref_times, .5), "refP90": pct(ref_times, .9)}
    return res
A = {r: d for r, d in runs.items() if d["corpus"] == "A"}
S = {r: d for r, d in runs.items() if d["corpus"] == "S"}
out = {"excluded": excluded, "idMismatch": mismatch}
pairs_a0.clear(); out["variantsA"] = evaluate(A)
a0pairs = [(m["id"], t["id"], m["outcome"], t["outcome"]) for m, t in pairs_a0]
out["A0pairs"] = len({p[0] for p in a0pairs}); out["A0mismatch"] = sorted({p for p in a0pairs if p[2] != p[3]})
out["variantsS"] = evaluate(S) if S else {}
allA = [m for d in A.values() for m in d["mutants"]]
out["sampleA"] = {"commits": len({r for r in A}), "decided": sum(1 for m in allA if m["outcome"] in ("killed", "survived", "timeout")),
                  "mutants": len(allA), "realGapLines": len({(m["run"], m["file"], m["line"]) for m in allA if m["cls"] == "real-gap"})}
out["classA"] = Counter(m["cls"] for m in allA)
out["anomalies"] = [m["id"] + "@" + m["run"] for m in allA if m["cls"] == "anomaly"]
def bylang(ms):
    t = defaultdict(Counter)
    for m in ms: t[m["rule"]]["generated"] += 1; t[m["rule"]][m["cls"]] += 1
    return {k: dict(v) for k, v in sorted(t.items())}
N = {r: d for r, d in runs.items() if d["corpus"] == "N"}
allN = [m for d in N.values() for m in d["mutants"]]
out["table2"] = {"A": bylang(allA), "N": bylang(allN), "S": bylang([m for d in S.values() for m in d["mutants"]])}
out["variantsN"] = evaluate(N) if N else {}
out["sampleN"] = {"commits": len(N), "decided": sum(1 for m in allN if m["outcome"] in ("killed", "survived", "timeout")),
                  "mutants": len(allN), "realGapLines": len({(m["run"], m["file"], m["line"]) for m in allN if m["cls"] == "real-gap"})}
out["classN"] = Counter(m["cls"] for m in allN)
out["anomaliesN"] = [m["id"] + "@" + m["run"] for m in allN if m["cls"] == "anomaly"]
def nullish(ms):
    return dict(Counter(m["cls"] for m in ms if m["rule"] == "nullish-to-or"))
out["nullish"] = {"A": nullish(allA), "N": nullish(allN)}
out["residualsAll"] = sorted(m["id"] + "@" + m["run"] for m in allA + allN if m["cls"] == "residual")
res_ids = sorted({m["id"] + "@" + m["run"] for m in allA if m["cls"] == "residual"})
k = max(1, math.ceil(len(res_ids)/20)); out["residualSample"] = res_ids[::k][:20]; out["residualTotal"] = len(res_ids)
# table 3
st = defaultdict(list); pt = Counter()
for rid, r in replies.items():
    if "stages" in r:
        for k2, v in r["stages"].items():
            if isinstance(v, (int, float)) and not isinstance(v, bool): st[k2].append(v)
    for m in r.get("mutants", []): pt[(m.get("path", "absent"), m.get("tests", "absent"), m.get("outcome"))] += 1
out["stages"] = {k2: {"median": statistics.median(v), "p90": pct(v, .9), "n": len(v)} for k2, v in st.items()}
out["pathTests"] = {"|".join(map(str, k2)): v for k2, v in sorted(pt.items())}
out["requests"] = [dict(id=r["id"], container=r["container"], op=r["op"], wallMs=r["wallMs"], status=r["status"],
                        mutants=len(replies.get(r["id"], {}).get("mutants", []))) for r in sorted(reqs.values(), key=lambda r: r["started"])]
out["liveMin"] = {c: round(sum(r["wallMs"] for r in reqs.values() if r["op"] == "mutate" and r["container"] == c)/60000, 1)
                  for c in {r["container"] for r in reqs.values()}}
json.dump(out, open(OUTJ, "w"), indent=1, default=str)
print(json.dumps({k2: out[k2] for k2 in ("sampleA", "classA", "liveMin", "excluded", "idMismatch", "A0pairs")}, default=str))
for n, v in out["variantsA"].items():
    if "k" in v: print(f"{n:20} {v['k']}/{v['n']} lb={v['wilsonLB'] and round(v['wilsonLB'],2)} saved={v['timeSaved'] and round(v['timeSaved'],2)} run={v['mutantsRun']}")
    else: print(f"{n:20} med {v['k_median']}/{v['n']} [{v['k_min']}-{v['k_max']}] saved~{v['timeSavedMedian'] and round(v['timeSavedMedian'],2)}")
kept = {r: sorted({(m["file"], m["line"]) for m in V["C2a"](gen_ok(d["mutants"]))}) for r, d in A.items()}
json.dump(kept, open(os.path.join(os.path.dirname(OUTJ) or ".", "c2a-kept.json"), "w"), indent=1)
