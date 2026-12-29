# Reproduce an outfit repair offline

The fixture runner compiles the repository's `src/repair.rs` with isolated library and history locations. It uses the regular repair path, runs it twice, and rolls back every saved edit. It never starts the app or game, downloads files, runs mod code or repairs the supplied source in place.

## Run a batch

Use a local, disposable **copy** of extracted avatar fixtures. Keep the fixture tree and output parent private and unchanged while the runner works. Use one character directory per avatar and one directory per outfit. Enabled and `DISABLED_` outfits can coexist when their names are distinct.

```text
avatar-fixtures/
    Avatar/
        Example/
            outfit.ini
            mesh/
                body.buf
                body.ib
        DISABLED_Another/
            face.ini
```

Run from the Mod Station repository root with Rust 2024 edition support and the locked crates already in Cargo's local cache. The runner has its own workspace and target directory. The following PowerShell commands create a fresh lab, then use [the independent checker](../README.md) with Python 3.11+ and NumPy.

```powershell
$runner = 'tools/verification/runner/Cargo.toml'
$env:CARGO_TARGET_DIR = Join-Path (Get-Location).Path 'target/fixture-build'
cargo run --offline --locked --manifest-path $runner -- --source ./avatar-fixtures --lab ./target/trial-lab --tag trial
python -B -X utf8 tools/verification/verify_draws.py trial --mode installed --lab ./target/trial-lab --root ./target/trial-lab/Mods
```

Choose an existing output parent and a **new** lab name for every run. The default tag is `trial`. Use the same checkout for both commands. The checker reads the rolled-back `Mods/` tree and overlays the first pass's snapshots. You can move the finished lab as a unit.

## Evidence

- `evidence.json` records per-outfit reports, fixes and hashes for the initial copy, first repair, repeat repair and rollback. Unchanged outfits have no rollback attempts. The source is read again at the end. Digests cover relative names, empty directories, file lengths and contents. They exclude timestamps and permissions.
- `trial/Repairs/` retains original and repaired INIs, generated resources and individual reports. Keep reports private because the Rust engine includes local paths.
- `trial.tsv` references the first repair and is published only on success. A changed source, stopped repair, new change on repeat, or incomplete rollback fails the run. The runner never deletes or reuses an existing lab.
- A successful batch confirms reproducible file operations. Inspect `verify_trial.json` for actual geometry evidence. Visibility, textures, animation and loader state still require separate in-game verification.

## Limits

Use Windows on a local disk or Linux on a recognized local filesystem. The runner rejects known app and loader paths, network paths, links, special files, file aliases, traversal and ambiguous history names. It expects clearly named active avatar overrides and limits inputs to extracted mesh, texture, image, shader-text and metadata files. Packages with opaque override names, unrelated content, archives or executables can be rejected. This is a local regression tool for trusted, stationary fixtures. Its path checks do not protect against a separate process replacing files concurrently.

## Synthetic tests

No player files are needed. The Rust suite exercises the actual engine, history, read-only originals and rejection cases. The Python test adds a three-vertex mesh with an oversized draw, moves the lab after rollback and requires the independent checker to reproduce the transition from `broken` to `checked`.

```powershell
cargo test --offline --locked --manifest-path tools/verification/runner/Cargo.toml --test runner
python -B -X utf8 tools/verification/runner/tests/check_manifest.py
```

If you set `CARGO_TARGET_DIR`, keep it set for the Python test so it can locate the debug executable.
