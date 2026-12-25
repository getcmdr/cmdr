# Real-Windows check on a real USB stick (2026-12-09)

The first pass on a physical USB stick, which never enumerated on Mami (`real-windows-check-2026-12-08.md` § 8): the
drive table (task 39a), Cmdr's own eject (task 39b, #1472), links and FAT/exFAT rules on the stick, and copy and move
between `C:` and the stick. Refs #942.

- **Machine**: Dóri's Dell Latitude 3420 (`ssh dori-dell`), Windows 11 Pro 25H2 build 26200, on battery, borrowed for
  the session. The infra repo's notes on that laptop hold the privacy rules this run followed (work only in
  `C:\cmdr-usb-test`, nothing under her profile).
- **Stick**: disk 1, `CHIPSBNK v1.9.13`, bus USB, 2,118,647,808 bytes, GPT, serial `2419050199564801`; partition 2 is
  `CMDRX (D:)`, exFAT, 1,117,519,872 bytes. USB device `USB\VID_1A68&PID_67D1`.
- **Build**: CI artifact 16260297382, `Cmdr_0.63.0_x64-portable.exe` (0.63.0, head `3a2013f096`), a release build.
- **How it ran**: `CMDR_DATA_DIR=C:\cmdr-usb-test\data`, `CMDR_MCP_ENABLED=1` and a fixed port and throwaway token (a
  release build honors both; it has no direct mode, so a copy, a move, and an eject each needed a click in Cmdr's
  window). Cmdr ran in her desktop session through a one-off scheduled task (Interactive principal, allowed on battery).
  MCP over `ssh -L` with `scripts/mcp-call.sh`; keys, clicks, and screenshots of Cmdr's own window from a PowerShell
  driver run the same way. Indexing of `C:` turned off right after launch.
- **Screenshots**: not in the repo; in the session scratchpad's `shots/` folder, which a reboot clears.
- **Cut short**: the laptop was needed back, so the run stopped after § 5; see "Not tested".

## Results

### 1. The drive table (39a): 4 pass

- Pass (the row): `CMDRX (D:)`, `exFAT`, `ejectable: true`; the picker (Alt+F2) draws it under Volumes with the ⏏ button
  and "1.06 GB free of 1.12 GB", matching `Get-Volume` (1,063,649,280 of 1,117,519,872 bytes). The status bar reads the
  same.
- Pass (removal, software): `pnputil /disable-device` on the stick's `USBSTOR` disk with the right pane on `D:/`:
  `Letting go of D:/ for Removal`, `Drive left` 0.94 s later, the row gone from `list_volumes` within 1.7 s of the
  command, and the pane on `~`.
- Pass (arrival, software): `pnputil /enable-device`: `Drive arrived` 0.26 s after `Volume Arrived`, the row back within
  1.1 s, same volume ID.
- Pass (arrival, a real plug): after § 5's eject, David replugged the stick: `Volume Arrived` 12:55:49.303,
  `Drive arrived` 12:55:49.562, same volume ID, no refresh.
- Seen: MCP `list_volumes` gives `C:` its `totalBytes` / `availableBytes` but leaves them out for `D:`, while the picker
  and the status bar show them.

### 2. Links on exFAT: 4 pass, 1 fail

Developer Mode off (`AllowDevelopmentWithoutDevLicense` absent).

- Pass (folder symlink `dlink`): "This drive can't hold links / The destination's file system can't hold symbolic links,
  so Cmdr didn't put the link at D:/t1\dlink. Nothing there changed. Copy to a drive formatted as NTFS, or leave the
  link out of what you copy." (`links_not_supported`); nothing written.
- Pass (file symlink `flink.txt`): the same, `links_not_supported`.
- Pass (junction `jlink`): the same dialog; nothing written. Its copy says "symbolic links" for a junction, and Explorer
  would copy a junction's contents to FAT instead. Worth a decision, not filed.
