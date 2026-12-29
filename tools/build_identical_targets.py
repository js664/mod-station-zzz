"""Generate optional outfit target substitutions from public importer metadata.

Usage: python tools/build_identical_targets.py <repair-lab> [--check] [--audit]
The input directory is the same one used by build_outfit_profiles.py. Its
history/ clone of github.com/Satan1c/ZZ-Model-Importer-Assets can be blobless.
Only the Git tree and data/*.json metadata are read. No asset downloads.

A row permits rewriting only the listed IDs in their original roles. An
unlisted different texture or component may be incompatible. This table does
not authorize replacing an entire mod or guessing the user's equipped skin.
"""
import argparse
from collections import defaultdict
import hashlib
from itertools import combinations
import json
import os
from pathlib import Path
import re
import subprocess


ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "src/identical_targets.json"
REV = "d61069fdd5e08dd1c31d46c8e86b691a4cffa4c8"
FIELDS = ("position_vb", "blend_vb", "texcoord_vb", "ib", "draw_vb")

# Explicit profile families. Never infer identity from a shared prefix, split
# forms, or file names alone. Proxy conversions have separate requirements.
FAMILIES = (
    ("Alice", "AliceSummer"),
    ("Aria", "AriaDiscordant", "AriaKfc"),
    ("AriaRobot", "AriaRobotDiscordant"),
    ("Astra", "AstraChandelier"),
    ("Dracaene", "DracaeneMoonlit"),
    ("Eldreda", "EldredaMoonlit"),
    ("Ellen", "EllenCampus"),
    ("Jane", "JaneSummer"),
    ("Lindverne", "LindverneMoonlit"),
    ("Lucy", "LucySummer"),
    ("Manato", "ManatoWhite"),
    ("Miyabi", "MiyabiBlossom"),
    ("NangongYu", "NangongYuKfc", "NangongYuRapsody"),
    ("Nicole", "NicoleCutie"),
    ("PanYinhu", "PanYinhuJewel"),
    ("Phoenix", "PhoenixDaydream", "PhoenixIllness"),
    ("Remielle", "RemielleMoonlight", "RemielleSummer"),
    ("Robin", "RobinCosmic"),
    ("Severian", "SeverianImpeccable"),
    ("Sigrid", "SigridSummer"),
    ("Sunna", "SunnaKfc", "SunnaMaid"),
    ("Velina", "VelinaLeisure"),
    ("Vivian", "VivianSummer"),
    ("YeShunguang", "YeShunguangDawnlight"),
    ("Yixuan", "YixuanTrailsOfInk"),
    ("Yuzuha", "YuzuhaSummer"),
)


def hooks(row):
    return tuple(
        v if re.fullmatch("[a-f0-9]{8}", v or "") else "-"
        for v in (row.get(field) for field in FIELDS)
    )


def load(lab):
    tree = subprocess.check_output(
        ["git", "-C", str(lab / "history"), "ls-tree", "-r", REV, "PlayerCharacterData"],
        text=True,
        env={**os.environ, "GIT_NO_LAZY_FETCH": "1"},
    )
    files = {}
    for line in tree.splitlines():
        details, path = line.split("\t", 1)
        files[path.removeprefix("PlayerCharacterData/")] = details.split()[-1]
    # Check every profile, including ones outside FAMILIES. An otherwise
    # identical texture can also be used by unrelated characters or parts.
    profiles = {}
    for path, digest in files.items():
        if not path.endswith("/hash.json"):
            continue
        actor = path.split("/")[0]
        buf = (lab / "data" / (actor + ".json")).read_bytes()
        if hashlib.sha1(f"blob {len(buf)}\0".encode() + buf).hexdigest() != digest:
            raise ValueError(f"{actor}.json is not the metadata at {REV}")
        rows = json.loads(buf)
        profiles[actor] = {r["component_name"]: r for r in rows}
        if len(profiles[actor]) != len(rows):
            raise ValueError(f"Duplicate component in {actor}.json")
    allowed = defaultdict(set)
    for line in (ROOT / "src/draw_data.txt").read_text().splitlines():
        actor, part, *draw = line.split()
        row = profiles[actor][part]
        groups = list(zip(row["object_indexes"], row.get("object_index_counts", [])))
        if list(hooks(row)) != draw[:5] or (
            groups and ",".join(f"{i}:{n}" for i, n in groups) != draw[5]
        ):
            raise ValueError(f"draw_data.txt differs from {REV} for {actor} {part}")
        allowed[actor].add(part)
    return profiles, allowed, files


