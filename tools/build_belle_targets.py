"""Build the opt-in Belle outfit joint table.

Run python tools/build_belle_targets.py [--check] [--reference PlayerCharacterData].
The optional reference directory comes from the public
Satan1c/ZZ-Model-Importer-Assets repository at d61069f. This offline compiler
stores only joint metadata. Matching positions and independently repeated
weight vectors on corresponding outfits establish the common slots. The
optional reference check validates their ranges, sidedness and triangle
coverage. It cannot verify the final in-game material or animation.
A destination slot only has meaning within its exact draw profile.

Each output row translates one source palette to a destination palette.
Choose the first row supporting ALL nonzero influences of a triangle. Split
on triangles, never by altitude or individual vertex. Duplicate seam vertices
in the two outputs with identical weights and corresponding joint IDs. Reject
unsupported triangles. A null slot is unavailable. Each limited pair contains a
source slot and the largest individual weight allowed on that route.

Summer Body and Hair serve as a common numbering system. Where a helper,
piece of fabric or ornament has no equivalent, the nearest supported parent
is marked estimated. A matching index is never assumed across palettes.
"""

import argparse
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PROFILE_PIN = "afabe80630ea5305d6d937b9a11681f466417a7376a0a19047d36e0d62c9dd5f"
OUT = ROOT / "src/belle_targets.json"
BASE, SUM, STAR, SUN = "Belle", "BelleSummer", "BelleBrilliance", "BelleSunlight"
# Only component palettes with distinct hooks and supported blend formats.
# Face and shared earring overrides have no owner-specific route here.
COUNTS = {
    BASE: {"Body": 130, "Legs": 27, "Hair": 35},
    SUM: {"Body": 119, "Shirt": 29, "Hair": 27},
    STAR: {"Body": 145, "Neck": 7, "Hair": 24, "Necktie": 7, "Hat": 2, "Player": 3},
    SUN: {"Body": 146, "Neck": 5, "Legs": 30, "Hair": 28, "BackRibbon": 4},
}


def groups(*pairs):
    result = {}
    for first, values in pairs:
        for i, v in enumerate(values, first):
            if i in result:
                raise ValueError(f"duplicate mapping of {i}")
            result[i] = v
    return result


# Summer Body slots 2, 9 and 16 are the shared lumbar, waist and pelvis
# transforms. Matching vertices and weights in independently authored versions
# of the same mesh confirm all three correspondences in both default buffers.
BASE_BODY = groups(
    (0, [2, 1, 3, 7, 2, 7, 7, 7, 8, 5, 8, 8, 8, 2, 9]),
    (15, [20, 12, 22, 19]),
    (21, [25, 21, 27]),
    (28, [4, 1, 9]),
    (31, [0, 0, 6, 6, 6, 83, 82, 82, 82, 13, 13, 14]),
    (43, [10, 10, 11, 11, 11, 85, 84, 84, 84, 16, 16, 17]),
    (73, [86]),
    (75, [51, 53, 52, 55, 54, 47, 46, 56, 50, 15, 48, 45, 49, 44]),
    (90, [64, 68, 61, 60, 66, 69, 67, 65, 63, 18, 57, 59, 58, 62]),
    (105, [1, 9]),  # shoulder decorations
    (111, [13, 13]),  # bracelet
    (117, [79, 79]),
)
BASE_LEGS = groups(
    (2, [7]),
    (9, [5]),
    (15, [4, 1, 2, 6, 0, 3, 12, 10, 14, 11, 9, 8, 15]),
    (55, [19, 20, 18, 3, 8, 18, 8, 13, 18, 11, 15, 17, 17, 15, 16, 17, 21, 22]),
    (74, [23]),
    (89, [24]),
    (104, [1]),
    (107, [1, 1, 1, 1]),  # waist ribbon
    (113, [23, 19, 24, 21]),  # soles follow toe and heel
)
# Hair's root is the actual head transform. Bind unsupported ornaments
# there, never to a loosely matching fringe on the opposite side.
BASE_HAIR = [0, 0, 0, 9, 8, 12, 10, 13, 14, 15, 17, 16, 11, 19, 22, 24, 23, 25, 27, 2, 6, 5, 33, 0, 0, 0, 0]
# fmt: off
SHIRT_BODY = [
       0,   1,  31,   3,   9,   2,  10,   4,   6,   5,   #   0..9
       7,   8,  11,  14,  43,  13,  12,   2,   2,   2,   #  10..19
       2,  31,  33,  33,  33,  43,  45,  45,  45,        #  20..28
]
# fmt: on

