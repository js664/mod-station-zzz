"""Build the experimental alternate-to-default joint tables offline.

Requires Python, NumPy, SciPy and PlayerCharacterData from
Satan1c/ZZ-Model-Importer-Assets at d61069fdd5e08dd1c31d46c8e86b691a4cffa4c8.
Only palette indices, capacities and routing penalties go into Mod Station.
No model, texture, vertex position or animation data is shipped.
"""
from pathlib import Path
import argparse
import json
import re
import numpy as np
from scipy.spatial import cKDTree
from scipy.sparse import csr_matrix

SRC = Path(__file__).resolve().parents[1] / "src"
profiles = [line.split() for line in (SRC / 'draw_data.txt').read_text().splitlines()]
names = {p[0] for p in profiles}
labels = (SRC / 'outfit_requirements.rs').read_text().split("pub(crate) fn named")[1].split("_ =>")[0]
alternates = {name for line in labels.splitlines() if '=>' in line
              for name in re.findall(r'"(\w+)"', line.split('=>')[0])} & names
pairs = {}
for src in sorted(alternates):
    possible = [t for t in names - alternates if src.startswith(t) and t != src]
    if possible:
        pairs[src] = max(possible, key=len)
layouts = {}
for line in (SRC / 'draw_layouts.txt').read_text().splitlines():
    *ids, width, fmt = line.split()
    layouts[tuple(ids)] = int(width), fmt
P = {p[0] + ' ' + p[1]: p for p in profiles}


def layout(key):
    return layouts.get(tuple(P[key][3:7]), (0, ""))


def shared(key, other):
    return any(row[0] == other and row[3:] == P[key][3:] for row in profiles)


def components(src, dst):
    return {p[1] for key, p in P.items() if p[0] == src and p[1] != 'Face'
            and not shared(key, dst) and layout(key)[0] in (4, 16, 32)}


def targets(src, dst, tag):
    parts = components(dst, src)
    main = {'Body', 'Legs', 'Torso'}
    if dst == 'Lucy':
        main.add('Belt')
    if dst == 'Ellen':
        main.add('Hair')
    if tag in main or tag in ('Shorts', 'Skirt'):
        if tag == 'Legs' and dst in ('Aria', 'Miyabi', 'Velina'):
            return ['Legs']
        if tag in ('Torso', 'Body') and dst in ('Aria', 'Miyabi', 'Velina'):
            return [next(t for t in ('Body', 'Torso') if t in parts)]
        return sorted(main & parts)
    if tag in parts:
        return [tag]
    if tag == 'Hat' and 'Hair' in parts:
        return ['Hair']
    return ['Body'] if 'Body' in parts else []


def read(key, folder):
    name, part = key.split()
    width, fmt = layout(key)
    stride = 40 + width + sum(dict(C=4, F=16, h=4, f=8)[c] for c in fmt)
    data = np.fromfile(folder / name / f'{name}{part}-vb.buf', 'u1').reshape(-1, stride)
    x = data[:, :12].view('<f4')
    if width == 4:
        return x, np.ones((len(x), 1)), data[:, 40:44].view('<u4')
    w = data[:, 40:40 + width // 2].view('<f4')
    ids = data[:, 40 + width // 2:40 + width].view('<u4')
    return x, w, ids


def anchors(key, folder):
    x, w, ids = read(key, folder)
    if not (np.isfinite(x).all() and (w >= 0).all() and np.allclose(w.sum(1), 1, atol=.0002)):
        raise ValueError(f'Bad reference {key}')
    r, c = np.where(w > 0)
    weights = csr_matrix((w[r, c].astype(float), (r, ids[r, c])), shape=(len(x), int(ids[r, c].max()) + 1))
    totals = weights.sum(axis=0).A1
    assert len(totals) <= 512
    centers = (weights.T @ x) / np.maximum(totals[:, None], 1e-12)
    return x, weights, centers, totals


def route(source, target, folder):
    x, w, a, sums = anchors(source, folder)
    y, v, b, totals = anchors(target, folder)
    # Vote using the skinning weights of coincident surface points.
    # Joint centers break ties on dissimilar clothing and sparse helpers.
    d, rows = cKDTree(y).query(x)
    conf = 1 / (.0004 + d[:, None])
    vw = v[rows]
    dot = (w.multiply(conf).T @ vw).toarray()
    norm = (w.power(2).T @ conf) @ (vw.power(2).T @ conf).T
    corr = dot / np.sqrt(np.maximum(norm, 1e-14))
    distance = np.linalg.norm(a[:, None] - b, axis=2)
    opposite = (a[:, None, 0] * b[:, 0] < 0) & (np.minimum(abs(a[:, None, 0]), abs(b[:, 0])) > .025)
    score = np.maximum(0, distance - .012) + .1 * (1 - corr) + opposite * .25
    score[:, totals == 0] = np.inf
    best = score.argmin(axis=1)
    cost = score[np.arange(len(a)), best]
    return dict(source=source, target=target, target_joint_count=len(b),
                joints=[int(k) if mass else None for k, mass in zip(best, sums)],
                cost=np.maximum(0, np.rint(cost * 1000)).astype(int).tolist())


def build(folder):
    custom = [row for table in ('agent', 'wise', 'belle')
              for row in json.loads((SRC / (table + '_targets.json')).read_text())]
    original = {(row['source'], row['target'].split()[0]) for row in custom}
    rows = []
    for src, dst in pairs.items():
        for tag in sorted(components(src, dst)):
            key = src + ' ' + tag
            if (key, dst) in original:
                continue
            for part in targets(src, dst, tag):
                rows.append(route(key, dst + ' ' + part, folder))
    return rows


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('references', type=Path)
    parser.add_argument('--check', action='store_true')
    args = parser.parse_args()
    rows = build(args.references)
    payload = ('[\n' + ',\n'.join(json.dumps(r) for r in rows) + '\n]\n').encode()
    file = SRC / 'default_targets.json'
    if args.check:
        assert file.read_bytes() == payload, 'Rebuild the default outfit table'
    else:
        file.write_bytes(payload)
    print(f'{len(rows)} component routes from {len(set(r["source"].split()[0] for r in rows))} variants')
