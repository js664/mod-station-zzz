"""Independent, read-only validation of the four historical ZZZ joint conversions.

See WEIGHTS.md for the input layout, example runs and test controls.
Uses literal external joint tables, current model JSON, actual original archives
and the generated before/after/created snapshots. No fixer code is executed.
This validates binary data and draw references. Check appearance in-game.
Checks static draws and merged exports with bounded orthogonal selectors.
Texture appearance and external shader effects are outside this check.
Explicit static null IB parts are accepted only with matching skip semantics,
an empty source IB, and at least one visible companion. Existing zero-weight
references are flagged independently of byte preservation.
Retired competing configurations are reported separately and never added to
the verified count. --require-all requires every row to be a verified mesh.
"""
from __future__ import annotations

import argparse
import ast
import copy
from collections import Counter, defaultdict
from dataclasses import dataclass
import json
from itertools import product
from pathlib import Path, PureWindowsPath
import re
import struct
import sys

WORKSPACE_SRC = Path(__file__).resolve().parents[2] / "src"


@dataclass(frozen=True)
class Signature:
    agent: str
    component: str
    position: str
    blend: str
    uv: str
    index: str
    output: str
    starts: tuple[int, ...]


# Appearance signatures copied independently from the historical importer data.
# The oldest exporters often had no active [Blend] so require their other hooks.
HISTORICAL = (
    Signature("Belle", "Body", "d2844c01", "d7ca821f", "caf95576", "1817f3ca", "ac1c8f80", (0,)),
    Signature("Grace", "Body", "26ffa186", "50837a5c", "e536af35", "0f82a13e", "e5e04f6f", (0,42885)),
    Signature("Lycaon", "Body", "b68056b4", "a485180e", "949e688a", "25196b7a", "2a340ed5", (0,)),
    Signature("Ellen", "Hair", "a5448398", "2f9df031", "9cddb082", "7f89a2b3", "d59a5fec", (0,)),
    Signature("Ellen", "Hair", "ba0fe600", "52188576", "5c33833e", "d44a8015", "77ac5f85", (0,)),
    Signature("Ellen", "Hair", "ba0fe600", "52188576", "a27a8e1a", "d44a8015", "77ac5f85", (0,)),
)


def need(ok, description):
    if not ok:
        raise ValueError(description)


def unique(items, description):
    values = list(items)
    need(len(values) == 1, f"{description} has {len(values)} candidates")
    return values[0]


def relative_name(name):
    """Treat paths inside a Windows mod or TSV consistently on every host."""
    win = PureWindowsPath(name)
    need(win.parts and not win.anchor and ".." not in win.parts and
         all(":" not in part for part in win.parts), f"nonlocal path {name!r}")
    return Path(*win.parts)


def beneath(base, path):
    need(path.resolve().is_relative_to(base.resolve()), f"path escapes {base}: {path}")
    return path


def local_resource(base, name):
    """Windows INIs are case-insensitive. Do not guess on ambiguous fixtures."""
    path = base
    for part in name.parts:
        candidate = path / part
        if sys.platform != "win32" and path.is_dir():
            matches = [p for p in path.iterdir() if p.name.casefold() == part.casefold()]
            need(len(matches) < 2, f"ambiguous resource name {part}")
            if matches:
                candidate = matches[0]
        path = beneath(base, candidate)
    return path


def batch_entries(lab, tag, samples):
    """Relocate absolute report paths using their verified run suffix only."""
    need(re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9_.-]*", tag), "expected a simple batch tag")
    manifest = beneath(lab, lab / f"{tag}.tsv")
    batch = beneath(lab, lab / tag)
    for line in manifest.read_text("utf-8-sig").splitlines():
        if not line.strip():
            continue
        columns = line.split("\t")
        need(len(columns) >= 2, "expected package and report columns")
        path = relative_name(columns[0])
        package = path.name.removeprefix("DISABLED_")
        need(package and package not in (".", "..") and len(path.parts) == 2, "expected character/package")
        source = beneath(samples, samples / path.parent / package)
        need(source.is_dir(), f"missing original package {package}")
        tail = PureWindowsPath(columns[-1]).parts[-5:]
        need(len(tail) == 5 and tail[:3] == ("Repairs", path.parent.name, f"mod-{package}") and
             tail[-1] == "report.txt", f"report does not match package {package}")
        report = beneath(batch, batch / relative_name("/".join(tail)))
        need(report.is_file(), f"missing repair report {report}")
        yield package, source, report.parent


