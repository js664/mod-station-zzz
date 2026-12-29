"""Rebuild Wise outfit joint maps with Python, NumPy and SciPy.

Read pinned importer references in memory. Emit joint IDs only.
Run python tools/build_wise_targets.py from a checkout. Add --check to audit
the committed table without rewriting it. No game installation is required.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from itertools import permutations
from pathlib import Path

import numpy as np
from scipy.optimize import linear_sum_assignment
from scipy.spatial import cKDTree

COMMIT = "d61069fdd5e08dd1c31d46c8e86b691a4cffa4c8"
RAW = f"https://raw.githubusercontent.com/Satan1c/ZZ-Model-Importer-Assets/{COMMIT}/PlayerCharacterData"
# Only vertex streams needed for static weight support analysis. Never copy a
# vertex, texture, pose, or bone matrix to the application or its generated map.
BLOBS = {
    "Wise Body": "cb7cb180c2543c443b55911572e5185fe46c7a4e",
    "Wise Hair": "e87c8a7d42a10c00de8167cd59e22955d1154229",
    "Wise Bag": "dd689712ae81f3c3874b3e8800e1ebbd4b71a888",
    "WiseSummer Body": "2afec350961f1f224b7b8fdea0a7d8afc3b83580",
    "WiseSummer Hair": "6bc76b838f09438061f1567727349c5baaa924c1",
    "WiseCrane Body": "f15bfc9739e2726654005210d83ead360a9a17dc",
    "WiseCrane Neck": "7b67b9846a707429f878bed78a8f05d4d39822a2",
    "WiseCrane Player": "c2361d44a91ca145e5d7e0cf99da8d4bd9f832f7",
    "WiseSkies Body": "c06d47b081891de141ba4976b0624a38dfa314b3",
    "WiseSkies Neck": "3687918d34b277c9f9e166bf5d3f7ab4ede914e1",
    "WiseSkies Necktie": "90c1be77ae5f295cb8d9fc947f002fb0f99ebf92",
}
for owner in ("WiseCrane", "WiseSkies"):
    BLOBS[owner + " Hair"] = BLOBS["Wise Hair"]


def read_reference(owner, filename, expected):
    url = f"{RAW}/{owner}/{filename}"
    hdr = {"User-Agent": "modstation-joint-map"}
    with urllib.request.urlopen(
        urllib.request.Request(url, headers=hdr), timeout=30
    ) as f:
        blob = f.read(4 << 20)
    digest = hashlib.sha1(f"blob {len(blob)}\0".encode() + blob).hexdigest()
    if digest != expected:
        raise ValueError(f"Unexpected revision of {filename}: {digest}")
    return blob


def load(label):
    owner, part = label.split()
    blob = read_reference(owner, f"{owner}{part}-vb.buf", BLOBS[label])
    K = 2 if part == "Player" else 4
    uv = 16 if part == "Necktie" else 20
    stream = np.frombuffer(blob, np.uint8).reshape(-1, 40 + 8 * K + uv)
    xyz = stream[:, :12].view("<f4")
    w = stream[:, 40 : 40 + 4 * K].view("<f4")
    j = stream[:, 40 + 4 * K : 40 + 8 * K].view("<u4")
    if not (
        np.isfinite(xyz).all()
        and (w >= 0).all()
        and np.allclose(w.sum(1), 1, atol=0.002)
        and j.max() < 512
    ):
        raise ValueError(f"Malformed {label}")
    weights = np.zeros((len(w), int(j[w > 0].max()) + 1))
    np.add.at(weights, (np.repeat(np.arange(len(w)), K), j.ravel()), w.ravel())
    return xyz, weights


def load_all():
    labels = [
        name for name in BLOBS if name not in ("WiseCrane Hair", "WiseSkies Hair")
    ]
    with ThreadPoolExecutor(max_workers=5) as pool:
        streams = dict(zip(labels, pool.map(load, labels)))
    for name in set(BLOBS) - streams.keys():
        streams[name] = streams["Wise Hair"]
    return streams


def stats(stream):
    x, w = stream
    mass = w.sum(0)
    center = (w.T @ x) / np.maximum(mass[:, None], 1e-8)
    dev = np.sqrt(
        np.maximum(
            (w.T @ (x * x)) / np.maximum(mass[:, None], 1e-8) - center * center, 0
        )
    )
    return {"c": center, "std": dev, "mass": mass, "adjacent": w.T @ w}


def compare(left, right):
    x, w = left
    y, u = right
    d, near = cKDTree(y).query(x)
    mask = d < 0.0002
    a = w[mask]
    b = u[near[mask]]
    n, m = w.shape[1], u.shape[1]
    if len(a) > 2:
        with np.errstate(divide="ignore", invalid="ignore"):
            rho = np.corrcoef(a.T, b.T)[:n, n:]
    else:
        rho = np.full((n, m), np.nan)
    return {"rho": rho, "hits": mask.sum(), "overlap": w.T @ u[near]}


INDEX = {
    "Wise": ("1a41057458da2fd3460b52be0386726cc74bf377", 38760),
    "WiseSummer": ("1660c3240d31d8a898fa98cd9783ec1ffababaf4", 51270 + 1578),
}


def triangles(owner):
    digest, n = INDEX[owner]
    blob = read_reference(owner, f"{owner}BodyA-ib.buf", digest)
    return np.frombuffer(blob, "<u2" if len(blob) == n * 2 else "<u4").reshape(-1, 3)


BASE, SUMMER, CRANE, SKIES = OUTFITS = ("Wise", "WiseSummer", "WiseCrane", "WiseSkies")

# The canonical IDs below name the standard Wise anatomical roles. Numeric
# identity is never assumed between separate palettes. A repeated role at a
# folded source joint is an attachment to a parent, not an inverse match.
# fmt: off
BODY = {
    BASE: list(range(120)),
    SUMMER: [
        96,97,65,45,101,106,16,17,23,63,44,108,66,11,11,11,11,19,11,18,22,29,21,21,21,21,21,64,98,57,
        39,62,48,103,35,43,36,40,104,37,105,31,32,34,38,33,100,102,99,41,45,52,50,107,51,42,49,47,109,46,
        16,16,45,0,8,3,4,9,7,53,55,54,45,45,67,10,20,15,12,2,13,14,1,30,24,28,25,6,27,26,5,
        56,70,72,68,69,71,79,73,74,75,76,77,78,81,80,110,60,59,58,
        61,84,86,82,83,85,93,87,88,89,90,91,92,95,94,115,
    ],
    CRANE: [
        65,45,63,106,97,101,23,23,17,44,66,108,97,10,11,16,19,18,21,22,13,29,23,67,
        24,28,12,14,15,2,0,1,8,25,26,27,6,4,9,5,57,
        55,54,56,68,72,69,70,71,73,74,75,76,77,78,79,80,81,
        60,59,61,82,83,84,85,86,87,88,89,90,91,92,93,94,95,
        16,16,3,7,64,58,53,110,62,115,54,23,
    ],
    SKIES: [
        16,17,23,19,18,21,16,22,16,11,116,119,62,58,118,117,66,67,115,44,45,65,63,97,64,29,101,
        111,114,113,112,57,53,110,
        10,13,12,15,2,1,0,8,3,20,24,26,25,28,6,30,4,9,5,7,
        59,60,61,86,82,84,85,83,87,88,89,90,91,92,95,93,94,
        4,4,4,4,0,0,0,0,112,117,
        54,55,56,71,54,59,72,68,70,69,73,74,75,76,77,78,81,79,80,
        21,21,21,45,45,23,
    ],
}

FOLDS = {
    BASE: set(),
    # Shorts hems follow their own thigh. The rear collar and pendant follow
    # the upper trunk. The two drawstrings follow the waist.
    SUMMER: {14,15,16,18,23,24,25,26,50,60,61,62,72,73},
    # Jacket and belt ornaments and a watch.
    CRANE: {7,12,22,75,76,85,86},
    # Belt, shoelaces, sleeve tips, wrist ornaments, thigh strap, backpack.
    SKIES: {6,8,*range(71,81),85,86,*range(100,106)},
}

# The base, Crane and Skies hair are byte-identical. The ten extra strands
# not present in the summer cap follow its head, never a remote hair spring.
HAIR = list(range(15)) + [16,17] + list(range(24,29))
NECK = [96,97,45,65,44]

# Extra draws have independent joint number spaces.
ATTACHMENTS = {
    'Wise Bag': [44,45,44,44,45,45,45,45],
    'WiseCrane Player': [16,17,17],
    'WiseSkies Necktie': [45]*6,
}

# Canonical joints absent from a requested target follow a local parent
# inferred from the source region and its co-influences. Keep left/right
# limbs separate. The head (96) must use the independent Neck draw instead.
PARENT = {
    13:12, 14:13, 20:18, 26:25, 27:26, 30:29,
    31:17, 32:16, 33:17, 34:16, 35:23, 36:17, 37:17, 38:23,
    39:23, 40:17, 41:17, 42:23, 43:17,
    46:45, 47:23, 48:23, 49:17, 50:17, 51:16, 52:16,
    98:23, 99:45, 100:23, 101:45, 102:23, 103:23, 104:16, 105:17,
    106:97, 107:17, 108:97, 109:23,
    111:53, 112:53, 113:53, 114:53, 116:58, 117:58, 118:58, 119:58,
}
# fmt: on


def label(owner, part):
    return f"{owner} {part}"


def direct_matches(source, target, pairs, data):
    """Check anatomical assignments against geometry, weights and adjacency."""
    a, b = stats(data[source]), stats(data[target])
    f, g = compare(data[source], data[target]), compare(data[target], data[source])
    j, k = np.asarray(list(pairs.items())).T
    assert len(set(k)) == len(k)

    def topology(d, order):
        q = d["adjacent"][order][:, order]
        np.fill_diagonal(q, 0)
        return q / np.maximum(np.linalg.norm(q, axis=1)[:, None], 1e-8)

    adj = topology(a, j) @ topology(b, k).T
    d = np.linalg.norm(a["c"][j, None] - b["c"][k][None, :], axis=2)
    s = np.linalg.norm(a["std"][j, None] - b["std"][k][None, :], axis=2)
    rho = np.nan_to_num(f["rho"][j][:, k])
    cov = (
        f["overlap"][j][:, k] / a["mass"][j, None]
        + (g["overlap"][k][:, j] / b["mass"][k, None]).T
    )
    # Compare independently fitted permutations. Do not silently settle ties
    # between anatomically close joints with a nearest-ID heuristic.
    for cost in [
        d,
        d + 0.25 * s,
        d + 0.25 * s - 0.05 * rho,
        d + 0.25 * s - 0.05 * rho - 0.02 * cov,
        d - 0.1 * rho - 0.04 * cov - 0.08 * adj,
    ]:
        x, y = linear_sum_assignment(cost)
        if not np.array_equal(x, y):
            raise ValueError(f"{source}: ambiguous joint assignments at {j[x != y]}")
    assert np.diag(d).max() < 0.10
    if source == "WiseSummer Body":
        assert np.count_nonzero(np.diag(rho) > 0.99999) == 37
    if source == "WiseSummer Hair":
        assert np.diag(rho).min() > 0.75
    if source == "WiseCrane Body":
        assert np.count_nonzero(np.diag(rho) > 0.98) >= 34
    if source == "WiseSkies Body":
        assert np.count_nonzero(np.diag(rho) > 0.89) >= 34
    print(
        source, len(j), "primary joints checked on", int(f["hits"]), "shared positions"
    )


def anatomy(plain):
    ref = label(BASE, "Body")
    for s in OUTFITS:
        a = label(s, "Body")
        assert len(BODY[s]) == plain[a][1].shape[1]
        assert len(set(BODY[s])) == len(BODY[s]) - len(FOLDS[s])
        direct = {i: r for i, r in enumerate(BODY[s]) if i not in FOLDS[s]}
        if s != BASE:
            direct_matches(a, ref, direct, plain)
    direct_matches("WiseSummer Hair", "Wise Hair", dict(enumerate(HAIR)), plain)


def to_body(owner, source_roles):
    # This map must not be inverted after folding. Resolve target roles from
    # each outfit's native joint table every time.
    ids = {r: i for i, r in enumerate(BODY[owner]) if i not in FOLDS[owner]}
    result = []
    extra = set()
    for i, role in enumerate(source_roles):
        if role == 96 and role not in ids:
            result.append(None)
            continue
        while role not in ids:
            extra.add(i)
            role = PARENT[role]
        result.append(ids[role])
    return result, extra


def to_hair(s, t):
    count = 32
    if s == SUMMER:
        return HAIR, set()
    if t == SUMMER:
        dest = {r: i for i, r in enumerate(HAIR)}
        return [dest.get(i, 0) for i in range(count)], set(range(count)) - dest.keys()
    return list(range(count)), set()


def to_neck(s):
    # The independent five-joint draws use head, neck, upper trunk and the two
    # shoulders. Summer's lower collar-only influences occur at the seam in the
    # importer reference. Keep these local to the same side of the collar.
    lookup = {r: i for i, r in enumerate(NECK)}
    if s == SUMMER:
        lookup.update({101: 2, 106: 3, 108: 4})
    joints = [
        lookup.get(r) if i not in FOLDS[s] else None for i, r in enumerate(BODY[s])
    ]
    return joints, {
        i for i, r in enumerate(BODY[s]) if joints[i] is not None and r not in NECK
    }


def record(src, dst, joints, folded, data):
    if len(joints) != data[src][1].shape[1]:
        raise ValueError(f"Wrong source palette size {src}")
    n = data[dst][1].shape[1]
    supported = {i for i, v in enumerate(joints) if v is not None}
    assert supported and all(0 <= joints[i] < n for i in supported)
    assert set(folded) <= supported
    if BLOBS[src] == BLOBS[dst]:
        assert joints == list(range(n))
        estimated = []
    else:
        info = compare(data[src], data[dst])
        rho = info["rho"]
        # Every unanchored joint and any substantial weight change is marked
        # estimated even when the anatomical consensus tests pass.
        estimated = sorted(
            i for i in supported if i in folded or not rho[i, joints[i]] >= 0.97
        )
    return {
        "source": src,
        "target": dst,
        "joints": joints,
        "estimated": estimated,
        "target_joint_count": n,
        "folded": sorted(folded),
    }


def routes(s, t, data):
    def row(source, target, joints, folded):
        return record(label(s, source), label(t, target), joints, folded, data)

    joints, extra = to_body(t, BODY[s])
    if s == SUMMER and t in (CRANE, SKIES):
        # Original summer mesh also places tiny collar weights on the seam.
        # Both sides of the split must be attached to exactly the same roles.
        for i, role in ((4, 45), (5, 65), (11, 44)):
            joints[i] = BODY[t].index(role)
            extra.add(i)
    yield row("Body", "Body", joints, extra | FOLDS[s])
    if None in joints:
        yield row("Body", "Neck", *to_neck(s))
    yield row("Hair", "Hair", *to_hair(s, t))
    if s in (CRANE, SKIES):
        if t in (CRANE, SKIES):
            yield row("Neck", "Neck", list(range(5)), set())
        else:
            yield row("Neck", "Body", *to_body(t, NECK))
    for src, roles in ATTACHMENTS.items():
        owner, part = src.split()
        if owner == s:
            dest, _ = to_body(t, roles)
            yield row(part, "Body", dest, set(range(len(roles))))


def valid_split(s, data, ib, rows):
    source = label(s, "Body")
    w = data[source][1]
    assert len(ib) * 3 == INDEX[s][1] and np.max(ib) < len(w)
    expected = (w[ib, BODY[s].index(96)] > 0).any(1)
    assert expected.sum() == (514 if s == BASE else 481)
    for t in (CRANE, SKIES):
        rows2 = [
            r for r in rows if r["source"] == source and r["target"].split()[0] == t
        ]
        assert [r["target"].split()[1] for r in rows2] == ["Body", "Neck"]
        available = []
        for r in rows2:
            disabled = np.flatnonzero([i is None for i in r["joints"]])
            ok = np.all(w[:, disabled] == 0, axis=1)
            available.append(ok[ib].all(axis=1))
        assert np.array_equal(~available[0], expected)
        assert np.all(available[0] | available[1])
        seam = np.intersect1d(ib[expected], ib[~expected])
        for i in np.flatnonzero(w[seam].sum(0)):
            assert BODY[t][rows2[0]["joints"][i]] == NECK[rows2[1]["joints"][i]]


def validate_routes(rows, data):
    """Audit the final directed maps including estimates and parent bindings."""
    pairs = {(r["source"], r["target"]): r for r in rows}
    assert len(pairs) == len(rows) == 43
    centers = {name: stats(stream)["c"] for name, stream in data.items()}
    for (src, dst), row in pairs.items():
        reverse = pairs.get((dst, src))
        for i, j in enumerate(row["joints"]):
            if j is None:
                continue
            a, b = centers[src][i], centers[dst][j]
            # Backpacks and straps move with the chest, so their mass can
            # sit farther from its center. No limb may switch sides.
            bag = src == "Wise Bag" or src == "WiseSkies Body" and i >= 103
            assert np.linalg.norm(a - b) < (0.27 if bag else 0.22)
            assert min(abs(a[0]), abs(b[0])) < 0.035 or a[0] * b[0] > 0
            if i in row["folded"]:
                continue
            assert reverse is not None
            if j not in reverse["folded"]:
                assert reverse["joints"][j] == i


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="Verify without writing")
    args = parser.parse_args()
    root = Path(__file__).resolve().parents[1]
    profiles = (root / "src" / "draw_data.txt").read_text().splitlines()
    report = "\n".join(sorted(x for x in profiles if x.split()[0] in OUTFITS))
    if (
        hashlib.sha256(report.encode()).hexdigest()
        != "6385669b84de8b37a545f51abe85876bfacdaf0829aa6362e4d7e107972a3bb6"
    ):
        raise ValueError(
            "Wise draw profiles changed. Review reference sources and joint support before rebuilding."
        )
    if not __debug__:
        raise RuntimeError("Run without python -O to retain validation")
    data = load_all()
    anatomy(data)
    rows = [r for s, t in permutations(OUTFITS, 2) for r in routes(s, t, data)]
    validate_routes(rows, data)
    for s in INDEX:
        valid_split(s, data, triangles(s), rows)
    dest = root / "src" / "wise_targets.json"
    if args.check:
        if json.loads(dest.read_text(encoding="utf-8")) != rows:
            raise ValueError("Committed Wise targets differ from the validated routes")
    else:
        dest.write_text(
            "[\n"
            + ",\n".join("  " + json.dumps(row, separators=(",", ":")) for row in rows)
            + "\n]\n",
            encoding="utf-8",
        )
    print(len(rows), "validated Wise mappings")


if __name__ == "__main__":
    main()
