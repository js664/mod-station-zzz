"""Read-only, independent offline triangle and draw-range audit for paired fixtures.

Only reads section text, mesh binaries, profile tables, and fixture manifests.
Never loads game plugins, shader code, user scripts, or the repair engine.
Writes verify_<tag>.json and verify_<tag>.csv to --output-dir (default --lab).
"""
from __future__ import annotations

import argparse
from collections import Counter, defaultdict
import csv
from dataclasses import dataclass, field
import itertools
import json
import os
from pathlib import Path, PureWindowsPath
import re
import sys
import time

import numpy as np


REPO = Path(__file__).resolve().parent.parent.parent
LAB = Path(os.environ.get("MODSTATION_VERIFY_LAB", REPO / "target" / "research")).expanduser()
SRC = Path(os.environ.get("MODSTATION_VERIFY_SRC", REPO / "src")).expanduser()
HEX = re.compile(r"[a-f0-9]{8}")
HASH_FILE = re.compile(r"[a-f0-9]{32}")
SWITCH = re.compile(r"(\$[a-z0-9_.\\-]+)\s*==\s*([0-9]+)\b")
CONTROL = re.compile(r"(else\s+if|elif|if|else|endif)(?:\s+(.+))?$")
NUMBERS = re.compile(r"-?[0-9]{1,10}")
DRAW_KEYS = {"draw", "drawindexed", "vb0", "vb1", "vb2", "ib", "run"}
LIMIT = 2_000_000
MAX_BIN = 144_000_000
MAX_KEYS = 96
MAX_OPS = 60_000
EPS = 1e-30


def number(value):
    s = str(value).strip()
    return int(s) if NUMBERS.fullmatch(s) else None


def val(fields, key):
    values = set(fields.get(key, ()))
    return next(iter(values)) if len(values) == 1 else ""


def index_lines(p):
    for line in p.read_text("utf-8-sig").splitlines():
        if line.strip() and not line.startswith("#"):
            yield line.split()


def split_parts(w):
    return tuple(tuple(map(int, item.split(":"))) for item in w.split(","))


@dataclass(frozen=True)
class Profile:
    label: str
    keys: tuple[str, ...]  # position, blend, UV, indexed, output
    parts: tuple
    strides: tuple[int, int, int] | None

    @property
    def layout(self):
        return self.keys, self.parts, self.strides


@dataclass(frozen=True)
class Candidate:
    current: Profile
    keys: tuple[str, ...]
    parts: tuple


def database(src):
    width = {"C": 4, "F": 16, "f": 8, "h": 4}
    layouts = {tuple(row[:4]): (40, sum(width[c] for c in row[5]), int(row[4]))
               for row in index_lines(src / "draw_layouts.txt")}
    profiles = {}
    canonical = {}
    alternatives = defaultdict(list)

    def register(candidate):
        for key in candidate.keys[:2]:
            if HEX.fullmatch(key):
                alternatives[key].append(candidate)

    for name, part, *rest in index_lines(src / "draw_data.txt"):
        if part in {"Shield", "MagusNozzle"}:
            continue
        keys = tuple(rest[:5])
        p = Profile(f"{name} {part}", keys, split_parts(rest[5]), layouts.get(keys[1:]))
        # Multiple outfits can have byte-identical signatures. Use one stable
        # component key for crosschecks before and after a historical rewrite.
        profiles[p.label] = canonical.setdefault(p.layout, p)
        register(Candidate(profiles[p.label], keys, p.parts))
    for name, part, *rest in index_lines(src / "outfit_history.txt"):
        p = profiles.get(f"{name} {part}")
        if p:
            register(Candidate(p, tuple(rest[:5]), split_parts(rest[7])))
    # Legacy face packages may have an older UV paired with an unchanged blend.
    for old_uv, new_uv, blend, ib, out in index_lines(src / "face_profiles.txt"):
        for p in profiles.values():
            if p.keys[1:] == (blend, new_uv, ib, out) and old_uv != new_uv:
                register(Candidate(p, (p.keys[0], blend, old_uv, ib, out), p.parts))
    return alternatives


def load_tables(src):
    """Keep imports usable by the test suite and let CLI users select a reference revision."""
    global PROFILES, TEX_LAYOUTS, AUX_SIGNATURES, AUX_MESHES
    profiles = database(src)
    layouts = {tuple(row[:4]): row[5] for row in index_lines(src / "draw_layouts.txt")}
    signatures = {tuple(row[1:5]) for row in index_lines(src / "position_data.txt")}
    meshes = {tuple(row[:4]) for row in index_lines(src / "mesh_data.txt")}
    PROFILES, TEX_LAYOUTS, AUX_SIGNATURES, AUX_MESHES = profiles, layouts, signatures, meshes


if __name__ != "__main__":
    load_tables(SRC)


AUX_COMPONENT = re.compile(r"(?:[a-z0-9_]*tanuki(?:skin)?combat|[a-z0-9_]*bagcharm|(?:default|skin)lod[0-9]+(?:base|strap))")
LOCAL_COMPONENT = re.compile(r"[a-z0-9_]*(?:hair|hairshadow|body|hand|forearm|face|wrist|peteyes|arm)")
LOCAL_ROUTE = re.compile(r"textureoverride([a-z0-9_]+?)(blend|position)((?:[ ._]?lod[0-9]+|_near|_far)?)$")
EXCLUDED = re.compile(r"weapon|ammo|knife|knive|sword|blade|pistol|武器|hammer|gun|sheath|rifle")


@dataclass
class Section:
    name: str
    fields: dict = field(default_factory=lambda: defaultdict(list))
    instructions: list = field(default_factory=list)

    def get(self, key):
        return val(self.fields, key)


def parse(text):
    item = None
    for line in text.splitlines():
        s = line.split(";", 1)[0].strip().lower()
        if not s:
            continue
        if s.startswith("[") and s.endswith("]"):
            item = Section(s[1:-1].strip())
            yield item
        elif item is not None:
            ctrl = CONTROL.fullmatch(s)
            if ctrl:
                item.instructions.append((ctrl[1], ctrl[2] or ""))
            elif "=" in s:
                k, v = map(str.strip, s.split("=", 1))
                item.fields[k].append(v)
                item.instructions.append((k, v))


def condition(expr, env):
    """Three valued. Unknown toggles keep all possible static ranges in scope."""
    expr = expr.strip()
    if "||" in expr:
        values = [condition(x, env) for x in expr.split("||")]
        return True if True in values else False if None not in values else None
    if "&&" in expr:
        values = [condition(x, env) for x in expr.split("&&")]
        return False if False in values else True if None not in values else None
    clause = re.fullmatch(r"([\w.\\$-]+)\s*(==|!=)\s*(-?\d{1,10})", expr)
    if clause and clause[1] in env:
        return (env[clause[1]] == int(clause[3])) == (clause[2] == "==")
    if expr in ("0", "1"):
        return expr == "1"
    return None


class Unresolved(Exception):
    """The verifier does not know enough to make an assertion."""


class Invalid(Exception):
    """A concrete problem with the referenced offline data."""


def static_ops(sec, env):
    stack = []
    active = True
    for k, v in sec.instructions:
        if k == "if":
            flag = condition(v, env)
            stack.append((active, active and flag is not True))
            active = active and flag is not False
        elif k in {"else if", "elif", "else"}:
            if not stack:
                raise Unresolved("conditional_syntax")
            parent, available = stack[-1]
            flag = True if k == "else" else condition(v, env)
            active = available and flag is not False
            stack[-1] = parent, available and flag is not True
        elif k == "endif":
            if not stack:
                raise Unresolved("conditional_syntax")
            active = stack.pop()[0]
        elif active:
            yield k, v
    if stack:
        raise Unresolved("conditional_syntax")


def group(ops):
    fields = defaultdict(list)
    for k, v in ops:
        fields[k].append(v)
    return fields


def one(fields, key):
    values = set(fields.get(key, ()))
    if len(values) != 1:
        raise Unresolved("no_" + key if not values else "variable_" + key)
    return next(iter(values))


