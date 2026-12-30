# Repairing outfits in Mod Station for ZZZ

> [!WARNING]
> Repair is in early alpha and often fails. It starts disabled. Open **Settings → Sidebar → Mod repair** and choose **Enable alpha** to try it. Back up your files first. Disabling Repair hides the tools, including rollback, and preserves the existing files and backups.

## Confidence and local repair memory

**High confidence** means Repair made a change and matched the verified draws to their mesh outputs without unresolved warnings. **Limited confidence** means the file checks cover only part of the result or there was no change to verify. **Experimental** marks estimated skin weights. **Incomplete** points to missing files or unresolved checks. Only a player can confirm how the outfit looks in ZZZ.

After testing in game, use **Looks right** or **Still broken** on the result. For a clean repair, Mod Station keeps a local fingerprint beside the rollback files. If the same package returns under the same mod history, Repair can reuse a confirmed INI correction, restore lost generated or previously recovered assets, and check the result again. It requires the same app version and repair database. Changes to meshes, local shortcuts or other input files prevent a match. **Still broken** and **Roll back** exclude those results from reuse. A previous confirmation is labeled separately. Older logs without fingerprints cannot be replayed.

## Conflict resolution

With **Smart** on, running Repair for a single enabled character outfit gives that outfit priority. Mod Station turns off a second active package only when the selected outfit has verified draws and covers every direct draw and override in the competing package. **Undo switch** restores that selection while available. **Roll back** handles the actual file edits separately. Disable Smart to keep selection manual. Bulk repair, disabled targets, conditionally selected looks and mixed packages keep their current selection.

## Mesh reconstruction

Repair can recover a missing or truncated UV or skin-weight stream from another export inside the same package when the positions, indices and remaining attributes agree byte for byte. Conflicting donor data blocks recovery. The result uses a private buffer that rollback can remove. A damaged stride can be corrected when the vertex count, known layout, file contents and referenced triangles agree. Missing positions cannot be inferred safely from a matching index count.

Repair also recognizes compatible NPC exports. For example, an older Asha mod asks for 60,000 body vertices while its three streams hold 39,207. The reference layout uses 16-byte texture coordinates. Repair checks the layout, part offsets and highest index before moving the mesh to the current draw and setting its limit.

## Packages with multiple outfit versions

If the author says to pick one folder, Repair checks whether sibling folders contain independent copies of the same verified game draws. When the package title uniquely identifies one version, Repair keeps it and comments out the other INIs. All files remain in place. The repair summary names the chosen and paused folders. Roll back to restore the previous files. To choose another version by hand, roll back and add DISABLED_ to the front of each unwanted folder name. If the title is ambiguous, Repair leaves the choice to you. Exports with shared controllers, conditional outfit keys or incomplete meshes are excluded from automatic selection.

## Start here

1. Open a mod in the library and choose **Repair**. The app applies supported fixes immediately and saves a rollback copy. It works on disabled outfits too.
2. Open **Details** for the files and changes. **Logs** opens the saved report location. If the outfit needs files, follow the recovery instructions below.
3. Enable one outfit for that character. In ZZZ press **F10**, switch to another character and return. Test each appearance key, move the character and check close-up and distant views.
4. If the result is worse, choose **Roll back** and repeat the reload. Rollback checks the modified files against the saved versions before restoring them.

**Draws checked** counts complete draw plans recognized by the mesh validator. It can cover only part of an outfit. **Looks right** and **Still broken** save your own in-game result in that run’s local log folder. No files are uploaded. An old rating never certifies a new repair.

Open **Repair → Details → Check for fixes** to look for an updated repair database on the Mod Station GitHub releases page. If a newer compatible pack is downloaded, restart Mod Station and run Repair again. A failed check leaves the offline rules available.

To fix several outfits, select them in the library and choose **Repair selected**. To process the entire library, open **Bulk repair**, choose **All mods** and **Repair all**. Completed changes remain saved if you stop a batch. **Roll back last batch** uses the most recent batch that changed files. A newer repair, external edit or missing backup can prevent rollback for a particular outfit.

