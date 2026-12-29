"""Build the scoped texture and texture-only index migrations.

Include the old exporter IDs and the entire current set of consumers of each
texture ID. A global update is valid only when it introduces no new consumers.
A shared map with broader scope must be routed through its own indexed part.
"""
from collections import defaultdict
from pathlib import Path
import json
import sys
from build_outfit_profiles import ROOT, ident

ROLES={"Diffuse","NormalMap","LightMap","MaterialMap"}
def textures(a):
    for i,group in enumerate(a.get("texture_hashes",[])):
        for role,ext,h in group:
            if role in ROLES and ident(h):
                yield i,role,h

def main(ref):
    src=ROOT/"src"
    rules={l.split()[0]:l.split()[1] for l in (src/"repair_data.txt").read_text().splitlines()}
    profiles={tuple(l.split()[:2]) for l in (src/"draw_data.txt").read_text().splitlines()}
    active={}
    consumers=defaultdict(set)
    locations=defaultdict(set)
    aliases=defaultdict(set)
    for p in (ref/"data").glob("*.json"):
        for a in json.loads(p.read_bytes()):
            key=p.stem,a["component_name"]
            ib=a.get("ib")
            if key in profiles:
                active[key]=a
            for i,role,h in textures(a):
                start=a["object_indexes"][i] if i<len(a["object_indexes"]) else -1
                consumers[h].add((ib,role,start))
    for line in (src/"context_data.txt").read_text().splitlines():
        old,new,role,ib,first=line.split()
        if role in ROLES and (ib,role,int(first)) in consumers[new]:
            locations[old].add((new,ib,role,int(first)))
    for p in (ref/"past").glob("*.json"):
        name=p.stem.rsplit("_",1)[0]
        for a in json.loads(p.read_bytes()):
            now=active.get((name,a["component_name"]))
            if not now or not ident(a.get("ib")):
                continue
            before=a["object_indexes"]
            after=now["object_indexes"]
            if len(before)>len(after) or not before:
                continue
            if a.get("object_classifications")!=now.get("object_classifications",[])[:len(before)]:
                continue
            prior=a["ib"]
            ib=now["ib"]
            if prior!=ib and rules.get(prior)=="!":
                aliases[prior].add((ib,tuple(zip(before,after))))
            for i,role,h in textures(a):
                if rules.get(h)!="!" or i>=len(before):
                    continue
                new={v for j,k,v in textures(now) if k==role and j==i}
                if len(new)==1:
                    locations[h].add((new.pop(),ib,role,after[i]))
    # Early Astra references use the longer agent name AstraYao.
    # These are literal HairA, LegsA and FaceA aliases in AstraYao.py.txt.
    for olds,new,role,parts in [
        (["da673df0","7a507e4a","4b1c1b47"],"e634238a","Diffuse",["Hair","Legs"]),
        (["34aad3b4","e4a4f975","c47a524a"],"34f0706c","LightMap",["Hair","Legs"]),
        (["0be99d44"],"883a578f","MaterialMap",["Hair","Legs"]),
        (["77670042"],"c41341b2","Diffuse",["Face"]),
    ]:
        for old in olds:
            for part in parts:
                ib=active["Astra",part]["ib"]
                if (ib,role,0) in consumers[new]:
                    locations[old].add((new,ib,role,0))
    # The low-resolution Wise BodyA chain in Wise.py.txt leads to the
    # same diffuse slot as the current high-resolution map. Bind that slot
    # locally rather than replacing the high-resolution hash globally.
    wise_aliases = {"ef76b675", "3d7a53b0", "dea7a8ca"}
    wise_body = active["Wise", "Body"]["ib"]
    if (wise_body, "Diffuse", 0) in consumers["ee65d7bc"]:
        for old in wise_aliases:
            if rules.get(old) == "!":
                locations[old].add(("ee65d7bc", wise_body, "Diffuse", 0))
    # JaneDoe.py.txt lists the old HeadA 1024p companion for the same
    # diffuse atlas. A new global hash would change texture resolution scope.
    jane_face = active["Jane", "Face"]["ib"]
    if rules.get("689639a5") == "!" and (jane_face, "Diffuse", 0) in consumers["3b75aa2c"]:
        locations["689639a5"].add(("3b75aa2c", jane_face, "Diffuse", 0))
    # Caesar's 1.3 body normal is also found on the 1024p alias.
    locations["8cdf95d0"].add(("ebac056e","92061e5e","NormalMap",0))
    # Wise's former head IB is documented for passive texture listeners.
    # No indexed migration without original offsets.
    aliases["4894246e"].add(("1fdaf388",()))
    aliases["039f30cf"].add(("dcc7bb78",()))  # Lighter Face, passive listener only
    result=[]
    for old,v in sorted(aliases.items()):
        if len(v)==1:
            ib,pairs=next(iter(v))
            result.append(f"I {old} {ib} "+(",".join(f"{a}:{b}" for a,b in pairs) or "-"))
    for old,values in sorted(locations.items()):
        if len({(n,role) for n,ib,role,i in values})!=1:
            continue
        new,_,role,_=next(iter(values))
        coverage={(ib,r,i) for _,ib,r,i in values}
        direct=consumers[new]<=coverage and role!="NormalMap" and old not in wise_aliases | {"689639a5"}
        for _,ib,_,first in sorted(values):
            result.append(f"T {old} {new} {role} {ib} {first} {int(direct)}")
    # N is a named binding, never a global ID change. Early Astra exports
    # use BodyA for the current TorsoA component. d9a12c0a also appears in
    # unrelated exports, so require a matching local map and mesh at runtime.
    torso = active["Astra", "Torso"]["ib"]
    if (torso, "NormalMap", 0) in consumers["ebac056e"]:
        result.append(f"N d9a12c0a ebac056e NormalMap {torso} 0 astrabodya")
    (src/"texture_slots.txt").write_bytes(("\n".join(result)+"\n").encode("ascii"))
    print(len(result),"slot records")

if __name__=="__main__":
    main(Path(sys.argv[1]))