class Package:
    """Resolve local paths in the package and its read-only snapshot overlays."""

    def __init__(self, base: Path, history: Path | None, after: bool):
        self.base = base.resolve(strict=True)
        self.overlay = []
        if history:
            history = history.resolve()
            for name in (["after", "created", "recovered"] if after else ["before"]):
                folder = history / name
                if folder.is_dir():
                    overlay = folder.resolve(strict=True)
                    if not overlay.is_relative_to(history):
                        raise ValueError("Snapshot overlay leaves its history directory")
                    self.overlay.append(overlay)
        self.case_entries = {}

    def local_path(self, root, rel):
        # INI names are normalized to lowercase. Resolve them as on Windows
        # on case-sensitive hosts too, without guessing between collisions.
        if os.name == "nt":
            return (root / rel).resolve()
        path = root
        for part in rel.parts:
            if not path.is_dir():
                return None
            if path not in self.case_entries:
                entries = defaultdict(list)
                for child in path.iterdir():
                    entries[child.name.casefold()].append(child)
                self.case_entries[path] = entries
            names = self.case_entries[path].get(part.casefold())
            if not names:
                return None
            if len(names) != 1:
                raise Unresolved("ambiguous_file_case")
            path = names[0].resolve()
            if not path.is_relative_to(root):
                raise Unresolved("outside_package")
        return path

    def resolve(self, rel: Path):
        for root in [*self.overlay, self.base]:
            path = self.local_path(root, rel)
            if path is None:
                continue
            if not path.is_relative_to(root):
                raise Unresolved("outside_package")
            if path.is_file():
                return path
        return None

    def files(self):
        paths = {}
        for folder in [self.base, *self.overlay]:
            for ini in folder.rglob("*.[iI][nN][iI]"):
                rel = ini.relative_to(folder)
                paths[PureWindowsPath(rel)] = rel
        for key in sorted(paths):
            rel = paths[key]
            if not any(x.lower().startswith("disabled") for x in rel.parts):
                yield rel

    def binary(self, parent, filename, suffix, resource):
        filename = filename.strip().strip('"')
        path = PureWindowsPath(filename)
        if path.drive or path.root or ":" in filename or ".." in path.parts:
            raise Unresolved("indirect_binary_path")
        if not path.suffix:
            # Extensionless exporter layout. Demand the same 32-hex token
            # in both declarations and positively identify the binary type.
            if (len(path.parts) != 2 or path.parts[0] != "hash" or not HASH_FILE.fullmatch(path.name)
                    or resource.name != "resource" + path.name or resource.get("type") != "buffer"):
                raise Unresolved("unknown_binary_name")
            if suffix == ".ib":
                if "stride" in resource.fields or resource.get("format").removeprefix("dxgi_format_") not in {"r16_uint", "r32_uint"}:
                    raise Unresolved("unknown_index_layout")
            elif suffix != ".buf" or "format" in resource.fields or not number(resource.get("stride")):
                raise Unresolved("unknown_vertex_layout")
        elif path.suffix not in ({".ib", ".buf"} if suffix == ".ib" else {suffix}):
            raise Unresolved("indirect_binary_path")
        f = self.resolve(parent.joinpath(*path.parts))
        if f is None:
            raise Invalid("missing_" + suffix[1:])
        if f.stat().st_size > MAX_BIN:
            raise Unresolved("size_limit")
        return f


class Program:
    def __init__(self, package, rel):
        self.package = package
        self.parent = rel.parent
        self.names = defaultdict(list)
        self.overrides = defaultdict(list)
        self.skins = []
        f = package.resolve(rel)
        if f is None or f.stat().st_size > 8_000_000:
            raise Unresolved("ini_limit")
        sections = list(parse(f.read_bytes().decode("utf-8-sig", "replace")))
        for s in sections:
            self.names[s.name].append(s)
            if s.name.startswith("textureoverride") and HEX.fullmatch(s.get("hash")):
                self.overrides[s.get("hash")].append(s)
        for group_ in self.overrides.values():
            for s in group_:
                linked = self.links(s)
                keys = set().union(*(set(cmd.fields) for cmd in linked))
                if {"draw", "vb0", "vb2"} <= keys:
                    self.skins.append(s)

    def links(self, section):
        pending = [section]
        seen = set()
        result = []
        while pending:
            s = pending.pop()
            if id(s) in seen:
                continue
            seen.add(id(s))
            result.append(s)
            for name in s.fields.get("run", ()):
                if name.startswith("commandlist"):
                    pending.extend(self.names.get(name, ()))
        return result

    def ops(self, section, env, stack=(), budget=None):
        if len(stack) >= 16 or section.name in stack:
            raise Unresolved("command_recursion")
        if budget is None:
            budget = [MAX_OPS]
        for k, v in static_ops(section, env):
            budget[0] -= 1
            if budget[0] < 0:
                raise Unresolved("instruction_limit")
            if k != "run" or not v.startswith(("commandlist", "customshader")):
                yield k, v
                continue
            called = self.names.get(v, ())
            if len(called) > 1:
                raise Unresolved("duplicate_command")
            if not called:
                # The importer handles its own texture commands outside this INI.
                if v == "commandlistskintexture" or "\\" in v:
                    continue
                raise Unresolved("external_command")
            if v.startswith("customshader") and "drawindexed" not in called[0].fields:
                continue
            yield from self.ops(called[0], env, (*stack, section.name), budget)

    def binary(self, name, suffix):
        values = self.names.get(name, ())
        if len(values) != 1 or not name.startswith("resource"):
            raise Unresolved("missing_resource" if not values else "ambiguous_resource")
        s = values[0]
        filename = one(s.fields, "filename")
        f = self.package.binary(self.parent, filename, suffix, s)
        return s, f

    def lookup(self, hook):
        h = hook.get("hash")
        choices = {}
        def bound(key, field):
            return any(field in c.fields for o in self.overrides.get(key, ()) for c in self.links(o))
        for candidate in PROFILES.get(h, ()):
            now = candidate.current
            used = []
            for i, (old, new) in enumerate(zip(candidate.keys, now.keys)):
                field = {2: "vb1", 3: "ib"}.get(i)
                prefer_old = field is not None and old != new and bound(old, field) and not bound(new, field)
                used.append(old if prefer_old or (new not in self.overrides and old in self.overrides) else new)
            slot = 1 if h in (now.keys[1], candidate.keys[1]) else 0
            used[slot] = h
            known = sum(used[i] in self.overrides for i in (2, 3, 4))
            if known < 2:
                continue
            changes = [i for i in (slot, 2, 3, 4) if used[i] != now.keys[i]]
            # A passive hash-only position/blend companion is not a second
            # skinning route. Collapse only identical active signatures.
            signature = now.layout, h, tuple(used[2:]), slot
            rank = (known, bound(used[3], "ib"), bound(used[2], "vb1"), -len(changes))
            choices[signature] = (rank, now, tuple(used), slot, changes)
        if not choices:
            return None
        best = max(item[0] for item in choices.values())
        matched = [item for item in choices.values() if item[0] == best]
        return matched[0][1:] if len(matched) == 1 else None

    def companion(self, hook):
        # A second form may lack a known blend ID while sharing one literal
        # branch selector and UV with a known form in the same INI. Validate
        # its indices separately, never claiming the unknown hash is current.
        own = hook.get("vb1")
        if not own:
            return None
        constants = {k: number(hook.get(k)) for k in hook.fields if k.startswith("$") and number(hook.get(k)) is not None}
        options = []
        for sibling in self.skins:
            if sibling is hook or sibling.get("vb1") != own:
                continue
            result = self.lookup(sibling)
            if result is None:
                continue
            profile, keys, slot, changed = result
            if changed or slot != 1:
                continue
            if not any(variable in constants and int(value) == constants[variable]
                       and number(sibling.get(variable)) not in (None, constants[variable])
                       for s in self.overrides.get(keys[3], ())
                       for k, expression in s.instructions if k in {"if", "elif", "else if"}
                       for variable, value in SWITCH.findall(expression) if len(value) <= 6):
                continue
            options.append((profile, keys, slot, changed))
        return options[0] if len(options) == 1 else None

    def variants(self, hook, keys):
        switches = defaultdict(set)
        constants = set()
        for k, v in hook.instructions:
            if k == "if":
                break
            if k.startswith("$") and number(v) is not None and hook.get(k) == v:
                constants.add(k)
        for section in [hook, *(s for h in keys[2:] for s in self.overrides.get(h, ()))]:
            for s in self.links(section):
                if not DRAW_KEYS.intersection(s.fields):
                    continue
                # Ignore selectors whose only purpose is swapping texture maps.
                frames = []
                for k, v in s.instructions:
                    if k == "if":
                        frames.append([v])
                    elif k in ("elif", "else if") and frames:
                        frames[-1].append(v)
                    elif k == "endif" and frames:
                        frames.pop()
                    elif k in {"ib", "vb0", "vb1", "vb2", "draw"} or (
                            k == "run" and any({"draw", "vb0", "vb1", "vb2", "ib"}.intersection(c.fields)
                                               for c in self.names.get(v, ()))):
                        for expression in itertools.chain.from_iterable(frames):
                            for variable, value in SWITCH.findall(expression):
                                if len(value) > 6:
                                    raise Unresolved("selector_range")
                                if variable not in constants:
                                    switches[variable].add(int(value))
        n = 1
        for numbers in switches.values():
            n *= len(numbers)
        if n > MAX_KEYS:
            raise Unresolved("selector_limit")
        for values in itertools.product(*(sorted(numbers) for numbers in switches.values())):
            yield dict(zip(switches, values))


def stream(program, name, role):
    sec, path = program.binary(name, ".buf")
    stride = number(one(sec.fields, "stride"))
    if stride is None or not 1 <= stride <= 256:
        raise Unresolved("unsupported_" + role + "_stride")
    length = path.stat().st_size
    if length % stride:
        raise Invalid("unaligned_" + role)
    if length // stride > LIMIT:
        raise Unresolved("vertex_limit")
    return path, stride, length // stride


def index_buffer(program, name):
    s, path = program.binary(name, ".ib")
    formats = {"r16_uint": "<u2", "r32_uint": "<u4"}
    dtype = formats.get(s.get("format").removeprefix("dxgi_format_"))
    if not dtype:
        raise Unresolved("index_format")
    if path.stat().st_size % np.dtype(dtype).itemsize:
        raise Invalid("unaligned_index")
    return np.fromfile(path, dtype=dtype)


def draw_range(expr, size, constants):
    if expr == "auto":
        return 0, size, 0
    fields = [x.strip() for x in expr.split(",")]
    args = [number(constants.get(x, x)) for x in fields]
    if len(args) != 3 or None in args:
        raise Unresolved("dynamic_index_range")
    count, start, base = args
    if count < 0 or start < 0:
        raise Invalid("negative_index_span")
    return start, count, base