An overlapping shortcut or resource may be intentional when the mod uses conditional selectors. When Smart cannot establish full coverage, try enabling one outfit at a time. The bulk pass caches a snapshot of active INIs and refreshes it during the run. Recheck individual outfits if files were edited concurrently.

## Outfit target

Some mods replace only one in-game outfit. Open the mod in the library to see the requirement. In the city press **T** for Proxy Outfit. Belle Swimsuit Thicc uses **Summer Skies** and Wise Peaceful Beach Days uses **Peaceful Waves**. Wise’s Dinah variants target the **Leisurely Summer** and **Shroomy Wealth** hats with **Soaring Crane**. Their archive names and covers can look alike.

For a supported mod open **Change outfit** from the mod page or cover context menu. Select the in-game outfit you intend to wear. Choose **Default** for the normal outfit. Mod Station checks the geometry, draw ranges, the size of new buffers and overlaps with active mods for this character. Review the result, then choose **Apply change**. The preview does not edit the mod. The picker uses local mod resources and never changes ownership or equips a cosmetic. Press **F10**, reload the area once and check movement and shortcuts. Select **Original** to undo a conversion while keeping edited keys. Return to Original before running Repair. A copy of the source INI is kept under `OutfitTargets` in the app data folder.

For a pack with multiple looks, select the source look first, then **Default**. Where a bundled Default INI would draw the same parts, the preview warns you. Applying pauses the overlapping overrides in the same transaction. **Restore original** reinstates them. Edited keys stay in place. Changes apply across presets. Restore before updating a converted mod.

The catalog includes a Default route for every named alternate outfit with a distinct body or torso in the bundled reference data. Some outfits already share the same body hooks. An accessory, texture edit or alternate form alone does not establish a separate body. The separate Ellen face and Komano Manato texture routes cover specific components only.

Mod Station checks the original draw IDs, triangle ranges, stream layouts and joint indices. It projects whole triangles, converts texture coordinates and preserves conditional index ranges. Supported exports include separate and integrated necks, older equivalent hooks and multiple bindings to the same conditional index buffer. Community mods with their own skinning or shader controllers can still require individual work. If the check fails, the preview leaves the files alone.

Some mods provide a replacement mesh for one draw and only change textures on a secondary part of the original outfit. For example, Wise’s Peaceful Speedo binds a custom body in the first draw. Its secondary body section only supplies textures to the game. Change outfit verifies the actual replacement indices and leaves those secondary textures on the original outfit. The unused index file is never attached. Repair can verify the active body without rewriting the secondary pass. If a custom draw still cannot be verified, the picker identifies the affected component.

The converter is experimental. It draws geometry only from the user's mod. The additional default mappings estimate joint correspondence from shared vertex weights and joint positions in pinned importer references. A weighted score chooses between different target components for each triangle. A small unmatched helper influence (at most 5% total per vertex on estimated routes) can follow the strongest remaining joint. Larger unknown influences block conversion. Check for seams, movement and clipping after reloading. An accessory that depends on the original outfit's own textures or shaders may stay on that outfit. A file check cannot verify appearance in ZZZ.

To reproduce the experimental default mapping table, install NumPy and SciPy and run `python tools/build_default_targets.py path/to/PlayerCharacterData --check` against the importer revision in that script. The application uses the checked-in table offline.

## Missing files

* **Restore files** uses the exact GameBanana release in the installation receipt. It checks the listing and archive, compares the local and archived resource declarations, and restores supported missing buffer, index and texture files. Existing files and local shortcuts stay in place. You can cancel while downloading.
* **Get base files** appears for recognized add-ons. The original Lucy Schoolgirl helmet add-on needs Lucy Schoolgirl Cosplay. Yixuan’s black and white override needs Tales of Ying & Yang. Mod Station checks the pinned pair and custom asset signatures, then fetches the missing files from the required release. The custom helmet and dress choices are retained.
* Recovery is an explicit action on a single mod. Bulk repair runs offline. If the original release has gone away, changed, or never contained the files, obtain the creator's matching base or update. Manually copied mods can lack a receipt. ZIP works directly. RAR and 7z require a supported 7-Zip installation.
* For certain incomplete outfits the app can remove a broken override so the game supplies the original part. That restores visibility with stock geometry or textures. It cannot reproduce missing custom artwork. Unused declarations, including some menu images and explicitly hidden parts, can appear as information.