# Independently matched weight vectors with corresponding shared geometry.
# Inferred IDs, including helper collapses, remain explicitly approximate.
# fmt: off
BASE_BODY_CHECKED = {
    0, 1, 2, 9, 14, 16, 28, 31, 34, 36, 37, 41, 42, 43, 46, 49, 53, 54, 73, 117,
    *range(75, 89), *range(90, 104),
}
# fmt: on
BASE_LEGS_CHECKED = {2, 9, 15, 16, 19, 20, 21, 24, 25, 26, 27, 56, 57, 62, 66, 69, 72}
SHIRT_CHECKED = {0, 1, 2, 3, 4, 5, 8, 10, 11, 12, 13, 14, 16}
BASE_HAIR_CHECKED = {0, 9, 10, 11, 12, 21}


def row(source, part, target, dest, joints, confirmed):
    n = COUNTS[source][part]
    cap = COUNTS[target][dest]
    used = {i for i, j in enumerate(joints) if j is not None}
    if (
        len(joints) != n
        or not used
        or not set(confirmed) <= used
        or any(not 0 <= joints[i] < cap for i in used)
    ):
        raise ValueError(f"invalid joint mapping for {source} {part} to {target} {dest}")
    return {
        "source": f"{source} {part}",
        "target": f"{target} {dest}",
        "joints": joints,
        "estimated": sorted(used - set(confirmed)),
        "target_joint_count": cap,
    }


# Brilliance and Sunlight move the head into a separate Neck draw.
# Their respective neck seams use the same upper-spine, neck, left and
# right shoulder transforms as their own body. Slot 73 is head-only.
STAR_BODY = groups(
    (0, [1, 40, 13, 84, 85, 86, 89, 87, 90, 12, 114, 113, 116, 108, 11]),
    (15, [127, 126, 129, 128, 136, 135, 130, 132, 131, 138, 142, 76, 80]),
    (28, [82, 83, 107]),
    (31, [2, 5, 3, 0, 68, 4, 69, 70, 43, 42, 41, 44]),
    (43, [8, 7, 9, 6, 71, 10, 73, 72, 38, 37, 27, 34]),
    (55, [60, 62, 61, 137, 139, 75, 140, 141, 74, 143, 144, 64, 79, 81, 78, 77, 63, 65]),
    (74, [133]),
    (75, [46, 50, 49, 52, 51, 56, 55, 58, 45, 57, 47, 54, 48, 53]),
    (89, [134]),
    (90, [22, 25, 30, 29, 33, 36, 24, 32, 21, 35, 26, 23, 28, 31]),
    (104, [126, 40, 11, 126, 126, 126, 126, 41, 41, 133, 60, 134, 63, 37, 37]),
)
STAR_NECK = {0: 3, 1: 5, 14: 4, 28: 1, 29: 2, 30: 6, 31: 5, 43: 4, 73: 0}
SUN_BODY = groups(
    (0, [4, 5, 34, 8, 9, 10, 33, 11, 13, 125, 13, 35, 36, 14, 12]),
    (15, [134, 124, 127, 126, 128, 1, 132, 133, 130, 129, 131, 3, 136]),
    (28, [6, 7, 15]),
    (31, [108, 109, 110, 113, 114, 112, 111, 88, 71, 72, 70, 73]),
    (43, [116, 118, 117, 119, 120, 121, 122, 107, 102, 101, 98, 99]),
    (55, [138, 140, 141, 2, 0]),
    (64, [135, 137, 145]),
    (71, [142, 144]),
    (74, [139]),
    (75, [74, 75, 86, 76, 78, 77, 80, 79, 81, 82, 84, 83, 85, 87]),
    (89, [143]),
    (90, [89, 90, 91, 97, 92, 93, 94, 95, 96, 100, 106, 104, 103, 105]),
    (104, [124, 5, 12, 124, 124, 124, 124, 70, 70, 139, 138, 143, 142, 101, 101]),
)
SUN_NECK = {0: 2, 1: 3, 14: 4, 28: 0, 29: 3, 30: 4, 31: 3, 43: 4, 73: 1}
# Keep the separate knee helpers in the Legs draw. Overlap the two
# adjacent thigh and calf chains so each indexed triangle stays intact.
SUN_LEGS = {
    16: 13,
    18: 16,
    19: 27,
    20: 13,
    22: 4,
    24: 1,
    25: 24,
    26: 15,
    27: 3,
    55: 23,
    56: 22,
    57: 17,
    58: 14,
    59: 12,
    60: 18,
    61: 19,
    62: 20,
    63: 21,
    64: 2,
    65: 0,
    66: 5,
    67: 6,
    68: 7,
    69: 8,
    70: 9,
    71: 11,
    72: 10,
}