def captured_source(program, fields, env):
    capture = val(fields, "vb0")
    if not capture or capture != val(fields, "vb3") or not capture.startswith("resource"):
        raise Unresolved("unverified_ib_switch")
    matched = []
    for hook in program.skins:
        profile = program.lookup(hook)
        if profile is None or profile[3]:
            continue
        _, keys, _, _ = profile
        skin = group(program.ops(hook, dict(env, draw_type=1)))
        if val(skin, capture) not in {"so0", "ref so0", "copy so0"}:
            continue
        if val(skin, "vb2") != val(fields, "vb2"):
            continue
        uvs = {v for sec in program.overrides.get(keys[2], ())
               for k, v in program.ops(sec, env) if k == "vb1"}
        if uvs != {val(fields, "vb1")}:
            continue
        streams = [stream(program, val(skin, "vb0"), "position"),
                   stream(program, val(fields, "vb1"), "uv"),
                   stream(program, val(fields, "vb2"), "blend")]
        if streams[0][1] != 40 or len({s[2] for s in streams}) != 1:
            continue
        draw = [number(x) for x in val(skin, "draw").split(",")]
        if len(draw) != 2 or draw[1] != 0 or draw[0] != streams[0][2]:
            continue
        matched.append((streams[0][0], draw[0]))
    if len(matched) != 1:
        raise Unresolved("cross_component_ib")
    path, count = matched[0]
    positions = np.fromfile(path, dtype="<f4").reshape(-1, 10)[:, :3]
    return positions, count, 0, count


def batches(program, ops, names, env):
    # Some sections draw a second IB using a vertex view captured by a
    # sibling section. Never validate it against the wrong source streams.
    groups = []
    current = []
    aliases = set()
    bound = None
    for k, v in ops:
        if k.startswith("resource") and v == "ref ib":
            aliases.add(k)
        if k == "ib" and v not in aliases:
            if bound and bound != v:
                groups.append(current)
                current = []
            bound = v
        current.append((k, v))
    groups.append(current)
    for i, batch in enumerate(groups):
        if i:
            fields = group(batch)
            if val(fields, "vb1") != names[1] or val(fields, "vb2") != names[2]:
                yield batch, captured_source(program, fields, env)
                continue
            capture = val(fields, "vb0")
            if not capture or capture != val(fields, "vb3") or not capture.startswith("resource"):
                raise Unresolved("unverified_ib_switch")
            if not any(s.get(capture) == "copy vb0" for h in program.overrides.values() for s in h):
                raise Unresolved("missing_vertex_capture")
        yield batch, None


def ranges(program, ops, inherited):
    """Match every static indexed draw to the IB bound when the command runs."""
    name = None
    aliases = set()
    constants = {}
    seen = set()
    for k, v in ops:
        if k.startswith("$"):
            if number(v) is not None:
                constants[k] = v
            else:
                constants.pop(k, None)
        elif k.startswith("resource") and v == "ref ib":
            aliases.add(k)
        elif k == "ib":
            if v in aliases:
                continue
            if name is not None and name != v:
                raise Unresolved("variable_ib")
            name = v
        elif k == "drawindexed":
            if name is None:
                raise Unresolved("index_binding_order")
            if name == "null" or number(v.split(",")[0]) == 0:
                continue
            args = tuple(constants.get(x.strip(), x.strip()) for x in v.split(","))
            seen.add(",".join(args))
    if name is None:
        raise Unresolved("no_index_binding")
    if name == "null":
        return None, []
    if not seen and inherited:
        seen.update(inherited)
    if not seen:
        if any(k == "drawindexed" for k, _ in ops):
            return None, []
        raise Unresolved("implicit_index_range")
    indices = index_buffer(program, name)
    spans = set()
    for expr in seen:
        spans.add(draw_range(expr, len(indices), constants))
    return indices, sorted(spans)


def distinct_ranges(spans):
    """Count overlapping alternatives just once, without mixing vertex bases."""
    merged = []
    for start, count, base in sorted(spans, key=lambda x: (x[2], x[0] % 3, x[0])):
        if not count:
            continue
        if merged:
            a, end, offset = merged[-1]
            if base == offset and (start - a) % 3 == 0 and start <= end:
                merged[-1] = (a, max(end, start + count), base)
                continue
        merged.append((start, start + count, base))
    return merged


def check_ib(record, indices, spans, positions, requested, start_vertex, records):
    record["draw_ranges"] += len(spans)
    valid = []
    for first, count, base in spans:
        if not count:
            continue
        if first + count > len(indices):
            record["errors"].add("drawindexed_past_index_buffer")
            record["overrun_indices"] = max(record.get("overrun_indices", 0), first + count - len(indices))
            continue
        if count % 3:
            record["uncertain"].add("non_triangle_draw")
            continue
        valid.append((first, count, base))
    if not valid:
        if not len(indices):
            record["errors"].add("empty_index_file")
        return
    merged = distinct_ranges(valid)
    if sum(b - a for a, b, _ in merged) > 18_000_000:
        raise Unresolved("index_budget")
    for first, end, base in merged:
        for i in range(first, end, 98_304):
            raw = indices[i:min(i + 98_304, end)]
            high, low = int(raw.max()) + base, int(raw.min()) + base
            record["highest_index"] = max(record.get("highest_index", -1), high)
            if low < 0 or high >= records:
                record["errors"].add("index_past_vertex_buffer")
                continue
            if low < start_vertex or high >= requested + start_vertex:
                record["errors"].add("index_outside_skinned_range")
            xyz = positions[(raw.astype(np.int64) + base).reshape(-1, 3)].astype(np.float64)
            if not np.isfinite(xyz).all():
                record["errors"].add("nonfinite_position")
                continue
            normals = np.cross(xyz[:, 1] - xyz[:, 0], xyz[:, 2] - xyz[:, 0])
            visible = np.count_nonzero(np.sum(normals * normals, axis=1) > EPS)
            record["triangles"] += len(xyz)
            record["nondegenerate"] += int(visible)


def disconnected_indices(program, profile, keys, record, positions, requested, first_vertex, records, parts):
    """Distinguish a surviving local mesh from an active draw binding."""
    if len(profile.parts) != 1 or profile.parts[0][0] != 0:
        return
    matches = set()
    if parts:
        for ops in parts.values():
            name = val(group(ops), "ib")
            if name:
                matches.add(name)
    else:
        for sec in program.overrides.get(keys[3], ()):
            if sec.name.endswith("ib") and sec.get("handling") == "skip" and sec.get("drawindexed") == "auto":
                matches.add("resource" + sec.name.removeprefix("textureoverride")[:-2] + "aib")
    if len(matches) != 1:
        return
    try:
        indices = index_buffer(program, next(iter(matches)))
        if not len(indices) or len(indices) % 3 or len(indices) != profile.parts[0][1]:
            return
        linked = {"errors": set(), "uncertain": set(), **{k: 0 for k in METRICS}}
        check_ib(linked, indices, [(0, len(indices), 0)], positions, requested, first_vertex, records)
        if not linked["errors"] and not linked["uncertain"] and linked["nondegenerate"]:
            record["inactive_index_evidence"] = {
                "indices": len(indices), "highest_index": linked["highest_index"],
                "nondegenerate": linked["nondegenerate"],
                "reason": "explicit_skip" if parts else "unbound_file",
            }
    except (OSError, Invalid, Unresolved):
        pass


def inspect_indices(program, profile, keys, env, record, positions, requested, first_vertex, records, names):
    parts = {}
    inherited = []
    global_skip = False
    defined = dict(profile.parts)
    for section in program.overrides.get(keys[3], ()):
        ops = list(program.ops(section, env))
        fields = group(ops)
        if "match_first_index" not in fields and val(fields, "handling") == "skip":
            global_skip = True
        if "match_first_index" not in fields and val(fields, "ib") == "null" and "drawindexed" not in fields:
            record["notes"].add("blanket_null_override")
            continue
        if "ib" not in fields:
            if "drawindexed" in fields and "match_first_index" not in fields:
                inherited.extend(fields["drawindexed"])
            elif "drawindexed" in fields:
                record["uncertain"].add("unbound_index_draw")
            continue
        first = number(val(fields, "match_first_index"))
        if first is None:
            if len(defined) == 1 and not fields.get("match_first_index"):
                first = next(iter(defined))
            else:
                record["uncertain"].add("indirect_index_match")
                continue
        if first in parts:
            record["uncertain"].add("multiple_index_matches")
            continue
        if first not in defined:
            record["mismatches"].add("index_match_start")
        if "match_index_count" in fields and defined.get(first):
            if number(val(fields, "match_index_count")) != defined[first]:
                record["mismatches"].add("index_match_count")
        parts[first] = ops
    if inherited and set(inherited) != {"auto"}:
        if set(inherited) == {"skip"}:
            disconnected_indices(program, profile, keys, record, positions, requested, first_vertex, records, parts)
        raise Unresolved("indirect_global_draw")
    if not parts:
        disconnected_indices(program, profile, keys, record, positions, requested, first_vertex, records, parts)
        raise Unresolved("no_index_parts")
    record["part_count"] = len(parts)
    record["expected_parts"] = len(defined)
    if not set(defined).issubset(parts):
        # A partial outfit may intentionally preserve some original components.
        record["notes"].add("partial_coverage")
    active = 0
    for first, ops in sorted(parts.items()):
        try:
            for batch, other in batches(program, ops, names, env):
                calls = inherited
                if not calls and not global_skip and defined.get(first) and not any(
                        k == "drawindexed" or k == "handling" and v == "skip" for k, v in batch):
                    calls = [f"{defined[first]},{first},0"]
                    record["notes"].add("implicit_game_draw")
                indices, spans = ranges(program, batch, calls)
                if indices is None:
                    record["hidden_parts"] += 1
                    continue
                active += 1
                if other is None:
                    check_ib(record, indices, spans, positions, requested, first_vertex, records)
                else:
                    # Keep foreign high indices separate from this component.
                    linked = {"errors": set(), "uncertain": set(), **{k: 0 for k in METRICS}}
                    check_ib(linked, indices, spans, *other)
                    for k in ("errors", "uncertain"):
                        record[k].update(linked[k])
                    record["draw_ranges"] += linked["draw_ranges"]
                    record["linked_draw_ranges"] = record.get("linked_draw_ranges", 0) + linked["draw_ranges"]
                    record["linked_triangles"] = record.get("linked_triangles", 0) + linked["triangles"]
                    record["notes"].add("checked_secondary_stream")
        except Invalid as exc:
            record["errors"].add(str(exc))
        except Unresolved as exc:
            record["uncertain"].add(str(exc))
    if not active and not record["errors"] and not record["uncertain"]:
        record["notes"].add("explicitly_hidden")
    elif active and not record["nondegenerate"] and not record["errors"] and not record["uncertain"]:
        record["uncertain"].add("only_degenerate_triangles")


