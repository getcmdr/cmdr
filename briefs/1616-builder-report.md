# #1616: a tint color per volume

Branch: `m1/1616` (three commits). Built as design A; no Rust touched.
**What changed**
- Each volume's submenu in the volume switcher (→ or right-click) ends in a "Pane color" grid: the 12 Settings colors, then "No color". Cloud drives, servers, and phones have it too. Favorites and the "Servers" row don't, since they aren't one volume. The list and the tabs stay plain.
- The volume's color wins over Settings > Pane tints; "No color" goes back to that tint.
- The tint follows the volume named in the path bar. Both cases are tested; the cloud-folder test fails with the old logic.
- Colors are stored by volume id, so they survive a restart, an unplug, and another mount path. Two drives with one name keep their own. When a saved server moves to a new address, its color goes along.
- Arrows walk the grid by row and column, Enter picks, Esc or ← (first column) backs out. For VoiceOver, each color has its name and says whether it's set.
**What I decided**
- Colors live in a hidden setting (`appearance.volumeColors`), like other per-volume choices.
- Picking a color closes the menu, so you see the tinted pane.
- The Servers list's own right-click menu has no colors; the volume switcher is the one place.
- Settings and the menu now draw the same color circle from one shared component.
**New English texts** (translated into all 13 languages, plus British and Australian spelling)
- "Pane color" / "No color"
- "Volume colors" (the setting's name, for search)
- "To color a single volume, pick a color in its menu in the volume switcher." (second line in the Pane tints card)
**Checks**
- Green: `svelte-check`, `svelte-tests-related`, `eslint-typecheck-ts`, `eslint-typecheck-svelte`, `module-cycles`, `module-pairs`, then `--fast`.
- Not run: `clippy`, `rust-tests`, and the other Rust lanes (no Rust changed); E2E; anything needing Docker, a NAS, or a real screen.
- Screenshots in `out/screenshots/`: the menu and a tinted pane in light and dark, and the Settings card (light). They come from the browser demo in headless Chromium, so the real app's WebKit look is unchecked.
**Limits**
- iCloud Books is outside iCloud Drive, so iCloud Drive's color doesn't reach it (expected).
- A drive with no file system UUID (some disk images and network mounts made by macOS) is known by its mount path, and a phone with no serial by its USB port: their color can get lost there. Exact clones of a drive share one color.
- Forgetting a server keeps its color stored, so it returns if you add the server again.
**Least sure about**
- How it sounds in real VoiceOver: only roles and names are tested.
- The translations: I wrote them from the existing wording in each language; the reference pile isn't readable from this account.
**Also seen, not fixed**: a submenu label shifts a few pixels when its checkmark appears at larger text sizes; German `fileOperations.extract.listLabel` gives a coverage warning.
**Hands-on test**
1. Open the volume switcher, press → on a USB drive, pick blue with the arrows and Enter: the pane turns faintly blue.
2. Set Settings > Pane tints > local volumes to green: that drive stays blue, other local panes turn green.
3. Unplug and replug the drive, then restart Cmdr: still blue.
4. Give iCloud Drive a color, then walk into its folder from Macintosh HD: the pane takes iCloud Drive's color once the path bar says iCloud Drive.
5. Pick "No color" on the drive: it turns green, the Settings tint.
6. Turn VoiceOver on and walk the grid; repeat step 1 in dark mode.
