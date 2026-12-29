# Offline outfit checks

`verify_draws.py` reads extracted outfits and checks whether their configured draws fit their mesh data and Mod Station's current reference layouts. It never starts ZZZ, runs mod code or edits outfits. The parser and calculations are independent of the repair engine. Both tools rely on the same layout tables, so an incorrect reference can affect both.

For comparison against external skin-weight and joint references, see [Verifying historical skin weights](WEIGHTS.md).

To create a new paired batch from local avatar fixtures using the app's Rust repair engine, use the [offline fixture runner](runner/README.md). It tests repeat repairs and rollback on a private copy and produces the manifest used by `--mode installed`.

Run `python -B tools/verification/compare_repairs.py PRIOR_LAB NEW_LAB` to check two installed-mode runs for regressions. Use the same input packages and verifier for both. See the [0.9.3 results](../../docs/repair-validation-0.9.3.md) for interpretation.

## Run a check

Use Python 3.11 or later with NumPy. Run these commands from the repository root. Tests create temporary fixtures and need no game files.

```powershell
python -B -X utf8 tools/verification/verify_tests.py
python -B -X utf8 tools/verification/verify_draws.py --help
python -B -X utf8 tools/verification/verify_draws.py current --mode direct --root ./Mods --output-dir ./reports
```

Direct mode reads `Character/Outfit` folders once. It includes disabled outfits and skips disabled INIs and disabled subfolders inside them. Reports contain outfit names, so keep personal library results private.

To compare saved repairs, supply the batch name without `.tsv` and an immutable copy of the packages from that run.

```powershell
python -B -X utf8 tools/verification/verify_draws.py trial --lab ./research --samples ./originals --src ./src
python -B -X utf8 tools/verification/verify_draws.py trial --lab ./research --samples ./originals --select 123456 --output subset
python -B -X utf8 tools/verification/verify_draws.py local --mode installed --lab ./research --root ./baseline/Mods
```

- `--lab` defaults to `target/research`. `--src` defaults to this checkout's `src`. Set `MODSTATION_VERIFY_LAB` and `MODSTATION_VERIFY_SRC` to change those defaults. The reference directory needs `draw_data.txt`, `draw_layouts.txt`, `outfit_history.txt`, `face_profiles.txt`, `position_data.txt` and `mesh_data.txt`.
- `--root` and `--samples` are aliases. GameBanana mode defaults to `<lab>/GB/samples` and expects numeric `modID-fileID` directories without the manifest's optional `DISABLED_` prefix. Installed mode preserves folder names and defaults to `<lab>/Mods`.
- The headerless UTF-8 TSV starts each row with `Character/Outfit` and ends it with the path to `<lab>/<batch>/Repairs/Character/mod-Outfit/<snapshot>/report.txt`. The checker rebases moved paths to the specified batch. It ignores intermediate columns and report contents. The snapshot's `before/` and `after/` override corresponding package files. The repaired view also loads `created/`. Keep the original root complete because unchanged files come from there.
- Read `verify_<batch>.csv` for counts and `verify_<batch>.json` for evidence. Reports go to `--output-dir` or the lab. Existing results are preserved. Choose another `--output` stem to rerun a check. A successful command means the audit completed. Check the report for failures.

## Interpret results

| Result | Evidence |
| --- | --- |
| `checked` | Supported bindings match a reference profile, draw ranges fit and at least one referenced triangle has nonzero area. |
| `broken` | A linked asset, draw range, index, stride alignment or position fails an offline check. |
| `mismatch` | The profile differs in keys, stride, reservation or part match. Review before asserting a visible failure. |
| `partial` / `unresolved` | Some or all relevant draws lack enough evidence, including dynamic bindings or unknown layouts. |
| `hidden` / `no_skin_draw` | A known empty selection or no supported skinning draw. Texture-only packages can fall here. |

A scenario pairs an INI and avatar component with one selector setting. Only flagged scenarios that subsequently reach `checked` count as rechecked. A package must clear all originally flagged scenarios to count as rechecked. Unprofiled companion bounds, retired duplicates and requests to use the game's original mesh stay separate. Alternative selectors may contribute triangles that never appear together.

These checks cannot establish visibility, texture identity, animation, live shader execution, loader allocation or final appearance. Verify those in the game separately.