def check_limit(program, keys, requested, record, env):
    declarations = program.overrides.get(keys[4], ())
    if len(declarations) != 1:
        record["notes"].add("implicit_or_shared_output_limit")
        return
    fields = group(static_ops(declarations[0], env))
    count = number(val(fields, "override_vertex_count"))
    stride = number(val(fields, "override_byte_stride"))
    if count is None or stride is None:
        record["notes"].add("implicit_output_limit")
        return
    record["reserved_bytes"] = count * stride
    if count * stride < requested * 40:
        # The importer may already have allocated a larger buffer in a prior scene.
        record["mismatches"].add("reservation_below_draw")


def alias_evidence(program, hook, keys, env, requested, uv_name):
    # Lower-detail draw IDs are often absent from importer profiles. Check
    # their shared command, reservation and UV binding independently, without
    # turning an unrecognized runtime ID into a verified current-profile pass.
    cmd = hook.get("run")
    if not cmd:
        return []
    aliases = []
    calls = {sec.get("run") for sec in program.overrides.get(keys[3], ())
             if sec.get("run").startswith("commandlist") and sec.get("run") != "commandlistskintexture"}
    for lod in program.skins:
        if lod is hook or lod.get("run") != cmd or "lod" not in lod.name or "blend" not in lod.name:
            continue
        left, right = lod.name.rsplit("blend", 1)
        if not left:
            continue
        info = {"hash": lod.get("hash"), "binding": "unknown", "allocation": "unknown", "reused_parts": 0}
        for sec in program.names.get(left + "texcoord" + right, ()):
            try:
                match = val(group(program.ops(sec, env)), "vb1")
                if match:
                    info["binding"] = "shared" if match == uv_name else "different"
            except Unresolved:
                pass
        for sec in program.names.get(left + "vertexlimitraise" + right, ()):
            try:
                props = group(static_ops(sec, env))
            except Unresolved:
                continue
            count = number(val(props, "override_vertex_count"))
            stride = number(val(props, "override_byte_stride"))
            if count is not None and stride is not None:
                info["reserved_bytes"] = count * stride
                info["allocation"] = "sufficient" if count * stride >= requested * 40 else "short"
        info["reused_parts"] = len({s.get("run") for group_ in program.overrides.values() for s in group_
                                     if s.name.startswith(left) and s.name.endswith(right)
                                     and s.get("run") in calls})
        aliases.append(info)
    return aliases


def attributes(record, profile, streams):
    """Check floating-point attributes when their data representation is known.

    A profile mismatch can mean intentionally different vertex data. Decode
    only a confirmed representation and report uncertain attributes separately
    from out-of-bounds reads.
    """
    if not profile.strides:
        return
    _, tex, blend = streams
    fmt = TEX_LAYOUTS.get(profile.keys[1:])
    if fmt and tex[1] == profile.strides[1] and tex[2]:
        channels = {"C": ("u1", 4), "F": ("<f4", 4), "f": ("<f4", 2), "h": ("<f2", 2)}
        dtype = np.dtype([(f"c{i}", *channels[c]) for i, c in enumerate(fmt)])
        if dtype.itemsize != tex[1]:
            raise Unresolved("unsupported_uv_representation")
        values = np.fromfile(tex[0], dtype=dtype)
        affected = np.zeros(len(values), dtype=bool)
        for i, c in enumerate(fmt):
            if c != "C":
                affected |= ~np.isfinite(values[f"c{i}"]).all(axis=1)
        if affected.any():
            record["uncertain"].add("nonfinite_uv")
            record["nonfinite_uv_rows"] = int(affected.sum())
        del values
    if blend[1] != profile.strides[2] or not blend[2]:
        return
    lanes = blend[1] // 4
    values = np.fromfile(blend[0], dtype="<u4").reshape(-1, lanes)
    if lanes in (4, 8):
        half = lanes // 2
        weights = values[:, :half].view("<f4")
        indices = values[:, half:]
        if not np.isfinite(weights).all():
            record["uncertain"].add("nonfinite_weights")
            return
        if ((weights < -0.0001) | (weights > 1.0001)).any():
            record["uncertain"].add("weight_outside_unit_interval")
        used = indices[weights > 0]
        if len(used):
            record["highest_weighted_joint"] = int(used.max())
            if (used == 669).any() or record["highest_weighted_joint"] > 1024:
                record["uncertain"].add("unusual_weighted_index")
        else:
            record["notes"].add("no_positive_weights")
    elif lanes in (1, 2):
        record["highest_weighted_joint"] = int(values[:, 0].max())
        if lanes == 2 and np.all(values[:, 1] == 1):
            record["notes"].add("rigid_unit_weight")


def null_selection(program, hook, profile, keys, selector):
    """No draw is a verified hide only with a full null indexed route."""
    if not selector or not profile.parts:
        return False
    expected = dict(profile.parts)
    for phase in (1, 2, 4):
        env = dict(selector, draw_type=phase)
        setup = group(program.ops(hook, env))
        if {"vb0", "vb1", "vb2", "vb3", "draw", "drawindexed", "ib", "handling"}.intersection(setup):
            return False
        for tex in program.overrides.get(keys[2], ()):
            if {"vb0", "vb1", "vb2", "vb3", "draw", "drawindexed", "ib"}.intersection(group(program.ops(tex, env))):
                return False
        if phase == 1:
            continue
        seen = {}
        broad_skip = False
        for part in program.overrides.get(keys[3], ()):
            fields = group(program.ops(part, env))
            if {"drawindexed", "vb0", "vb1", "vb2", "vb3", "draw"}.intersection(fields):
                return False
            if "match_first_index" not in fields:
                if broad_skip or "ib" in fields or fields.get("handling") != ["skip"]:
                    return False
                broad_skip = True
                continue
            at = number(val(fields, "match_first_index"))
            if at not in expected or at in seen or fields.get("ib") != ["null"]:
                return False
            if "match_index_count" in fields and number(val(fields, "match_index_count")) != expected[at]:
                return False
            if "handling" in fields and fields.get("handling") != ["skip"]:
                return False
            seen[at] = fields.get("handling") == ["skip"]
        if set(seen) != set(expected) or not (broad_skip or all(seen.values())):
            return False
    return True


