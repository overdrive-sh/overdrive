import re,sys,glob,os,json
FAULT=("VmmSigkill","DeviceSlow","LaunchCmdFail","CpCrash","NodeReboot")
rows=[]
for f in sorted(glob.glob("spike-scratch/dst-trace-module-import/evidence/chunks/volume-*-chunk-*.qnt")):
    if f.endswith("chunk-1.qnt"): continue
    runs=re.split(r"\n  run ",open(f).read())[1:]
    for r in runs:
        acts=re.findall(r"\.then\((\w+)(?:\((\d+)\))?\)",r)
        launches=max([int(a) for _,a in acts if a]+[0])
        faults=sum(1 for n,_ in acts if n in FAULT)
        rows.append((os.path.basename(f),launches,faults,len(acts)))
print("volume traces",len(rows),"max launches",max(r[1] for r in rows),"max faults",max(r[2] for r in rows),"max actions",max(r[3] for r in rows))
from collections import Counter
print("launches dist",sorted(Counter(r[1] for r in rows).items()))
print("faults dist",sorted(Counter(r[2] for r in rows).items()))
g=[]
for f in sorted(glob.glob("spike-scratch/dst-trace-module-import/evidence/chunks/gateway-*-chunk-*.qnt")):
    if f.endswith("chunk-1.qnt"): continue
    for r in re.split(r"\n  run ",open(f).read())[1:]:
        g.append((len(re.findall(r"\.then\(stage\)",r)),len(re.findall(r"probe_result",r)),len(re.findall(r"\.then\(",r))))
print("gateway traces",len(g),"max stages",max(x[0] for x in g),"max probes",max(x[1] for x in g),"max actions",max(x[2] for x in g))
print("gateway stages dist",sorted(Counter(x[0] for x in g).items()))
acts=Counter()
for f in glob.glob("spike-scratch/dst-trace-module-import/evidence/chunks/gateway-*.qnt"):
    acts.update(re.findall(r"\.then\((\w+)",open(f).read()))
print(acts)
