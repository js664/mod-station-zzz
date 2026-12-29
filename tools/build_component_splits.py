"""Build the split-skeleton lookup from paired historical and current importer dumps.

Use the directory from build_component_profiles.py plus beforeBelleHairA-ib.buf
and nowBelleHair-vb.buf
from the same current reference. Keep only joint permutations and distinct
multi-influence identity checks. No mod or outfit files are inputs.
"""
from collections import defaultdict
from hashlib import sha256
from pathlib import Path
import json
import struct
import sys

from build_component_profiles import SOURCES, ROOT, rows, xyz_key, correspond

SOURCES["nowBelleHair"] = ("a5e62ece", 92)


def secondary(old, current):
    # Derive sparse palettes too. Joints removed by the game have no vote.
    lookup = defaultdict(list)
    for xyz, pairs, _ in current:
        lookup[xyz_key(xyz)].append(pairs)
    votes = defaultdict(set)
    for pos, pairs, _ in old:
        weights = [w for w, _ in pairs]
        for other in lookup.get(xyz_key(pos), ()):
            if [w for w, _ in other] != weights:
                continue
            for (w, a), (_, b) in zip(pairs, other):
                if weights.count(w) == 1:
                    votes[a].add(b)
    assert all(len(v) == 1 for v in votes.values())
    palette = {i: next(iter(v)) for i, v in votes.items()}
    assert sorted(palette.values()) == list(range(35))
    return palette


def tag(pairs):
    values = sorted(((round(w * 10000), j) for w, j in pairs), reverse=True)
    data = b"".join(struct.pack("<HI", w, j) for w, j in values)
    return int.from_bytes(sha256(data).digest()[:8], "big")


def evidence(stream, mapping):
    old, new = set(), set()
    for _, pairs, _ in stream:
        if len(pairs) < 2 or not all(j in mapping for _, j in pairs):
            continue
        old.add(tag(pairs))
        new.add(tag([(w, mapping[j]) for w, j in pairs]))
    return {"source": sorted(old - new), "converted": sorted(new - old)}


def build(directory):
    legacy = list(rows(directory, "beforeBelleHair"))
    legs = [r for r in legacy if all(j < 27 for _, j in r[1])]
    head = [r for r in legacy if all(j >= 27 for _, j in r[1])]
    assert len(legacy) == len(legs) + len(head)
    primary, _ = correspond(legs, list(rows(directory, "nowBelleLegs")))
    extra = secondary(head, rows(directory, "nowBelleHair"))
    # Compare triangle membership too. The same set of vertex positions
    # can be reused by an outfit with a different mesh.
    ib = (directory / "beforeBelleHairA-ib.buf").read_bytes()
    native = []
    for tri in struct.iter_unpack("<3H", ib):
        if all(all(j >= 27 for _, j in legacy[i][1]) for i in tri):
            native.append(b"".join(sorted(legacy[i][0] for i in tri)))
    assert len(native) == 4771
    topology = sha256(b"".join(sorted(native))).hexdigest()
    return [dict(source="11e38ebb", target="Belle Hair", first=min(extra), topology=topology,
                 indices=[extra.get(j) for j in range(min(extra), max(extra)+1)],
                 evidence=[evidence(legs, dict(enumerate(primary))), evidence(head, extra)])]


if __name__ == "__main__":
    folder = Path(sys.argv[1])
    data = build(folder)
    body = {}
    current = list(rows(folder, "nowBelleBody"))
    for name in ("beforeBelleBody", "oldBelleBody"):
        stream = list(rows(folder, name))
        mapping, _ = correspond(stream, current)
        body[SOURCES[name][0]] = evidence(stream, dict(enumerate(mapping)))
    (ROOT / "src/binding_profiles.json").write_bytes((json.dumps(body, separators=(",", ":")) + "\n").encode())
    (ROOT / "src/split_profiles.json").write_bytes((json.dumps(data, separators=(",", ":")) + "\n").encode())