def transferred_draw(program, hook, source, selector, names):
    """Recognize a fully suppressed mesh drawn in another component's input layout.

    The output capture must follow its skin draw. Only a single matching
    indexed consumer may read it in both indexed passes, after drawing its own
    geometry and rebinding the source IB, UV and blend together.
    """
    if selector or len(source.parts) != 1 or source.strides is None:
        return None
    skin_ops = list(program.ops(hook, {"draw_type": 1}))
    captures = [(i, k) for i, (k, v) in enumerate(skin_ops) if k.startswith("resource") and v == "ref so0"]
    if len(captures) != 1:
        return None
    at, ref = captures[0]
    if [k for k, _ in skin_ops[:at] if k == "draw"] != ["draw"] or any(k == "draw" for k, _ in skin_ops[at:]):
        return None
    decl = program.names.get(ref, ())
    if len(decl) != 1 or decl[0].get("type") != "buffer" or decl[0].get("stride") != "40":
        return None
    if set(decl[0].fields) != {"type", "stride"} or hook.get("handling") != "skip":
        return None
    writers = [sec for sections in program.names.values() for sec in sections if ref in sec.fields]
    readers = [sec for sections in program.names.values() for sec in sections
               if any(v == ref for _, v in sec.instructions)]
    if len(writers) != 1 or writers[0] is not hook or len(readers) != 1:
        return None
    carrier = readers[0]
    if not carrier.name.startswith("textureoverride") or carrier.get("vb0") != ref or carrier.get("vb3") != ref:
        return None
    direct = program.overrides.get(source.keys[3], ())
    broad = [s for s in direct if "match_first_index" not in s.fields]
    local = [s for s in direct if "match_first_index" in s.fields]
    if len(broad) != 1 or len(local) != 1 or broad[0].get("handling") != "skip":
        return None
    if number(local[0].get("match_first_index")) != source.parts[0][0]:
        return None
    for listener in direct:
        if "match_last_index" in listener.fields:
            return None
        if "match_index_count" in listener.fields and number(listener.get("match_index_count")) != source.parts[0][1]:
            return None
    source_ib = local[0].get("ib")
    if not source_ib.startswith("resource") or local[0].fields.get("ib") != [source_ib]:
        return None
    # Conditional commands and alternate routes have to be resolved before
    # this rule can establish a unique destination.
    if any(k in {"if", "elif", "else", "else if"} for section in (*direct, carrier)
           for k, _ in section.instructions):
        return None
    target_ib = carrier.get("hash")
    if not target_ib or target_ib == source.keys[3]:
        return None
    targets = []
    for sibling in program.skins:
        info = program.lookup(sibling)
        if info and not info[3] and info[2] == 1 and info[0].keys[3] == target_ib:
            targets.append((sibling, info[0]))
    if len(targets) != 1:
        return None
    target_hook, target = targets[0]
    if target.strides is None or list(program.variants(target_hook, target.keys)) != [{}]:
        return None
    if source.label.split()[0] != target.label.split()[0]:
        return None
    first = number(carrier.get("match_first_index"))
    if first not in dict(target.parts):
        return None
    if "match_index_count" in carrier.fields and number(carrier.get("match_index_count")) != dict(target.parts)[first]:
        return None
    carriers = program.overrides.get(target_ib, ())
    blanket = [s for s in carriers if not s.get("match_first_index")]
    if len(blanket) != 1 or blanket[0].get("handling") != "skip":
        return None
    if {"match_last_index", "match_index_count", "ib", "run"}.intersection(blanket[0].fields):
        return None
    if any(k in {"if", "elif", "else", "else if"} for k, _ in blanket[0].instructions):
        return None
    if sum(s.get("match_first_index") == str(first) for s in carriers) != 1:
        return None
    evidence = None
    for phase in (2, 4):
        env = {"draw_type": phase}
        if any(k == "drawindexed" and v not in {"", "skip"} for s in direct for k, v in program.ops(s, env)):
            return None
        if any(k in {"ib", "draw", "vb0", "vb3"} for k, _ in program.ops(hook, env)):
            return None
        global_ops = group(program.ops(blanket[0], env))
        inherited = global_ops.get("drawindexed", [])
        ops = list(program.ops(carrier, env))
        calls = [(k, v) for k, v in ops if k in {"ib", "draw", "drawindexed", "vb0", "vb1", "vb2", "vb3"}]
        if len(calls) not in (7, 8) or [k for k, _ in calls[:3]] != ["ib", "drawindexed", "ib"]:
            return None
        if calls[0][1] == source_ib or calls[2][1] != source_ib or not calls[0][1].startswith("resource"):
            return None
        if dict(calls[3:7]) != {"vb0": ref, "vb1": names[1], "vb2": names[2], "vb3": ref}:
            return None
        if len(calls) == 7 and inherited == ["auto"]:
            mode = "inherited_auto"
        elif not inherited and calls[7:] == [("drawindexed", "auto")]:
            mode = "local_auto"
        else:
            return None
        if evidence is not None and evidence != mode:
            return None
        evidence = mode
    return target, source_ib, evidence


def check_skin(program, hook, profile, keys, slot, changed, selector, record):
    skin = group(program.ops(hook, dict(selector, draw_type=1)))
    # A character-form override often selects the appropriate shared texture
    # and index handlers by assigning a literal before its first condition.
    for k, v in hook.instructions:
        if k == "if":
            break
        if k.startswith("$") and number(v) is not None and val(skin, k) == v:
            selector = {**selector, k: number(v)}
    if not skin.get("draw"):
        if not changed and null_selection(program, hook, profile, keys, selector):
            record["notes"].add("explicitly_hidden")
            record["notes"].add("empty_selector_with_null_indices")
            record["hidden_parts"] = len(profile.parts)
            return
        raise Unresolved("empty_selector")
    request = [number(x) for x in one(skin, "draw").split(",")]
    if len(request) != 2 or None in request:
        raise Unresolved("variable_draw")
    requested, start = request
    if requested < 0 or start < 0:
        raise Invalid("negative_draw")
    record["vertex_request"] = requested
    if start:
        raise Unresolved("nonzero_first_vertex")
    if not requested:
        # A zero draw with null IB, used to hide a part, is not missing geometry.
        assigned = [v for sec in program.overrides.get(keys[3], ())
                    for k, v in program.ops(sec, dict(selector, draw_type=2)) if k == "ib"]
        if assigned and set(assigned) == {"null"}:
            record["notes"].add("zero_draw")
        else:
            record["uncertain"].add("zero_draw_with_unverified_indices")
        return
    if slot == 0:
        record["notes"].add("legacy_position_route")
    for index in changed:
        record["mismatches"].add("historical_" + ["position", "blend", "uv", "index", "output"][index])
    env = dict(selector, draw_type=2)
    indexed = group(program.ops(hook, env))
    uv = set(indexed.get("vb1", ()))
    for override in program.overrides.get(keys[2], ()):
        uv.update(group(program.ops(override, env)).get("vb1", ()))
    if len(uv) != 1:
        raise Unresolved("missing_uv_binding" if not uv else "variable_uv")
    base = [v for v in skin.get("vb0", []) if not (v.startswith("ref ") and v.endswith(" unless_null"))]
    if len(set(base)) == 1 and len(base) != len(skin["vb0"]):
        name = base[0]
        record["notes"].add("base_before_runtime_effect")
    else:
        name = one(skin, "vb0")
    blend = one(skin, "vb2")
    if indexed.get("vb2") and set(indexed["vb2"]) != {blend}:
        raise Unresolved("pass_specific_blend")
    names = (name, next(iter(uv)), blend)
    streams = [stream(program, n, role) for n, role in zip(names, ("position", "uv", "blend"))]
    strides = tuple(x[1] for x in streams)
    counts = tuple(x[2] for x in streams)
    record["strides"] = strides
    record["vertex_counts"] = counts
    transferred = None
    if slot == 1 and not changed and "ref so0" in (v for _, v in hook.instructions):
        transferred = transferred_draw(program, hook, profile, selector, names)
    layout = profile
    if transferred:
        layout, _, mode = transferred
        record["source_strides"] = profile.strides
        record["capture_target"] = {"component": layout.label, "hash": layout.keys[1],
                                    "indexed_hash": layout.keys[3], "draw": mode}
        record["notes"].add("captured_stream_in_secondary_pass")
    record["expected_strides"] = layout.strides
    if layout.strides is None:
        record["uncertain"].add("no_reference_layout")
    else:
        for kind, given, expected in zip(("position", "uv", "blend"), strides, layout.strides):
            if given != expected:
                record["mismatches"].add(kind + "_stride")
    if len(set(counts)) > 1:
        record["uncertain"].add("unequal_stream_lengths")
    if requested > min(counts[0], counts[2]):
        record["errors"].add("draw_past_skin_stream")
    elif requested < min(counts[0], counts[2]):
        record["notes"].add("partial_vertex_draw")
    if strides[0] != 40:
        raise Unresolved("position_layout")
    check_limit(program, keys, requested, record, env)
    attributes(record, layout, streams)
    aliases = alias_evidence(program, hook, keys, env, requested, names[1])
    if aliases:
        record["lod_aliases"] = aliases
        if any(a["allocation"] == "short" for a in aliases):
            record["notes"].add("short_lod_reservation")
        if any(a["binding"] == "different" for a in aliases):
            record["notes"].add("different_lod_uv")
    positions = np.fromfile(streams[0][0], dtype="<f4").reshape(-1, 10)[:, :3]
    if transferred:
        _, resource, _ = transferred
        indices = index_buffer(program, resource)
        check_ib(record, indices, [(0, len(indices), 0)], positions, requested, start, min(counts))
        record["part_count"] = record["expected_parts"] = 1
        if not record["nondegenerate"] and not record["errors"]:
            record["uncertain"].add("only_degenerate_triangles")
    else:
        inspect_indices(program, profile, keys, env, record, positions, requested, start, min(counts), names)


REASONS = ("errors", "mismatches", "uncertain", "notes")
METRICS = ("triangles", "nondegenerate", "draw_ranges", "hidden_parts")
STATES = ("checked", "broken", "mismatch", "unresolved", "hidden")


def selector_signature(program, hook, keys, env):
    """Fingerprint active geometry instructions, independently of resource bytes.

    Multiple axes are proven separable only when every joint setting issues
    the exact same geometry operations as its already checked component.
    """
    required = {"vb0", "vb1", "vb2", "vb3", "ib", "draw", "drawindexed", "handling",
                "hash", "match_first_index", "match_index_count", "override_byte_stride",
                "override_vertex_count"}
    bundles = []
    for kind in (1, 2, 4):
        context = dict(env, draw_type=kind)
        skin = list(program.ops(hook, context))
        for k, v in hook.instructions:
            if k == "if":
                break
            if k.startswith("$") and number(v) is not None and hook.get(k) == v:
                context[k] = number(v)
        relevant = [skin]
        if kind != 1:
            relevant.extend(list(program.ops(sec, context)) for key in keys[2:]
                            for sec in program.overrides.get(key, ()))
        bundles.append(tuple(tuple((k, v) for k, v in ops if k in required) for ops in relevant))
    return tuple(bundles)


