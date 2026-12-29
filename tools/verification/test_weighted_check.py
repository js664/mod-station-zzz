"""Synthetic tests for the read-only joint verifier. No game files required."""

import contextlib
import io
import json
from pathlib import Path
import struct
import tempfile
import unittest
from unittest import mock

import weighted_check as checked


OLD = next(sig for sig in checked.HISTORICAL if sig.agent == "Grace")
NEW = checked.Signature("Grace", "Body", "11111111", "22222222", "33333333",
                        "44444444", "55555555", (0, 42927))


def ini(modern):
    """One drawn triangle pair plus one deliberately hidden legacy part."""
    sig = NEW if modern else OLD
    if modern:
        skin = f"""[TextureOverrideGraceBodyBlend]
hash = {sig.blend}
handling = skip
vb0 = ResourceP
vb2 = ResourceB
draw = 4, 0
[TextureOverrideGraceBodyVertexLimitRaise]
hash = {sig.output}
override_byte_stride = 40
override_vertex_count = 4"""
        broad, local, draw = "", "handling = skip", "drawindexed = auto"
    else:
        skin = f"""[TextureOverrideGraceBodyPosition]
hash = {sig.position}
vb0 = ResourceP
vb2 = ResourceB
draw = 4, 0"""
        broad = f"""[TextureOverrideGraceBodyIB]
hash = {sig.index}
handling = skip
drawindexed = auto"""
        local, draw = "", ""
    text = fr"""{skin}
[TextureOverrideGraceBodyTexcoord]
hash = {sig.uv}
vb1 = ResourceU
{broad}
[TextureOverrideGraceBodyA]
hash = {sig.index}
{local}
match_first_index = 0
run = CommandListSkinTexture
ib = ResourceGraceBodyAIB
{draw}
[TextureOverrideGraceBodyB]
hash = {sig.index}
{local}
match_first_index = {sig.starts[1]}
run = CommandListSkinTexture
ib = null
[ResourceGraceBodyAIB]
type = Buffer
format = DXGI_FORMAT_R16_UINT
filename = Mesh\A.ib
[ResourceP]
stride = 40
filename = Mesh\P.buf
[ResourceU]
stride = 24
filename = Mesh\U.buf
[ResourceB]
stride = 32
filename = Mesh\{"new" if modern else "old"}.buf
"""
    if not modern:
        text += r"""[ResourceGraceBodyBIB]
type = Buffer
format = DXGI_FORMAT_R32_UINT
filename = Mesh\B.ib
"""
    return text


def blend(joint):
    # The second slot has zero weight. Its joint ID must be preserved too.
    return (struct.pack("<4f4I", 1, 0, 0, 0, joint, 2, 0, 0) +
            struct.pack("<4f4I", 0, 0, 0, 0, 2, 0, 0, 0) * 3)