## If part of the outfit is still missing

ZZMI can keep the previous vertex allocation until a model reloads. If switching away and back fails, restart ZZZ with the outfit enabled. Belle’s School Day Fashion ponytail returned after a character swap with its 7,471-vertex mesh already correct.

* **F10 swap protection** in Settings is on by default. Mod Station checks the locally installed position, joint and UV streams, then writes numeric reservations in `Mods/ModStation-F10.ini`. It covers verified disabled outfits without loading their meshes or executing their commands. ZZMI allocates space when the game creates a buffer. Press F10 and reload the area once after initial setup or a new maximum. An existing buffer cannot grow during F10. The extra space can use more graphics memory. Turning the setting off removes only an intact generated file.
* **Protect swaps** stores a small `SwitchboardReserve` INI in the character folder, reserving room for verified meshes even when the outfit is off. This can consume additional graphics memory. Choose **Remove reserve** to undo it. Manually moving or deleting a mod can leave its reservation behind.
* **Rebuild draws** offers an extra pass on supported meshes that already fit. Try it if parts still disappear after the model reloads. **Match vertex counts** can also appear for ambiguous padded draws. The app leaves intentional partial draws and unsupported layouts for review.
* A card warning can mean an old release date, superseded resource ID or older face layout. The age reference is September 16, 2026. A date warning can remain after a successful repair. A clean card or file check cannot prove the picture in ZZZ is correct.

The app keeps reports, original INIs, resulting INIs and copies of generated files under `%LOCALAPPDATA%\ModStation\Repairs`, or `%LOCALAPPDATA%\Switchboard\Repairs` for installations using the earlier data directory. Each repair runs the applicable rules again until the proposed files stabilize. It records a single rollback point per outfit for the changes from that action. A no-change check leaves the previous rollback available.

## What changes on disk

| Symptom | Evidence and correction |
| --- | --- |
| The game shows the default outfit | Match historical resource IDs, first-index constraints, texture roles and companion streams to a current component. Reconnect local resources and place supported shared maps at the appropriate indexed draw. Anby Drip’s hair and body need separate map assignments even when a game ID is shared. |
| A head floats or body parts vanish | Check position, blend and UV lengths, index data, draw ranges and the skinned output limit. Rebuild verified legacy Position draws at the Blend hook and issue the appropriate indexed pass. Koleda’s old export had an inactive limit. Lifeguard Trigger requested 192,000 vertices from three 191,987-row streams. |
| One preset fails while another works | Validate each supported selector separately. Preserve hotkeys, outer manager conditions, hidden alternatives, and independent color choices. Correct bindings before a draw and remove proven redundant commands. A mod that names an external controller still needs that controller. |
| A skin is stretched, deformed or has broken textures | Convert supported historical vertex layouts, UV channels and joint mappings into private buffer copies. Rebuild known split or combined components only with a matching profile. Original buffers remain intact. |
| A few skin weights are invalid | Recover data from verified duplicates. A tightly bounded repair can estimate isolated all-invalid weights if connected and nearby surfaces agree on the joints. The log calls out estimates. Check movement in ZZZ and roll back if the motion is wrong. |
| A resource is missing or empty | Reconnect a unique local file, match a complete sibling mesh when every stream is verified, or offer original-file recovery. Retire a known unused empty index placeholder only with evidence the part is intentionally hidden. |

### Recent examples