def current(row, reference):
    table = beneath(reference, reference / (row.agent + ".json"))
    rows = json.loads(table.read_bytes())
    match = unique((r for r in rows if r["component_name"] == row.component), "current component")
    return Signature(row.agent, row.component, match["position_vb"], match["blend_vb"],
                     match["texcoord_vb"], match["ib"], match["draw_vb"],
                     tuple(match["object_indexes"]))


def mapping(owner, reference):
    # Parse *only* the literal argument tuple. Do not import community code.
    table = beneath(reference, reference / (owner + ".py.txt"))
    code = table.read_text("utf-8-sig")
    found = []
    for node in ast.walk(ast.parse(code)):
        if not (isinstance(node, ast.Tuple) and len(node.elts) == 2 and
                isinstance(node.elts[0], ast.Name) and node.elts[0].id == "update_buffer_blend_indices"):
            continue
        _, source, target = ast.literal_eval(node.elts[1])
        need(len(source) == len(set(source)) == len(target), "ambiguous source joint table")
        found.append(dict(zip(source, target)))
    need(found and all(d == found[0] for d in found), f"inconsistent {owner} joint maps")
    return found[0]


@dataclass
class Section:
    name: str
    fields: dict
    commands: list

    def values(self, name):
        return self.fields.get(name, [])

    def value(self, name):
        return unique(set(self.values(name)), f"[{self.name}] {name}")