def geometry(actor, part, row, files):
    labels = row.get("object_classifications", [])
    starts = row.get("object_indexes", [])
    counts = row.get("object_index_counts", [])
    if not labels or len(set(labels)) != len(labels) or not (
        len(labels) == len(starts) == len(counts) == len(row.get("texture_hashes", []))
    ):
        return None
    if any(n <= 0 for n in counts):
        return None
    suffixes = [".fmt", "-vb.buf"] + [label + "-ib.buf" for label in labels]
    ids = [files.get(f"{actor}/{actor}{part}{suffix}") for suffix in suffixes]
    if not all(ids):
        return None
    return row.get("root_vs"), labels, starts, counts, ids


def ownership(profiles):
    owners = defaultdict(lambda: defaultdict(set))
    for actor, parts in profiles.items():
        for part, row in parts.items():
            for field, value in zip(FIELDS, hooks(row)):
                if value != "-":
                    owners[value][actor].add((part, "hooks", field))
            for group, slots in enumerate(row.get("texture_hashes", [])):
                for slot, (role, ext, value) in enumerate(slots):
                    fmt = row.get("textures", {}).get(value, {}).get("format")
                    owners[value][actor].add((part, "textures", group, slot, role, ext, fmt))
    return owners


def target(source, dest, parts, owners):
    # A signature records every occurrence. Require a bijection on parts,
    # groups, slots, roles and formats. Exclude third-party aliases and
    # ambiguous one-to-many or many-to-one changes, even inside one outfit.
    signatures = {source: {}, dest: {}}
    for value, use in owners.items():
        if len(use) != 1 or value == "00000000":
            continue
        actor, uses = next(iter(use.items()))
        if actor not in signatures or any(u[0] not in parts for u in uses):
            continue
        kinds = {u[1] for u in uses}
        if len(kinds) != 1:
            continue
        kind = next(iter(kinds))
        if kind == "textures" and any(u[-2] != ".dds" or not u[-1] for u in uses):
            continue
        signatures[actor][frozenset(uses)] = value
    changes = {"hooks": {}, "textures": {}}
    touched = set()
    for signature in signatures[source].keys() & signatures[dest].keys():
        before, after = (signatures[a][signature] for a in (source, dest))
        kind = next(iter(signature))[1]
        changes[kind][before] = after
        touched.update(u[0] for u in signature)
    if not touched:
        return None
    return {"source": source, "target": dest, "parts": sorted(touched), **changes}


def build(profiles, allowed, files, audit=False):
    owners = ownership(profiles)
    results = []
    for family in FAMILIES:
        for a, b in combinations(family, 2):
            parts = set()
            for part in allowed[a] & allowed[b]:
                left = geometry(a, part, profiles[a][part], files)
                if left and left == geometry(b, part, profiles[b][part], files):
                    parts.add(part)
            route = target(a, b, parts, owners)
            if audit:
                print(f"{a} <-> {b}: {', '.join(sorted(parts)) or '-'}")
            if not route:
                continue
            # A partial mesh retarget can leave the mod binding one outfit's
            # UVs and another's blend data. Require the entire tuple to match.
            def matches(part):
                before, after = hooks(profiles[a][part]), hooks(profiles[b][part])
                return tuple(route["hooks"].get(v, v) for v in before) == after

            if all(matches(part) for part in route["parts"]):
                reverse = {"source": b, "target": a, "parts": route["parts"]}
                for kind in ("hooks", "textures"):
                    reverse[kind] = {v: k for k, v in route[kind].items()}
                results.extend((route, reverse))
    return sorted(results, key=lambda route: (route["source"], route["target"]))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("lab", type=Path)
    parser.add_argument("--check", action="store_true", help="fail if output is stale")
    parser.add_argument("--audit", action="store_true", help="list all identical parts")
    args = parser.parse_args()
    routes = build(*load(args.lab), audit=args.audit)
    data = (json.dumps(routes, sort_keys=True, indent=2) + "\n").encode()
    if args.check:
        if OUT.read_text(encoding="utf-8") != data.decode():
            raise SystemExit(f"{OUT.name} is stale")
    else:
        OUT.write_bytes(data)
    print(f"{len(routes)} directional routes in {OUT.name}")


if __name__ == "__main__":
    main()