def joint_settings(program, groups, index):
    variants = [g for g in groups if len(g[2]) > 1]
    if len(variants) < 2:
        return None
    axes = defaultdict(set)
    for _, _, rows in variants:
        for record in rows:
            for name, value in record["selectors"].items():
                axes[name].add(value)
    axes = {name: sorted(values) for name, values in axes.items() if len(values) > 1}
    combinations = 1
    for values in axes.values():
        combinations *= len(values)
    details = {"ini": index, "axes": axes, "settings": combinations, "proven": 0}
    if combinations <= 1:
        return None
    if combinations > MAX_KEYS:
        details["unverified"] = "selector_limit"
        return details
    try:
        # Independent controls can also affect a third apparently fixed
        # component, so include single-variant groups in the comparison.
        existing = {}
        for hook, keys, rows in groups:
            for rec in rows:
                if rec["status"] == "checked":
                    existing[id(rec)] = selector_signature(program, hook, keys, rec["selectors"])
        for selection in itertools.product(*axes.values()):
            combined = dict(zip(axes, selection))
            for hook, keys, rows in groups:
                matching = [rec for rec in rows if all(k not in combined or combined[k] == v
                                                      for k, v in rec["selectors"].items())]
                if len(matching) != 1 or id(matching[0]) not in existing:
                    break
                rec = matching[0]
                if selector_signature(program, hook, keys, {**rec["selectors"], **combined}) != existing[id(rec)]:
                    details["unverified"] = "cross_selector_dependency"
                    rec["status"] = "unresolved"
                    if "cross_selector_dependency" not in rec["uncertain"]:
                        rec["uncertain"].append("cross_selector_dependency")
                    break
            else:
                details["proven"] += 1
    except Unresolved as exc:
        details["unverified"] = str(exc)
    return details


def static_subdraws(program, hook, part):
    # Read-only evidence for separately guarded numeric spans, including the
    # final three-index marker commonly used to hide a model.
    if not hook.get("vb0") or not part.get("ib"):
        return []
    draws = []
    stack = []
    for key, expression in part.instructions:
        if key == "if":
            stack.append(expression)
        elif key in ("elif", "else if", "else") and stack:
            stack[-1] = expression
        elif key == "endif" and stack:
            stack.pop()
        elif key == "drawindexed":
            if len(stack) != 1 or len(draws) >= MAX_KEYS:
                return []
            condition_match = SWITCH.fullmatch(stack[0])
            if not condition_match or len(condition_match[2]) > 6 or expression == "auto":
                return []
            draws.append((condition_match[1], int(condition_match[2]), expression))
    if len(draws) < 2 or len({d[0] for d in draws}) != 1 or len({d[1] for d in draws}) != len(draws):
        return []
    indices = index_buffer(program, part.get("ib"))
    pos, stride, count = stream(program, hook.get("vb0"), "position")
    if stride != 40:
        return []
    points = np.fromfile(pos, dtype="<f4").reshape(-1, 10)[:, :3]
    evidence = []
    for name, value, expr in draws:
        first, length, base = draw_range(expr, len(indices), {})
        item = {"selector": name, "value": value, "first": first, "count": length, "available": len(indices)}
        if first + length > len(indices):
            item["result"] = "past_index_buffer"
        elif length and base == 0:
            refs = indices[first:first + length]
            item["result"] = "bounded" if int(refs.max()) < count else "past_vertex_buffer"
            item["min_index"], item["max_index"] = int(refs.min()), int(refs.max())
        else:
            item["result"] = "unverified"
        evidence.append(item)
    if (len(indices) >= 6 and len(indices) % 3 == 0 and count >= 3
            and np.array_equal(indices[-3:], np.arange(count - 3, count))
            and int(indices[:-3].max()) == count - 4
            and np.isfinite(points[-3:]).all() and (points[-3:] == points[-1]).all()):
        evidence[-1]["isolated_degenerate_tail"] = len(indices) - 3
    return evidence


def companion_geometry(program, index):
    """Read linked companion/ornament files, preserving unknown profile status.

    Supporting tables include hash quadruples but no trustworthy stream
    layout. Never count these observations as verified current avatars.
    """
    linked = []
    for hook in program.skins:
        route = LOCAL_ROUTE.fullmatch(hook.name)
        if not route or EXCLUDED.search(hook.name) or program.lookup(hook):
            continue
        if not (LOCAL_COMPONENT.fullmatch(route[1]) or AUX_COMPONENT.fullmatch(route[1])):
            continue
        stem = "textureoverride" + route[1]
        related = [program.names.get(stem + k + route[3], ()) for k in ("texcoord", "ib", "vertexlimitraise", "a")]
        if not all(len(group_) == 1 for group_ in related):
            continue
        tex, ib, limit, first = (g[0] for g in related)
        group_hash = ib.get("hash")
        if first.get("hash") != group_hash or first.get("match_first_index") != "0":
            continue
        if not first.get("ib") or len(program.overrides.get(group_hash, ())) != 2:
            continue
        current = (hook.get("hash"), tex.get("hash"), group_hash, limit.get("hash"))
        if any(not HEX.fullmatch(v) for v in current):
            continue
        anchored_here = current in AUX_SIGNATURES and current in AUX_MESHES
        linked.append((hook, current, anchored_here, first, route[2]))
    evidence = []
    for hook, current, anchored_here, part, route in linked:
        slot = 1 if route == "blend" else 0
        key = ("-", *current) if slot else (current[0], "-", *current[1:])
        profile = Profile("Unprofiled", key, ((0, 0),), None)
        try:
            choices = list(program.variants(hook, profile.keys))
        except Unresolved:
            choices = [None]
        for selector in choices:
            row = {"ini": index, "hash": hook.get("hash"), "selectors": selector,
                   "basis": "auxiliary_hashes" if anchored_here else "local_bindings_only",
                   **{k: set() for k in REASONS}, **{k: 0 for k in METRICS}}
            try:
                if selector is None:
                    raise Unresolved("variable_companion")
                check_skin(program, hook, profile, profile.keys, slot, [], selector, row)
                extra = static_subdraws(program, hook, part)
                if extra:
                    row["subdraws"] = extra
            except Invalid as exc:
                row["errors"].add(str(exc))
            except Unresolved as exc:
                row["uncertain"].add(str(exc))
            except OSError:
                row["uncertain"].add("binary_unavailable")
            row["bounds"] = ("invalid" if row["errors"] else
                             "bounded" if row["nondegenerate"] and not row["mismatches"] and
                             row["uncertain"] == {"no_reference_layout"} else "unresolved")
            for reason in REASONS:
                row[reason] = sorted(row[reason])
            evidence.append(row)
    return evidence


def examine(program, index):
    groups = []
    unmatched = 0
    rows = []
    for hook in program.skins:
        # Keep unsupported unrelated components out of the verified denominator.
        if re.search(r"weapon|ammo|knife|knive|sword|blade|pistol|武器", hook.name):
            continue
        result = program.lookup(hook)
        unmatched_form = result is None
        if unmatched_form:
            unmatched += 1
            result = program.companion(hook)
        if result is None:
            continue
        profile, keys, slot, changed = result
        try:
            choices = list(program.variants(hook, keys))
        except Unresolved as exc:
            rows.append({"ini": index, "component": profile.label, "status": "unresolved", "uncertain": [str(exc)]})
            continue
        by_hook = []
        groups.append((hook, keys, by_hook))
        for selector in choices:
            item = {"ini": index, "component": profile.label, "route": "position" if slot == 0 else "blend",
                    "selection": list(selector.values()), "selectors": selector, "hash": hook.get("hash"),
                    **{k: set() for k in REASONS}, **{k: 0 for k in METRICS}}
            if unmatched_form:
                item["uncertain"].add("unmapped_form")
                item["component"] = profile.label + " (linked variant)"
            try:
                check_skin(program, hook, profile, keys, slot, changed, selector, item)
            except Invalid as exc:
                item["errors"].add(str(exc))
            except Unresolved as exc:
                item["uncertain"].add(str(exc))
            except OSError:
                item["uncertain"].add("binary_unavailable")
            if item["errors"]:
                status = "broken"
            elif item["mismatches"]:
                status = "mismatch"
            elif item["uncertain"]:
                status = "unresolved"
            elif item["nondegenerate"]:
                status = "checked"
            elif {"zero_draw", "explicitly_hidden"} & item["notes"]:
                status = "hidden"
            else:
                status = "unresolved"
            item["status"] = status
            for key in REASONS:
                item[key] = sorted(item[key])
            rows.append(item)
            by_hook.append(item)
    settings = joint_settings(program, groups, index)
    for row in rows:
        destination = row.get("capture_target")
        if destination and row["status"] == "checked":
            target = [x for x in rows if x.get("hash") == destination["hash"]]
            if (len(target) != 1 or target[0]["status"] != "checked"
                    or "checked_secondary_stream" not in target[0]["notes"]
                    or target[0].get("linked_triangles") != row["triangles"]):
                row["uncertain"].append("capture_destination_unverified")
                row["status"] = "unresolved"
            elif target[0].get("linked_draw_ranges") == row["draw_ranges"]:
                # The carrier independently proved the same geometry. Keep
                # that evidence but count its physical draw ranges only once.
                target[0]["draw_ranges"] -= row["draw_ranges"]
    return rows, unmatched, settings