# fmt: off
STAR_CHECKED = {
    0, 1, 2, 9, 14, 15, 16, 19, 20, 21, 24, 25, 26, 27, 28, 31, 33, 34, 36, 38, 39, 40, 41, 42, 43,
    45, 46, 48, 50, 51, 52, 53, 54, 56, 57, 62, 66, 69, 72, *range(75, 89), *range(90, 104),
}
SUN_CHECKED = {
    0, 1, 2, 9, 14, 15, 16, 19, 20, 21, 24, 25, 26, 27, 28, 31, 34, 36, 39, 40, 41, 42, 43,
    46, 50, 51, 52, 53, 54, 56, 57, 66, 72, *range(75, 89), *range(90, 104),
}
# fmt: on
SUN_LEGS_CHECKED = {20, 24, 26, 27, 57, 59, 60, 62, 63, 65, 66, 67, 69, 70}

# Extra hair roles after 26 represent the back root, left and right
# outer strands, and lower fringe. If missing, use their parent instead.
STAR_HAIR = [1, 1, 1, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 2, 3, 4, 22, 1, 1, 1, 1]
SUN_HAIR = [1, 1, 1, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 21, 2, 3, 4, 26, 1, 1, 1, 1]
STAR_HAIR_CHECKED = {0, 19, 20}
SUN_HAIR_CHECKED = {0, *range(3, 22)}

