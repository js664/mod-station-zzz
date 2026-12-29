"""Derive split components, skin permutations and source checks for Repair.

Usage: python tools/build_component_profiles.py DIR
DIR contains oldBelleBody-vb.buf (d09c9ed), beforeBelle{Body,Hair}-vb.buf
(271eedb) and nowBelle{Body,Legs}-vb.buf (d61069f), copied from
Satan1c/ZZ-Model-Importer-Assets / PlayerCharacterData/Belle.
Only mapping metadata and non-reversible checks go into the application.
"""
from collections import defaultdict
from itertools import product
from hashlib import sha256
from pathlib import Path
import json
import struct
import sys

ROOT = Path(__file__).resolve().parents[1]
SOURCES = {
    "oldBelleBody": ("caf95576", 92),
    "beforeBelleBody": ("801edbf4", 92),
    "beforeBelleHair": ("11e38ebb", 92),
    "nowBelleBody": ("40a897ab", 96),
    "nowBelleLegs": ("e317bb99", 92),
}


def rows(directory, name):
    _, stride = SOURCES[name]
    data = (directory / (name + "-vb.buf")).read_bytes()
    assert len(data) % stride == 0
    for start in range(0, len(data), stride):
        xyz = data[start:start + 12]
        w = struct.unpack_from("<4f", data, start + 40)
        j = struct.unpack_from("<4I", data, start + 56)
        weights = sorted(((int(v * 10000 + .5) / 10000, i) for v, i in zip(w, j) if v > 0), reverse=True)
        yield xyz, weights, data[start + 74]


def xyz_key(xyz):
    return tuple(round(v * 100000) for v in struct.unpack("<3f", xyz))


def correspond(old, new):
    # Match the entire weight vector. Seams can have duplicate positions.
    # Do not let equal-weight ties or unmatched vertices vote.
    lookup = defaultdict(list)
    for xyz, pairs, color in new:
        lookup[xyz_key(xyz)].append((pairs, color))
    votes = defaultdict(set)
    colors = set()
    matched = 0
    for xyz, pairs, color in old:
        keys = [w for w, _ in pairs]
        offsets = (range(v - 1, v + 2) for v in xyz_key(xyz))
        neighbors = (row for slot in product(*offsets) for row in lookup.get(slot, ()))
        for other, dest_color in neighbors:
            if [w for w, _ in other] != keys:
                continue
            colors.add((color, dest_color))
            for (w, a), (_, b) in zip(pairs, other):
                if keys.count(w) == 1:
                    votes[a].add(b)
            matched += 1
            break
    assert len(colors) == 1, colors
    assert all(len(v) == 1 for v in votes.values()), votes
    mapped = [next(iter(votes[k])) for k in range(len(votes))]
    assert sorted(mapped) == list(range(len(mapped)))
    assert matched > len(new) * .96, matched
    return mapped, colors.pop()


def anchors(old, mapped, alternate):
    # Identify previously hash-patched mods by unmodified binding samples.
    # Each record contains a truncated weight digest and an expected joint.
    points = defaultdict(set)
    for xyz, pairs, _ in old:
        w, joint = pairs[0]
        if w < .35 or len(pairs) < 2 or pairs[1][0] >= w - .01:
            continue
        key = sha256(struct.pack("<4H", *([round(v * 10000) for v, _ in pairs] + [0] * (4 - len(pairs))))).hexdigest()[:16]
        points[key].add(joint)
    valid = {}
    for key in sorted(points):
        if len(points[key]) != 1:
            continue
        j = next(iter(points[key]))
        if mapped[j] != j and (not alternate or alternate[j] != mapped[j]):
            valid[key] = j
    return valid


def build(directory):
    streams = {key: list(rows(directory, key)) for key in SOURCES}
    history = {s.split()[4]: s.split() for s in (ROOT / "src/outfit_history.txt").read_text().splitlines()
               if s.startswith("Belle ")}
    profiles = []
    for name in ("beforeBelleHair", "beforeBelleBody", "oldBelleBody"):
        source, _ = SOURCES[name]
        old = streams[name]
        split = name.endswith("Hair")
        target = "Legs" if split else "Body"
        new = streams["nowBelle" + target]
        head = []
        if split:
            head = sorted(p for p, w, _ in old if all(j >= 27 for _, j in w))
            old = [r for r in old if all(j < 27 for _, j in r[1])]
            assert len(old) + len(head) == len(streams[name])
            head = sorted(set(head))
            assert len(head) == 2488
        mapping, color = correspond(old, new)
        assert len(mapping) == (27 if split else 130)
        other = None
        if not split:
            other = correspond(streams["oldBelleBody" if name.startswith("before")
                                        else "beforeBelleBody"], new)[0]
        points = anchors(old, mapping, other)
        assert len(points) > 64
        profiles.append(dict(source=source, target="Belle " + target, target_uv=SOURCES["nowBelle" + target][0],
                             indices=int(history[source][9].split(":")[1]),
                             joint_map=mapping, color=color, anchors=dict(list(points.items())[:64 if split else 512]),
                             native_count=len(head), native_digest=sha256(b"".join(head)).hexdigest() if head else None))
    return profiles


if __name__ == "__main__":
    data = build(Path(sys.argv[1]))
    out = ROOT / "src/component_profiles.json"
    out.write_bytes(("[\n" + ",\n".join(json.dumps(row) for row in data) + "\n]\n").encode())
    for row in data:
        print(row["source"], "->", row["target"], len(row["joint_map"]), "joints")
