<p align="center">
  <a href="https://js664.github.io/mod-station-zzz/"><img src="website/assets/mod-station.svg" width="128" height="128" alt="Mod Station's Banana Bangboo"></a>
</p>

<h1 align="center">Mod Station for ZZZ</h1>

<p align="center">
  Browse GameBanana, save outfits and switch your whole roster in Zenless Zone Zero.
</p>

<p align="center">
  <strong><a href="https://js664.github.io/mod-station-zzz/#download">Download for Windows x64</a></strong>
  &nbsp; · &nbsp; <a href="#get-started">Setup guide</a>
  &nbsp; · &nbsp; <a href="https://github.com/js664/mod-station-zzz/releases">Release notes</a>
  &nbsp; · &nbsp; <a href="https://github.com/js664/mod-station-zzz/issues">Report a bug</a>
</p>

## Get started

1. **Set up ZZMI.** Install [XXMI Launcher](https://github.com/SpectrumQT/XXMI-Launcher) and select ZZMI for Zenless Zone Zero.
2. **Install Mod Station.** Run `ModStation-Setup.exe` and open **Mod Station for ZZZ** from Start. ZIP, 7z, RAR and the Visual C++ runtime are included.
3. **Connect your library.** Confirm the detected folder or select **Choose folder** and pick the XXMI Launcher, ZZMI or Mods directory. Mod Station checks that it can write to the library and its parent.
4. **Try an outfit.** Choose a character and install a mod from GameBanana. Switch it on, then press <kbd>F10</kbd> in ZZZ.

> [!IMPORTANT]
> Mod Station is an unofficial tool. Back up your mods before making bulk changes and check the game’s rules before using third-party mods.

<details>
<summary><strong>Where is my Mods folder?</strong></summary>

The default location is `%APPDATA%\XXMI Launcher\ZZMI\Mods`. Organize manually installed files as `Mods\Character\Mod name\mod.ini`. To switch locations later, finish your downloads and use **Settings → Sidebar → Set up on next launch**. Advanced profiles can set `MODSTATION_MODS` to an absolute path to bypass detection. The installer works without a separate installation of 7-Zip, GitHub CLI or Rust.

</details>

<details>
<summary><strong>Where are my settings and backups?</strong></summary>

The app keeps its settings, downloaded thumbnails, archive and backups under `%LOCALAPPDATA%\ModStation`. If you used Switchboard, it continues using `%LOCALAPPDATA%\Switchboard` so your history stays available. The older `SWITCHBOARD_MODS` override is still supported.

**Delete permanently** removes the selected mod folders and their contents from disk. Disable the mod first. If ZZZ may still be using it, choose **Reload & delete** and switch to the game. With the standard ZZMI binding, Mod Station tries F10 once when ZZZ is in front. It waits for ZZMI to save a fresh marker after the reload or for ZZZ to close. Wait for confirmation before removing files. You can cancel while waiting. The same check applies when single-mod confirmation is off. Custom bindings and portable overrides use manual reload. Review the full selection first, including entries hidden by a Storage filter. Undo cannot recover deleted files. Existing archives and previous versions saved by Updates stay in Storage until you delete them there.

</details>

<details>
<summary><strong>Why hasn't a change appeared?</strong></summary>

Open the mod or right-click its cover and choose **Change outfit**. **Replaces** shows the in-game outfit you need to wear. For a multi-outfit pack, pick the look you want first. Choose **Default** to preview it on the normal outfit. Review possible conflicts and disk space, then select **Apply change**. To undo, select the outfit marked **Original**, then **Restore original**. The mod stays enabled or disabled as before.

Outfit conversion is experimental. It edits local mod files and leaves cosmetic ownership unchanged. Some outfits have different rigs, and hair or clothing movement may change. The picker only appears for recognized configurations. See the [outfit compatibility notes](REPAIRS.md#outfit-target).

Press **F10** with ZZMI running. After first enabling **Settings → F10 swap protection** or installing a larger mesh, reload the area once. Mod Station reserves space for the largest verified installed meshes, including disabled outfits. See the [repair guide](REPAIRS.md) for limitations.

</details>

## Everyday controls

Choose **Enabled** beside **Other** to see active mods from every character and category. Search by character or mod name, click a cover to edit it, or use its switch to disable it. Press Ctrl+Z to undo a toggle.

| To do this | Use |
| :--- | :--- |
| Toggle an outfit | Middle-click its cover |
| Undo a switch | <kbd>Ctrl</kbd> + <kbd>Z</kbd> |
| Open the quick switcher | <kbd>Ctrl</kbd> + <kbd>Shift</kbd> + <kbd>Q</kbd> |
| Search your library | <kbd>Ctrl</kbd> + <kbd>F</kbd> |
| Rescan your mods | <kbd>F5</kbd> |
| Apply changes in ZZZ | <kbd>F10</kbd> |

<details>
<summary><strong>Library shortcuts</strong></summary>

- **Middle-click** a mod to toggle it. **Ctrl+Z** steps back through up to 20 consecutive outfit switches. Deletion remains permanent.
- **Double-click** a sidebar portrait to randomize its outfit. **Ctrl+Shift+R** randomizes the current character.
- **Right-click** a cover for the menu or hold the button for the action wheel. Click a command or slide and release. **Esc** dismisses the wheel.
- Drop up to 25 ZIP, RAR or 7z archives on a sidebar character or the open library. Confirm the destination to install them disabled. The installer includes 7-Zip for RAR and 7z.
- **Settings → Controls** changes shortcuts and mouse behavior. **Settings → Appearance** adjusts character artwork or turns it off. Reduce motion also skips the startup animation.

- **Ctrl+click** a cover to select it. **Shift+click** adds a range in the current view. Drag one cover or a selection onto a sidebar folder to organize mods without moving their files.
- **Right-click** a character to revisit recent outfits or randomize. Right-click a mod to change its cover. Drag to frame the picture and adjust the zoom.
- **Ctrl+wheel** resizes library and store covers. Use the mouse thumb buttons or **Alt+Left** and **Alt+Right** for navigation. Scroll through photos in the full-screen viewer.
- Open **Settings → Appearance** for accent color, patterns, sidebar width, motion and optional sounds.
- In **Storage → Duplicates**, review matching copies before permanent deletion. **Select disabled** skips enabled mods. Copies saved in folders, favorites or presets are protected. Each group keeps a verified copy.

</details>

## Guides

<details>
<summary><strong>Discover mods</strong></summary>

**For You** combines new and updated releases, chart leaders, favorite characters and followed creators. Ranking runs locally using favorites, follows, bookmarks, downloads and outfits you enable. It does not record clicks or viewing time. When enough choices are available, every fifth slot explores outside those preferences. Repeated creators and characters move down. Hover a cover badge to see why a mod appears.

Select **+ Follow** beside a creator on a mod page or on their profile. **Following** lists their ZZZ releases newest first. **Creators** lets you review and remove local follows. Use **Browse** for the usual catalog, filters, search and sort. Character stores still open directly into their own catalog.

**Rising** tracks movement across the first 40 listings in each of five GameBanana charts for downloads, views, likes, newest and recently updated. While Mod Station runs, it checks roughly every 20 minutes and keeps public counter observations locally for three days. It can keep measuring recent releases for two days after they leave the charts. Results cover sampled mods and depend on when GameBanana refreshes its counters.

The first visit needs two observations at least ten minutes apart. Hover a gain badge for the measured window, typically six hours. Overall ranking emphasizes the latest hour and considers acceleration and chart climbs. Select a metric to rank only by that activity. Refresh to see new measurements without losing your place to automatic reordering.

The design draws on [X’s Home Mixer](https://github.com/xai-org/x-algorithm/tree/303c941ad2758d42e51c1224782d25782e9dcdb6/home-mixer) for combining sources, filtering candidates and reducing creator repetition. Mod Station uses its own local scoring rules. GameBanana receives normal catalog requests including character categories and creator IDs.

</details>

<details>
<summary><strong>Switching presets</strong></summary>

- Click the preset bar at the top of the library. Select the character tab to switch only their mods, or **Global** to save or apply a setup across all characters and Other. The current preset name and accent appear in the header.
- **Save current setup** opens the name field in place. Enter a unique name and choose **Save & use**. Press Escape to cancel. Choose **Apply** to switch, **Reapply** to restore the saved settings or **Unlink preset** to keep your current mods without an active preset.
- The pencil opens the preset editor. **Manage** shows the current setup and how many mods each preset will enable or disable. Expand a row to change its accent or delete it.
- Finish customizing a skin in ZZZ and press **F10** to flush the menu settings before saving. To update an existing look, choose **Edit → Capture settings → Save changes**. Renaming or duplicating a saved look preserves its settings.
- Both scopes include disabled mods. Mod Station uses the latest values ZZMI has saved for persistent numeric options, including sliders in separate INIs. When ZZMI clears disabled mods, it falls back to the last observed values, then the mod defaults. Controls that exist only in game memory cannot be captured.
- When you apply a look, Mod Station matches controls against the installed INIs. It stages a one-time command in each affected mod’s ModStation-Skin.ini for the next reload. A disabled mod picks up the look when you enable it and reload. The preset does not lock the menu or overwrite ZZMI’s user file. Unmatched controls are skipped.
- Toggle a mod or edit a shortcut to leave the affected preset. The saved version stays intact. Press **F10** after applying a preset, even when two looks use the same mod. Pins, covers, names and display preferences have no effect on a preset.
- Click a preset name on the **Presets** page to inspect its saved mods. Click again, use **Collapse**, or press Escape to close. **Browse all** (Ctrl+F) searches across characters and global presets. If a folder is missing, choose **Fix links** to open the editor.
- Click the pencil next to a preset on the top bar or Presets page. Rename it, change its accent or select mods by clicking covers. **Selected** shows only members. **Use enabled mods** replaces the draft with the current selection for that scope. Choose **Duplicate** to save a separate copy. Saving leaves your live mods alone. If you changed the active set, select it again to apply the new version.
- When a folder moves, check the suggested match and click **Reconnect**. If the editor has no unique match, click **Choose replacement** and select a cover. **Remove from preset** only removes the saved link.
- Open the floating switcher with **Ctrl+Shift+Q** while Mod Station has focus or click the arrow beside the logo. Use **1** for mods, **2** for character presets and **3** for global presets. Pin it to keep it above other windows. After pressing **F10** in ZZZ, click the pending indicator to clear it. Mod Station does not monitor keyboard input in the game.

</details>

<details>
<summary><strong>Outfit controls</strong></summary>

The **NSFW** switch in the bottom left controls actual ZZMI outfits. Open it or press **Ctrl+Shift+N** to review active mods. GameBanana ratings and name matches provide starting labels. Check unrated items and click any row to correct a match. **Show all** includes disabled mods. **Save labels** leaves your outfit selection alone.

Choose **Pause** and press **F10 in ZZZ**. Mod Station remembers the outfits it disabled, including across restarts. Turn the switch back on to restore that set and press **F10** again. The store filter is independent. A preset that would enable a paused outfit must wait until you restore it.

</details>

<details>
<summary><strong>Move a library or make a backup</strong></summary>

1. Open **Manage → Transfer**. In a narrow window, look for the two arrows. Export to a new `.mstation` file outside the Mods folder.
2. Choose **Transfer** for a smaller package. It saves GameBanana file IDs and checksums, INIs, customizations, local mods and files that cannot be linked to an exact download. Choose **Offline backup** to include all supported files from enabled and disabled mods. Keep an offline copy if a mod might be removed or you have manually changed assets.
3. On the other PC, set up ZZMI, open **Transfer → Import file**, and select the package. Review **View mods** for the saved states, installed sizes and source of each mod. Choose whether to restore on/off states, change matching shortcuts in existing mods and bring over appearance and sidebar options.
4. Queue missing mods and keep the package in place. New folders install disabled. **Downloads** lets you pause and restart the import. The app verifies the assets and skips mismatched or unavailable files. **Retry skipped** checks for exact versions again. Use **Locate file** if the package moved.
5. In **Downloads → Review**, click **Apply settings** to finish. If everything is already installed, you can apply from the initial preview. Presets, bookmarks, favorites, aliases and covers merge into your library. The app backs up existing settings and changed INIs in `Backups\Import-…` under its local data folder. Unrelated mods remain untouched. Press **F10** in ZZZ to load changes.

Packages may contain private settings and mod assets. Keep them private, and only import files you trust. The package excludes the game, launcher, ZZMI files outside mod folders, archived removals, download history and old backup directories. The receiving PC keeps its content filter, automatic update preferences and warning settings. A linked file can disappear from GameBanana after export. An offline backup avoids this dependency.

</details>

<details>
<summary><strong>Managing your library</strong></summary>

- **Settings → Hide creator popups in all mods** suppresses standard ZZMI “Created by” and “Made by” messages. Press **F10** after changing the setting. The helper applies automatically to newly enabled outfits, leaves other messages visible and never edits the author’s INI.
- Star characters directly from the sidebar. **Other** stays pinned above Favorites and Characters. It collects UI, Bangboo, uncategorized skins, miscellaneous mods and unknown folders. Filter by type, then click the sort button to cycle through default, A-Z, newest and largest. Select All acts on the current filter.
- Click **Default** beside Characters or open **Settings → Character order** for **Recently changed**. Mod changes move the character up. Visiting a character does not affect the order. Pinned characters stay in Favorites.
- Hover over **Folders** and click **+** to group mods across characters. **Manage mods** lets you search and select several at once. A mod can belong to multiple folders. You can also right-click a mod and choose **Organize in folders**.
- Use the switch on a folder card to enable or disable that mod. Click its cover for details. The orange back arrow, mouse Back button, **Alt+Left** or **Esc** returns to the same folder and keeps your search and scroll position.
- Open a folder and choose **Edit** to rename, recolor, move or remove it. Removing a folder keeps every mod installed. Choose **Repair** to review a repair batch for that folder.
- Click **•••** beside a mod’s switch for **Repair**, **Open folder**, **Reset shortcuts**, **Archive** or **Delete**. Choose **••• → View archive** in the character header to restore an archived mod. Restored mods start disabled and keep their folder memberships.
- Choose **••• → Select mods** in the character header to start multi-select. Click cards or use Ctrl+A, then choose Folders, Repair or Delete. Review the selection and confirm **Delete permanently** to remove all selected folders.
- The square Browse for new mods card opens that character’s GameBanana catalog.
- Smart starts on. When enabling an outfit it disables same-character mods that override matching draw ranges or texture bindings. Custom scripts may hide a conflict. Choose **••• → Smart switching** to turn it off for independent switches. Undo reverses the whole change.
- Launching Mod Station again brings back the existing window. If an older copy is finishing a transfer, new installs wait in a saved queue and start automatically. Downloads opens beside the sidebar. Back returns to the previous view. Transfers continue while you browse. The app remembers the queue order, paused state and recent results. Files with a checksum can resume from saved parts when the server supports range requests. Other files restart safely. Mod Station distributes parallel ranges across GameBanana’s gateway addresses, retries slow ranges on a cache that is already delivering the file, and keeps healthy ranges running during temporary outages. A transfer with no progress for 24 seconds or less than 64 KiB in 45 seconds yields its place. Interrupted connections get one more automatic attempt, even if the queue has only one job. Rate limits and permanent errors are reported without automatic retries. Cancelling discards the partial file unless another queued mod needs the same archive.
- Bookmarks are separate from favorite local installs. The store remembers the previous page, search and scroll position when you return from Bookmarks. Store rating filters also apply to saved listings. If file information is unavailable, the listing stays visible.
- Choose **••• → Grid size** in a character library or **S / M / L / XL** below the store to resize covers. The library refreshes automatically after file changes. Press **F5** for an immediate rescan. **M** is the default and fits three columns at the standard window size. Your selection is saved automatically.
- **Settings → Appearance** changes the sidebar width, mod card size and default accent. Active presets temporarily use their own accent. Click a mod cover to open its details, then the preview to enlarge it.
- Updates checks GameBanana files with source IDs. Check now refreshes the list. Review means you need to verify the proposed variant. Auto-update is off initially. Enable it to check on startup and every six hours while running. Only unambiguous replacements with matching file names qualify. Updates preserve the enabled state and matching shortcuts. Incompatible shortcut layouts stop an update. Previous versions go to Archive. Other local changes may need reapplying. Use Downloads to cancel queued transfers.
- Check **Repair → Details → Check for fixes** for compatible database updates. Save an in-game result with **Looks right** or **Still broken** in the repair summary. Only your local repair log receives this information.
- Open **Tools → Bulk repair** in the sidebar. Choose the character or All mods, including disabled folders. Stop takes effect between mods. Roll back last batch restores only the saved batch and skips newer or modified repairs. Press F10 in ZZZ after applying or reversing a batch.
- Storage shows the largest mods first. Click covers to select or deselect multiple mods. Review deletion lists every selected folder, including those hidden by search or filters.
- Click a sidebar character to return to its local library, including from GameBanana. Hover a character to see the installed count on their portrait. Click the banana on the right to open their store. Hover the portrait to magnify it. For supported characters the first hover fetches a higher-resolution portrait from Enka.Network and caches it locally. Offline, the existing portrait remains available. Star characters and mods to pin them.
- Use the gear beside the update icon to reorder navigation and library sections, collapse groups or reset the sidebar. Search includes folded groups. Windows animation preferences control motion.
- **Open mod** appears after installation. After it fades, use Downloads → View in library.
- Possible conflicts flag enabled mods within one character or category that override overlapping game resources. Conditions can make a pair compatible. Dismiss keeps the reminder until the overlap clears. Settings lets you mute warnings. Right-click a mod to edit its name or cover. Both stores offer Hide installed. Sound and volume are in the manager.

</details>

<details>
<summary><strong>Inside the app</strong></summary>

Right-click a library card and choose **Archive** to keep its files outside ZZMI. In **Storage**, filter to **Archived**, select one cover and click **Restore** to return it disabled. Restoring never replaces an installed mod. **Delete** permanently removes the selected folders after confirmation and skips the Recycle Bin.

| Feature | How it works |
| --- | --- |
| **Disable all mods** | Open **Tools → Updates → Disable all mods**. Review the enabled count and confirm. This includes Other. **Restore mods** brings back the previous switches, even after restart. Disabling again replaces that restore point. Press **F10** after either action. |
| **Library** | Toggle a mod without losing your place. Open its cover to edit a shortcut. Click **Default** beside Characters to sort by recent mod changes. Switch back there or in **Settings**. Pinned characters keep their own section. |
| **Store** | Browse all ZZZ mods or one character. Switch between **Gallery** and **Description** while the file list stays visible. Open **Description** in the library for the creator’s notes or an included readme. Click the bookmark on a cover or mod page to save it. **Bookmarks** searches saved titles and authors. Click the **Installed** badge to open your local copy, even when disabled. A count such as **1/3 installed** means other files are available. **Other version** means your installed file is no longer listed. **Hide installed** keeps listings with uninstalled files visible. Matching uses GameBanana IDs in the local install receipt. Manually copied folders without IDs cannot be matched reliably. |
| **Creator profiles** | Open a creator from a store listing, a linked library mod or **Following → Creators**. The banner uses their filtered mod covers. Collapse it for a larger grid. **Mods** lets you search, sort, bookmark and install their ZZZ uploads. **About** shows their public title and GameBanana account stats. Following is local to Mod Station. **Back** or **Esc** returns to the previous mod. The banana button opens their full GameBanana profile in your browser. |
| **Presets** | Save, edit, duplicate or reconnect character and global presets. **Transfer** exports your library and settings. |
| **Queue / Downloads** | Pause, resume, reorder, retry or cancel. The queue remembers where you left off when the app closes. New installs start disabled. The installer supports ZIP, RAR and 7z out of the box. |
| **Repair (early alpha, opt-in)** | Try to fix supported outfit draws, IDs and texture bindings across your library. Restore missing files on individual mods and roll back changes. See the [repair guide](REPAIRS.md). |
| **Storage** | Find large mods and review a selection before deleting. Permanent deletion skips the Recycle Bin. |

**Shortcuts** &nbsp; <kbd>Ctrl</kbd> + <kbd>F</kbd> Search &nbsp; · &nbsp; <kbd>F5</kbd> Rescan &nbsp; · &nbsp; <kbd>Esc</kbd> Back &nbsp; · &nbsp; <kbd>Ctrl</kbd> + <kbd>Z</kbd> Undo &nbsp; · &nbsp; <kbd>Ctrl</kbd> + <kbd>Shift</kbd> + <kbd>Q</kbd> Quick switcher

</details>

<details>
<summary><strong>App updates</strong></summary>

The GitHub and GameBanana editions use the same Windows profile. To switch, close Mod Station and run the other installer under the same Windows account. Open it once to resume your existing library, presets, preferences and queued downloads. No export or second copy of your mods is needed. The installed edition sets the source for future app updates. Optional repair database updates use GitHub in both editions.

Click the update icon beside Settings for the installed version, release notes, and manual checks. Checks run at startup and every six hours. The update icon turns yellow when a newer stable installer is available. Opt in to **Auto-update** to stage a verified installer and run it on normal exit when transfers and repairs are idle. Restart & install applies it immediately. This control is separate from the GameBanana mod updater.

</details>

### Repair (early alpha)

Repair is off by default, including on upgrades. To try it, open **Settings → Sidebar → Mod repair** and confirm **Enable alpha**. This reveals the repair actions described in this guide. Most broken outfits may still fail. Back up your mods and test one at a time. Disabling the feature hides the actions and preserves your edits and rollback history.

If an outfit looks wrong after a switch, press <kbd>F10</kbd> in ZZZ, then switch away from the character and back. If it still looks wrong, check which base outfit the mod replaces. The [repair guide](REPAIRS.md) covers supported fixes, backups and rollback.

## Build from source

Use current stable Rust with the Windows x64 MSVC toolchain, Visual Studio C++ Build Tools, a Windows SDK and 7-Zip for the archive test.

```powershell
cargo test --release --locked
cargo build --release --locked
```

Open `target\release\ModStation.exe`. The app uses Rust and [GPUI](https://www.gpui.rs/). The checked-in repair tables are sufficient to build the app.

<details>
<summary><strong>Installer and app updates</strong></summary>

Run `tools\prepare-installer.ps1` on an x64 build machine with 7-Zip and the Visual Studio redistributable files. This stages 7-Zip 26.06, its corresponding source and license notices and Microsoft’s app-local runtime in `target\installer-deps`. The script verifies release checksums and the runtime signature. Build the release as above and compile `ModStation.iss` with Inno Setup 6 on Windows. The default executable path is `target\release\ModStation.exe`. For a custom Cargo target directory, pass `"/DBuildDir=$env:CARGO_TARGET_DIR\release"` to ISCC. Distribute `dist\ModStation-Setup.exe`. The installer registers a per-user uninstaller. Removing the application keeps the mod library, settings and archives.

For distribution run `tools\package.ps1` after staging dependencies. It builds the GitHub edition by default. For the GameBanana edition pass `-GameBananaToolId` followed by the numeric ID of **your own** ZZZ Tool listing. The script sets the compile-time variable `MODSTATION_GB_TOOL_ID` for that build only. Never publish a test build with a placeholder ID.

Upload the generated ZIP to the pinned Tool listing. Set the file version to the Cargo version and paste the generated `sha256:…` line from `description.txt` at the start of the file description. The updater checks the public listing, file version, scan status and archive size. It accepts a ZIP containing only `ModStation-Setup.exe` and verifies the installer digest before launch. The checksum relies on control of the listing. It is not a code signature. Include a link to the matching public source tag on the listing.

Use tags matching Cargo versions and attach **ModStation-Setup.exe**. Beta clients check both beta and stable releases. Stable clients ignore prereleases. The updater uses GitHub’s public API and validates the downloaded length and SHA-256 digest before running the installer. A source push alone does not trigger an update.

The [website](website/) deploys to GitHub Pages when a release is published or edited. Attach the installer before publishing. The build selects the newest published release with a completed Windows installer, including betas. The page also checks for late uploads on load and keeps the built link if GitHub is unavailable. Run **Actions → Publish website → Run workflow** to refresh the site after a late upload.

</details>

## Before you install mods

Only install files from authors you trust. Archive checks cannot verify what a shader or script does. Store ratings come from GameBanana and can be incomplete. The app contacts GameBanana for catalog data, previews and downloads.

This is an independent fan project. It includes no game client, launcher, mod packs or personal library data. Zenless Zone Zero and GameBanana belong to their respective owners.
