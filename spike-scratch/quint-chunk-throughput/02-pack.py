#!/usr/bin/env python3
"""Parse the captured dst chunks into per-binding run pools (deduplicated); classify CpCrash-then-Reclaim runs."""
import glob, json, os, re, statistics

HERE = os.path.dirname(os.path.abspath(__file__))
chunks = sorted(glob.glob(os.path.join(HERE, "out/chunks/*.qnt")))
pools = {}
seen = {}
skipped = 0
for path in chunks:
    text = open(path).read()
    if ".expect(false)" in text:
        skipped += 1
        continue
    lines = text.split("\n")
    imp = next((l for l in lines if l.strip().startswith("import ")), None)
    if imp is None:
        continue
    binding = re.match(r"\s*import (\w+)\.\*", imp).group(1)
    pool = pools.setdefault(binding, {"import": imp.strip(), "runs": []})
    bodies, cur = [], None
    for l in lines:
        m = re.match(r"  run trace_\d+ = (.*)$", l)
        if m:
            if cur is not None:
                bodies.append("\n".join(cur))
            cur = [m.group(1)]
        elif cur is not None:
            if l == "}":
                bodies.append("\n".join(cur))
                cur = None
            else:
                cur.append(l)
    if cur is not None:
        bodies.append("\n".join(cur))
    for b in bodies:
        if b in seen.setdefault(binding, set()):
            continue
        seen[binding].add(b)
        pool["runs"].append(b)


def reclaim(b):
    i = b.find("t_CpCrash")
    return i >= 0 and b.find("t_Reclaim", i) >= 0


out = {}
print(f"chunk files read: {len(chunks)} (canary chunks skipped: {skipped})")
for binding, pool in pools.items():
    runs = pool["runs"]
    rec = [r for r in runs if reclaim(r)]
    norm = [r for r in runs if not reclaim(r)]
    steps = [r.count(".then(") for r in norm] or [0]
    print(f"{binding}: distinct runs {len(runs)}; CpCrash-then-Reclaim {len(rec)}; others {len(norm)}; "
          f"then-steps/run (others) mean {statistics.mean(steps):.1f} median {statistics.median(steps)} max {max(steps)}")
    out[binding] = {"import": pool["import"], "norm": norm, "reclaim": rec}
json.dump(out, open(os.path.join(HERE, "out/pools.json"), "w"))