# Canonical role by source slot. Helpers without an equivalent use the
# closest supported anatomical parent, retained as an approximation.
# fmt: off
BASE_BODY_ROLES = [
      31,   1,   0,   2,  28,   9,  34,   7,  11,  14,   #   0..9
      43,  46,  16,  41,  42,  84,  53,  54,  99,  18,   #  10..19
      15,  22,  17,  18,  16,  21,  24,  23,  22,  24,   #  20..29
      16,  20,  20,  16,  24,  16,  16,  20,  20,  20,   #  30..39
      20,  24,  24,  24,  88,  86,  81,  80,  85,  87,   #  40..49
      83,  75,  77,  76,  79,  78,  82, 100, 102, 101,   #  50..59
      93,  92, 103,  98,  90,  97,  94,  96,  91,  95,   #  60..69
      31,  16,  16,  16,  16,  16,   7,   2,   0, 117,   #  70..79
       0,   0,  37,  36,  49,  48,  73,  16,   9,  17,   #  80..89
       9,   2,   6,   0,  31,   9,  15,   9,   2,  16,   #  90..99
      31,   0,   0,   2,   9,  17,  21,   2,   1,   4,   # 100..109
       9,   0,  43,   0,   9,  16,   2,   9,  23,   2,   # 110..119
      43,   0,   0,   2,   9,  23,  11,  14,  13,  12,   # 120..129
]
BASE_LEG_ROLES = [
      19,  16,  17,  20,  15,   9,  18,   2,  26,  25,   #   0..9
      22,  24,  21,  62,  23,  27,  69,  66,  57,  55,   #  10..19
      56,  71,  72,  74,  89,   9,   2,                  #  20..26
]
STAR_BODY_ROLES = [
      34,   0,  31,  33,  36,  32,  46,  44,  43,  45,   #   0..9
      48,  14,   9,   2,   9,   9,  15,   9,   9,  23,   #  10..19
      23,  98,  90, 101,  96,  91, 100,  53, 102,  93,   #  20..29
      92, 103,  97,  94,  54,  99,  95,  52,  51,  50,   #  30..39
       1,  41,  40,  39,  42,  83,  75,  85,  87,  77,   #  40..49
      76,  79,  78,  88,  86,  81,  80,  84,  82,  38,   #  50..59
      55,  57,  56,  71,  66,  72,  55,  71,  35,  37,   #  60..69
      38,  47,  50,  49,  63,  60,  26,  70,  69,  67,   #  70..79
      27,  68,  28,  29,   3,   4,   5,   7,   0,   6,   #  80..89
       8,  16,  16,  16,  18,  17,  20,  16,  17,  16,   #  90..99
      16,  20,  20,  20,   0,   2,   7,  30,  13,  16,   # 100..109
      22,  16,  16,  11,  10,   0,  12,  21,  23,  24,   # 110..119
      24,  24,  24,   0,   2,  11,  16,  15,  18,  17,   # 120..129
      21,  23,  22,  74,  89,  20,  19,  58,  24,  59,   # 130..139
      61,  62,  25,  64,  65,                            # 140..144
]
SUN_BODY_ROLES = [
      59,  20,  58,  26,   0,   1,  28,  29,   3,   4,   #   0..9
       5,   7,  14,   8,  13,  30,  20,  20,  20,  16,   #  10..19
      20,  24,  24,  24,  16,  24,  24,  24,  16,  16,   #  20..29
      20,  20,  73,   6,   2,  11,  12,   8,  23,  23,   #  30..39
       9,   9,   9,   9,  17,  17,   9,   9,   9,   9,   #  40..49
       9,   9,   9,   9,   2,   9,   9,  16,   9,   9,   #  50..59
       9,  16,  16,  16,   9,   9,  38,  39,  51,  50,   #  60..69
      41,  39,  40,  42,  75,  76,  78,  80,  79,  82,   #  70..79
      81,  83,  84,  86,  85,  87,  77,  88,  38,  90,   #  80..89
      91,  92,  94,  95,  96,  97,  98,  93,  53,  54,   #  90..99
      99,  52,  51, 102, 101, 103, 100,  50,  31,  32,   # 100..109
      33,  37,  36,  34,  35,  40,  43,  45,  44,  46,   # 110..119
      47,  48,  49,  52,  16,   9,  18,  17,  19,  24,   # 120..129
      23,  25,  21,  22,  15,  64,  27,  65,  55,  74,   # 130..139
      56,  57,  71,  89,  72,  66,                       # 140..145
]
SUN_LEG_ROLES = [
      65,  24,  64,  27,  22,  66,  67,  68,  69,  70,   #   0..9
      72,  71,  59,  20,  58,  26,  18,  57,  60,  61,   #  10..19
      62,  63,  56,  55,  25,  23,  17,  19,  74,  89,   #  20..29
]
# fmt: on

# Source-only ornaments use the wrist, head or spinal parent for a fixed
# attachment instead of hijacking an unrelated target physics chain.
ROLES = {
    SUM: {"Body": list(range(119)), "Shirt": SHIRT_BODY},
    BASE: {"Body": BASE_BODY_ROLES, "Legs": BASE_LEG_ROLES},
    STAR: {
        "Body": STAR_BODY_ROLES,
        "Neck": [73, 28, 29, 0, 14, 1, 30],
        "Necktie": [28, 0, 0, 2, 2, 0, 0],
        "Player": [16, 16, 16],
    },
    SUN: {
        "Body": SUN_BODY_ROLES,
        "Legs": SUN_LEG_ROLES,
        "Neck": [28, 73, 0, 29, 30],
        "BackRibbon": [2, 9, 2, 2],
    },
}

