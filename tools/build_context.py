"""Run with python tools/build_context.py target/repair-lab. Inputs in REPAIRS.md."""
import ast
import json
import re
import sys
from pathlib import Path
from collections import defaultdict, Counter

root = Path(sys.argv[1])
src = Path(__file__).resolve().parents[1] / "src"
review = {h for h,t,_ in map(str.split,(src/"repair_data.txt").read_text().splitlines()) if t=="!"}
roles = ("Diffuse","NormalMap","LightMap","MaterialMap")
streams = ("blend_vb","position_vb","texcoord_vb","draw_vb","ib")
def valid(x):
    return isinstance(x,str) and re.fullmatch("[a-f0-9]{8}",x)
def ids(record):
    for k in streams:
        if valid(record.get(k)):
            yield k,record[k]
    for i,group in enumerate(record.get("texture_hashes",[])):
        for role,_,h in group:
            if valid(h) and role in roles:
                yield (role,i),h

current = {}
live = set()
edges = defaultdict(set)
owners = defaultdict(set)
twins = defaultdict(set)
blocked = set()
labels = defaultdict(set)
for p in (root/"data").glob("*.json"):
    for row in json.loads(p.read_bytes()):
        current[p.stem,row["component_name"]] = row
        live.update(h for k,h in ids(row))
for p in (root/"past").glob("*.json"):
    name = p.stem.rsplit("_",1)[0]
    for row in json.loads(p.read_bytes()):
        dest = current.get((name,row["component_name"]))
        if not dest:
            continue
        targets = dict(ids(dest))
        for k,h in ids(row):
            if k in targets and h in review and (isinstance(k,str) or row.get("object_classifications")==dest.get("object_classifications")):
                edges[h].add(targets[k])
                owners[h].add(name)
for item in json.loads((root/"old.json").read_bytes()):
    if valid(item["To"]):
        edges[item["From"]].add(item["To"])
# Read only literal ID tuples. Never import or execute the fixer scripts.
for p in (root/"data").glob("*.py.txt"):
    for table in ast.walk(ast.parse(p.read_text("utf-8-sig"))):
        if not isinstance(table,ast.Dict):
            continue
        for key,val in zip(table.keys,table.values):
            h = getattr(key,"value",None)
            if not valid(h):
                continue
            owners[h].add(p.name.split(".")[0])
            for n in ast.walk(val):
                if not isinstance(n,ast.Tuple) or len(n.elts)<2:
                    continue
                op = getattr(n.elts[0],"id","")
                args = [v.value for v in ast.walk(n.elts[1]) if valid(getattr(v,"value",None))]
                if op=="log":
                    for v in ast.walk(n.elts[1]):
                        if isinstance(v,ast.Constant) and isinstance(v.value,str):
                            labels[h].update(re.findall(r"\b[a-zA-Z]+[A-Z]\b",v.value))
                if op=="update_hash" and len(args)==1:
                    edges[h].add(args[0])
                if op=="multiply_section_if_missing" and "2048" in ast.unparse(n.elts[1]):
                    twins[h].update(set(args)&live)
                if op in ("zzz_13_remap_texcoord","zzz_12_shrink_texcoord_color","update_buffer_blend_indices","transfer_indexed_sections"):
                    blocked.add(h)
rules = set()
for old in sorted(review):
    h = old
    seen = set()
    while h not in live and len(edges[h])==1 and h not in seen:
        seen.add(h)
        h = next(iter(edges[h]))
    if h not in live and not edges[h] and len(twins[h])==1:
        h = next(iter(twins[h]))
    if h not in live or old in live or seen & blocked or h in blocked:
        continue
    for (name,part),row in current.items():
        if name not in owners[old] or not valid(row.get("ib")):
            continue
        for k,target in ids(row):
            if target!=h:
                continue
            if isinstance(k,tuple):
                role,i = k
                names = {part}
                if part=="Face":
                    names.add("Head")
                if part=="Amillion":
                    names.add("Bangboo")
                classes=row.get("object_classifications",[])
                if labels[old] and (i>=len(classes) or not any(alias+classes[i] in labels[old] for alias in names)):
                    continue
                if i < len(row["object_indexes"]):
                    rules.add((old,h,role,row["ib"],str(row["object_indexes"][i])))
            elif k!="ib" and all(valid(row.get(x)) for x in streams):
                rules.add((old,h,k,row["ib"],",".join(row[x] for x in streams[:-1] if x!=k)))
out = sorted(rules)
print(len(current),len(live),len({x[0] for x in out}),Counter(k for _,_,k,_,_ in out))
(src/"context_data.txt").write_text("".join(" ".join(r)+"\n" for r in out),encoding="ascii")

