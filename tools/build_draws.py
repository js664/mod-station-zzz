"""Build the offline ZZZ avatar draw reference from importer hash.json files.

Usage: python tools/build_draws.py path/to/repair-lab/data
Inputs are the character JSON metadata used by build_context.py.
No textures, geometry, executable fixer code, or user files are embedded.
"""
from pathlib import Path
import json
import re
import sys

def build(source):
    rows = set()
    for path in sorted(source.glob("*.json")):
        for component in json.loads(path.read_bytes()):
            part = component["component_name"]
            if part in {"CombatKama", "Kama", "HipAmmo", "ShoulderAmmo", "Hammer"}:
                continue
            fields = [component.get(k) or "-" for k in ("position_vb", "blend_vb", "texcoord_vb", "ib", "draw_vb")]
            if not all(re.fullmatch(r"[a-f0-9]{8}", h) for h in fields[1:]):
                continue
            assert fields[0] == "-" or re.fullmatch(r"[a-f0-9]{8}", fields[0])
            first = component.get("object_indexes", [])
            counts = component.get("object_index_counts", [])
            if not first or len(first) != len(set(first)):
                continue
            parts = ",".join(f"{i}:{counts[j] if len(counts)==len(first) else 0}" for j,i in enumerate(first))
            rows.add(" ".join([path.stem, part, *fields, parts]))
    if not rows:
        raise ValueError("No character profiles")
    return "\n".join(sorted(rows)) + "\n"

if __name__ == "__main__":
    result = build(Path(sys.argv[1]))
    (Path(__file__).resolve().parents[1] / "src/draw_data.txt").write_bytes(result.encode("ascii"))
    print(len(result.splitlines()), "draw profiles")
