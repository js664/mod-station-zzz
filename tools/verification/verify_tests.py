"""Tiny synthetic controls for the independent offline auditor. No game assets."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import numpy as np

from verify_draws import (
    SRC, condition, distinct_ranges, fallback_evidence, inspect, manifest, parse, save, snapshot, static_ops,
)

INI = """[TextureOverrideHairBlend]
hash = 313933a0
handling = skip
run = CommandListSkin
[CommandListSkin]
if DRAW_TYPE == 2 || DRAW_TYPE == 4
    vb1 = ResourceUV
    vb2 = ResourceB
    checktextureoverride = ib
elif DRAW_TYPE == 1
    vb0 = ResourceP
    vb2 = ResourceB
    draw = 3, 0
endif
[TextureOverrideHairTexcoord]
hash = 496a781d
vb1 = ResourceUV
[TextureOverrideHairVertexLimitRaise]
hash = 91ffb01c
override_vertex_count = 3
override_byte_stride = 40
[TextureOverrideHairA]
hash = 5c0240db
match_first_index = 0
handling = skip
ib = ResourceI
drawindexed = 3, 0, 0
[ResourceP]
stride = 40
filename = p.buf
[ResourceB]
stride = 32
filename = b.buf
[ResourceUV]
stride = 20
filename = t.buf
[ResourceI]
format = DXGI_FORMAT_R16_UINT
filename = i.ib
"""


TRANSFER = """[TextureOverrideHairBlend]
hash=d88fa0aa
handling=skip
vb2=ResourceB
if draw_type == 1
vb0=ResourceP
draw=3,0
ResourceVirtual = ref so0
endif
[ResourceVirtual]
type=Buffer
stride=40
[TextureOverrideHairUV]
hash=22a08e39
vb1=ResourceUV
[TextureOverrideHairVertexLimitRaise]
hash=bd669b85
override_vertex_count=3
override_byte_stride=40
[TextureOverrideHairIB]
hash=542b8aa9
handling=skip
drawindexed=
[TextureOverrideHairA]
hash=542b8aa9
match_first_index=0
ib=ResourceI
[TextureOverrideBodyBlend]
hash=da216bb6
handling=skip
vb2=ResourceBodyBlend
if draw_type == 1
vb0=ResourceBodyPosition
draw=3,0
endif
[TextureOverrideBodyTexcoord]
hash=e1ae7f38
vb1=ResourceBodyUV
[TextureOverrideBodyVertexLimitRaise]
hash=84ed822e
override_vertex_count=3
override_byte_stride=40
[TextureOverrideBodyIB]
hash=8899e0fd
handling=skip
drawindexed=auto
[TextureOverrideBodyA]
hash=8899e0fd
match_first_index=0
ib=ResourceBodyI
drawindexed=auto
ib=ResourceI
vb0=ResourceVirtual
vb1=ResourceUV
vb2=ResourceB
vb3=ResourceVirtual
[ResourceBodyPosition]
stride=40
filename=p.buf
[ResourceBodyBlend]
stride=32
filename=b.buf
[ResourceBodyUV]
stride=20
filename=t.buf
[ResourceBodyI]
format=r16_uint
filename=i.ib
[ResourceP]
stride=40
filename=p.buf
[ResourceB]
stride=32
filename=b.buf
[ResourceUV]
stride=20
filename=t.buf
[ResourceI]
format=r16_uint
filename=i.ib
"""


class Geometry(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix="verify_test_")
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.pkg = self.root / "sample"
        self.pkg.mkdir()
        self.hist = self.root / "snapshots"
        self.p = np.zeros((3, 10), dtype="<f4")
        self.p[1, 0] = 1
        self.p[2, 1] = 1
        self.p.tofile(self.pkg / "p.buf")
        (self.pkg / "t.buf").write_bytes(bytes(60))
        (self.pkg / "b.buf").write_bytes(bytes(96))
        np.array([0, 1, 2], dtype="<u2").tofile(self.pkg / "i.ib")

    def result(self, text=INI, after=False):
        (self.pkg / "test.ini").write_text(text, encoding="utf-8-sig")
        doc = inspect(self.pkg, self.hist, after)
        self.assertNotIn(str(self.root), json.dumps(doc))
        return doc

    def test_direct_cli_from_another_directory(self):
        library = self.root / "library with spaces"
        target = library / "Avatar" / "DISABLED_Example"
        target.parent.mkdir(parents=True)
        self.pkg.rename(target)
        (target / "TEST.INI").write_text(INI.replace("p.buf", "P.BUF"), encoding="utf-8-sig")
        original = {p.name: p.read_bytes() for p in target.iterdir()}
        output = self.root / "reports"
        script = Path(__file__).resolve().with_name("verify_draws.py")
        cmd = [sys.executable, "-B", "-X", "utf8", str(script), "direct_test", "--mode", "direct",
               "--root", str(library), "--src", str(SRC.resolve()), "--output-dir", str(output)]
        run = subprocess.run(cmd, cwd=self.root, env={**os.environ, "MODSTATION_VERIFY_SRC": "missing"},
                             capture_output=True, encoding="utf-8")
        self.assertEqual(run.returncode, 0, run.stderr)
        doc = json.loads((output / "verify_direct_test.json").read_text("utf-8"))
        self.assertEqual(doc["items"]["Avatar/DISABLED_Example"]["current"]["status"], "checked")
        self.assertTrue((output / "verify_direct_test.csv").is_file())
        self.assertEqual({p.name: p.read_bytes() for p in target.iterdir()}, original)

    def test_paired_cli_with_relocated_windows_snapshot(self):
        library = self.root / "samples"
        target = library / "Avatar" / "123-456"
        target.parent.mkdir(parents=True)
        self.pkg.rename(target)
        lab = self.root / "fixture"
        hist = lab / "example" / "Repairs" / "Avatar" / "mod-123-456" / "100"
        (hist / "after").mkdir(parents=True)
        (hist / "report.txt").write_bytes(b"not parsed")
        (hist / "after" / "test.ini").write_text(INI, encoding="utf-8")
        (target / "test.ini").write_text(INI.replace("i.ib", "missing.ib"), encoding="utf-8")
        report = r"R:\old\lab\example\Repairs\Avatar\mod-123-456\100\report.txt"
        (lab / "example.tsv").write_text(f"Avatar\\DISABLED_123-456\tignored\t{report}\n", encoding="utf-8")
        script = Path(__file__).resolve().with_name("verify_draws.py")
        cmd = [sys.executable, "-B", "-X", "utf8", str(script), "example", "--lab", str(lab),
               "--samples", str(library), "--output", "relocated"]
        run = subprocess.run(cmd, cwd=self.root, env={**os.environ, "MODSTATION_VERIFY_SRC": str(SRC.resolve())},
                             capture_output=True, encoding="utf-8")
        self.assertEqual(run.returncode, 0, run.stderr)
        doc = json.loads((lab / "verify_relocated.json").read_text("utf-8"))
        self.assertEqual(doc["items"]["123-456"]["before"]["status"], "broken")
        self.assertEqual(doc["items"]["123-456"]["after"]["status"], "checked")
        self.assertEqual(doc["items"]["123-456"]["crosscheck"]["rechecked_scenarios"], 1)
        self.assertNotIn(json.dumps(str(lab))[1:-1], json.dumps(doc))
        self.assertNotIn(json.dumps(report)[1:-1], json.dumps(doc))

    def test_relative_installed_manifest_preserves_disabled_prefix(self):
        lab = self.root / "lab"
        root = self.root / "original"
        package = root / "Avatar" / "DISABLED_Example"
        package.mkdir(parents=True)
        snap = lab / "fixture" / "Repairs" / "Avatar" / "mod-Example" / "01"
        snap.mkdir(parents=True)
        (snap / "report.txt").touch()
        relative = "fixture/Repairs/Avatar/mod-Example/01/report.txt"
        (lab / "fixture.tsv").write_text(f"Avatar/DISABLED_Example\t{relative}\n", encoding="utf-8")
        found = list(manifest("fixture", "installed", root.resolve(), [], lab))
        self.assertEqual(found, [("Avatar/DISABLED_Example", "Avatar", package.resolve(), snap.resolve())])

    def test_invalid_snapshots_fail_closed(self):
        lab = self.root.resolve()
        for path in ("../report.txt", r"R:\elsewhere\report.txt", "tag/Repairs/A/mod-X/x:stream/report.txt",
                     "report.txt/../tag/Repairs/A/mod-X/1/report.txt", "tag/Repairs/A/mod-X/1/log.txt",
                     "wrong/Repairs/A/mod-X/1/report.txt", "tag/Repairs/A/mod-Y/1/report.txt",
                     "tag/Repairs/B/mod-X/1/report.txt"):
            with self.subTest(path=path), self.assertRaises(ValueError):
                snapshot(path, "tag", lab, "A", "X")

    def test_mixed_case_mesh_on_case_sensitive_host(self):
        # Exercise the portable lookup even when running on Windows.
        mesh = self.pkg / "Mixed"
        mesh.mkdir()
        (self.pkg / "p.buf").rename(mesh / "Position.BUF")
        with patch("verify_draws.os") as host:
            host.name = "posix"
            result = self.result(INI.replace("p.buf", "mixed/position.buf"))
        self.assertEqual(result["status"], "checked")

    def test_cli_wont_write_inside_package_tree(self):
        library = self.root / "library"
        target = library / "Avatar" / "Example"
        target.mkdir(parents=True)
        script = Path(__file__).resolve().with_name("verify_draws.py")
        cmd = [sys.executable, "-B", "-X", "utf8", str(script), "direct_test", "--mode", "direct",
               "--root", str(library), "--src", str(SRC.resolve()), "--output-dir", str(target / "reports")]
        run = subprocess.run(cmd, cwd=self.root, capture_output=True, encoding="utf-8")
        self.assertEqual(run.returncode, 2)
        self.assertIn("outside the package root", run.stderr)
        self.assertEqual(list(target.iterdir()), [])

    def test_existing_reports_are_preserved(self):
        csv_file = self.root / "verify_demo.csv"
        csv_file.write_bytes(b"old")
        with self.assertRaises(FileExistsError):
            save("demo", {}, self.root)
        self.assertEqual(csv_file.read_bytes(), b"old")
        self.assertFalse((self.root / "verify_demo.json").exists())

    def test_good_geometry(self):
        result = self.result()
        self.assertEqual(result["status"], "checked")
        self.assertEqual((result["triangles"], result["nondegenerate"]), (1, 1))
        self.assertEqual(result["components"][0]["highest_index"], 2)

    def test_invalid_floating_uv(self):
        blob = bytearray(60)
        blob[4:6] = np.array([np.nan], dtype="<f2").tobytes()
        (self.pkg / "t.buf").write_bytes(blob)
        result = self.result()
        self.assertIn("nonfinite_uv", result["uncertain"])
        self.assertEqual(result["status"], "unresolved")

    def test_joint_padding_is_ignored(self):
        rows = np.zeros((3, 8), dtype="<u4")
        rows[:, 4:] = 669
        rows[:, 0] = np.array([1.0], dtype="<f4").view("<u4")[0]
        rows[:, 4] = 2
        rows.tofile(self.pkg / "b.buf")
        self.assertEqual(self.result()["status"], "checked")
        rows[1, 4] = 669
        rows.tofile(self.pkg / "b.buf")
        self.assertIn("unusual_weighted_index", self.result()["uncertain"])

    def test_blend_nonfinite_never_passes(self):
        rows = np.zeros((3, 8), dtype="<f4")
        rows[0, 0] = np.nan
        rows.tofile(self.pkg / "b.buf")
        self.assertIn("nonfinite_weights", self.result()["uncertain"])

    def test_null_zero_and_real_suppressed_draw_differ(self):
        ini = INI.replace("draw = 3, 0", "draw = 0, 0")
        self.assertEqual(self.result(ini)["status"], "unresolved")
        hidden = ini.replace("ib = ResourceI", "ib = null")
        self.assertEqual(self.result(hidden)["status"], "hidden")

    def test_repeated_ib_keeps_matching_reference(self):
        ini = INI.replace("ib = ResourceI", "ib = ResourceI\nib = ResourceI")
        self.assertEqual(self.result(ini)["status"], "checked")

    def test_duplicate_resources_are_inconclusive(self):
        ini = INI + "[ResourceUV]\nstride=20\nfilename=alternate.buf\n"
        self.assertIn("ambiguous_resource", self.result(ini)["uncertain"])

    def test_split_ib_checks_the_tail_span(self):
        ini = INI.replace("drawindexed = 3, 0, 0",
            "drawindexed=3,0,0\nib=ResourceTail\nvb0=ResourceCap\nvb1=ResourceUV\n"
            "vb2=ResourceB\nvb3=ResourceCap\ndrawindexed=6,0,0")
        ini += "[TextureOverrideCapture]\nhash=5c0240db\nResourceCap=copy vb0\n[ResourceTail]\nformat=r16_uint\nfilename=i.ib\n"
        self.assertIn("drawindexed_past_index_buffer", self.result(ini)["errors"])

    def test_implicit_index_bounds(self):
        ini = INI.replace("handling = skip\nib = ResourceI\ndrawindexed = 3, 0, 0", "ib = ResourceI")
        result = self.result(ini)
        self.assertIn("implicit_game_draw", result["notes"])
        self.assertIn("drawindexed_past_index_buffer", result["errors"])

    def test_unmapped_lod_cannot_inflate_pass_count(self):
        ini = INI.replace("ib = ResourceI\ndrawindexed = 3, 0, 0",
                          "run=CommandListPart\n[CommandListPart]\nib=ResourceI\ndrawindexed=3,0,0")
        ini += ("[TextureOverrideHairLODBlend]\nhash=bbbbbbbb\nrun=CommandListSkin\n"
                "[TextureOverrideHairLODTexcoord]\nhash=cccccccc\nvb1=ResourceUV\n"
                "[TextureOverrideHairLODVertexLimitRaise]\nhash=dddddddd\n"
                "override_vertex_count=3\noverride_byte_stride=40\n"
                "[TextureOverrideHairLODA]\nhash=eeeeeeee\nrun=CommandListPart\n")
        result = self.result(ini)
        self.assertEqual(result["checked"], 1)
        self.assertEqual(result["status"], "partial")
        self.assertEqual(result["shared_lod_bindings"], 1)

    def extensionless_ini(self):
        directory = self.pkg / "hash"
        directory.mkdir()
        ini = INI
        for code, role, file in [("a", "ResourceP", "p.buf"), ("b", "ResourceI", "i.ib"),
                                 ("c", "ResourceB", "b.buf"), ("d", "ResourceUV", "t.buf")]:
            token = code * 32
            (directory / token).write_bytes((self.pkg / file).read_bytes())
            ini = ini.replace(role, "Resource" + token).replace("filename = " + file, "type=Buffer\nfilename=hash/" + token)
        return ini

    def test_extensionless_explicit_layout(self):
        ini = self.extensionless_ini()
        self.assertEqual(self.result(ini)["status"], "checked")
        np.array([0, 1, 3], dtype="<u2").tofile(self.pkg / "hash" / ("b" * 32))
        self.assertIn("index_past_vertex_buffer", self.result(ini)["errors"])

    def test_reject_extensionless_alias_and_declared_type_mismatch(self):
        ini = self.extensionless_ini()
        for bad in [ini.replace("hash/", "nested/"), ini.replace("hash/", "hash/1"),
                    ini.replace("Resource" + "a" * 32, "ResourceOther"),
                    ini.replace("type=Buffer", "type=Texture2D"),
                    ini.replace("R16_UINT", "R8_UINT")]:
            self.assertEqual(self.result(bad)["status"], "unresolved")

    def test_historical_passive_companion_does_not_change_direct_position_route(self):
        ini = INI.replace("313933a0", "7ff000de").replace("496a781d", "f4fbc5c0")
        ini = ini.replace("91ffb01c", "2fe26340").replace("5c0240db", "f478ee4c")
        ini += "[TextureOverrideLegacyBlend]\nhash=fd363c76\n"
        result = self.result(ini)
        self.assertEqual(result["checked"], 1)
        self.assertIn("legacy_position_route", result["notes"])

    def test_independent_four_by_four_controls(self):
        def choose(variable):
            return "".join(("if " if i == 0 else "else if ") + variable + "==" + str(i) + "\ndraw=3,0\n"
                           for i in range(4)) + "endif"
        one = INI.replace("draw = 3, 0", choose("$skirt"))
        two = INI.replace("draw = 3, 0", choose("$swapvar"))
        two = (two.replace("TextureOverrideHair", "TextureOverrideOther")
               .replace("CommandListSkin", "CommandListOther").replace("Resource", "ResourceOther")
               .replace("313933a0", "fef908be").replace("496a781d", "0dda44b1")
               .replace("5c0240db", "cdb2cc7d").replace("91ffb01c", "8ca7dc4b"))
        result = self.result(one + two)
        self.assertEqual(result["checked"], 8)
        self.assertEqual(result["selector_pairs"][0]["settings"], 16)
        self.assertEqual(result["selector_pairs"][0]["proven"], 16)
        faulty = one.replace("draw=3,0", "draw=5,0", 1) + two
        evidence = self.result(faulty)
        self.assertEqual(evidence["broken"], 1)
        self.assertEqual(evidence["selector_pairs"][0]["proven"], 12)

    def test_unprofiled_companion_stays_unverified_with_valid_bounds(self):
        ini = INI.replace("TextureOverrideHair", "TextureOverrideDefaultLOD0Base")
        ini = (ini.replace("313933a0", "085ab253").replace("496a781d", "a5097f50")
               .replace("5c0240db", "e72984d1").replace("91ffb01c", "1a6468e1"))
        ini += "[TextureOverrideDefaultLOD0BaseIB]\nhash=e72984d1\nhandling=skip\n"
        result = self.result(ini)
        self.assertEqual(result["checked"], 0)
        self.assertEqual(result["status"], "unresolved")
        self.assertEqual(result["companion_evidence"][0]["bounds"], "bounded")
        bad = ini.replace("3, 0, 0", "6, 0, 0")
        self.assertEqual(self.result(bad)["companion_evidence"][0]["bounds"], "invalid")

    def test_only_active_calls_count(self):
        ini = INI.replace("drawindexed = 3, 0, 0", "[TextureOverrideIB]\nhash=5c0240db\nhandling=skip\ndrawindexed=skip")
        result = self.result(ini)
        self.assertIn("indirect_global_draw", result["uncertain"])
        self.assertEqual(result["checked"], 0)

    def test_companion_subdraws_preserve_invalid_tail_evidence(self):
        ini = INI.replace("TextureOverrideHair", "TextureOverrideDefaultLOD2Base")
        ini = (ini.replace("313933a0", "4f4b736c").replace("496a781d", "c28c79f9")
               .replace("5c0240db", "afb0a890").replace("91ffb01c", "cb351492")
               .replace("run = CommandListSkin\n[CommandListSkin]\n", "")
               .replace("draw = 3, 0", "draw = 9, 0").replace("override_vertex_count = 3", "override_vertex_count = 9"))
        ini += "[TextureOverrideDefaultLOD2BaseIB]\nhash=afb0a890\nhandling=skip\n"
        ini = ini.replace("drawindexed = 3, 0, 0",
                          "if $state==0\ndrawindexed=3,0,0\nendif\n"
                          "if $state==1\ndrawindexed=9,3,0\nendif\n"
                          "if $state==2\ndrawindexed=3,12,0\nendif")
        np.vstack((self.p, self.p, np.zeros_like(self.p))).tofile(self.pkg / "p.buf")
        (self.pkg / "t.buf").write_bytes(bytes(180))
        (self.pkg / "b.buf").write_bytes(bytes(288))
        np.arange(9, dtype="<u2").tofile(self.pkg / "i.ib")
        result = self.result(ini)
        item = result["companion_evidence"][0]
        self.assertEqual(item["bounds"], "invalid")
        self.assertEqual(item["subdraws"][-1]["isolated_degenerate_tail"], 6)
        self.assertEqual(item["subdraws"][1]["result"], "past_index_buffer")
        self.assertEqual(result["checked"], 0)

    def test_captured_vertex_source_uses_destination_uv(self):
        result = self.result(TRANSFER)
        self.assertEqual(result["checked"], 2)
        source = result["components"][0]
        self.assertEqual(source["source_strides"], (40, 24, 32))
        self.assertEqual(source["expected_strides"], (40, 20, 32))
        self.assertEqual(source["nondegenerate"], 1)
        self.assertEqual(source["capture_target"]["component"], "Lighter Body")
        self.assertEqual(source["capture_target"]["draw"], "inherited_auto")
        self.assertEqual(result["draw_ranges"], 2)
        self.assertEqual(result["triangles"], 2)

    def test_transfer_requires_single_unconditional_route(self):
        invalid = [
            TRANSFER.replace("drawindexed=\n", "drawindexed=auto\n"),
            TRANSFER.replace("draw=3,0\nResourceVirtual = ref so0", "ResourceVirtual = ref so0\ndraw=3,0"),
            TRANSFER.replace("vb3=ResourceVirtual", "vb3=ResourceOther"),
            TRANSFER.replace("vb3=ResourceVirtual", "if $toggle==1\nvb3=ResourceVirtual\nendif"),
            TRANSFER.replace("drawindexed=auto\nib=ResourceI", "ib=ResourceI"),
            TRANSFER.replace("handling=skip\ndrawindexed=auto", "handling=skip"),
            TRANSFER + "[Other]\nResourceVirtual=copy vb0\n",
            TRANSFER.replace("match_first_index=0", "match_first_index=0\nmatch_index_count=3", 1),
        ]
        for ini in invalid:
            row = self.result(ini)["components"][0]
            self.assertNotEqual(row["status"], "checked")
            self.assertNotIn("capture_target", row)

    def test_transferred_wrong_width_never_passes(self):
        (self.pkg / "hair.buf").write_bytes(bytes(72))
        ini = TRANSFER.replace("[ResourceUV]\nstride=20\nfilename=t.buf",
                               "[ResourceUV]\nstride=24\nfilename=hair.buf")
        record = self.result(ini)["components"][0]
        self.assertIn("uv_stride", record["mismatches"])

    def test_null_skip_hides_only_fully_suppressed_branch(self):
        ini = INI.replace("handling = skip\nrun = CommandListSkin", "run = CommandListSkin")
        ini = ini.replace("[CommandListSkin]", "[CommandListSkin]\nif $swapvar==0\nhandling=skip")
        ini = ini.replace("[TextureOverrideHairTexcoord]", "else if $swapvar==1\nendif\n[TextureOverrideHairTexcoord]")
        ini = ini.replace("hash = 496a781d\nvb1 = ResourceUV", "hash=496a781d\nif $swapvar==0\nvb1=ResourceUV\nendif")
        ini = ini.replace("handling = skip\nib = ResourceI\ndrawindexed = 3, 0, 0",
                          "if $swapvar==0\nib=ResourceI\ndrawindexed=auto\nelse if $swapvar==1\nib=null\nendif")
        guarded = ini + "[TextureOverrideHairIB]\nhash=5c0240db\nhandling=skip\n"
        self.assertEqual(self.result(guarded)["hidden"], 1)
        self.assertEqual(self.result(guarded)["checked"], 1)
        self.assertIn("empty_selector", self.result(ini)["uncertain"])
        self.assertEqual(self.result(guarded.replace("ib=null", "ib=ResourceI"))["hidden"], 0)

    def test_game_mesh_fallback_is_not_verified_custom_geometry(self):
        old = INI.replace("filename = ", "filename = missing-")
        new = """[TextureOverrideHairBlend]