* **Belle Simple Pantsu** used an old combined hair and leg mesh. An ID-only migration shifted vertices onto unrelated joints. Repair recognizes both historical and previously relabelled copies, separates the verified stock head region, restores native hair, reindexes the leg triangles and binds the jacket and leg variants to current joint palettes. A changed head or an unverified selector branch blocks the conversion. The original buffers stay intact.
* **Wise Peaceful Beach Days** needed the second shirt panel to reuse the colour selector. This mod and **Belle Swimsuit Thicc** also have shortcuts that can go inactive during cached poses. Repair refreshes the activation flag on a verified indexed body draw.
* **Belle Vest Toggle** requested 7,416 body vertices from files with 5,096. Repair restores the key’s missing activation flag, moves the draw after the correct binding, and converts the UV stream from 20 to 24 bytes per vertex. It also checks for old joint assignments in previously converted copies. The original game branch stays available.
* **Corin with new doll** and **Nicole Slight changes** have six and seven missing animation weights respectively. The original values are unknown. For these exact meshes, Repair estimates the missing rows in a private copy. It checks matching weights around Corin’s damaged triangles and interpolates Nicole’s from connected triangles. After F10, change characters and check movement before keeping the result.
* **Burnice White** had a gated hair draw requesting 6,714 vertices from streams that held 5,409. Repair corrects that draw and preserves the allocation shared with the game’s original pass.
* **Nicole Demara** had a master INI that switched between two outfits. Repair checks each option in isolation, moves the draw after its resource bindings and reserves space for 4,658 hair and 21,971 body vertices. It keeps both selection conditions.
* **Evelyn Chevalier** had two body draws whose command lists used different orders. Repair follows each selector value to the corresponding files, even when the file numbers have gaps. A separate malformed shoulder selector still needs review.
* **Lucy High Waisted** shipped without the geometry for two independent game parts. After checking the supplied mesh files and the original draw pattern, Repair lets the game draw those parts. This uses the stock shapes and keeps the outfit’s texture checks. An intentional hide or a partial replacement prevents this fallback.

A hard geometry check detects conditions such as drawing beyond a buffer. Passing the check does not establish that a shader ran, the right skin was selected, or every animation looks correct. Custom loader formats, arbitrary missing author assets, unknown skeletons and conflicting mods can require manual work. Repair leaves an incompatible custom index format untouched.

## Reference data and verification

The embedded data covers 106 character and outfit variants. The reference set includes 384 historical character files starting July 12, 2024. The importer snapshot dates to December 23, 2026. Later patches and individual skins can differ. The app uses these tables offline.