class Model:
    def __init__(self, path, source, root, created=None):
        self.items = []
        self.by_hash = defaultdict(list)
        self.by_name = defaultdict(list)
        self.source = source
        self.root = root
        self.created = created
        for line in path.read_text("utf-8-sig", errors="replace").splitlines():
            text = line.split(";", 1)[0].strip().lower()
            if text.startswith("[") and text.endswith("]"):
                item = Section(text[1:-1].strip(), defaultdict(list), [])
                self.items.append(item)
                self.by_name[item.name].append(item)
            elif self.items and text:
                self.items[-1].commands.append(text)
                if "=" not in text:
                    continue
                k, v = map(str.strip, text.split("=", 1))
                self.items[-1].fields[k].append(v)
        for item in self.items:
            if item.name.startswith("textureoverride") and len(item.values("hash")) == 1:
                self.by_hash[item.value("hash")].append(item)

    def hooks(self, key, field):
        return [s for s in self.by_hash.get(key, ()) if s.values(field)]

    # Resolve actual calls and branch conditions instead of assuming that
    # suffix ".1" describes preset 1. Some exporters permute resource numbers.
    @staticmethod
    def internal(value):
        return value.startswith("commandlist") and "\\" not in value and value != "commandlistskintexture"

    def reachable(self, section, stack=()):
        need(section.name not in stack and len(stack) < 10, "cyclic local command list")
        yield section
        for cmd in section.values("run"):
            if self.internal(cmd):
                yield from self.reachable(self.resource(cmd), (*stack, section.name))

    def skin_candidate(self, sig):
        for key in (sig.position, sig.blend):
            for item in self.by_hash.get(key, ()):
                if item.values("draw"):
                    return True
                if any(self.internal(cmd) and
                       any(s.values("draw") for s in self.by_name.get(cmd, ()))
                       for cmd in item.values("run")):
                    return True
        return False

    def selectors(self, sig, all_commands=False):
        identifiers = (sig.position, sig.blend, sig.uv, sig.index, sig.output)
        result = defaultdict(set)
        for key in identifiers:
            for hook in self.by_hash.get(key, ()):
                for body in self.reachable(hook):
                    if not all_commands and not (body.values("draw") or body.values("vb1") or body.values("ib")
                            or body.values("handling") or body.values("drawindexed")):
                        continue
                    for line in body.commands:
                        condition = re.fullmatch(r"(?:if|elif|else\s+if)\s+(\$\w+)\s*==\s*(\d+)", line)
                        if condition:
                            result[condition[1]].add(int(condition[2]))
        return dict(result)

    def evaluated(self, section, variables, stack=()):
        need(section.name not in stack and len(stack) < 10, "cyclic local command list")
        def condition(expr):
            hits = []
            for term in expr.split("||"):
                match = re.fullmatch(r"(draw_type|\$\w+)\s*==\s*(\d+)", term.strip())
                need(match and match[1] in variables, f"unresolved conditional {expr}")
                hits.append(variables[match[1]] == int(match[2]))
            return any(hits)
        active = True
        branches = []
        for line in section.commands:
            if line.startswith("if "):
                hit = condition(line[3:])
                branches.append((active, hit, False))
                active = active and hit
            elif line.startswith(("elif ", "else if ")) or line == "else":
                need(branches and not branches[-1][2], "unmatched alternate branch")
                parent, taken, _ = branches.pop()
                hit = line == "else" or condition(re.sub(r"^(?:elif|else\s+if)\s+", "", line))
                active = parent and hit and not taken
                branches.append((parent, taken or hit, line == "else"))
            elif line == "endif":
                need(branches, "unexpected endif")
                active = branches.pop()[0]
            elif active:
                need("=" in line, "unrecognized command")
                key, value = map(str.strip, line.split("=", 1))
                if key == "run" and self.internal(value):
                    yield from self.evaluated(self.resource(value), variables, (*stack, section.name))
                else:
                    if key == "run":
                        need(value in ("commandlistskintexture", r"commandlist\zzmi\settextures"),
                             f"unverified external command {value}")
                    yield key, value
        need(not branches, "unclosed conditional")

    def preset(self, sig, variable, value, modern, extra=None):
        projected = copy.copy(self)
        projected.by_hash = defaultdict(list)
        projected.routes = []
        for key in (sig.position, sig.blend, sig.uv, sig.index, sig.output):
            for hook in self.by_hash.get(key, ()):
                def run(draw_type):
                    args = {**(extra or {}), variable: value, "draw_type": draw_type}
                    commands = list(self.evaluated(hook, args))
                    route = []
                    for i, (field, argument) in enumerate(commands):
                        if field == r"resource\zzmi\normalmap":
                            match = re.fullmatch(r"ref\s+(resource[\w.]+)", argument)
                            need(match, "indirect normal map binding")
                            texture = self.data_path(self.resource(match[1]))
                            need(texture.is_file() and texture.stat().st_size, "missing or empty normal map binding")
                            need(commands[i + 1:i + 2] == [("run", r"commandlist\zzmi\settextures")],
                                 "normal map has no texture dispatch")
                            argument = "<local normal map>"
                        route.append((field, argument))
                    projected.routes.append((hook.name, draw_type, route))
                    return commands
                def applied(fields):
                    item = Section(hook.name, defaultdict(list), [])
                    for k, v in fields:
                        item.fields[k].append(v)
                    return item
                skin = key in (sig.position, sig.blend)
                commands = run(1 if skin else 2)
                result = applied(commands)
                if modern:
                    if not skin:
                        need(commands == run(4), "indexed pass 2/4 mismatch")
                    if key == sig.blend:
                        need(result.values("handling") == ["skip"] and len(result.values("draw")) == 1,
                             "preset must issue one skinning draw")
                        for draw_type in (2, 4):
                            route = applied(run(draw_type))
                            need(route.values("handling") == ["skip"] and
                                 not route.values("draw") and route.values("checktextureoverride") == ["ib"],
                                 "incorrect indexed dispatch")
                            need(route.value("vb2") == result.value("vb2"), "preset blend changed on indexed pass")
                            result.fields["vb1"].append(route.value("vb1"))
                    if key == sig.index and result.values("drawindexed"):
                        binding = [i for i,(k,v) in enumerate(commands) if k == "ib"]
                        indexed = [i for i,(k,v) in enumerate(commands) if k == "drawindexed"]
                        need(binding and min(indexed) > min(binding), "draw issued before binding its index stream")
                projected.by_hash[key].append(result)
        return projected

    def controls(self):
        return [(s.name, s.commands) for s in self.items
                if s.name == "present" or s.name.startswith("key") or s.name == "constants"]

    def resource(self, key):
        return unique(self.by_name.get(key, ()), key)

    def data(self, resource):
        return self.data_path(resource).read_bytes()

    def data_path(self, resource):
        name = relative_name(resource.value("filename").strip('"'))
        relative = self.source.parent.relative_to(self.root) / name
        if self.created is not None:
            extra = local_resource(self.created, relative)
            if extra.exists():
                return extra
        return local_resource(self.root, relative)

    def stream(self, name):
        item = self.resource(name)
        data = self.data(item)
        stride = int(item.value("stride"))
        need(0 < stride <= 128 and data and len(data) % stride == 0, "partial vertex row")
        return [data[i:i + stride] for i in range(0, len(data), stride)]

    def vertices(self, sig, modern):
        skin = unique(self.hooks(sig.position, "draw") + self.hooks(sig.blend, "draw"), "skin draw")
        uv = unique(self.hooks(sig.uv, "vb1"), "UV binding")
        if modern:
            need(skin.value("hash") == sig.blend, "still bound on Position")
            if skin.values("vb1"):
                need(skin.value("vb1") == uv.value("vb1"), "stale inline UV")
        pos, blend, tex = self.stream(skin.value("vb0")), self.stream(skin.value("vb2")), self.stream(uv.value("vb1"))
        need(len(pos) == len(blend) == len(tex), "unequal stream lengths")
        need(len(pos[0]) == 40 and len(blend[0]) == 32, "unexpected skin layout")
        if modern:
            limit = unique(self.hooks(sig.output, "override_vertex_count"), "output reservation")
            need(int(limit.value("override_vertex_count")) >= len(pos), "short output reservation")
            need(int(limit.value("override_byte_stride")) >= 40, "invalid output stride")
            draw = tuple(map(int, skin.value("draw").split(",")))
            need(draw == (len(pos), 0), "invalid vertex draw")
        return list(zip(pos, blend, tex))

    def hidden_part(self, sig, part, start, modern):
        # A null index binding can intentionally hide an optional mesh. A
        # missing/unreadable buffer, a skip by itself, or a zero-count draw
        # cannot establish this. Only recognize an unconditional static form.
        expected = {"hash": [sig.index], "match_first_index": [str(start)],
                    "run": ["commandlistskintexture"], "ib": ["null"]}
        hooks = self.by_hash[sig.index]
        broad = [s for s in hooks if not s.values("match_first_index")]
        need(len(hooks) == len(sig.starts) + len(broad) and len(sig.starts) > 1,
             "ambiguous hidden part")
        for s in hooks:
            if s is part or s in broad:
                continue
            # The visible companion must still draw its own real index buffer
            # exactly once under a skip, inherited only on the legacy route.
            need(s.values("handling") == (["skip"] if modern else []) and
                 s.values("drawindexed") == (["auto"] if modern else []) and
                 len(s.values("ib")) == 1 and s.values("ib") != ["null"] and
                 set(s.fields) <= {"hash", "handling", "match_first_index", "run", "ib",
                                   r"resource\zzmi\normalmap", "drawindexed"} and
                 s.values("run") in (["commandlistskintexture"],
                                     ["commandlistskintexture", r"commandlist\zzmi\settextures"]) and
                 len(s.commands) == sum(map(len, s.fields.values())),
                 "ambiguous visible part alongside null binding")
            if modern:
                keys = [c.split("=", 1)[0].strip() for c in s.commands]
                need(keys[-1:] == ["drawindexed"], "indexed draw must follow binding")
        if modern:
            expected["handling"] = ["skip"]
            need(not broad, "unscoped skip or draw on hidden part")
        else:
            parent = unique(broad, "inherited empty part hook")
            need(parent.fields == {"hash": [sig.index], "handling": ["skip"], "drawindexed": ["auto"]}
                 and len(parent.commands) == 3, "missing or conditional inherited skip")
            declared = self.resource(part.name.replace("textureoverride", "resource", 1) + "ib")
            need(declared.values("type") == ["buffer"] and
                 declared.values("format") in (["dxgi_format_r32_uint"], ["dxgi_format_r16_uint"]) and
                 len(declared.values("filename")) == 1 and not self.data(declared),
                 "unproven empty original IB")
        need(part.fields == expected and len(part.commands) == len(expected),
             "hidden part requires a direct static null binding with skip")

    def draws(self, sig, size, modern=False):
        hooks = self.by_hash.get(sig.index, ())
        shared = [d for section in hooks if not section.values("match_first_index")
                  for d in section.values("drawindexed")]
        groups = []
        for start in sig.starts:
            parts = [s for s in hooks if s.values("match_first_index") == [str(start)] and s.values("ib")]
            if not parts and len(sig.starts) > 1 and start == 31275 and sig.agent == "Belle":
                # The current extra part has no counterpart in the old file.
                need(not any(s.values("handling") == ["skip"] and not s.values("match_first_index")
                             for s in hooks), "new Belle detail suppressed")
                continue
            part = unique(parts, f"indexed part {start}")
            if "null" in part.values("ib"):
                self.hidden_part(sig, part, start, modern)
                groups.append([])
                continue
            ib = unique((self.resource(key) for key in part.values("ib")
                         if key in self.by_name and self.resource(key).values("filename")), f"IB {start}")
            fmt = ib.value("format").removeprefix("dxgi_format_")
            binary = self.data(ib)
            all_indices = [i[0] for i in struct.iter_unpack({"r16_uint": "<H", "r32_uint": "<I"}[fmt], binary)]
            output = []
            for value in shared + part.values("drawindexed"):
                count, first, base = (len(all_indices), 0, 0) if value == "auto" else map(int, value.split(","))
                need(count > 0 and not count % 3 and first >= 0 and first + count <= len(all_indices),
                     "draw range exceeds IB")
                output.extend(n + base for n in all_indices[first:first + count])
            need(output and min(output) >= 0 and max(output) < size, "out-of-range vertex index")
            groups.append(output)
        need(any(groups), "no rendered triangles")
        return groups