- Pass (the dialog's own words): the "Developer Mode" variant didn't show, as expected for a FAT destination.
- Fail (a folder holding a link, `withlink`): same dialog ending "Nothing there changed", but `D:\t1\withlink` is left
  on the stick, empty, and `plain.txt` beside the link wasn't copied. #1843 (the copy brings everything but the links
  since, and counts them; not yet rechecked on a stick).
- Seen: paths mix separators (`D:/t1\dlink`, #1225); the error dialog offers "Send error report…" for a destination
  limit.

### 3. Copy C: → stick: 1 pass, 1 fail

- Pass: `tree` (three levels), a 64 MiB random file, a hidden + read-only file, and small files: "Copy complete: 9 files
  (0 skipped, 0 refused, 67.11 MB)" through `WindowsCopyFileEx`, about 3 MB/s on this stick. SHA-256 of the 64 MiB file
  equal; Hidden and ReadOnly kept; folder dates kept.
- Fail: `ads.txt`, with a named stream `extra`, arrives with its main stream only, and nothing says so. #1841 (says so
  since, before the copy and after it; not yet rechecked on a stick).
- Seen: the copy dialog's destination field read `/t1` for a multi-item copy and `D:/t1/jlink` for one item, neither in
  Windows' own spelling (`D:\t1`).

### 4. FAT name and time rules on exFAT: 4 pass, 1 fail

- Pass (time): exFAT through Windows keeps the last-write time in 2 s steps, rounded UP: `10:00:01.700` lands as
  `10:00:02.000`, and `12:31:20.21` as `12:31:22.00`. Creation time keeps 10 ms (`08:00:03.300` kept). Moving the file
  back to `C:` keeps `10:00:02`.
- Pass (the 2 s tolerance): `compare_folders` `C:/cmdr-usb-test/src/tree` vs `D:/t1/tree`, `dateAndSize`:
  `toleranceSecs: 2`, 3 equal, nothing newer, though every file differs by 1.79 s.
- Pass (names refused): MCP `mkfile` on the stick refuses `aux.txt`, `CON`, `bad:name.txt`, `q?.txt`, `trail.`, and
  `trail ` with `nameNotAllowed`; `case.txt` beside `Case.txt` with `alreadyExists`; `ok-é.txt` is created.
- Pass (the naming dialog): "Folder names here can't end with a space or a period" for `trail.`, and ""CON" is reserved
  by Windows, so it can't be a folder name here" for `CON`, OK disabled.