def summarize(rows, unmatched, unavailable):
    counts = Counter(item["status"] for item in rows)
    stats = {k: counts[k] for k in STATES}
    stats["unmapped_hooks"] = unmatched
    stats["unreadable_ini"] = unavailable
    for k in METRICS:
        stats[k] = sum(item.get(k, 0) for item in rows)
    aliases = [alias for row in rows for alias in row.get("lod_aliases", [])]
    stats["lod_aliases"] = len(aliases)
    stats["shared_lod_bindings"] = sum(a["binding"] == "shared" and a["allocation"] == "sufficient"
                                       and a["reused_parts"] > 0 for a in aliases)
    for k in REASONS:
        stats[k] = sorted({warning for item in rows for warning in item.get(k, [])})
    if stats["broken"]:
        state = "broken"
    elif stats["mismatch"]:
        state = "mismatch"
    elif stats["unresolved"] or stats["unmapped_hooks"] or stats["unreadable_ini"]:
        state = "partial" if stats["checked"] else "unresolved"
    elif stats["checked"]:
        state = "checked"
    elif stats["hidden"]:
        state = "hidden"
    else:
        state = "no_skin_draw"
    return {"status": state, **stats, "components": rows}


def inspect(folder, hist, after):
    package = Package(folder, hist, after)
    unmatched = unavailable = 0
    rows = []
    paired = []
    support = []
    for index, ini in enumerate(package.files(), 1):
        try:
            program = Program(package, ini)
            result, count, settings = examine(program, index)
            if count:
                support.extend(companion_geometry(program, index))
            if settings:
                paired.append(settings)
            unmatched += count
            rows.extend(result)
        except (Unresolved, OSError):
            unavailable += 1
    result = summarize(rows, unmatched, unavailable)
    if paired:
        result["selector_pairs"] = paired
    if support:
        result["companion_evidence"] = support
    return result


def missing_component_files(program, hook, keys, selectors):
    """Prove every referenced local skin stream and IB is missing."""
    names = set()
    for selector in selectors:
        before = group(program.ops(hook, dict(selector, draw_type=1)))
        names.add((one(before, "vb0"), ".buf"))
        names.add((one(before, "vb2"), ".buf"))
        env = dict(selector, draw_type=2)
        tex = [v for sec in program.overrides.get(keys[2], ()) for k, v in program.ops(sec, env) if k == "vb1"]
        ib = [v for sec in program.overrides.get(keys[3], ()) for k, v in program.ops(sec, env) if k == "ib"]
        if len(tex) != 1 or not ib or "null" in ib:
            return 0
        names.add((tex[0], ".buf"))
        names.update((v, ".ib") for v in ib)
    absent = set()
    for resource, suffix in names:
        try:
            program.binary(resource, suffix)
        except Invalid as exc:
            if str(exc) != "missing_" + suffix[1:]:
                return 0
            absent.add(program.names[resource][0].get("filename"))
        else:
            return 0
    return len(absent)


def passive_game_mesh(program, profile):
    """The game mesh is no longer skipped. Texture handling is independent."""
    positions, indices = 0, set()
    for key in profile.keys[:3] + profile.keys[4:]:
        for sec in program.overrides.get(key, ()):
            if any(k != "hash" and (k, v) != ("$active", "1") for k, v in sec.instructions):
                return False
            if key in profile.keys[:2]:
                positions += 1
    for part in program.overrides.get(profile.keys[3], ()):
        if any(k not in {"hash", "match_first_index", "match_index_count"}
               and (k, v) != ("run", "commandlistskintexture") for k, v in part.instructions):
            return False
        first = number(part.get("match_first_index"))
        if first not in dict(profile.parts) or first in indices:
            return False
        if "match_index_count" in part.fields and number(part.get("match_index_count")) != dict(profile.parts)[first]:
            return False
        for linked in program.links(part):
            if {"ib", "draw", "drawindexed", "vb0", "vb1", "vb2", "handling"}.intersection(linked.fields):
                return False
        indices.add(first)
    return positions == 1 and indices == set(dict(profile.parts))


def texture_observations(program, original, selectors):
    stem = re.sub("(position|blend)$", "", original.name)
    textures, missing = set(), set()
    for sections in program.overrides.values():
        for sec in sections:
            if not sec.name.startswith(stem):
                continue
            for selection in selectors:
                for k, v in program.ops(sec, dict(selection, draw_type=2)):
                    if k != "this" or len(program.names.get(v, ())) != 1:
                        continue
                    name = program.names[v][0].get("filename").strip('"')
                    path = PureWindowsPath(name)
                    if path.drive or path.root or ":" in name or ".." in path.parts:
                        continue
                    if path.suffix not in {".dds", ".jpg", ".jpeg", ".png"}:
                        continue
                    textures.add(name)
                    if not program.package.resolve(program.parent.joinpath(*path.parts)):
                        missing.add(name)
    return len(textures), len(missing)


def fallback_evidence(before, after, folder, history):
    possible = defaultdict(list)
    for row in before["components"]:
        if set(row.get("errors", ())).intersection({"missing_buf", "missing_ib"}):
            possible[row["ini"], row["component"], row["hash"]].append(row["selectors"])
    if not possible:
        return []
    old, new = Package(folder, history, False), Package(folder, history, True)
    paths = list(old.files())
    if paths != list(new.files()):
        return []
    confirmed = []
    for (index, label, key), selectors in possible.items():
        others = [x for x in before["components"] if x["component"] == label]
        if len(others) != len(selectors) or any(x["component"] == label for x in after["components"]):
            continue
        try:
            source = Program(old, paths[index - 1])
            target = Program(new, paths[index - 1])
            active = [s for s in source.skins if s.get("hash") == key]
            if len(active) != 1:
                continue
            hook = active[0]
            match = source.lookup(hook)
            if not match or match[3] or match[0].label != label:
                continue
            profile, keys, _, _ = match
            total = missing_component_files(source, hook, keys, selectors)
            if not total or not passive_game_mesh(target, profile):
                continue
            if any(set(Program(new, other).overrides).intersection(keys)
                   for other in paths if other != paths[index - 1]):
                continue
            textures, absent = texture_observations(target, hook, selectors)
            confirmed.append({"ini": index, "component": label, "selectors": selectors,
                              "missing_original_mesh_files": total, "texture_paths": textures,
                              "remaining_missing_texture_paths": absent,
                              "outcome": "game_mesh_requested"})
        except (Unresolved, Invalid, OSError):
            continue
    return confirmed