* [Model importer asset history](https://github.com/Satan1c/ZZ-Model-Importer-Assets/tree/d61069fdd5e08dd1c31d46c8e86b691a4cffa4c8/PlayerCharacterData) supplies resource IDs, layouts, components, texture roles, object classifications and first indices.
* [ZZMI tools v3.2](https://github.com/Satan1c/ZZMI_tools/releases/tag/v3.2) and [ZZZ Mod Fixer](https://github.com/Vonksdesu/ZZZ-Mod-Fixer/tree/0aa483d6) provide additional historical links. The generators read literal metadata. No third-party fixer is executed.
* The [face fixer](https://gamebanana.com/tools/24133) describes the 36 to 48 byte transition. The [Jane migration](https://github.com/Satan1c/ZZMI_tools/wiki/Jane-2.5-fix), [index and vertex repair](https://gamebanana.com/tools/24146) and [slot fixes](https://gamebanana.com/tools/20096) describe other layout changes.
* See XXMI’s [override parsing](https://github.com/SpectrumQT/XXMI-Libs-Package/blob/v1.4.6/DirectX11/IniHandler.cpp) and [buffer creation](https://github.com/SpectrumQT/XXMI-Libs-Package/blob/v1.4.6/DirectX11/HackerDevice.cpp) for why an in-game model reload matters.

The repair database has 511 component profiles, 409 layout records, 89 historical component layouts and 103 face profiles. These counts include skins and components. They do not measure success rates. `repair_data.txt` stores historical destinations and first-index mappings. An exclamation mark blocks global substitution. The scoped rules in `context_data.txt` and `texture_slots.txt` use local component evidence to resolve shared resource IDs.

The [independent verification tools](tools/verification/README.md) check both sides of a repair and provide separate [weighted geometry checks](tools/verification/WEIGHTS.md). Retain the report for the exact build you tested.

### Rebuilding the tables

Run these commands from the repository root with a local reference snapshot. The first directory contains `data/Name.json`, `data/Name.py.txt`, `past/Name_revision.json`, `history/` and `old.json`. The second contains historical and current format metadata named by Git blob ID with a `.fmt` extension. Only the generated text tables are required in the compiled application.

```powershell
$ref = "path/to/repair-lab"
python tools/build_context.py "$ref"
python tools/build_draws.py "$ref/data"
python tools/build_outfit_profiles.py "$ref" "path/to/format-blobs"
python tools/build_texture_slots.py "$ref"
cargo test --release --locked
python -B -m unittest discover -s tools/verification -p "*test*.py"
```

## Maintaining repair rules

The initial pack in `src/repair_recipes.json` targets importer snapshot `d61069f`. It adds 65 scoped historical ID aliases to the existing profile and texture tables. A conventional export with a missing UV binding, UV section, skin binding or skin draw must match its surviving component hooks, file sizes, complete indexed draws and last vertex before the repair can be saved. Historical first index and count filters are updated as a pair when they match one compatible revision. Conditions and preset selectors outside the damage remain intact.

* Recipe pack 6 pairs Zhu Yuan BH Textures MegaToggle v6 (1899683) with the author's required eleven-look base (1290815). The other download on the base page only covers six looks. The repair checks both controllers' resource names, paths, strides and formats before filling absent variant folders. Existing textures, shaders, controls and configuration edits stay in place. Menu exports with shared streams are checked against the final indexed vertex for each choice before any draw count changes.
* Recipe pack 5 recognizes older position-driven outfits with a blank vertex limit. F10 swap protection checks the position, skin and UV files against the declared draw and verifies the last referenced vertex across the complete index ranges. It can reserve capacity for a disabled outfit before Repair. Only numeric limits go into ModStation-F10.ini. A newly added or increased limit in Repair prompts a character switch, since F10 cannot resize an existing buffer.
* Zhu Yuan Straitjacket (2024) needed 44,450 body vertices where the previous reservation covered 27,900. The player confirmed a correct render after switching away and back. The body and hair use their own verified counts. No joint changes were needed.
* Belle Alt Outfit combines custom hair and legs in a single historical buffer. The extra conversion is pinned to all four input streams. The mapping was checked against corresponding weighted vertices from the old and current reference models. Separate triangles keep both parts, including the 3,860 hair vertices. The conversion rejects mixed triangles. It removes two obsolete influences only at weights up to 0.002, normalizes rows, and uses separate current draws for hair and legs. The body gets its own joint and UV conversion. The original buffers stay in place.
* The Qingyi Clothing Break add-on from file 1416081 needs the base from file 1415009. The 15 missing assets can be restored automatically from an installed sibling folder when each file matches the release digest. Otherwise the individual repair screen offers the pinned base download. The other file on the same listing has different geometry.
* A layout difference by itself can reflect an intentional export or a stale reference. Custom layouts stay intact. Check them in ZZZ before approving a conversion.

Run `python tools/repair_case.py OPERATION_FOLDER` on a repair snapshot or pass `--before original.ini --after working.ini`. It prints review candidates, including any saved visual verdict from that run. Optional `--gguf MODEL.gguf` asks a locally installed llama-cli for a second opinion using only the draft metadata. This utility never installs proposals. Check candidate roles, layout, skeleton, texture slots and unaffected outfits before promoting a rule. Run the synthetic tests and the [isolated fixture runner](tools/verification/runner/README.md), verify a second repair makes no changes, verify rollback and test the result in ZZZ.

To publish a compatible update, preserve prior rules, increment the revision and attach the complete JSON as `repair-recipes-vN.json` to a stable release on the configured repository. The app verifies the asset length and GitHub digest, validates the schema and importer snapshot and caches the pack for the next launch. A new importer snapshot or conversion algorithm requires a new application build. No installer or rule pack is published by a local build.
