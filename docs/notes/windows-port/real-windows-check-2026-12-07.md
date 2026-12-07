# Real-Windows check of the #942 push (2026-12-07)

A check pass of what landed for the Windows port up to PR #1743, sections A–I of that day's QA checklist (drives and
USB, file identity, search and Ask Cmdr paths, icons, crash capture, links, watches and the index, volumes, smaller
fixes). Refs #942.

- **Machine**: Mami (`ssh mami`), Windows 10 Pro 22H2 build 19045, Hungarian locale, 1600 × 900 at 100 %. How to reach
  it and run the GUI: `real-windows-check-2026-11-19.md` and `docs/tooling/ci.md` § Windows lane (builder hygiene).
  David watched part of the run through Chrome Remote Desktop.
- **Build**: `main` at `3f4f1adc97` (PR #1743 merged) in the warm pair `D:\src\cmdr-m6` + `D:\targets\m6`,
  `CARGO_BUILD_JOBS=2`, `pnpm tauri build --debug --no-bundle` started through `run-on-desktop.sh`. Twelve days of
  `main` since the pair's last build made it nearly cold: 37m 04s in cargo.
- **How it ran**: as the 2026-11-25 pass: its own fresh `CMDR_DATA_DIR` (`D:\w1207\data`, later `data2` and one scratch
  dir per crash kind), indexing on, Cmdr's MCP server (`CMDR_MCP_ENABLED`, `CMDR_MCP_PORT`, a throwaway
  `CMDR_MCP_TOKEN`, `CMDR_MCP_DIRECT_MODE=1`) over `ssh -L` with `scripts/mcp-call.sh`, and a PowerShell driver run in
  Admin's session through `run-on-desktop.sh --wait` (`keybd_event`, `mouse_event`, `MoveWindow`,
  `Graphics.CopyFromScreen`). `net use`, `subst`, and the file holders ran in Admin's session. Fixtures under
  `C:\Users\Admin\w1207` and `D:\w1207`.
- **The USB stick**: plugged in, but it never enumerated: Device Manager showed "Unknown USB Device (Device Descriptor
  Request Failed)" (`USB\VID_0000&PID_0002`). `pnputil /restart-device`, `/remove-device`, and `/scan-devices` brought
  it back in the same state. One of Mami's ports is charge-only (the infra repo's Mami notes), so it likely sits in that
  one. Where a check needed a removable FAT volume, a 64 MB exFAT VHD on `D:` (diskpart, `T:`) stood in; each such line
  says so.
- **Screenshots**: not in the repo; in the session scratchpad's `shots/` folder, which a reboot clears.

## Results, one line per check

### A. Drives and USB (39a, 39b): 2 pass on a stand-in, 1 fail, 1 not checkable, the stick needs David

- Pass on the VHD stand-in (A1): attaching it made a `W1207FAT (T:)` row (exFAT, `ejectable: true`) with no refresh;
  `diskpart detach vdisk` with a pane on `T:/` dropped the row and moved the pane to `~` within 3 s (`Drive left`,
  `Unregistered volume`).
- Pass on the VHD stand-in (A2): with a pane on `T:/` and its index on (`fresh`), the Shell's own "Eject" verb
  (`Shell.Application` → `Namespace(17).ParseName('T:\').InvokeVerb('Eject')`, what Explorer runs) detached it; the log
  reads `Index of … for the removal: Released { was_indexing: true }`, and the pane went to `~`. The same sequence also
  logged `Taking T:/ back: its removal didn't happen` and
  `WARN indexing::smb_index SMB index gate: '…' is not an SMB volume` before `Drive left`, both out of place for a
  removal that happened.
- Pass (A3, in use): with `T:\held.txt` held open (no sharing), the pane's ⏏ button shows "Couldn't eject W1207FAT (T:):
  Something is still in use there. Close any open files and apps, then try again." (MCP `eject`: `unmountRefused`). The
  pane stays, and its watch is live again: a file made from outside showed within 0.7 s.
- Pass (A3, never offered): `ejectable: false` for `C:`, a `subst` drive (`X:`), and a mapped share (`Y:`); `true` for
  the USB build SSD `D:` and the VHD.
