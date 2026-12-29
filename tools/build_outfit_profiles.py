"""Rebuild avatar migrations from the Importer metadata, without model assets.

Run build_draws.py first. The first directory contains data, past and history
as used by build_context.py. The second contains Git blob IDs with a .fmt
extension. Never import or execute a community fixer. Only read literal maps.
"""
import ast
import collections
import hashlib
import json
from pathlib import Path
import re
import subprocess
import sys

ROOT=Path(__file__).resolve().parents[1]
FIELDS=("position_vb","blend_vb","texcoord_vb","ib","draw_vb")
CODES={"R8G8B8A8_UNORM":"C", "R32G32B32A32_FLOAT":"F",
       "R16G16_FLOAT":"h", "R32G32_FLOAT":"f"}
SIZE={"C":4,"F":16,"h":4,"f":8}
def ident(v):
    return isinstance(v,str) and re.fullmatch("[a-f0-9]{8}",v) is not None

def vals(a):
    return tuple(a[k] if ident(a.get(k)) else "-" for k in FIELDS)

def objid(buf):
    return hashlib.sha1(f"blob {len(buf)}\0".encode()+buf).hexdigest()

def layout(file):
    if not file.exists():
        return "-"
    buf=file.read_bytes()
    assert objid(buf)==file.stem
    text=buf.decode("utf-8-sig")
    parts=re.findall(r"SemanticName: (\S+)[\s\S]*?Format: (\S+)[\s\S]*?AlignedByteOffset: (\d+)",text)
    start=next((i for i,row in enumerate(parts) if row[0]=="COLOR"),None)
    if start==None:
        return "-"
    used=parts[start:]
    if any(v not in CODES or s!=("TEXCOORD" if i else "COLOR") for i,(s,v,_) in enumerate(used)):
        return "-"
    out=""
    off=int(used[0][2])
    for _,fmt,pos in used:
        if off!=int(pos):
            return "-"
        out+=CODES[fmt]
        off+=SIZE[CODES[fmt]]
    if int(re.search(r"stride: (\d+)",text).group(1))!=off:
        return "-"
    return out

def load(ref,formats):
    current={}
    hashes={}
    for path in (ref/"data").glob("*.json"):
        buf=path.read_bytes()
        hashes[objid(buf)]=json.loads(buf)
        for row in hashes[objid(buf)]:
            current[path.stem,row["component_name"]]=row
    for p in (ref/"past").glob("*.json"):
        b=p.read_bytes()
        hashes[objid(b)]=json.loads(b)
    rows=[r.split() for r in (ROOT/"src/draw_data.txt").read_text().splitlines()]
    names={(r[0],r[1]) for r in rows}
    cmd=["git","-C",str(ref/"history"),"log","--raw","--no-renames","--no-abbrev","--reverse","--format=%H","d61069fdd5e08dd1c31d46c8e86b691a4cffa4c8","--","PlayerCharacterData/*/hash.json","PlayerCharacterData/*/*.fmt"]
    history=subprocess.check_output(cmd,text=True)
    by_commit=collections.defaultdict(dict)
    for line in history.splitlines():
        if line.startswith(":"):
            key,op,path=line.split()[-3:]
            by_commit[commit][path]=key
        elif line:
            commit=line
    files={}
    layouts={}
    profiles=collections.defaultdict(dict)
    for commit,changed in by_commit.items():
        files.update(changed)
        for agent in {pth.split("/")[1] for pth in changed}:
            for a in hashes.get(files.get(f"PlayerCharacterData/{agent}/hash.json"),[]):
                part=a["component_name"]
                if (agent,part) not in names:
                    continue
                fmt=files.get(f"PlayerCharacterData/{agent}/{agent}{part}.fmt")
                if fmt not in layouts:
                    layouts[fmt]=layout(formats/(str(fmt)+".fmt"))
                profiles[agent,part][vals(a)]=(a,layouts[fmt])
    for r in rows:
        a=current[r[0],r[1]]
        assert tuple(r[2:7])==vals(a)
    return current,profiles

def remaps(ref):
    result={}
    for owner in ("Belle","Grace","Ellen","Lycaon"):
        txt=(ref/"data"/(owner+".py.txt")).read_text("utf-8-sig")
        for d in ast.walk(ast.parse(txt)):
            if not isinstance(d,ast.Dict):
                continue
            for key,vals_in in zip(d.keys,d.values):
                for node in ast.walk(vals_in):
                    if (not isinstance(node,ast.Tuple) or len(node.elts)!=2
                        or getattr(node.elts[0],"id",None)!="update_buffer_blend_indices"):
                        continue
                    _,src,dst=ast.literal_eval(node.elts[1])
                    assert len(src)==len(dst)==len(set(src))
                    assert all(isinstance(n,int) and 0<=n<=1024 for n in src+dst)
                    # 669 is a deleted joint marker, not a usable joint.
                    result[key.value]=dict(zip(src,dst))
    assert len(result)==5
    return result