# Order matters. Adjacent seam transforms are deliberately included in
# two palettes, but triangles compatible with both use the first one.
DESTS = {
    BASE: [("Body", BASE_BODY, BASE_BODY_CHECKED), ("Legs", BASE_LEGS, BASE_LEGS_CHECKED)],
    SUM: [("Body", dict(enumerate(range(119))), set(range(119)))],
    STAR: [("Body", STAR_BODY, STAR_CHECKED), ("Neck", STAR_NECK, {73})],
    SUN: [("Body", SUN_BODY, SUN_CHECKED), ("Legs", SUN_LEGS, SUN_LEGS_CHECKED), ("Neck", SUN_NECK, {28, 73})],
}

# The extra common hair roles 27–33 correspond to the back root, outer
# strands on either side, and the lower fringe. The original source slots
# for a missing strand fall back to their own side or to the head.
HAIR_DESTS = {
    BASE: (BASE_HAIR + [1, 29, 30, 26, 31, 32, 34], BASE_HAIR_CHECKED),
    SUM: (list(range(27)) + [0, 0, 0, 0, 0, 0, 22], set(range(27))),
    STAR: (STAR_HAIR + [0, 1, 1, 1, 1, 1, 23], STAR_HAIR_CHECKED),
    SUN: (SUN_HAIR + [0, 22, 23, 20, 24, 25, 27], SUN_HAIR_CHECKED),
}
# fmt: off
HAIR_ROLES = {
    BASE: [0, 27, 19, 28, 19, 21, 20, 6, 4, 3, 6, 12, 5, 7, 8, 9, 11, 10, 10, 13, 13, 13, 14, 16, 15, 17, 30, 18, 28, 28, 29, 31, 32, 22, 33],
    SUM: list(range(27)),
    STAR: [27, 0, 19, 20, 21, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 0, 22, 33],
    SUN: [27, 0, 19, 20, 21, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 30, 18, 28, 29, 31, 32, 22, 33],
}
# fmt: on


def confirmed_roles(source, part):
    if (source, part) == (SUM, "Shirt"):
        return SHIRT_CHECKED
    for name, mapping, checked in DESTS[source]:
        if name == part:
            return {mapping[i] for i in checked}
    return set()


def pair(source, target):
    for part, roles in ROLES[source].items():
        exact = confirmed_roles(source, part)
        if source == STAR and part == "Neck" and target == SUN:
            yield row(source, part, target, "Neck", [1, 0, 3, 2, 4, 3, 4], {0})
            continue
        covered = set()
        for dest, mapping, checked in DESTS[target]:
            # The neck, if authored separately, remains a separate draw
            # when its new outfit has a neck palette too.
            if part == "Neck" and target in (SUN, STAR) and dest != "Neck":
                continue
            if part == "Legs" and target == BASE and dest != "Legs":
                continue
            joints = [mapping.get(i) for i in roles]
            if dest == "Legs" and target == SUN and source == STAR:
                joints = [j if i == 126 or roles[i] != 16 else None for i, j in enumerate(joints)]
            if dest == "Neck" and source == BASE and part == "Body":
                joints = [j if i in (0, 1, 2, 4, 9, 10, 80, 86) else None for i, j in enumerate(joints)]
            waist = source == SUN and target == BASE and part == "Body" and dest == "Legs"
            if waist:
                # The two sides of the waist seam carry trace torso weights.
                # Use the same hip anchor as the neighboring skirt vertices.
                joints[11] = joints[35] = joints[125]
            active = {i for i, j in enumerate(joints) if j is not None}
            if active - covered:
                confirmed = {s for s in active & exact if roles[s] in checked}
                entry = row(source, part, target, dest, joints, confirmed)
                # Restrict helper substitutions to the measured residual
                # influences at a seam. A major weight cannot jump palettes.
                limits = {11: 0.008, 35: 0.008} if waist else {}
                if dest == "Neck" and part == "Body":
                    limits = {i: 0.1 for i in active if roles[i] in (31, 43)}
                    if source == BASE:
                        limits[80] = 0.06
                if target == SUN and dest == "Legs":
                    limits = {i: 0.001 for i in active if roles[i] == 16}
                if source == SUM and target == BASE and part == dest == "Body":
                    limits = {i: 0.002 for i in active if i in (15, 17, 18, 21, 22, 23)}
                if limits:
                    entry["limited"] = sorted(limits.items())
                yield entry
                covered.update(active)
    source_hair, verified = HAIR_DESTS[source]
    target_hair, checked = HAIR_DESTS[target]
    roles = HAIR_ROLES[source]
    yield row(
        source,
        "Hair",
        target,
        "Hair",
        [target_hair[i] for i in roles],
        {s for s, i in enumerate(roles) if i in verified & checked and source_hair[i] == s},
    )
    if source == STAR:
        yield row(source, "Hat", target, "Hair", [target_hair[0], target_hair[0]], set())