def expected_uv(owner, src):
    if owner == "Ellen":
        if len(src) == 36:
            rgba = struct.unpack_from("<4f", src)
            need(all(0 <= v <= 1 for v in rgba), "invalid float colors")
            return bytes(int(v * 255 + .5) for v in rgba) + src[16:]
        if len(src) == 24 and src[:16] == struct.pack("<4f", 1, 1, 1, 1) and not any(src[20:]):
            return b"\xff" * 4 + src[16:20] + bytes(16)
    width = 20 if owner == "Lycaon" else 24
    if len(src) == 12:
        src = src[:8] + bytes(8) + src[8:]
    need(0 <= width - len(src) <= 8, "unknown UV layout")
    return src.ljust(width, b"\x00")


def verify(before, after, old, target, table, row):
    vertices = before.vertices(old, False)
    old_skin = unique(before.hooks(old.position, "draw") + before.hooks(old.blend, "draw"), "original skin")
    row["original_draw"] = int(old_skin.value("draw").split(",")[0])
    groups = before.draws(old, len(vertices))
    updates, removed, expected, zero = 0, set(), {}, set()
    for i, (pos, blend, uv) in enumerate(vertices):
        weights = struct.unpack_from("<4f", blend)
        joints = struct.unpack_from("<4I", blend, 16)
        need(all(0 <= x <= 1 for x in weights), "nonfinite/invalid original weights")
        if not any(weights):
            zero.add(i)
        mapped = [table.get(j, j) if w else j for j, w in zip(joints, weights)]
        if any(j == 669 and w for j, w in zip(mapped, weights)):
            need(all(j == 669 or not w for j, w in zip(mapped, weights)), "mixed live and deleted weights")
            need(abs(sum(weights) - 1.0) < .001, "unexpected retired weight sum")
            removed.add(i)
            continue
        updates += sum(x != y for x, y in zip(mapped, joints))
        expected[i] = (pos, blend[:16] + struct.pack("<4I", *mapped), expected_uv(old.agent, uv))
    survivors = []
    dropped = 0
    for indices in groups:
        valid = []
        for n in range(0, len(indices), 3):
            tri = indices[n:n+3]
            count = sum(x in removed for x in tri)
            need(count in (0, 3), "triangle overlaps a deleted joint")
            if count:
                dropped += 1
            else:
                valid.extend(tri)
        survivors.append(valid)
    if removed:
        need(old.agent == "Lycaon" and len(vertices) == 8980 and len(removed) == 601 and
             dropped == 776 and len(survivors[0]) == 33660, "unrecognized retired geometry")
    row.update(in_vertices=len(vertices), out_vertices=len(expected), weighted_refs=updates,
               retired_vertices=len(removed), retired_triangles=dropped,
               retained_triangles=sum(map(len, survivors)) // 3)
    if zero:
        affected = Counter(sum(k in zero for k in g[n:n+3])
                           for g in survivors for n in range(0, len(g), 3))
        referenced = {k for g in survivors for k in g if k in zero}
        row.update(zero_weight_vertices=len(zero), zero_weight_referenced=len(referenced),
                   fully_unweighted_triangles=affected[3], mixed_weight_triangles=affected[1] + affected[2])
        if referenced:
            row["warning"] = f"{len(referenced)} referenced vertices already lack skin weights"
    if not after.hooks(target.blend, "draw"):
        old_skin = before.vertices(old, False)
        same = after.vertices(old, False)
        need(old_skin == same, "modified streams without a current draw")
        need(after.draws(old, len(vertices)) == groups, "old IB changed without new binding")
        row["status"] = "untouched"
        return
    actual = after.vertices(target, True)
    row["repaired_draw"] = len(actual)
    new_groups = after.draws(target, len(actual), True)
    need(len(new_groups) == len(survivors), "indexed group count changed")
    need(list(map(bool, groups)) == list(map(bool, new_groups)), "visible or hidden parts changed")
    need(len(actual) == len(expected), "unexpected number of output vertices")
    # Compare complete vertex tuples, so the four streams cannot drift apart.
    # Reordering is allowed if the same corners are used by every triangle.
    if Counter(actual) != Counter(expected.values()):
        for slot, label in enumerate(("position", "weighted joints", "UV")):
            if Counter(v[slot] for v in actual) != Counter(v[slot] for v in expected.values()):
                raise ValueError(f"{label} bytes disagree with independent conversion")
        raise ValueError("streams no longer describe the same vertices")
    for old_group, new_group in zip(survivors, new_groups):
        need(len(old_group) == len(new_group), "different surviving index count")
        need(all(expected[i] == actual[j] for i, j in zip(old_group, new_group)),
             "triangle order, winding or referenced vertex changed")
    if not all(groups):
        row["hidden_parts"] = [{"from": old.starts[i], "to": target.starts[i]}
                               for i, g in enumerate(groups) if not g]
    row["status"] = "verified"


MAX_SELECTORS = 4
MAX_COMBINATIONS = 128


def control_values(model, name, stack=()):
    """Bound discrete state from constants, cycle keys and simple Present copies."""
    need(name not in stack and len(stack) < 8, f"cyclic control source {name}")
    defaults, cycles, copies = [], [], set()
    assignment = re.compile(r"((?:(?:global|persist|post|pre)\s+)*)" +
                            re.escape(name) + r"\s*=(?!=)\s*(.+)")
    possible_write = re.compile(r"(?:(?:global|persist|post|pre)\s+)*" + re.escape(name) + r"\b")
    for body in model.items:
        for line in body.commands:
            match = assignment.fullmatch(line)
            if not match:
                need(not possible_write.match(line), f"unsupported assignment to {name}")
                continue
            prefix, rhs = match.groups()
            if body.name == "constants" and prefix in ("global ", "global persist "):
                need(rhs.isdecimal(), f"dynamic initial value for {name}")
                defaults.append(int(rhs))
            elif body.name.startswith("key") and not prefix and body.values("type") == ["cycle"]:
                need(re.fullmatch(r"\d+(?:\s*,\s*\d+)*", rhs), f"dynamic cycle for {name}")
                cycles.append({int(x) for x in rhs.split(",")})
            elif body.name == "present" and not prefix and re.fullmatch(r"\$\w+", rhs):
                copies.add(rhs)
            else:
                raise ValueError(f"unresolved assignment to {name} in [{body.name}]")
    need(len(copies) <= MAX_SELECTORS, f"too many control sources for {name}")
    need(len(defaults) == 1 and len(cycles) == 1, f"ambiguous initial value or cycle for {name}")
    values = cycles[0].union(defaults)
    for source in sorted(copies):
        values.update(control_values(model, source, (*stack, name)))
    return values


def branch_plans(before, after, sig, target):
    geometry = before.selectors(sig)
    if not geometry:
        return [(None, None, [{}])], False
    need(len(geometry) == 1, "multiple independent geometry controls")
    need(before.controls() == after.controls(), "key, default or Present changed")
    modern = bool(after.by_hash.get(target.blend))
    active = target if modern else sig
    need(geometry == after.selectors(active), "geometry preset choices changed")
    primary, choices = next(iter(geometry.items()))
    domains = {}
    for model, signature in ((before, sig), (after, active)):
        for name, values in model.selectors(signature, all_commands=True).items():
            need(name not in domains or domains[name] == values, f"selector choices changed for {name}")
            domains[name] = values
    need(len(domains) <= MAX_SELECTORS, "too many preset selectors")
    combinations = 1
    for name, values in domains.items():
        need(len(values) >= 2, f"unknown preset set for {name}")
        combinations *= len(values)
        need(combinations <= MAX_COMBINATIONS, "too many preset combinations")
        need(all(control_values(model, name) == values for model in (before, after)),
             f"unproven selector coverage for {name}")
    need(domains.get(primary) == choices, "inconsistent geometry selector")
    other = sorted(set(domains) - {primary})
    variants = [dict(zip(other, values))
                for values in product(*(sorted(domains[name]) for name in other))]
    return [(primary, choice, variants) for choice in sorted(choices)], modern


def verify_presets(before, after, sig, target, table, row, primary, value, variants, modern):
    """Check all orthogonal controls but count each geometry preset only once."""
    if not primary:
        verify(before, after, sig, target, table, row)
        return
    row.update(selector=primary, preset=value)
    evidence = None
    routes = None
    for extra in variants:
        try:
            original = before.preset(sig, primary, value, False, extra)
            repaired = after.preset(target if modern else sig, primary, value, modern, extra)
            current_routes = original.routes, repaired.routes
            need(routes is None or routes == current_routes, "secondary selector changes draw routing")
            checked = {}
            verify(original, repaired, sig, target, table, checked)
            need(evidence is None or evidence == checked, "secondary selector changes geometry")
            evidence, routes = checked, current_routes
        except (ValueError, KeyError, OSError, struct.error) as error:
            if extra:
                assignment = ", ".join(f"{key}={choice}" for key, choice in extra.items())
                raise ValueError(f"{assignment}: {error}") from error
            raise
    need(evidence is not None, "no preset combinations")
    row.update(evidence)
    if len(variants) > 1:
        row["verified_combinations" if row["status"] == "verified" else "checked_combinations"] = variants


def validate_retirement(before, after, prior, sig, now):
    """Distinguish a missing, competing INI from a second working mesh.

    A retired declaration is never a successful binary conversion. Accept this
    classification only with separate proof of the same original resource names,
    absent streams and index data, and a verified surviving sibling INI.
    """
    skin = unique(before.hooks(sig.position, "draw"), "original competing draw")
    uv = unique(before.hooks(sig.uv, "vb1"), "original competing UV")
    candidate = unique(prior.hooks(sig.position, "draw"), "surviving draw")
    sibling_uv = unique(prior.hooks(sig.uv, "vb1"), "surviving UV")
    need(skin.value("draw").replace(" ", "") == candidate.value("draw").replace(" ", ""),
         "retired sibling draw count differs")
    for item, owner, key in ((skin, candidate, "vb0"), (skin, candidate, "vb2"), (uv, sibling_uv, "vb1")):
        name = item.value(key)
        need(name == owner.value(key) and name not in before.by_name, "separate resource in retired draw")
        need(prior.data(prior.resource(name)), "surviving sibling has no source bytes")
    parts = before.hooks(sig.index, "ib")
    need(len(parts) == len(sig.starts), "unexpected number of retired draws")
    for part in parts:
        res = before.resource(part.value("ib"))
        ib = relative_name(res.value("filename").strip('"'))
        need(not local_resource(before.source.parent, ib).exists(), "retired draw has its own IB")
    for key in (sig.position, sig.uv, sig.blend, sig.index, sig.output,
                now.position, now.uv, now.blend, now.index, now.output):
        need(not after.by_hash.get(key), "competing draw still active")


def scan(tag, lab, samples, reference):
    rows = []
    maps = {agent: mapping(agent, reference) for agent in dict.fromkeys(s.agent for s in HISTORICAL)}
    current_sigs = {s: current(s, reference) for s in HISTORICAL}
    for package, source, history in batch_entries(lab, tag, samples):
        attempts = []
        for f in source.rglob("*"):
            if f.suffix.lower() != ".ini" or not f.is_file():
                continue
            rel = beneath(source, f).relative_to(source)
            if any(name.lower().startswith("disabled") for name in rel.parts):
                continue
            b = beneath(history, history / "before" / rel)
            a = beneath(history, history / "after" / rel)
            if b.is_file() or a.is_file():
                need(b.is_file() and b.read_bytes() == f.read_bytes(), "backup did not match original package")
                need(a.is_file(), "after snapshot missing")
            before = Model(f, f, source)
            for sig in HISTORICAL:
                target = current_sigs[sig]
                if not ({sig.position, sig.uv, sig.index} <= before.by_hash.keys() and before.skin_candidate(sig)):
                    continue
                if sig.uv == target.uv and sig.blend not in before.by_hash:
                    continue
                base = {"package": package, "ini": rel.as_posix(), "agent": sig.agent, "part": sig.component}
                after = Model(a if a.is_file() else f, f, source, beneath(history, history / "created"))
                try:
                    plans, modern = branch_plans(before, after, sig, target)
                except (ValueError, KeyError) as error:
                    rows.append(dict(base, status="failed", reason=str(error)))
                    continue
                for variable, value, variants in plans:
                    row = base.copy()
                    try:
                        verify_presets(before, after, sig, target, maps[sig.agent], row,
                                       variable, value, variants, modern)
                    except (ValueError, KeyError, OSError, struct.error) as error:
                        row.update(status="failed", reason=str(error))
                    attempts.append((sig, row, before, after))
                    rows.append(row)
        for sig, row, before, after in attempts:
            if row["status"] != "failed" or "selector" in row:
                continue
            survivors = [(r, b) for s, r, b, _ in attempts if s == sig and r["status"] == "verified" and
                         "selector" not in r and b.source.parent == before.source.parent]
            if len(survivors) != 1:
                continue
            sibling, prior = survivors[0]
            try:
                validate_retirement(before, after, prior, sig, current_sigs[sig])
            except (ValueError, KeyError, OSError, struct.error):
                continue
            row.update(status="retired_duplicate", sibling=sibling["ini"], original_error=row["reason"],
                       reason="No local streams or IB, obsolete hooks removed and sibling verified separately")
    return rows


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tag", help="batch name without the .tsv suffix")
    parser.add_argument("--src", type=Path, default=WORKSPACE_SRC,
                        help="workspace src directory used to locate defaults beside it")
    parser.add_argument("--lab", type=Path, help="batch root (default <workspace>/target/research)")
    parser.add_argument("--reference", type=Path,
                        help="JSON and .py.txt folder (default <workspace>/target/repair-lab/data)")
    parser.add_argument("--samples", type=Path, help="unmodified package root (default <lab>/GB/samples)")
    parser.add_argument("--json", action="store_true", help="print the complete evidence as JSON")
    parser.add_argument("--require-all", action="store_true", help="fail on untouched or retired cases too")
    args = parser.parse_args(argv)
    workspace = args.src.resolve().parent
    lab = (args.lab or workspace / "target/research").resolve()
    reference = (args.reference or workspace / "target/repair-lab/data").resolve()
    samples = (args.samples or lab / "GB/samples").resolve()
    try:
        rows = scan(args.tag, lab, samples, reference)
    except (OSError, ValueError, KeyError, TypeError, SyntaxError) as error:
        parser.error(str(error))
    ok = [r for r in rows if r["status"] == "verified"]
    summary = {"tag": args.tag, "status": dict(Counter(r["status"] for r in rows)),
               "verified_packages": len(set(r["package"] for r in ok)),
               "verified_cases": len(ok)}
    for field in ("weighted_refs", "in_vertices", "out_vertices", "retired_vertices", "retired_triangles",
                  "retained_triangles"):
        summary[field] = sum(r[field] for r in ok)
    summary["verified_hidden_parts"] = sum(len(r.get("hidden_parts", ())) for r in ok)
    summary["zero_weight_cases"] = sum(bool(r.get("zero_weight_referenced")) for r in rows)
    summary["zero_weight_referenced"] = sum(r.get("zero_weight_referenced", 0) for r in rows)
    if args.json:
        print(json.dumps({"summary": summary, "rows": rows}, indent=2))
    else:
        for r in rows:
            preset = f'{r["selector"]}={r["preset"]}' if "selector" in r else ""
            fields = [r["status"], r["package"], r["agent"]]
            if preset:
                fields.append(preset)
            fields.append(r.get("weighted_refs", "-"))
            if "verified_combinations" in r:
                fields.append(f'{len(r["verified_combinations"])} combinations checked')
            if "hidden_parts" in r:
                fields.append(f'{len(r["hidden_parts"])} hidden part(s) preserved')
            print(*fields, r.get("reason", ""), r.get("warning", ""))
        print(summary)
    return 1 if not rows or any(r["status"] == "failed" for r in rows) or (args.require_all and len(ok) != len(rows)) else 0


if __name__ == "__main__":
    sys.exit(main())
