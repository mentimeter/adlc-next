#!/usr/bin/env python3
"""Markdown tables for the TypeScript study. usage: tables_ts.py <an.json> <an-chunk.json>"""
import json, sys
d, dc = json.load(open(sys.argv[1])), json.load(open(sys.argv[2]))
def s(ms): return f"{round(ms/1000)} s"
def corpus(rid):
    p = rid.split("-")[0]
    return {"A": "A", "N": "N", "S": "S", "B1": "B1-checks", "SW": "switched", "B3": "B3-plain"}[p]
print("### Table 1\n\n| Request | Corpus or check | Op | Mutants | Wall time | Status |\n|---|---|---|---:|---:|---|")
seen = set()
for r in d["requests"]:
    if r["id"] in seen: continue
    seen.add(r["id"])
    print(f"| `{r['id']}` | {corpus(r['id'])} | {r['op']} | {r['mutants'] if r['op']=='mutate' else '–'} | {s(r['wallMs'])} | {r['status']} |")
print()
cols = ["generated", "killed", "real-gap", "gap-timeout", "residual", "unviable", "invalid", "timeout", "anomaly"]
for k, title in (("A", "Corpus A"), ("N", "Corpus N"), ("S", "Corpus S (fixture)")):
    print(f"\n**{title}**\n\n| Rule | " + " | ".join(c.capitalize() if c not in ("real-gap", "gap-timeout") else c for c in cols) + " |")
    print("|---|" + "---:|" * len(cols))
    for rule, c in d["table2"][k].items():
        print(f"| `{rule}` | " + " | ".join(str(c.get(x, 0)) for x in cols) + " |")
print("\n### Table 3\n\n| Stage | Median | p90 | Replies |\n|---|---:|---:|---:|")
for k, v in sorted(d["stages"].items()):
    if k.endswith("Ms"): print(f"| `{k}` | {s(v['median'])} | {s(v['p90'])} | {v['n']} |")
print("\n| Path | Tests | Outcome | Mutants |\n|---|---|---|---:|")
for k, v in d["pathTests"].items():
    p, t, o = k.split("|"); print(f"| {'absent' if p=='None' else p} | {t} | {o} | {v} |")
for key, name in (("variantsA", "A"), ("variantsN", "N")):
    print(f"\n### Table 4 ({name})\n\n| Variant | real-gap lines kept | Wilson 95% LB | Mutants run | Not run | Time saved (one setup per commit) | Time saved (setup per request) | p50 / p90 | Reference p50 / p90 |\n|---|---:|---:|---:|---:|---:|---:|---:|---:|")
    for n, v in d[key].items():
        vc = dc[key][n]
        if "k" in v:
            print(f"| `{n}` | {v['k']}/{v['n']} ({round(100*v['retention'])}%) | {round(100*v['wilsonLB'])}% | {v['mutantsRun']} | {v['notRun']} | {round(100*v['timeSaved'])}% | {round(100*vc['timeSaved'])}% | {s(v['p50'])} / {s(v['p90'])} | {s(v['refP50'])} / {s(v['refP90'])} |")
        else:
            print(f"| `{n}` (30 seeds) | median {v['k_median']}/{v['n']} (min {v['k_min']}, max {v['k_max']}) | – | – | – | {round(100*v['timeSavedMedian'])}% | {round(100*vc['timeSavedMedian'])}% | – | – |")