- Fail (A3, Cmdr's own eject of a VHD): with nothing holding `T:`, the ⏏ button (twice) and MCP `eject` log
  `Asking Windows to eject … (DetachImage)`, then
  `Windows couldn't eject …: Windows named no image file behind the volume`, and the frontend logs
  `Eject refused: unexpected` and shows NOTHING: no toast, the drive stays. `Get-DiskImage` names the image
  (`D:\w1207\fat.vhd`, attached, `PhysicalDrive2`), and Explorer's Eject verb detached it. The message comes from
  `file_system/volume/eject/platform/windows.rs::detach_image`, when `backing_file` gets nothing from
  `GetStorageDependencyInformation`; it asks on the volume handle AFTER `lock_and_dismount`, and the status it got isn't
  logged. Two bugs: the backing-file query (the dismounted handle, or the flag) and the silent `unexpected` refusal.
- Not checkable (A4): an operation queued on a drive being ejected needs a drive slow enough to queue on; the VHD
  finished every copy at once.
- Needs David: plug the stick into the other USB port (not the charge-only one) and run A1–A4 on it: plug it in with
  Cmdr open (row with no refresh), "Safely remove hardware" from the tray with a pane on it and its index on, Cmdr's ⏏
  with and without a file held open (`[IO.File]::Open(path,'Open','Read','None')` in PowerShell), and pull it by hand
  with a pane on it (pane to `~`). A1's arrival needs a real plug; the rest can also be driven over SSH once it
  enumerates.

### B. File identity (#1639, #1445): 3 pass

- Pass (B1): copying `D:\w1207\fx\x` into `\\localhost\D$\w1207\fx\x\sub` and, through `Y:` mapped to `\\localhost\D$`,
  into `Y:\w1207\fx\x\sub`: the dialog opens with Copy live, and confirming refuses with "Can't copy a folder into
  itself" (`destination_inside_source`); nothing written either time. The dialog also offers "Send error report…" for
  what is a person's mistake.
- Pass (B2): a file copy onto `Y:\w1207\fx` lands with its bytes. Under an ancestor Admin can't LIST
  (`icacls … /deny Admin:(RD)`), a file and a folder copy both land, since the guard's handle open doesn't need listing.
  Under an ancestor Admin can't open at all (`/deny Admin:(F)`, which also denies the `SYNCHRONIZE` every `CreateFileW`
  asks for; `inner` still reachable by bypass traverse) a folder copy fails closed: the log reads
  `Couldn't resolve destination path: Access is denied. (os error 5)`, nothing lands, and the person sees "Couldn't copy
  / Couldn't copy the file. Try again. If the problem persists, check the technical details below." with Retry: generic,
  and "the file" for a folder.
- Pass (B3): About on a file Cmdr just copied within `C:` reads "Text, 10 bytes, copied here with Cmdr on 2026-12-07
  21:37" and, under "Where it came from", "Cmdr's history: An AI client copied this here with Cmdr on 2026-12-07 21:37.
  From C:\Users\Admin\w1207\copysrc\c1.txt" (`about_item` → `cmdrOperation: known, kind: copy`).

### C. Search and Ask Cmdr paths (#1452, #1453, #1411): 2 pass

- Pass (C1): MCP `search` answers `C:/Users/Admin/w1207/search/…` on the boot drive and `D:/w1207/fx/search/…` on `D:`
  (by `volumeId`), no `D://`. The dialog's rows read "D: / w1207 / fx / search" and, scoped to `C:/`, "~ / w1207 /
  search": no drive-less `/Users/…` any more, though the boot drive shows `~` where the checklist expected `C:\Users\…`
  (the tab labels use `~` too). Go to file lands on `D:/w1207/fx/search` with the cursor on `qz_w1207_d_1.txt`, and on
  `C:/Users/Admin/w1207/search/sub` with the cursor on `qz_w1207_c_3.txt`.