def build():
    return [
        r
        for source in (SUM, BASE, STAR, SUN)
        for target in (BASE, SUM, STAR, SUN)
        if source != target
        for r in pair(source, target)
    ]


def encode(rows):
    return ("[\n" + ",\n".join(json.dumps(r) for r in rows) + "\n]\n").encode()


def profiles(rows, root=ROOT):
    # A new IB or vertex layout warrants a new cross-check, even if the
    # character name did not change.
    from hashlib import sha256

    names = {r[k] for r in rows for k in ("source", "target")}
    layouts = {}
    for line in (root / "src/draw_layouts.txt").read_text().splitlines():
        *ids, skin, uv = line.split()
        layouts[tuple(ids)] = (int(skin), uv)
    records = {}
    for line in (root / "src/draw_data.txt").read_text().splitlines():
        owner, part, _, *ids, offsets = line.split()
        name = f"{owner} {part}"
        if name in names:
            width, fmt = layouts[tuple(ids)]
            counts = [int(s.split(":")[1]) for s in offsets.split(",")]
            records[name] = (line, width, fmt, counts)
    if set(records) != names:
        raise ValueError(f"Missing draw profiles {names - set(records)}")
    digest = sha256(json.dumps(records, sort_keys=True).encode()).hexdigest()
    if digest != PROFILE_PIN:
        raise ValueError(f"Review Belle profile changes before regeneration ({digest})")
    return records


def validate(rows):
    # Confirmed transforms must preserve their role when traversing the
    # table in either direction. Approximate cloth attachments can be many-to-one.
    for owner, destinations in DESTS.items():
        for part, mapping, checked in destinations:
            if any(ROLES[owner][part][mapping[i]] != i for i in checked):
                raise ValueError(f"Broken round trip in {owner} {part}")
        hair, checked = HAIR_DESTS[owner]
        if any(HAIR_ROLES[owner][hair[i]] != i for i in checked):
            raise ValueError(f"Broken round trip in {owner} Hair")
    seen = set()
    for r in rows:
        key = (r["source"], r["target"])
        if key in seen:
            raise ValueError(f"Duplicate target {key}")
        seen.add(key)
        for i, weight in r.get("limited", []):
            if i not in r["estimated"] or not 0 < weight < 1:
                raise ValueError(f"Invalid helper bound for {key} slot {i}")
    expected = {f"{owner} {part}" for owner, parts in COUNTS.items() for part in parts}
    if expected != {r["source"] for r in rows}:
        raise ValueError("Missing or unexpected source palette")
    for source in sorted(expected):
        owner, part = source.split()
        for target in COUNTS.keys() - {owner}:
            routes = [r for r in rows if r["source"] == source and r["target"].split()[0] == target]
            # Every source slot must have a destination at full weight.
            # A narrowly limited seam substitution cannot satisfy this check.
            total = {
                i
                for r in routes
                for i, j in enumerate(r["joints"])
                if j is not None and i not in dict(r.get("limited", []))
            }
            if total != set(range(COUNTS[owner][part])):
                raise ValueError(f"Incomplete palette for {source} to {target}")


