"""Pass one synthetic, broken avatar fixture through Rust and the independent checker."""

import json
import os
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import unittest

RUNNER = Path(__file__).resolve().parents[1]
VERIFY = RUNNER.parent
sys.path.insert(0, str(VERIFY))
from verify_tests import INI


def files_below(root):
    return {p.relative_to(root): p.read_bytes() for p in root.rglob("*") if p.is_file()}


class FixturePipeline(unittest.TestCase):
    def test_repair_and_inspect(self):
        target = Path(os.environ.get("CARGO_TARGET_DIR", RUNNER / "target")).resolve()
        exe = target / "debug" / ("fixture-runner.exe" if os.name == "nt" else "fixture-runner")
        self.assertTrue(exe.is_file(), "Build the fixture runner in debug mode first")
        with tempfile.TemporaryDirectory(prefix="avatar_pipeline_") as tmp:
            root = Path(tmp)
            source, lab = root / "synthetic input", root / "isolated run"
            outfit = source / "Avatar" / "DISABLED_Example"
            outfit.mkdir(parents=True)
            ini = INI.replace("draw = 3, 0", "draw = 30, 0")
            ini += "\n[TextureOverrideFace]\nhash=6cfb2498\nmatch_first_index=7182\n"
            (outfit / "avatar.ini").write_text(ini, encoding="utf-8")
            position = [0.0] * 30
            position[10], position[21] = 1.0, 1.0
            (outfit / "p.buf").write_bytes(struct.pack("<30f", *position))
            (outfit / "b.buf").write_bytes(bytes(96))
            (outfit / "t.buf").write_bytes(bytes(60))
            (outfit / "i.ib").write_bytes(struct.pack("<3H", 0, 1, 2))
            original = files_below(source)

            subprocess.run([exe, "--source", source, "--lab", lab, "--tag", "trial"], cwd=root, check=True)
            self.assertEqual(original, files_below(source))
            self.assertEqual(original, files_below(lab / "Mods"))
            evidence = json.loads((lab / "evidence.json").read_text("utf-8"))
            self.assertTrue(evidence["passed"])
            outfit_id = "Avatar/DISABLED_Example"
            row = evidence["outfits"][outfit_id]
            self.assertGreater(row["first"]["fixes"], 0)
            self.assertEqual(row["repeat"]["fixes"], 0)
            self.assertEqual(len(row["rollback"]["attempts"]), 1)

            # The first-pass report must remain usable after rollback and moving the lab.
            moved = root / "relocated lab"
            lab.rename(moved)
            subprocess.run([sys.executable, "-B", "-X", "utf8", VERIFY / "verify_draws.py", "trial",
                            "--mode", "installed", "--lab", moved, "--root", moved / "Mods"], check=True, cwd=root)
            result = json.loads((moved / "verify_trial.json").read_text("utf-8"))["items"][outfit_id]
            self.assertEqual(result["before"]["status"], "broken")
            self.assertEqual(result["after"]["status"], "checked")
            self.assertEqual(result["crosscheck"]["hard_problem_scenarios_rechecked"], 1)
            self.assertEqual(original, files_below(source))


if __name__ == "__main__":
    unittest.main()
