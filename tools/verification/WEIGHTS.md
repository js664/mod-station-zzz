# Verifying historical skin weights

`weighted_check.py` checks a saved repair against an original, extracted mod and independent reference data. It reads INIs and mesh buffers, then writes results to standard output. It does not open the game, load plugins, run community code, start a repair or change a package. A verified row establishes that a supported mesh conversion preserved its data. It cannot establish how the outfit looks in ZZZ.

## Quick start

Use Python 3.10 or later. These two scripts use only the standard library. Run the synthetic tests from the repository root without downloading any mods or reference files.

```console
python -B tools/verification/test_weighted_check.py -v
python -B tools/verification/weighted_check.py --help
```

The tests build a tiny mesh and paired snapshots in a temporary directory. They cover joint and weight bytes, UV and position corruption, triangle winding, hidden parts, merged selectors, secondary colour controls, relocated reports, rejected paths and CLI status codes.

For an existing offline batch named `trial`, use the batch name without `.tsv`.

```console
python -B tools/verification/weighted_check.py trial --json --require-all
python -B tools/verification/weighted_check.py trial --lab ./research --samples ./originals --reference ./reference/data
```

| Option | Meaning | Default |
| --- | --- | --- |
| `--src` | Workspace source folder used to locate sibling `target` directories | This checkout's `src` |
| `--lab` | Directory containing the TSV and the directory named after its batch | `<workspace>/target/research` |
| `--samples` | Original extracted packages under character folders | `<lab>/GB/samples` |
| `--reference` | Directory containing importer JSON and joint table text files | `<workspace>/target/repair-lab/data` |
| `--json` | Print individual cases and summary counters as JSON | Human-readable output |
| `--require-all` | Fail if a detected row was untouched or retired | Fail for a failed case or no detected cases |

Explicit paths can be absolute or relative to the current working directory. `--src` supplies the workspace location only. The verifier obtains its expected joint values from external references independently of the app's generated tables.

## Inputs

Use a previously completed batch with immutable original packages and the corresponding repair snapshots. The examples below show the minimum layout for one changed INI. Repeat the same subdirectories beneath `before`, `after` and `created` if the INI lives deeper in the package.

```text
<samples>/Grace Howard/example/
    Grace.ini
    Mesh/BodyBlend.buf
    ... other source buffers and index files
<lab>/trial.tsv
<lab>/trial/Repairs/Grace Howard/mod-example/1/
    report.txt
    before/Grace.ini
    after/Grace.ini
    created/Mesh/new-blend.buf
```

The UTF-8 TSV has no header. The first column holds `Grace Howard\DISABLED_example` or `Grace Howard\example`. The last column ends in `Repairs\Grace Howard\mod-example\1\report.txt`. Separate columns with actual tab characters. Intervening summary columns are ignored. Both slash styles work. The checker resolves the final five components beneath `<lab>/<tag>` so a batch can move without editing the original machine's absolute paths. The character and package must agree with the first column.

Provide all four reference pairs even if the batch contains one character. Each of `Belle`, `Ellen`, `Grace` and `Lycaon` needs `Name.json` and `Name.py.txt` in the reference folder. See [the documented asset sources](../../REPAIRS.md#evidence-and-scope) for the importer and fixer snapshots. Keep the matching revisions with your batch.

- `Name.json` is the current importer `hash.json` list for the character. Each selected component needs `component_name`, `position_vb`, `blend_vb`, `texcoord_vb`, `ib`, `draw_vb` and `object_indexes`.
- `Name.py.txt` contains the original per-character fixer text. The checker parses literal `update_buffer_blend_indices` arguments with Python's AST. Conflicting joint tables or dynamically computed lists invalidate the reference.

## Reading the result

| Status | Meaning |
| --- | --- |
| `verified` | Every expected vertex tuple and surviving indexed triangle matched the independently computed conversion. |
| `untouched` | The original geometry still uses its legacy binding. Its data and indices stayed unchanged. |
| `retired_duplicate` | A competing declaration lacked its own data. Its hooks were removed and one surviving sibling passed separately. This row contributes no verified geometry. |
| `failed` | A required check failed or a detected conversion could not be proved. Read the row's `reason`. |

Exit code `0` means the requested policy passed. Code `1` means a row failed, no eligible rows were found, or `--require-all` found an untouched or retired row. Code `2` indicates a CLI or input error such as a missing report, invalid reference or a backup differing from the original.

`weighted_refs` counts remapped joint slots with nonzero weight. A vertex may contribute more than one. `verified_cases` counts components and individual geometry presets. A row’s `verified_combinations` lists all secondary selector assignments tested against that geometry. For four geometry presets with two colours each, eight checks contribute four cases and four sets of mesh counters. If any combination fails, the whole preset fails. `verified_packages` counts distinct package names with at least one verified case. Packages without a recognized historical signature do not contribute a row. None of these counts is a game-wide success rate.

`zero_weight_referenced` counts vertices that the original triangles still use despite having no skin weights. The JSON separates fully unweighted and mixed triangles. Preserving pre-existing zero weights can pass the byte comparison and still leave a visible defect. Keep these warnings in the review queue even when `--require-all` passes.

## Scope

- Covers historical Belle, Grace and Lycaon body signatures and Ellen hair signatures listed in `HISTORICAL`. Unknown signatures, disabled inner INIs and unrelated packages are outside the check.
- Compares complete position, blend and UV tuples with expected transformations. Vertex reordering is permitted only when every surviving indexed corner still references the same tuple in the same order. Only the known disconnected Lycaon retirement pattern can drop triangles.
- Checks static draws and merged exports with one geometry selector and up to three independent secondary selectors. The checker verifies every combination up to a total of 128. It uses initial values, cycle keys and simple `Present` copies to establish each control’s possible values. Ambiguous assignments, unsupported conditionals and larger products fail verification for the merged case.
- Secondary selectors may switch a local normal map with a matching texture dispatch. The file must exist and be nonempty. Every combination repeats the vertex and index checks. All other commands, including draw routing, must agree across the secondary selections for a given geometry.
- A static hidden part requires a deliberate null binding, an empty original IB, a matching skip and a visible companion.
- Does not simulate shaders, arbitrary command lists, multiple independent geometry selectors, texture appearance, physics or interaction with other enabled mods. Check visual results in-game separately.