def evaluate(records, tag, mode):
    results = {}
    for key, agent, folder, history in records:
        before = inspect(folder, history, False)
        after = inspect(folder, history, True) if history else before
        if key in results:
            raise RuntimeError("Two fixture IDs are identical")
        results[key] = dict(agent=agent, before=before, after=after)
        if history:
            recovered = fallback_evidence(before, after, folder, history)
            if recovered:
                results[key]["game_mesh_fallbacks"] = recovered
                after["notes"].append("game_mesh_requested_for_missing_geometry")
                if any(x["remaining_missing_texture_paths"] for x in recovered):
                    after["notes"].append("missing_fallback_texture_paths")
    if not results:
        raise RuntimeError("No matching fixtures")
    counters = {}
    if mode == "direct":
        results = {k: {"agent": v["agent"], "current": v["before"]} for k, v in results.items()}
    for side in (("current",) if mode == "direct" else ("before", "after")):
        stage = [row[side] for row in results.values()]
        total = {
            "packages": dict(Counter(item["status"] for item in stage)),
            "packages_with_checked_components": sum(item["checked"] > 0 for item in stage),
            "totals": {k: sum(item[k] for item in stage) for k in (*STATES, *METRICS, "unmapped_hooks", "unreadable_ini", "lod_aliases", "shared_lod_bindings")},
            **{k: dict(Counter(reason for item in stage for reason in item[k])) for k in REASONS},
        }
        total["unprofiled_bounds"] = dict(Counter(x["bounds"] for item in stage for x in item.get("companion_evidence", ())))
        counters[side] = total
        print(side, total["packages"])
        print(side, total["totals"])
        print(side, "hard errors", total["errors"], "layout concerns", total["mismatches"])
    if mode == "direct":
        return dict(tag=tag, mode=mode, packages=len(results), summary=counters, items=results,
                    scope=["Current offline geometry only. No repair comparison or in-game verification."])
    transitions = Counter(f'{x["before"]["status"]} -> {x["after"]["status"]}' for x in results.values())
    print("transitions", dict(transitions))
    regression = Counter()
    for entry in results.values():
        before, after = entry["before"], entry["after"]
        def label(row):
            return row.get("ini"), row.get("component"), tuple(sorted(row.get("selectors", {}).items()))
        checked = {label(x) for x in after["components"] if x["status"] == "checked"}
        flags = {label(x) for x in before["components"] if x["status"] in ("broken", "mismatch")}
        remaining = flags - checked
        introduced = set(after["errors"]) - set(before["errors"])
        prior = {label(x) for x in before["components"]}
        current = {label(x) for x in after["components"]}
        alternatives = []
        # If a redundant broken copy was retired, record the remaining
        # component but do not count removal as passing the retired draw.
        for key in sorted(remaining - current):
            same = [other for other in checked & prior if other[1:] == key[1:]]
            if len(same) == 1:
                alternatives.append({"component": key[1], "prior_ini": key[0], "remaining_checked_ini": same[0][0]})
        entry["crosscheck"] = {
            "other_checked_copy": alternatives,
            "flagged_scenarios": len(flags),
            "rechecked_scenarios": len(flags) - len(remaining),
            "all_flagged_scenarios_rechecked": bool(flags and not remaining),
            "new_error_types": sorted(introduced),
            "hard_problem_scenarios": sum(x["status"] == "broken" for x in before["components"]),
            "hard_problem_scenarios_rechecked": sum(x["status"] == "broken" and label(x) in checked for x in before["components"]),
            "new_unresolved_reasons": sorted(set(after["uncertain"]) - set(before["uncertain"])),
            "triangle_diff": after["triangles"] - before["triangles"],
        }
        if entry.get("game_mesh_fallbacks"):
            regression["game_mesh_fallback_packages"] += 1
            regression["game_mesh_fallback_scenarios"] += sum(len(x["selectors"]) for x in entry["game_mesh_fallbacks"])
        regression["flagged_packages"] += int(bool(flags))
        regression["rechecked_packages"] += int(bool(flags and not remaining))
        regression["new_error_type_packages"] += int(bool(introduced))
        regression["hard_problem_scenarios"] += entry["crosscheck"]["hard_problem_scenarios"]
        regression["hard_problem_scenarios_rechecked"] += entry["crosscheck"]["hard_problem_scenarios_rechecked"]
        regression["flagged_scenarios"] += len(flags)
        regression["rechecked_scenarios"] += len(flags) - len(remaining)
    print("paired", dict(regression))
    return dict(tag=tag, mode=mode, packages=len(results), summary=counters, transitions=dict(transitions), paired=dict(regression),
                scope=[
                    "Offline current-profile skinning and indexed geometry. No in-game visual claims.",
                    "Each checked component/selection has linked streams, bounded draws and nondegenerate triangles.",
                    "Broken means at least one referenced binary, index span or vertex range failed an offline check.",
                    "Mismatches are historical profile keys, declarations or strides, separately from hard errors.",
                    "Partial means checked geometry plus other unverified hooks. Unmapped hooks include alternate detail levels.",
                    "No skin draw includes texture-only and unsupported packages. Neither is counted as healthy.",
                    "Triangles count the union of index spans per part and selector across static toggle branches. Dynamic expressions may remain unknown.",
                    "Visibility, materials, animation, skeleton semantics, active game state and runtime allocations are untested.",
                ], items=results)


def snapshot(report, tag, lab, agent, folder):
    """Match the manifest's character and package before trusting a relocated report."""
    parts = PureWindowsPath(report).parts
    expected = ("Repairs", agent, "mod-" + folder.removeprefix("DISABLED_"))
    if (len(parts) < 5 or parts[-5:-2] != expected or parts[-1] != "report.txt"
            or (len(parts) > 5 and parts[-6] != tag) or ".." in parts):
        raise ValueError("Report must match the batch, character and package")
    # Ignore all original machine prefixes. The only approved location is
    # <lab>/<tag>/Repairs/<agent>/mod-<package>/<snapshot>/report.txt.
    if any(":" in part or part != part.rstrip(" .") for part in parts[-5:]):
        raise ValueError("Invalid snapshot path segment")
    batch = lab / tag
    candidate = batch.joinpath(*parts[-5:])
    path = candidate.resolve(strict=True)
    if path != candidate or not path.is_file():
        raise ValueError("Report must be a regular file inside the batch")
    return path.parent


def manifest(tag, mode, root, selected, lab=LAB):
    lab = lab.resolve(strict=True)
    source = (lab / (tag + ".tsv")).resolve(strict=True)
    if not source.is_relative_to(lab):
        raise ValueError("Manifest must be inside the lab")
    for line in source.read_text(encoding="utf-8-sig").splitlines():
        # The manifest is used only to locate snapshots. Ignore the engine’s result columns.
        relative, *_, report = line.split("\t")
        path = PureWindowsPath(relative)
        if path.drive or path.root or len(path.parts) != 2 or ".." in path.parts or ":" in relative:
            raise ValueError("Invalid fixture path")
        agent, folder = path.parts
        if mode == "gb":
            folder = folder.removeprefix("DISABLED_")
            if not re.fullmatch(r"[0-9]+-[0-9]+", folder):
                raise ValueError("Use --mode installed for a local library manifest")
        key = folder if mode == "gb" else agent + "/" + folder
        if selected and not any(x.lower() in key.lower() for x in selected):
            continue
        directory = (root / agent / folder).resolve(strict=True)
        if not directory.is_relative_to(root) or not directory.is_dir():
            raise ValueError("Expected an original package directory under --root")
        history = snapshot(report, tag, lab, agent, folder)
        yield key, agent, directory, history


def folders(root, selected):
    for directory in sorted(root.glob("*/*")):
        if not directory.is_dir() or directory.is_symlink() or not directory.resolve().is_relative_to(root):
            continue
        key = directory.relative_to(root).as_posix()
        if selected and not any(x.lower() in key.lower() for x in selected):
            continue
        yield key, directory.parent.name, directory, None


def save(tag, document, directory=LAB):
    directory.mkdir(parents=True, exist_ok=True)
    target = directory / ("verify_" + tag)
    if target.with_suffix(".csv").exists() or target.with_suffix(".json").exists():
        raise FileExistsError("Results already exist. Choose a new --output or --output-dir.")
    with target.with_suffix(".json").open("x", encoding="utf-8") as output:
        json.dump(document, output, indent=2, ensure_ascii=False)
    fields = ("status", *STATES, "unmapped_hooks", "unreadable_ini", "lod_aliases", "shared_lod_bindings", *METRICS, *REASONS)
    with target.with_suffix(".csv").open("x", encoding="utf-8-sig", newline="") as output:
        writer = csv.writer(output)
        paired = ("flagged_scenarios", "rechecked_scenarios", "hard_problem_scenarios",
                  "hard_problem_scenarios_rechecked", "new_error_types", "new_unresolved_reasons", "triangle_diff")
        sides = ("before", "after")
        if document["mode"] == "direct":
            sides = ("current",)
            paired = ()
        writer.writerow(["outfit", "agent", *(f"{side}_{k}" for side in sides for k in fields), *paired])
        for outfit, row in document["items"].items():
            data = [outfit, row["agent"]]
            for side in sides:
                for k in fields:
                    value = row[side][k]
                    data.append(" | ".join(value) if isinstance(value, list) else value)
            for k in paired:
                value = row["crosscheck"][k]
                data.append(" | ".join(value) if isinstance(value, list) else value)
            writer.writerow([("'" + v) if isinstance(v, str) and v.startswith(("=", "+", "-", "@")) else v for v in data])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tag", help="TSV stem in the research directory, e.g. gb9")
    parser.add_argument("--mode", choices=["gb", "installed", "direct"], default="gb",
                        help="Use direct with --root to check an existing library without snapshots")
    parser.add_argument("--lab", type=Path, default=LAB,
                        help="Directory holding the TSV and snapshots (default target/research)")
    parser.add_argument("--src", type=Path, default=SRC,
                        help="Directory holding Mod Station's six reference tables (default src)")
    parser.add_argument("--root", "--samples", type=Path,
                        help="Original package root containing Character/Outfit directories")
    parser.add_argument("--output-dir", type=Path, help="Report directory (default --lab)")
    parser.add_argument("--select", nargs="*", default=[], help="Optional ID or outfit substrings")
    parser.add_argument("--output", help="Alternate output stem after verify_")
    args = parser.parse_args()
    output = args.output or args.tag + ("_subset" if args.select else "")
    if not all(re.fullmatch(r"[A-Za-z0-9_-]{1,64}", key) for key in (args.tag, output)):
        parser.error("Use a plain file stem")
    if args.mode == "direct" and args.root is None:
        parser.error("--mode direct requires a --root containing Character/Outfit directories")
    if args.mode == "installed" and args.root is None:
        print("Warning: the lab copy may change between passes. Use --root with a read-only baseline for reproducible installed comparisons.", file=sys.stderr)
    try:
        lab = args.lab.expanduser().resolve()
        src = args.src.expanduser().resolve(strict=True)
        load_tables(src)
        root = args.root or (lab / "GB" / "samples" if args.mode == "gb" else lab / "Mods")
        root = root.expanduser().resolve(strict=True)
        if not root.is_dir():
            parser.error("--root must be a directory")
        destination = (args.output_dir or lab).expanduser().resolve()
        if destination.is_relative_to(root):
            parser.error("Choose an --output-dir outside the package root")
        t0 = time.perf_counter()
        if args.mode == "direct":
            records = folders(root, args.select)
        else:
            records = manifest(args.tag, args.mode, root, args.select, lab)
        report = evaluate(records, args.tag, args.mode)
        if not report["items"]:
            parser.error("No matching Character/Outfit packages")
        save(output, report, destination)
    except (OSError, ValueError, RuntimeError) as exc:
        parser.error(str(exc))
    print("wrote", f"verify_{output}.json and .csv", "in", round(time.perf_counter() - t0, 1), "s")


if __name__ == "__main__":
    main()