- Fail (a source named with a trailing period): `trailing-dot.` on NTFS (made through `\\?\`) lists fine but its copy
  fails as `source_not_found`, "Couldn't find the file". #1842 (fixed since; not yet rechecked on a stick).
- Seen: the New folder dialog, opened over MCP, came up with no focus in its field (three Tabs reached it); the eject
  question's ✕ crowds its two-line title. Both possibly from driving the window from a background task, not filed.

### 5. Move and eject: 3 pass, 1 partial

- Pass (move C: → stick, across volumes): `movetree` (two levels) lands whole on `D:\t1`, nothing left on `C:`.
- Pass (move stick → C:): `movetree` and `odd-second.txt` land in `C:\cmdr-usb-test\back`, gone from the stick.
- Pass (move within the stick): `Case.txt` and the 64 MiB file into `D:\t1\tree`.
- Pass (eject, idle; #1472): MCP `eject` → `diskEjected`; `Windows ejected …` 80 ms after
  `Asking Windows to eject … (RemoveDevice)`, `Drive left`, the pane on `~`. `Get-Disk` lists only disk 0; the USB
  device reads problem code 47 (`CM_PROB_HELD_FOR_EJECT`, "safe to remove"). `pnputil /restart-device` can't bring it
  back without a reboot, hence the replug in § 1.
- Partial (eject with a file held, #1472): with `D:\t1\ads.txt` open unshared in another PowerShell, the stick stays,
  the pane stays on `D:/t1`, and the watcher takes the drive back (`Taking D:/ back: its removal didn't happen`). But
  nobody is named: `unmountRefused`, `holders: { type: "incomplete", named: [] }`, "held by nobody anything could name:
  CONFIGRET 23, veto type 6 STORAGE\Volume\{…}". So #1472's "Done when" isn't met yet; it stays open (comment there).

## Open problems, by severity

1. **Medium**: a copy to FAT/exFAT drops named streams silently (#1841).
2. **Medium**: a name ending in a period can't be read for a copy (#1842).
3. **Medium**: a held-file eject refuses correctly but can't name the holder (#1472, open).
4. **Low**: a folder with a link leaves an empty folder while saying nothing changed (#1843).

## Not tested

- The chip's ⏏ (as opposed to MCP `eject`) on the stick, and its toast for a held file.
- "Safely remove hardware" from the tray with a pane and an index on the stick, and pulling the stick by hand with a
  pane on it (removal here was `pnputil` and Cmdr's own eject).
- An operation queued on the stick while it ejects.
- FAT32: the stick wasn't reformatted (4 GiB file limit, FAT32's own name and time rules). It stays as it was: GPT, an
  APFS-type partition plus `CMDRX (D:)` exFAT, with the test files under `D:\t1` (not `CMDRTEST`).
- A copy from the stick to `C:` (only moves went that way), and delete on the stick (no Recycle Bin there).

## To recheck on a stick, since #1841 and #1842

CI's Windows lane covers both on NTFS. It has no FAT32 or exFAT drive, no desktop, and no share, so these are open:

- A file with a named stream, and a downloaded one (`Zone.Identifier` only), to a real FAT32 and a real exFAT stick: the
  dialog's yellow line names the first and stays away for the second; the completion note does the same. Then a move:
  the line says that moving loses the extra data.
- The same move confirmed before the line shows (F6, Enter right away), and once with "Skip confirmation" on: the file
  is on the stick, its original stays, and the toast says so. Confirmed with the line on screen, the original goes
  (#2325).
- A file and a folder with a named stream, moved into an existing zip, and compressed with "Move into the archive" where
  the Recycle Bin is off: both stay, their neighbors go, and the toast counts two (#2311, #2320). On a FAT32 stick,
  plain files still go.
- Which streams ordinary files hold: `Get-ChildItem -Recurse | Get-Item -Stream *` over Downloads, a OneDrive folder, a
  Dropbox folder, a folder of photos, and a few plain folders. Any name on most files that isn't in
  `cmdr_fs::extra_streams::is_windows_own` or `cmdr_fs::metadata::is_sync_note` leaves most originals behind on a move
  into a zip or onto a stick. Dropbox's names there come from its help page and a user's report; what Google Drive and
  OneDrive write, if anything, is open.
- The line on screen for less than a second when Enter comes: the original stays. After a second it goes.
- `notes.` beside `notes`, `spaced ` (trailing space), and `aux.txt`, made through `\\?\`: copy, move, rename, delete,
  and undo in the running app, on `C:` and on an SMB share. To a stick, Cmdr asks (Skip, Skip all, or Stop).
- The Recycle Bin on `notes.`: it stays, `notes` stays, and the dialog offers renaming or a permanent delete.
- "Move into the archive" with `notes.` picked, saved again before saying yes: it stays.
- An item whose path is past 259 characters, picked itself: copy, move, rename, and delete.
- The same on ReFS (a Dev Drive), where nothing has run yet.

Passed on Windows 10 22H2 on Mami, on FAT32 and exFAT virtual disks, 2026-12-24 (batch 9): a move with a file and a
folder that carry extra data, with an Enter right away, one after 0.6 s, one after 1.3 s, with "Skip confirmation", and
by cut and paste. A downloaded file in the same moves always went. Copies, and the rest of the list, are still open.
