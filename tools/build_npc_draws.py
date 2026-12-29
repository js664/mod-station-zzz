"""Build from Satan1c/ZZ-Model-Importer-Assets NPCData at d61069fdd5e08dd1c31d46c8e86b691a4cffa4c8.

Usage: python tools/build_npc_draws.py path/to/NPCData [--check]
Only metadata enters the app. Require complete matching formats and offsets.
"""
import json
from pathlib import Path
import re
import sys

SRC = Path(__file__).resolve().parents[1] / 'src'
BASE = [
    ('POSITION', 'R32G32B32_FLOAT', '0'),
    ('NORMAL', 'R32G32B32_FLOAT', '12'),
    ('TANGENT', 'R32G32B32A32_FLOAT', '24'),
    ('BLENDWEIGHTS', 'R32G32B32A32_FLOAT', '40'),
    ('BLENDINDICES', 'R32G32B32A32_UINT', '56'),
    ('COLOR', 'R8G8B8A8_UNORM', '72'),
    ('TEXCOORD', 'R16G16_FLOAT', '76'),
    ('TEXCOORD', 'R32G32_FLOAT', '80'),
]


def layout(path):
    if not path.is_file():
        return None
    data = path.read_text()
    stride = re.search(r'^stride: (\d+)', data, re.M)
    columns = [re.findall(r'^  ' + k + r': (\S+)', data, re.M)
               for k in ('SemanticName', 'Format', 'AlignedByteOffset')]
    fields = list(zip(*columns, strict=True))
    if not stride or fields[:8] != BASE:
        return None
    extra = fields[8:]
    if extra != [('TEXCOORD', 'R16G16_FLOAT', str(88 + i * 4)) for i in range(len(extra))]:
        return None
    if len(extra) <= 3 and int(stride[1]) == 88 + 4 * len(extra):
        return 'Chf' + 'h' * len(extra)


def build(source):
    rows = []
    used = {tuple(line.split()[3:7]) for line in (SRC / 'draw_data.txt').read_text().splitlines()}
    for path in sorted(source.glob('*/hash.json')):
        name = path.parent.name
        for item in json.loads(path.read_bytes()):
            part = item['component_name']
            if part not in ('Head', 'Hair', 'Body', 'Tail', 'Skin', 'Legs', 'Arms', 'Hat',
                            'Clothes', 'Mustache', 'Backpack', 'SkirtSide'):
                continue
            fmt = layout(path.with_name(name + part + '.fmt'))
            keys = [item.get(k) or '' for k in ('position_vb', 'blend_vb', 'texcoord_vb', 'ib', 'draw_vb')]
            if not fmt or not all(re.fullmatch('[a-f0-9]{8}', k) for k in keys):
                continue
            start = item.get('object_indexes', [])
            count = item.get('object_index_counts', [])
            if not start or len(count) != len(start) or any(c <= 0 or c % 3 for c in count):
                continue
            if start != [sum(count[:i]) for i in range(len(start))]:
                continue
            if tuple(keys[1:]) in used:
                continue
            used.add(tuple(keys[1:]))
            parts = ','.join(f'{i}:{n}' for i, n in zip(start, count))
            rows.append(' '.join([name, part, *keys, parts, fmt, ','.join(map(str, start))]))
    if not rows:
        raise ValueError('Missing NPC metadata')
    return ('\n'.join(sorted(rows)) + '\n').encode('ascii')


if __name__ == '__main__':
    out = SRC / 'npc_draws.txt'
    data = build(Path(sys.argv[1]))
    if '--check' in sys.argv:
        if data != out.read_bytes():
            raise SystemExit('NPC draw metadata differs')
    else:
        out.write_bytes(data)
    print(len(data.splitlines()), 'verified NPC components')