def build(ref,formats):
    current,hist=load(ref,formats)
    remap=remaps(ref)
    out=set()
    faces=set()
    for (name,part),rows in sorted(hist.items()):
        today=current[name,part]
        target=vals(today)
        destfmt=rows[target][1]
        if destfmt=="-":
            continue
        for keys,(row,fmt) in rows.items():
            if fmt=="-":
                continue
            ib=keys[3]
            if part=="Face" and destfmt=="Fffff" and keys[2]!="-":
                if ib==target[3] and row.get("object_indexes")==today.get("object_indexes"):
                    faces.add(" ".join([keys[2],target[2],target[1],target[3],target[4]]))
                continue
            if "-" in keys or keys==target:
                continue
            before=row["object_indexes"]
            after=today["object_indexes"]
            if len(before)>len(after) or not before or row.get("object_classifications")!=today.get("object_classifications",[])[:len(before)]:
                continue
            kind="same"
            if (name,part)==("Belle","Hair") and keys[3]=="bea4a483":
                # One historical draw became four independent palettes.
                parts=("Hair","Earrings","Hairpin","Legs")
                assert sum(sum(current[name,k]["object_index_counts"]) for k in parts)==sum(row["object_index_counts"])
                kind="components"
            elif len(before)<len(after):
                if (name,part) in (("Belle","Body"),("BelleSunlight","Neck")):
                    assert row["object_index_counts"]==today["object_index_counts"][:len(before)]
                    kind="extra"
                elif (name,part) in (("Lucy","Hair"),("Qingyi","Hair")):
                    kind="split"
                else:
                    continue
            mapping=next((remap[key] for key in keys if key in remap),{})
            if (name,part)==("Ellen","Hair") and keys[1]=="2f9df031":
                mapping=remap["52188576"]
            if name in ("Ellen","Lycaon","Grace","Belle") and mapping:
                assert (name,part) in (("Belle","Body"),("Ellen","Hair"),("Lycaon","Body"),("Grace","Body"))
            joints=",".join(f"{a}:{b}" for a,b in sorted(mapping.items())) or "-"
            starts=",".join(f"{n}:{c}" for n,c in zip(before,row["object_index_counts"]))
            out.add(" ".join([name,part,*keys,fmt,destfmt,starts,kind,joints]))
    # 2.1 was superseded before the importer committed the first Summer
    # descriptor. Require all five independently recorded update pairs.
    src=("a3b56c9b","be70426a","3d3199c5","f34fdc84","cf3319f6")
    current_body=current["YuzuhaSummer","Body"]
    destinations=vals(current_body)
    text=(ref/"data"/"YuzuhaSummer.py.txt").read_text("utf-8-sig")
    for h,t in zip(src,destinations):
        assert any(h in line and "update_hash" in line and t in line for line in text.splitlines())
    assert current_body["object_indexes"]==[0,43176]
    assert current_body["object_index_counts"]==[43176,408]
    assert hist["YuzuhaSummer","Body"][destinations][1]=="Chfh"
    out.add("YuzuhaSummer Body "+" ".join(src)+" Chfh Chfh 0:43176,43176:408 same -")
    # Face UV IDs predating the first recorded face descriptor. The current
    # blend, indexed draws and skinned output must all agree in the INI.
    for agent,h in [("Anby","ba016a6e"),("Koleda","a5539a26")]:
        t=vals(current[agent,"Face"])
        faces.add(" ".join([h,t[2],t[1],t[3],t[4]]))
    return sorted(out),sorted(faces)


def current_layouts(ref,formats):
    current,hist=load(ref,formats)
    rows=set()
    for (name,part),versions in hist.items():
        keys=vals(current[name,part])
        _,fmt=versions[keys]
        if fmt=="-":
            continue
        path=formats.parent/"formats"/(name+part+".fmt")
        if not path.exists():
            continue
        buf=path.read_bytes()
        assert layout(formats/(objid(buf)+".fmt"))==fmt
        color=re.search(r"SemanticName: COLOR[\s\S]*?AlignedByteOffset: (\d+)",buf.decode("utf8"))
        size=int(color.group(1))-40
        assert size in (4,8,16,32)
        # Rigid-stream repair relies on exactly this layout, not byte size alone.
        if size in (4,8):
            attrs=re.findall(r"SemanticName: (BLEND\w+)\s+SemanticIndex: 0\s+Format: (\w+)\s+InputSlot: 0\s+AlignedByteOffset: (\d+)",buf.decode("utf8"))
            expected=[("BLENDINDICES","R32_UINT","40")]
            if size==8:
                expected.append(("BLENDWEIGHTS","R32_UINT","44"))
            assert attrs==expected, (name,part,attrs)
        rows.add(" ".join([keys[1],keys[2],keys[3],keys[4],str(size),fmt]))
    return sorted(rows)

if __name__=="__main__":
    history,faces=build(Path(sys.argv[1]),Path(sys.argv[2]))
    for key,rows in [("outfit_history",history),("face_profiles",faces),("draw_layouts",current_layouts(Path(sys.argv[1]),Path(sys.argv[2])))]:
        print(key,len(rows))
        (ROOT/"src"/(key+".txt")).write_bytes(("\n".join(rows)+"\n").encode("ascii"))