def verify_reference(rows, records, read):
    """Optional independent topology checks with public importer anchors."""
    import numpy as np

    centers = {}
    triangles = 0
    for name in sorted({r["source"] for r in rows}):
        owner, part = name.split()
        _, skin, uv, counts = records[name]
        if skin not in (16, 32):
            raise ValueError(f"Unsupported source palette {name}")
        stride = 40 + skin + sum({"C": 4, "h": 4, "f": 8}[c] for c in uv)
        prefix = f"{owner}/{owner}{part}"
        data = np.frombuffer(read(prefix + "-vb.buf"), np.uint8).reshape(-1, stride)
        coords = data[:, :12].view("<f4")
        weights = data[:, 40 : 40 + skin // 2].view("<f4")
        ids = data[:, 40 + skin // 2 : 40 + skin].view("<u4")
        n = COUNTS[owner][part]
        if (
            not np.isfinite(coords).all()
            or not (weights >= 0).all()
            or not np.allclose(weights.sum(1), 1, atol=0.0002)
            or set(ids[weights > 0].tolist()) != set(range(n))
        ):
            raise ValueError(f"Invalid or changed anchor palette for {name}")
        ids = np.where(weights > 0, ids, 0)
        # Compare average weighted positions on the same anatomical side.
        sums = np.bincount(ids.ravel(), weights.ravel())
        centers[name] = np.stack(
            [np.bincount(ids.ravel(), (weights * axis[:, None]).ravel()) / sums for axis in coords.T], axis=1
        )
        for slot, size in enumerate(counts):
            index = np.frombuffer(read(prefix + chr(65 + slot) + "-ib.buf"), "<u2")
            # Importer snapshots can store the entire IB per draw or just
            # that draw's subrange. Select a shared range only once.
            if len(index) == sum(counts):
                start = sum(counts[:slot])
                index = index[start : start + size]
            if len(index) != size or index.max() >= len(data):
                raise ValueError(f"Unexpected reference index range for {name}")
            tris = index.reshape(-1, 3)
            for target in COUNTS.keys() - {owner}:
                assigned = np.zeros(len(tris), dtype=bool)
                for r in rows:
                    if r["source"] != name or r["target"].split()[0] != target:
                        continue
                    good = np.array([j is not None for j in r["joints"]])[ids] | (weights == 0)
                    for i, cap in r.get("limited", []):
                        good &= (ids != i) | (weights <= cap)
                    assigned |= good.all(axis=1)[tris].all(axis=1)
                if not assigned.all():
                    raise ValueError(f"Unmatched triangle for {name} to {target}")
                triangles += len(tris)
    for r in rows:
        for i, j in enumerate(r["joints"]):
            if j is None:
                continue
            a, b = centers[r["source"]][i], centers[r["target"]][j]
            crossed = a[0] * b[0] < 0 and min(abs(a[0]), abs(b[0])) > 0.025
            # The largest displacement is on a shared calf joint weighted
            # only near a shoe in one draw and across the shin in another.
            if crossed or np.linalg.norm(a - b) > 0.275:
                raise ValueError(f"Check anchors {r['source']} {i} to {r['target']} {j}")
    print(f"Checked {triangles:,} triangle assignments against public reference data")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="compare without writing")
    parser.add_argument("--reference", type=Path, help="public PlayerCharacterData directory (NumPy required)")
    args = parser.parse_args()
    rows = build()
    records = profiles(rows)
    validate(rows)
    if args.reference:
        verify_reference(rows, records, lambda path: (args.reference / path).read_bytes())
    payload = encode(rows)
    if args.check:
        if OUT.read_bytes() != payload:
            raise SystemExit("Belle target metadata is out of date")
    else:
        OUT.write_bytes(payload)
    print(f"Verified {len(rows)} palettes for {len(COUNTS) * (len(COUNTS) - 1)} directed outfit pairs")


if __name__ == "__main__":
    main()