class Weights(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.workspace = Path(temp.name)
        self.lab = self.workspace / "target/research"
        self.ref = self.workspace / "target/repair-lab/data"
        self.ref.mkdir(parents=True)
        for sig in checked.HISTORICAL:
            metadata = dict(component_name=sig.component, position_vb=NEW.position,
                            blend_vb=NEW.blend, texcoord_vb=NEW.uv, ib=NEW.index,
                            draw_vb=NEW.output, object_indexes=NEW.starts)
            (self.ref / f"{sig.agent}.json").write_text(json.dumps([metadata]), "utf8")
            (self.ref / f"{sig.agent}.py.txt").write_text(
                "raise RuntimeError('must never be run')\n"
                "ops = [(update_buffer_blend_indices, ('fixture', [2], [7]))]\n", "utf8")
        self.samples = self.lab / "GB/samples"
        self.original = self.samples / "Grace/example"
        self.mesh = self.original / "Mesh"
        self.mesh.mkdir(parents=True)
        self.ini = self.original / "Test.INI"
        self.ini.write_text(ini(False), "utf8")
        (self.mesh / "P.buf").write_bytes(b"".join(struct.pack("<10f", i, *([0] * 9)) for i in range(4)))
        (self.mesh / "U.buf").write_bytes(bytes(range(96)))
        (self.mesh / "old.buf").write_bytes(blend(2))
        (self.mesh / "A.ib").write_bytes(struct.pack("<6H", 0, 1, 2, 1, 2, 3))
        (self.mesh / "B.ib").write_bytes(b"")
        self.run = self.lab / "unit/Repairs/Grace/mod-example/1"
        for folder in ("before", "after", "created/Mesh"):
            (self.run / folder).mkdir(parents=True)
        (self.run / "report.txt").write_text("synthetic run", "utf8")
        (self.run / "before/Test.INI").write_bytes(self.ini.read_bytes())
        self.after = self.run / "after/Test.INI"
        self.after.write_text(ini(True), "utf8")
        self.generated = self.run / "created/Mesh/new.buf"
        self.generated.write_bytes(blend(7))
        self.manifest = self.lab / "unit.tsv"
        self.manifest.write_text("Grace\\DISABLED_example\tDone\t"
                                 "D:\\moved\\old-tag\\Repairs\\Grace\\mod-example\\1\\report.txt\n", "utf8")

    def verify(self):
        before = checked.Model(self.ini, self.ini, self.original)
        after = checked.Model(self.after, self.ini, self.original, self.run / "created")
        row = {}
        checked.verify(before, after, OLD, NEW, {2: 7}, row)
        return row

    def cli(self, *args):
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            status = checked.main(["unit", "--json", *map(str, args)])
        return status, json.loads(buf.getvalue())

    def test_relocated_report_paths_and_workspace_defaults(self):
        first = self.cli("--src", self.workspace / "src", "--require-all")
        explicit = self.cli("--lab", self.lab, "--samples", self.samples,
                            "--reference", self.ref, "--require-all")
        self.assertEqual(first, explicit)
        status, evidence = first
        self.assertEqual(status, 0)
        row, = evidence["rows"]
        self.assertEqual(row["status"], "verified")
        self.assertEqual(row["weighted_refs"], 1)
        self.assertEqual(row["hidden_parts"], [{"from": 42885, "to": 42927}])
        self.assertEqual(row["zero_weight_referenced"], 3)
        self.assertEqual(row["mixed_weight_triangles"], 1)
        self.assertEqual(row["fully_unweighted_triangles"], 1)
        self.assertEqual(evidence["summary"]["zero_weight_cases"], 1)

    def test_changes_to_zero_weight_rows_or_joint_slots_fail(self):
        for byte in (0, 16, 20, 32, 48):
            with self.subTest(byte=byte):
                data = bytearray(blend(7))
                data[byte] ^= 1
                self.generated.write_bytes(data)
                with self.assertRaisesRegex(ValueError, "weighted joints"):
                    self.verify()

    def test_unchanged_does_not_count_as_verified(self):
        self.after.write_bytes(self.ini.read_bytes())
        code, result = self.cli("--src", self.workspace / "src")
        self.assertEqual(code, 0)
        self.assertEqual(result["summary"]["status"], {"untouched": 1})
        self.assertEqual(result["summary"]["verified_cases"], 0)
        self.assertEqual(self.cli("--src", self.workspace / "src", "--require-all")[0], 1)

    def test_unrelated_rows_do_not_count_as_success(self):
        for f in (self.ini, self.after, self.run / "before/Test.INI"):
            f.write_text("[Constants]\n", "utf8")
        code, result = self.cli("--src", self.workspace / "src")
        self.assertEqual((code, result["rows"]), (1, []))

    def test_zero_weight_does_not_authorize_omitting_triangles(self):
        generated_ib = self.generated.with_name("A.ib")
        for indices in [(0, 1, 2), (0, 2, 1, 1, 2, 3), (0, 1, 2, 1, 2, 4)]:
            with self.subTest(indices=indices):
                generated_ib.write_bytes(struct.pack(f"<{len(indices)}H", *indices))
                with self.assertRaises(ValueError):
                    self.verify()

    def test_visible_companion_and_hidden_part_must_both_survive(self):
        for unknown in (
            ini(True).replace("42927", "42885"),
            ini(True).replace("ib = null", "ib = ResourceGraceBodyAIB\ndrawindexed = auto"),
            ini(True).replace("ib = null", "ib = null\ndrawindexed = auto"),
            ini(True).replace("ib = ResourceGraceBodyAIB", "ib = null"),
            ini(True).replace("handling = skip\nmatch_first_index = 0", "match_first_index = 0"),
            ini(True).replace("handling = skip\nmatch_first_index = 42927", "match_first_index = 42927"),
            ini(True).replace("ib = ResourceGraceBodyAIB\ndrawindexed = auto",
                              "drawindexed = auto\nib = ResourceGraceBodyAIB"),
        ):
            with self.subTest(ini=unknown):
                self.assertNotEqual(unknown, ini(True))
                self.after.write_text(unknown, "utf8")
                with self.assertRaises(ValueError):
                    self.verify()

    def test_original_hidden_part_requires_a_real_empty_ib(self):
        ib = self.mesh / "B.ib"
        ib.write_bytes(bytes(12))
        with self.assertRaisesRegex(ValueError, "unproven empty original IB"):
            self.verify()
        ib.unlink()
        with self.assertRaises(FileNotFoundError):
            self.verify()

    def test_generated_position_or_uv_damage_fails(self):
        for name in ("U.buf", "P.buf"):
            with self.subTest(name=name):
                output = self.generated.with_name(name)
                changed = bytearray((self.mesh / name).read_bytes())
                changed[-1] ^= 1
                output.write_bytes(changed)
                with self.assertRaisesRegex(ValueError, "bytes disagree"):
                    self.verify()
                output.unlink()

    def test_reject_unsafe_paths_and_mismatched_backup(self):
        for bad in ("..\\outside", "/absolute", "C:\\abc", "C:foo", "a:stream", "\\\\host\\x"):
            with self.subTest(path=bad), self.assertRaises(ValueError):
                checked.relative_name(bad)
        with self.assertRaisesRegex(ValueError, "simple batch tag"):
            list(checked.batch_entries(self.lab, "../unit", self.samples))
        (self.run / "before/Test.INI").write_text("different", "utf8")
        with self.assertRaisesRegex(ValueError, "backup did not match"):
            checked.scan("unit", self.lab, self.samples, self.ref)
        text = self.manifest.read_text("utf8").replace("mod-example", "mod-other")
        self.manifest.write_text(text, "utf8")
        with self.assertRaisesRegex(ValueError, "report does not match"):
            list(checked.batch_entries(self.lab, "unit", self.samples))

    def test_ambiguous_or_executable_joint_map_is_rejected(self):
        raw = self.ref / "Grace.py.txt"
        for body in ("[2, 2], [4, 5]", "[2], calculate_joints()"):
            with self.subTest(body=body):
                raw.write_text(f"ops = [(update_buffer_blend_indices, ('x', {body}))]\n", "utf8")
                with self.assertRaises(ValueError):
                    checked.mapping("Grace", self.ref)

    def merged(self):
        old = checked.Signature("Belle", "Body", OLD.position, OLD.blend, OLD.uv, OLD.index,
                                OLD.output, (0,))
        new = checked.Signature("Belle", "Body", NEW.position, NEW.blend, NEW.uv, NEW.index,
                                NEW.output, (0,))
        controls = """[Constants]
global persist $style = 0
global persist $colour = 0
[KeySelect]
type = cycle
$style = 0,1
[KeyColour]
type = cycle
$colour = 0,1
"""
        for modern, sig, file in [(False, old, self.ini), (True, new, self.after)]:
            commands = """handling = skip
vb0 = ResourceP
vb2 = ResourceB
draw = 4, 0"""
            if modern:
                commands = """handling = skip
if draw_type == 2 || draw_type == 4
vb1 = ResourceU
vb2 = ResourceB
checktextureoverride = ib
elif draw_type == 1
vb0 = ResourceP
vb2 = ResourceB
draw = 4, 0
endif"""
            text = controls + f"""[TextureOverrideSkin]
hash = {sig.blend if modern else sig.position}
run = CommandListSkin
[CommandListSkin]
if $style == 0
{commands}
else if $style == 1
{commands}
endif
[TextureOverrideUV]
hash = {sig.uv}
vb1 = ResourceU
[TextureOverrideReservation]
hash = {sig.output}
override_byte_stride = 40
override_vertex_count = 4
[TextureOverrideA]
hash = {sig.index}
match_first_index = 0
handling = skip
ib = ResourceGraceBodyAIB
{"run = CommandListNormal" if modern else ""}
drawindexed = auto
"""
            if modern:
                text += r"""[CommandListNormal]
if $colour == 0
Resource\ZZMI\NormalMap = ref ResourceN.0
run = CommandList\ZZMI\SetTextures
else if $colour == 1
Resource\ZZMI\NormalMap = ref ResourceN.1
run = CommandList\ZZMI\SetTextures
endif
[ResourceN.0]
filename = Mesh\Zero.dds
[ResourceN.1]
filename = Mesh\One.dds
"""
            text += ini(modern)[ini(modern).index("[ResourceGraceBodyAIB]"):]
            file.write_text(text, "utf8")
        for stem in ("Zero", "One"):
            (self.mesh / (stem + ".dds")).write_bytes(b"DDS " + bytes(124))
        before = checked.Model(self.ini, self.ini, self.original)
        after = checked.Model(self.after, self.ini, self.original, self.run / "created")
        return before, after, old, new

    def test_all_secondary_values_are_verified_without_inflating_geometry(self):
        job = self.merged()
        plans, modern = checked.branch_plans(*job)
        self.assertEqual(len(plans), 2)
        rows = []
        for plan in plans:
            row = {}
            checked.verify_presets(*job, {2: 7}, row, *plan, modern)
            self.assertEqual(row["verified_combinations"], [{"$colour": 0}, {"$colour": 1}])
            self.assertEqual(row["status"], "verified")
            rows.append(row)
        self.assertEqual(sum(r["retained_triangles"] for r in rows), 4)
        self.assertEqual(sum(r["weighted_refs"] for r in rows), 2)

    def test_corruption_in_secondary_branch_fails_whole_geometry_case(self):
        for broken in ("lost texture", "changed command", "lost dispatch"):
            with self.subTest(broken=broken):
                job = self.merged()
                plans, modern = checked.branch_plans(*job)
                after = job[1]
                if broken == "lost texture":
                    (self.mesh / "One.dds").unlink()
                elif broken == "changed command":
                    after.resource("commandlistnormal").commands.insert(-1, "vb1 = resourceother")
                else:
                    after.resource("commandlistnormal").commands.pop(-2)
                row = {}
                with self.assertRaisesRegex(ValueError, r"\$colour=1"):
                    checked.verify_presets(*job, {2: 7}, row, *plans[0], modern)
                self.assertNotIn("weighted_refs", row)
                self.assertNotIn("verified_combinations", row)

    def test_ambiguous_cycles_and_dynamic_writes_are_rejected(self):
        for edit in ("$colour = 0,1,2", "$colour = 0,$other", "$colour = 0,1\n$colour = 0,1"):
            with self.subTest(edit=edit):
                job = self.merged()
                for model in job[:2]:
                    commands = model.resource("keycolour").commands
                    commands[1:] = edit.splitlines()
                with self.assertRaises(ValueError):
                    checked.branch_plans(*job)
        job = self.merged()
        job[1].resource("commandlistnormal").commands.append("$colour = 2")
        with self.assertRaisesRegex(ValueError, "unresolved assignment"):
            checked.branch_plans(*job)

    def test_sparse_present_copies_and_recursive_inputs(self):
        before, _, _, _ = self.merged()
        before.items.extend([
            checked.Section("constants", {}, ["global persist $crown = 0"]),
            checked.Section("keycrown", {"type": ["cycle"]}, ["$crown = 2,3"]),
            checked.Section("present", {}, ["$style = $crown"]),
        ])
        self.assertEqual(checked.control_values(before, "$style"), {0, 1, 2, 3})
        before.items[-1].commands.append("$crown = $style")
        with self.assertRaisesRegex(ValueError, "cyclic control source"):
            checked.control_values(before, "$style")

    def test_three_controls_make_a_complete_cartesian_product(self):
        job = self.merged()
        for model in job[:2]:
            model.items.extend([
                checked.Section("constants", {}, ["global persist $lighting = 2"]),
                checked.Section("keylighting", {"type": ["cycle"]}, ["$lighting = 2,7"]),
            ])
        job[1].resource("commandlistnormal").commands.extend(
            ["if $lighting == 2", "else if $lighting == 7", "endif"])
        plans, _ = checked.branch_plans(*job)
        self.assertEqual(len(plans), 2)
        for _, _, variants in plans:
            self.assertEqual(variants, [{"$colour": c, "$lighting": l} for c in (0, 1) for l in (2, 7)])

    def test_selector_bounds_fail_before_enumeration(self):
        job = self.merged()
        for limit, bound in (("MAX_SELECTORS", 1), ("MAX_COMBINATIONS", 3)):
            with self.subTest(limit=limit), mock.patch.object(checked, limit, bound):
                with self.assertRaisesRegex(ValueError, "too many preset"):
                    checked.branch_plans(*job)

    def test_merged_selector_resolves_actual_nested_calls(self):
        self.ini.write_text("""[TextureOverrideTest]
hash = 11111111
run = CommandListA
[CommandListA]
if $style == 0
    run = CommandListB
else if $style == 1
    vb0 = ResourceP.0
endif
[CommandListB]
vb0 = ResourceP.1
""", "utf8")
        source = checked.Model(self.ini, self.ini, self.original)
        for selector, expected in ((0, "resourcep.1"), (1, "resourcep.0")):
            preset = source.preset(NEW, "$style", selector, False)
            self.assertEqual(preset.hooks(NEW.position, "vb0")[0].value("vb0"), expected)
        with self.assertRaisesRegex(ValueError, "unresolved conditional"):
            source.preset(NEW, "$different", 0, False)


if __name__ == "__main__":
    unittest.main()