hash=313933a0
$active=1
[TextureOverrideHairA]
hash=5c0240db
match_first_index=0
run=CommandListSkinTexture
[TextureOverrideHairDiffuse]
hash=abcdef01
this=ResourceMap
[ResourceMap]
filename=missing.dds
"""
        (self.hist / "after").mkdir(parents=True)
        dst = self.hist / "after/test.ini"
        dst.write_text(new)
        before, after = self.result(old), self.result(old, after=True)
        values = fallback_evidence(before, after, self.pkg, self.hist)
        self.assertEqual(values[0]["missing_original_mesh_files"], 4)
        self.assertEqual(values[0]["remaining_missing_texture_paths"], 1)
        self.assertEqual(after["checked"], 0)
        dst.write_text(new.replace("match_first_index=0", "match_first_index=0\nhandling=skip"))
        self.assertFalse(fallback_evidence(before, self.result(old, after=True), self.pkg, self.hist))

    def test_incomplete_skin_does_not_count_as_wholly_missing(self):
        prior = INI.replace("filename = p.buf", "filename = nowhere.buf")
        (self.hist / "after").mkdir(parents=True)
        (self.hist / "after/test.ini").write_text(
            "[TextureOverrideHairBlend]\nhash=313933a0\n"
            "[TextureOverrideHairA]\nhash=5c0240db\nmatch_first_index=0\nrun=CommandListSkinTexture\n")
        before, after = self.result(prior), self.result(prior, after=True)
        self.assertEqual(before["broken"], 1)
        self.assertFalse(fallback_evidence(before, after, self.pkg, self.hist))

    def test_strict_draw_count(self):
        over = self.result(INI.replace("draw = 3", "draw = 4"))
        self.assertIn("draw_past_skin_stream", over["errors"])
        short = self.result(INI.replace("draw = 3", "draw = 2"))
        self.assertIn("index_outside_skinned_range", short["errors"])

    def test_partial_draw_is_valid_when_only_unused_vertices_omitted(self):
        np.vstack((self.p, np.zeros((1, 10), dtype="<f4"))).tofile(self.pkg / "p.buf")
        (self.pkg / "t.buf").write_bytes(bytes(80))
        (self.pkg / "b.buf").write_bytes(bytes(128))
        self.assertEqual(self.result()["status"], "checked")

    def test_ib_start_and_base_vertex(self):
        for args, reason in [("3, 1, 0", "drawindexed_past_index_buffer"),
                             ("3, 0, -1", "index_past_vertex_buffer"),
                             ("3, 0, 1", "index_past_vertex_buffer")]:
            result = self.result(INI.replace("3, 0, 0", args))
            self.assertIn(reason, result["errors"])

    def test_auto_and_32_bit_buf(self):
        np.array([0, 1, 2], dtype="<u4").tofile(self.pkg / "indices.buf")
        ini = INI.replace("i.ib", "indices.buf").replace("R16_UINT", "R32_UINT")
        ini = ini.replace("drawindexed = 3, 0, 0", "[TextureOverrideIB]\nhash=5c0240db\nhandling=skip\ndrawindexed=auto")
        self.assertEqual(self.result(ini)["status"], "checked")

    def test_degenerate_triangles_cannot_pass(self):
        np.array([0, 1, 1], dtype="<u2").tofile(self.pkg / "i.ib")
        self.assertIn("only_degenerate_triangles", self.result()["uncertain"])

    def test_nonfinite_referenced_position(self):
        self.p[1, 0] = float("nan")
        self.p.tofile(self.pkg / "p.buf")
        self.assertIn("nonfinite_position", self.result()["errors"])

    def test_selector_coverage_and_no_toggling(self):
        ini = INI.replace("draw = 3, 0", "if $swapvar == 0\ndraw=3,0\nelse if $swapvar == 1\ndraw=4,0\nendif")
        stats = self.result(ini)
        self.assertEqual([x["status"] for x in stats["components"]], ["checked", "broken"])

    def test_profile_changes_separate_from_hard_errors(self):
        result = self.result(INI.replace("496a781d", "39538886"))
        self.assertEqual(result["status"], "mismatch")
        self.assertIn("historical_uv", result["mismatches"])
        self.assertFalse(result["errors"])

    def test_missing_resource_and_unknown_path(self):
        self.assertIn("missing_buf", self.result(INI.replace("p.buf", "missing.buf"))["errors"])
        self.assertIn("indirect_binary_path", self.result(INI.replace("p.buf", "../p.buf"))["uncertain"])

    def test_disabled_ignored(self):
        (self.pkg / "DISABLED_faulty.ini").write_text(INI.replace("draw = 3", "draw = 9"))
        self.assertEqual(self.result()["status"], "checked")

    def test_created_files_and_snapshot_precedence(self):
        (self.hist / "after").mkdir(parents=True)
        (self.hist / "created").mkdir()
        replacements = {"p.buf": "modstation-position-a.buf", "t.buf": "modstation-uv-a.buf",
                        "b.buf": "modstation-blend-a.buf", "i.ib": "modstation-index-a.ib"}
        ini = INI
        for old, new in replacements.items():
            ini = ini.replace(old, new)
            (self.hist / "created" / new).write_bytes((self.pkg / old).read_bytes())
        (self.hist / "after/test.ini").write_text(ini)
        old = INI.replace("draw = 3", "draw = 9")
        self.assertEqual(self.result(old, after=False)["status"], "broken")
        self.assertEqual(self.result(old, after=True)["status"], "checked")

    def test_ambiguous_uv_binding(self):
        ini = INI.replace("vb1 = ResourceUV", "vb1 = ResourceAlt", 1)
        self.assertIn("variable_uv", self.result(ini)["uncertain"])

    def test_unsupported_never_passes(self):
        self.assertEqual(self.result("[Other]\na=b")["status"], "no_skin_draw")
        self.assertEqual(self.result(INI.replace("313933a0", "ffffffff"))["status"], "unresolved")

    def test_unknown_dynamic_index_count(self):
        result = self.result(INI.replace("3, 0, 0", "$amount,0,0"))
        self.assertEqual(result["status"], "unresolved")

    def test_unbalanced_conditional(self):
        self.assertIn("conditional_syntax", self.result(INI.replace("endif", "", 1))["uncertain"])

    def test_deduplicate_intersections_and_preserve_base(self):
        self.assertEqual(distinct_ranges([(0, 6, 0), (3, 6, 0), (0, 3, 1)]),
                         [(0, 9, 0), (0, 3, 1)])

    def test_unknown_conditional_preserves_ranges(self):
        sec = list(parse("[Test]\nif $x==0\nn=1\nelse\nn=2\nendif"))[0]
        self.assertEqual(list(static_ops(sec, {})), [("n", "1"), ("n", "2")])
        self.assertIsNone(condition("$x == 0 && $y == 0", {"$x": 0}))


if __name__ == "__main__":
    unittest.main()