- Pass (C2, through `list_dir`, the tool Ask Cmdr calls; the chat itself needs an AI provider Mami doesn't have): a new
  `D:` folder holding a junction and a folder symlink reads `source: live` with all four children (`j` and `s` as
  `isDirectory` + `isSymlink`); reading through the junction and the symlink reads live on `D:` and on `C:`
  (`inside.txt`). The `C:` folder holding them came from the index.

### D. Icons (#1479, #1489, #1498): 1 pass, 2 fail

- Fail, #1479 reopened (D1): in `C:\Users\Admin`, System → Cmdr gold → System → gold → System over `set_setting`, no
  navigation: 3D Objects, Contacts, Favorites, Links, OneDrive, Saved Games, and Searches keep their icons every time,
  and reopening on gold draws all thirteen right. But from the second state on, Desktop, Documents, Downloads, Music,
  Pictures, and Videos draw a blank page on gold and on System, still blank 30 s later, until a relaunch. Evidence and a
  likely cause on the issue.
- Pass (D2): Open with on a `.txt` lists "Notepad (default)" and "WordPad" with their icons, on a `.jpg` "Photos
  (default)", "Snip & Sketch", "Paint 3D", and "Paint" with theirs; labels aligned, "Choose another app" aligned with
  them; the main context menu has no icon column and no gap.
- Fail, #1489 reopened (D3): with Desktop and Documents redirected to `D:\w1207\redir\…` and a fresh data dir,
  `favorites.json` seeds the `D:` paths, but the picker draws both as plain folders where Explorer draws their icons.
  The `imageres.dll` ids are right: all six match Windows' `FolderDescriptions` registry and each folder's `desktop.ini`
  on Mami. `cmdr://state`'s `favorites:` block still names `C:/Users/Admin/Desktop`, the likely cause (on the issue).
- Seen: Explorer at 16 px draws Contacts, Favorites, Links, Saved Games, and Searches as bare glyphs, Cmdr as a folder
  with a small glyph; Explorer draws OneDrive as the blue cloud, Cmdr as a plain folder. The picker's first favorite
  reads "Home" where the store names it "User folder".

### E. Crash capture and release (47, #1474, #1467): 1 pass, 2 not checkable

- Pass (E1), each kind on its own scratch data dir, crashing at 25 s (`CMDR_DEV_CRASH=<kind>@25`) so
  `updates.crashReports` could be turned off first and the next launch keeps the file:
  - `access-violation`: `signal: EXCEPTION_ACCESS_VIOLATION`, `osException` "… (0xC0000005): reading 0x0000000000000010,
    at Cmdr.exe+0x1568f07", 12 frames as `Cmdr.exe+0x…`, `appFate: ended`; the "Send crash report?" card (CRASH-5NDTR).
  - `stack-overflow`: `EXCEPTION_STACK_OVERFLOW (0xC00000FD)`, 54 frames, `ended`; the card.
  - `abort`: `SIGABRT`, `osException` "abort() called", 17 frames, `ended`; the card.
  - `panic`: the app kept running (as designed); next launch `signal: panic`, "CMDR_DEV_CRASH: a panic on purpose",
    thread `dev-crash`, 28 frames resolved to names (`cmdr_lib::crash_reporter::build_panic_report…`),
    `appFate: keptRunning`; the "Send report?" card reading "Cmdr ran into a problem in the background last time and
    kept running." (CRASH-WJYP9).
- Found: with `updates.crashReports` on (the default), the relaunch after the access violation showed "Crash report
  sent. Thanks for helping improve Cmdr." while the backend logged
  `Crash reporter: skipping send (debug build, E2E build, or CI)` and deleted the report (`pending_delivery.rs` removes
  the claim either way). Nothing left the box, but the toast says it did, and the file a person would check is gone.
- Not checkable (E2): a release-shaped build is another cold cargo run of 40+ minutes here, not cheap.
- Not checkable (E3): no MSIX dev-identity install tooling on Mami, not cheap.

### F. Links (#1376, #1394): 6 pass

- Pass (F1, Developer Mode off): a copy of `links\jsrc` (holding the junction `jlink` → `links\target`) within `C:`
  lands `jlink` as a `<JUNCTION>` (reparse tag `0xa0000003`, mount point to the same target), and Enter on it in Cmdr
  lists `t.txt`.
- Pass (F2): a copy of the folder symlink `dlink` shows "Turn on Developer Mode to copy links / Windows lets apps make
  symbolic links only with Developer Mode on, so Cmdr didn't put the link at C:/Users/Admin/w1207/links/dst\dlink.
  Nothing there changed." (`links_need_developer_mode`); `dst` untouched. The path mixes `/` and `\`.
- Pass (F3, Developer Mode on): a copy of `ssrc` lands `dlink` and `dangling` as `<SYMLINKD>`, `flink.txt` as
  `<SYMLINK>`, targets kept as written (`..\target`, `..\nowhere`, `..\target\t.txt`), and `plain.txt` beside them.
- Pass (F4): a move of `jmove` (holding the junction `mj`) from `C:` to `D:\w1207\fx` lands with `m.txt` and the
  junction, nothing left on `C:`, the target folder and `t.txt` intact.
- Pass (F5, on the exFAT VHD): a copy of `dlink` to `T:\` shows "This drive can't hold links / … so Cmdr didn't put the
  link at T:/dlink. Nothing there changed. Copy to a drive formatted as NTFS, or leave the link out of what you copy."
- Pass (F6): Developer Mode was off (`AllowDevelopmentWithoutDevLicense` absent under an existing `AppModelUnlock` key)
  and is again; the value was removed.

### G. Watches and index (#1345, #1499): 5 pass

- Pass (G1): two panes idle 4.3 min (`cpu_diagnostics` mark → `sinceMark`): the four `notify-rs windows loop` threads
  spent 62.5 ms of CPU together (0.024 % of a core), the three debouncer loops 0. Context switches from the Thread perf
  counters (`Win32_PerfRawData_PerfProc_Thread`) over 60 s and then 150 s: zero for six of the seven notify threads; one
  windows loop 7.3/s, then 0.37/s (the `C:` index watch, while the walk and its aftermath ran).
- Pass (G2): with a pane on `w1207\watch`, a create, a rename, and a delete from PowerShell each showed in
  `cmdr://state` 0.61–0.63 s after the SSH command returned.
- Pass (G3): renaming `g3\a` (above the right pane's `g3\a\b`) from Cmdr moved that pane to `g3`, the nearest folder
  left, no "Path not found"; it doesn't follow the rename to `g3\a2\b`. Deleting a pane's folder: see H3.
- Pass (G4): `quit` with two listing watches and the index watch open: the process was gone 0.1 s after the answer,
  three times.
- Pass (G5): a fresh `C:` index with `RUST_LOG=info,stall_probe::writer=debug,indexing::writer=debug`: 680,443 entries,
  the walk 2m 41s. 450 `root` heartbeats, max gap 6.3 s, none over 10 s; no `held 'root' for` or `Waited … to flush`
  line; 39 `Sliced subtree aggregate:` lines; "Writer: the index started empty, so it's paid once the roll-ups settle"
  and "Ledger heal: this index started empty and has settled, so it's marked healed" at 21:24:52; one
  `process_live_batch_slow batch_size=4478 batch_ms=1825`. A file made during the walk was in `list_dir`
  (`source: index`) 0.7 s later.

### H. Volumes (#1492, #1495, #1341, #1358): 4 pass

- Pass (H1): `W:` → `\\localhost\C$`, a pane on `//localhost/C$/Users/Admin/w1207`; `net use W: /delete` logs
  `Keeping share //localhost/C$/: its mapped letter went, the share still answers`, and the pane stays (checked at 4 s
  and 12 s). Its volume name still reads `C$ (\\localhost) (W:)` after `W:` is gone.
- Pass (H2): `V:` and `W:` both → `\\localhost\C$\Users\Admin\w1207` give one row,
  `w1207 (\\localhost\C$\Users\Admin) (V:)`; `W:/search` opens with the breadcrumb `W:\search`, though the volume chip
  beside it reads "(V:)".
- Pass (H3): `rd /s /q` of a folder a pane shows: `D:\x_w1207` lands on `D:/`, `D:\w1207\fx\rd` (pane on `rd\inner`) on
  `D:/w1207/fx`, `fx\gone\deep` (pane on `deep\pane`) on `fx\gone`.
- Pass (H4): the delete dialog for `seven.txt` plus `sub` reads "12 bytes / 2 files / 0 folders" on `subst X:` (with
  "This volume doesn't have a Recycle Bin") and on `\\localhost\C$\…` (with "Move to the Recycle Bin" on). The log:
  `scan preview … complete: 2 files, 0 dirs, 12 bytes in 0.0s` on volume `path-x-…` and on `smb-localhost-445-c-…`; no
  `scan_watchdog` line. #1358's zeros didn't reproduce; #1358 stays open for its owner to judge.

### I. Other landed fixes: 4 pass

- Pass (I1): `cmdr.log` pre-filled past 50 MB while Cmdr was out, then held open by another process. With
  `ReadWrite, Delete` sharing (a log-tail tool), the first record rotated it: `cmdr.log.1` 52,000,204 bytes, a fresh
  `cmdr.log`. With `ReadWrite` only (no delete sharing) the rename fails, and the live file stays at 52 MB after the
  holder closes, until another 50 MB, as `apps/desktop/src-tauri/src/logging/DETAILS.md` § Rotation describes.
- Pass (I2): with `manual-servers.json` held by `[IO.File]::Open(…,'Open','Read','Read')`, removing a saved server shows
  "Cmdr couldn't save your change to the servers you added by address / Another app, like an antivirus or backup tool,
  may have been using the file. Your change works until you close Cmdr. Try again in a moment to keep it." with Try
  again; after the release, Try again shows "Your change is saved now." and the file reads `"servers": []`. The MCP
  `remove_manual_server` call still answered "OK: Removed server" while the save had failed.
- Pass (I3): `cpu_diagnostics` answers with real readings (per-thread CPU, 46–56 threads, `reconcile-read` at 71 % of a
  core during the walk). `memory_diagnostics` isn't offered on Windows by design (`platform/windows/mod.rs`:
  `memory_diagnostics: false`, "the footprint alone reaches the watchdog and the RAM gauge"). The RAM gauge
  (`CMDR_LOG_RAM_USE=1`) prefixes every log line (`(121 MiB)`).
- Pass (I4): in a folder of three files and a subfolder, each of Smart, Content, and On disk, four selections each:
  every reading is at or under the total ("16 bytes of 150.02 kB (0%)" … "150.02 kB of 150.02 kB (100%)"); two files in
  `C:\Users\Admin` read "67 bytes of 9.85 MB (0%)". On disk reads the same as Content: Windows rows carry no on-disk
  size and fall back to the content size.

## Also seen

- Memory: the app sat at 506–512 MiB after the first `C:` walk (121 MiB before it), idle.
- `D:`'s index is "off", yet after one whole-`D:` MCP search it holds 640,940 entries (98.2 MiB), and `list_dir` on a
  `D:` folder answers from it with "The index may have drifted since the last full scan".
- MCP `switch_pane` with `pane: "left"` twice left focus on the right pane (`cmdr://state` `focused: right`), so the
  Search dialog opened on the right pane's folder.
- "Send error report…" sits on dialogs for a person's own mistakes (copy into itself, the Developer Mode refusal).
- `net use X: /delete` in the desktop session waits for a Y/N answer when Cmdr has a file on the share open; agents
  driving it need `/y`.

## Open problems, by severity

1. **Medium**: Cmdr's own eject of a disk image fails ("Windows named no image file behind the volume") and the UI says
   nothing (§ A3). Not filed: for the next agent.
2. **Low**: after one App color switch, the six known folders draw a blank page until a relaunch (#1479, reopened).
3. **Low**: a favorite whose known folder is redirected off `C:` draws the plain folder (#1489, reopened).
4. **Low**: on a dev build with crash reports on, the relaunch toast says "Crash report sent" while nothing was sent,
   and the report is deleted (§ E). Not filed.
5. **Low**: a folder copy that fails closed on an unopenable ancestor reads "Couldn't copy the file." (§ B2); a pane's
   volume name keeps a gone letter (§ H1); MCP `remove_manual_server` answers OK on a failed save (§ I2). Not filed.
6. Untested: everything on the real USB stick (§ A), A4, E2, E3, and the Ask Cmdr chat itself (no AI provider).

## Mami after the run

- Cmdr quit; no `cmdr`, `cargo`, `node`, Notepad, or Explorer window of this run left; the one held-file PowerShell of
  each hold ended on its own.
- `net use` and `subst` in Admin's session list nothing (`W:`, `V:`, `Y:`, `X:` all removed); the VHD detached and its
  file deleted; Developer Mode off again (value removed); Desktop and Documents back at `%USERPROFILE%\Desktop` and
  `%USERPROFILE%\Documents` (`User Shell Folders` and `Shell Folders`); the `denyroot` deny ACEs removed before the
  folder went. Display scale untouched. No firewall rule for `cmdr.exe`. The Recycle Bin is empty, no Recent shortcuts
  from this run. `%APPDATA%\com.veszelovszki.cmdr\license.json` unchanged (54 bytes, 2026-11-25 05:27:29Z).
- `C:\Users\Admin\w1207`, `D:\w1207` (the data dirs, build log, driver, VHD), and this run's job folders removed.
- `cmdr-m6` on `origin/main` (`3f4f1adc97`), clean; `D:\targets\m6` holds this build. The USB stick is still plugged in,
  in its failed state.
