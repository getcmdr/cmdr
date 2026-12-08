# Real-Windows recheck of the fixes after the 2026-12-07 pass (2026-12-08)

A recheck of what landed after `real-windows-check-2026-12-07.md`: the icon fixes (#1479, #1489), image eject (#1472's
follow-up), the kept-unsent crash toast, SMB OS mounts (task 45), and #1391, #1392, #1337, #1423, #1358. Refs #942.

- **Machine**: Mami (`ssh mami`), Windows 10 Pro 22H2 build 19045, Hungarian locale, 1600 × 900 at 100 %. How to reach
  it and run the GUI: `real-windows-check-2026-11-19.md` and `docs/tooling/ci.md` § Windows lane (builder hygiene).
- **Build**: `main` at `260f3ce468` in the warm pair `D:\src\cmdr-m6` + `D:\targets\m6`, `CARGO_BUILD_JOBS=2`,
  `pnpm tauri build --debug --no-bundle` started through `run-on-desktop.sh` (21 min, 18m 38s in cargo).
- **How it ran**: as the 2026-12-07 pass: a fresh `CMDR_DATA_DIR` per part (`D:\w1208\data`, `data2` for the redirected
  folders and the images, `data3` for the crash and everything after), indexing on, Cmdr's MCP server over `ssh -L` with
  `scripts/mcp-call.sh`, and a PowerShell driver in Admin's session through `run-on-desktop.sh --wait` (`keybd_event`,
  `mouse_event`, `SendKeys` for text, `Graphics.CopyFromScreen`). Cmdr ran with a normal user token, like a
  double-click. `net use`, `subst`, `cmdkey`, and the file holder ran in Admin's session. Two throwaway local accounts
  (`cmdrqa1`, `cmdrqa2`) and a throwaway share (`\\localhost\w1208s` on `D:\w1208\share`) stood in for a server.
  Fixtures under `C:\Users\Admin\w1208` and `D:\w1208`.
- **Screenshots**: not in the repo; in the session scratchpad's `shots/` folder (`i<item>-…`), which a reboot clears.

## Results, one line per check

### 1. Icons (#1479, #1489): 2 pass

- Pass (#1479): in `C:\Users\Admin`, App color System → Cmdr gold → System → gold → System → gold over `set_setting`, no
  navigation, a screenshot about 3 s after each switch and one 30 s after the last: Desktop, Documents, Downloads,
  Music, Pictures, and Videos keep their icons every time, in both panes, as do 3D Objects, Contacts, Favorites, Links,
  Saved Games, and Searches.
- Pass (#1489): with Desktop and Documents redirected to `D:\w1208\redir\…` (`User Shell Folders` and `Shell Folders`,
  each folder with its `desktop.ini`) and a fresh data dir, `favorites:` in `cmdr://state` names
  `D:/w1208/redir/Desktop` and `…/Documents` on `build (D:)`, the picker draws both with their own icons, and picking
  Desktop lands the pane on `D:/w1208/redir/Desktop`. The redirect is back.
- Seen: every volume row of the picker reads "Unavailable" under an empty "?" space bar (`C:`, `D:`, the images), all
  run long, while the status bar shows the right figure ("17.3 GB of 79.3 GB free") and `space_poller` logs
  `volume-space-changed` for them. No WARN line. Not chased.

### 2. Image eject (#1472 follow-up): 1 pass, 1 fail, held file pass

- Pass (ISO): MCP `eject` on a mounted `W1208ISO (F:)` (CDFS, made with IMAPI2) answers `diskEjected`; the log reads
  `Windows ejected vol-…`, and `Get-DiskImage` reads `Attached: False`.
- Fail (VHD and VHDX): MCP `eject` on `W1208VHD (T:)` (exFAT) and the chip's ⏏ on `W1208VHDX (U:)` (NTFS) both log
  `Asking Windows to eject … (DetachImage)`, then
  `WARN eject Windows couldn't eject …: the image wouldn't detach (error 1314)` (`ERROR_PRIVILEGE_NOT_HELD`), and the
  image stays attached. The Shell's Eject verb run in the same session with the same normal token
  (`Namespace(17).ParseName('T:\').InvokeVerb('Eject')`) detached the VHD at once, and Cmdr's pane on `T:` fell back to
  `~`. Evidence on #1472 (still open).
- Pass (the toast): the refused VHDX shows "Couldn't eject W1208VHDX (U:): Windows wouldn't let it go this time. Try
  again, or eject it from File Explorer." (the new `osDeclined` copy, no more silent `unexpected`). Its "Try again"
  can't help for 1314, and it carries "Send error report…".
- Pass (held file): with `T:\held.txt` open unshared, ⏏ logs
  `the volume lock was refused (error 5): a file there is open` and toasts "Couldn't eject W1208VHD (T:): Something is
  still in use there. Close any open files and apps, then try again."
- Pass (arrival): attaching the three images over SSH brought their rows (`ejectable: true`) with no refresh.

### 3. Crash toast: pass

- `CMDR_DEV_CRASH=panic` on a fresh data dir: `crashing on purpose with Panic in 3 s`, the app kept running, and
  `crash-report.json` (3,153 bytes) appeared. Relaunched without it (crash reports on, the default), the log reads
  `Crash reporter: this build doesn't send reports (debug build, E2E build, or CI), so the report stays in the data dir as crash-report.unsent.CRASH-JFVFA.json`,
  the file is there (3,615 bytes), and the toast reads "This build of Cmdr doesn't send reports, so last session's
  report stayed on this computer, in Cmdr's data folder."

### 4. SMB OS mounts (task 45): 4 pass, 2 fail, 1 not checkable

- Pass (sign-in): `connect_to_server` `localhost`, then opening it in a pane: the first connection put up Windows
  Firewall's prompt for `D:\targets\m6\debug\cmdr.exe` (cancelled; its two Block rules removed after), then the "Sign in
  to localhost" sheet, Remember ticked by default. Signed in as `cmdrqa1`, the share list reads `w1208s` "as cmdrqa1".
- Pass (Remember): `cmdkey /list` in Admin's session holds `Domain:target=localhost`, "Domain Password", user `cmdrqa1`
  (beside Cmdr's own `LegacyGeneric:target=Cmdr:smb://localhost`).
- Pass (the mapping): opening `w1208s` maps `Z:` (the highest free letter) to `\\localhost\w1208s`, not remembered
  (`net use`), and the server sees the mapping as `DESKTOP-UQ7GNDA\cmdrqa1` (`Get-SmbSession`). The row reads
  `w1208s (\\localhost) (Z:)`, `connectionState: direct`.
- Fail (the pane on the new drive): the pane lands on `Z:/` and shows "Path not found / Cmdr couldn't find Z:\". The
  smb2 session is handed the drive path as a share path: `SmbVolume::list_directory(share="w1208s")` answers
  `STATUS_OBJECT_NAME_NOT_FOUND`, `recentErrors` "Path not found: Z://Z:/", and `nav_to_path` `Z:/sub` answers "Path not
  found: Z://Z:/sub". The log also warns
  `Two different mount roots (Z:/ and //localhost/w1208s/) claim volume ID smb-localhost-445-w1208s-…`. `dir Z:\` in
  Admin's session lists the share fine. A drive mapped by `net use` (`Z:` → `\\localhost\C$`, § 5) lists fine, so it's
  the mount Cmdr makes itself. Not filed: for the next agent.
- Fail (Disconnect from the drive): the chip's ⏏ on the mapped share toasts "Couldn't disconnect w1208s (\\localhost)
  (Z:): Something went wrong, and Cmdr couldn't tell what." with "Send error report…"; the log reads
  `unmount (no tool on Windows) … couldn't start: Windows has no unmount tool; a drive ejects through its drive flight`
  and `Eject refused: unexpected`. The `localhost` row's menu in Servers offers no Disconnect either (Open, Edit
  server…, Sign in as…, Forget saved password, Forget server). Not filed.
- Pass (Disconnect from the palette): "Disconnect server" with the cursor on `localhost` logs
  `Disconnected a mapped drive: device=Z:`; `net use` lists nothing, and the volume falls back to its
  `//localhost/w1208s/` root.
- Pass (Forget): "Forget saved password" on the `localhost` row removes both the `Domain:target=localhost` entry and
  Cmdr's own (`cmdkey /list`).
- Pass ("one account per server"): with `net use \\localhost\w1208s /user:cmdrqa2` in Admin's session, opening the share
  as `cmdrqa1` (Remember off) shows "Windows is already connected to "localhost" as another account, and it uses one
  account per server. Disconnect its other shares from "localhost", then try again." with Try again and Go back.
- Not checkable (Explorer reuses the saved sign-in): on a loopback server Windows ignores Credential Manager. With
  Cmdr's entry in place, `net use Y: \\localhost\w1208s` signed in as Admin (the server's session list), and so did a
  `cmdkey /add:DESKTOP-UQ7GNDA /user:cmdrqa1` control under the machine's own name. Cmdr's entry has the shape `cmdkey`
  writes; reuse needs a real remote server.
- Seen: after the "one account per server" screen, the right pane kept drawing it over every later navigation (a `Z:`
  folder, the folder mount) while `cmdr://state` named the new path; its Go back button cleared it.

### 5. #1391, #1392: 1 pass, 1 fail

- Pass (#1391): with `Z:` → `\\localhost\C$` (`net use` in Admin's session), `nav_to_path`
  `//localhost/C$/Users/Admin/w1208/x` lands on `Z:/Users/Admin/w1208/x` on `C$ (\\localhost) (Z:)`
  (`smb-localhost-445-c-…`); the MCP call answers "didn't land: … came to rest at Z:/Users/Admin/w1208/x", which is the
  respelling, not a miss. In the Copy dialog, typing `\\localhost\C$\Users\Admin\w1208\x\c5.txt` over the destination
  keeps the picker on `C$ (\\localhost) (Z:)`; the copy logs `copy_between_volumes … dest=//localhost/C$/` (that
  volume's share root) and lands 16 bytes in `C:\Users\Admin\w1208\x\c5.txt`. Its temp path still mixes separators
  (`…/w1208/x\\c5.txt`, #1225).
- Fail, #1392 reopened: with `D:` mounted at `C:\Users\Admin\w1208\dmount` (`mountvol`, 17:27:34–17:29:54), the pane at
  the mount and below it reads `volume: C:` and the status bar shows NO free-space figure ("No selection, 14 files and 8
  dirs."), still blank after 15 s, where a plain `C:` folder reads "17.3 GB of 79.3 GB free (21%)" and `D:` "320 GB of
  500 GB free (64%)". Evidence on the issue.
- Seen: the `C:` index walks into the folder mount and indexes `D:`'s tree under `C:/Users/Admin/w1208/dmount/…`
  (`Verifier: scanned new dir … dmount/targets (122665 entries, 21101ms)`).

### 6. #1337, #1423: 3 pass

- Pass (#1337, zip): Go to path (Ctrl+G) with `D:\w1208\x\bundle.zip\docs` opens inside the zip, listing `readme.txt`,
  the tab `docs (D:/w1208/x/bundle.zip/docs)`; MCP `nav_to_path` with the backslash spelling lands the same.
- Pass (#1337, short name): Go to path with `C:\Users\Admin\w1208\LONGNA~1\inner` lands on
  `C:/Users/Admin/w1208/LongNameFolderForTest/inner`; `nav_to_path` `…/LONGNA~1` on `…/LongNameFolderForTest`.
- Pass (#1423): a pane on `Z:/Users/Admin/w1208/src5` (`Z:` → `\\localhost\C$`), then `Stop-Service LanmanServer`, so
  the share refuses (a stopped server, not a hanging one: loopback can't be firewalled). `Z:` unregistered at once;
  `about_item` on `//localhost/C$/Users/Admin/w1208/src5/c5.txt` (the share's volume) answered in 0.19 s with the card
  (identity `unknown`, real type from the extension, removal `cantTell`). The server was started again.

### 7. #1358: did not reproduce

- `subst X: C:\Users\Admin\w1208\del`, the delete dialog on `folder` (five files of 100–500 bytes plus `sub\s.txt`):
  "1.52 kB / 6 files / 1 folder" with "This volume doesn't have a Recycle Bin". The log:
  `scan preview … complete: 6 files, 1 dirs, 1515 bytes in 0.0s (path="X:/folder" on volume path-x-…)`.
- The same folder at `//localhost/C$/Users/Admin/w1208/del` (no letter mapped): "1.52 kB / 6 files / 1 folder" with
  "Move to the Recycle Bin" on;
  `scan preview … complete: 6 files, 1 dirs, 1515 bytes in 0.0s (… on volume smb-localhost-445-c-…)`. The pane's
  `volume:` reads `unknown` there.
- No `scan_watchdog` line either time. #1358 stays open for its owner to judge.

### 8. The USB stick: not checkable

- It still doesn't enumerate: Device Manager shows "Unknown USB Device (Device Descriptor Request Failed)"
  (`USB\VID_0000&PID_0002`), now on `Port_#0003` (on 2026-12-07 on `Port_#0001`). `pnputil /restart-device` and
  `/remove-device` + `/scan-devices` bring it back in the same state, at the start and again at the end of the run. The
  Pixel that worked over MTP that morning enumerated on `Port_#0001`, and PnP's history shows a Kingston DataTraveler G3
  once enumerated there, so both data ports refuse this stick at the descriptor stage. Section A of the 2026-12-07
  checklist didn't run on it; § 2 covers arrival, eject, and a held file on images instead.

## Open problems, by severity

1. **Medium**: a share Cmdr maps itself opens on "Path not found" (`Z://Z:/`), so task 45's mount is unusable in the
   pane (§ 4). Not filed.
2. **Medium**: Cmdr's eject of a VHD or VHDX fails with 1314 where Explorer's Eject works unelevated (§ 2, #1472).
3. **Low**: below a folder mount the status bar shows no free space (§ 5, #1392 reopened).
4. **Low**: the chip's ⏏ on a mapped share says "Something went wrong", and the Servers row has no Disconnect; only the
   palette's "Disconnect server" unmaps (§ 4). Not filed.
5. **Low**: the picker's volume rows read "Unavailable" for space (§ 1); a mount-error screen stays drawn over later
   navigation (§ 4); the `C:` index walks into a folder mount (§ 5). Not filed.
6. Untested: everything on the real USB stick (§ 8), and Explorer reusing a saved sign-in against a remote server (§ 4).

## Mami after the run

- Cmdr quit; no `cmdr`, `cargo`, `node`, or driver process of this run left, no scheduled task under `\agent-tools\`.
- `net use` and `subst` in Admin's session list nothing (`Z:`, `Y:`, `X:` all removed); `cmdkey /list` holds only the
  two Microsoft account entries that were there before. The three images detached and deleted; the folder mount removed
  (`mountvol /D`). Desktop and Documents back at `%USERPROFILE%\Desktop` and `%USERPROFILE%\Documents`.
- The `w1208s` share and the `cmdrqa1` and `cmdrqa2` accounts removed (no profile folders were made); LanmanServer
  running. The two Block rules Windows made for `cmdr.exe` at the firewall prompt removed. The Recycle Bin is empty, no
  Recent shortcuts from this run. `%APPDATA%\com.veszelovszki.cmdr\license.json` unchanged (54 bytes, 2026-11-25
  05:27:29Z).
- `C:\Users\Admin\w1208`, `D:\w1208` (data dirs, build log, driver, images), and this run's job folders removed.
- `cmdr-m6` on `origin/main` (`260f3ce468`), clean; `D:\targets\m6` holds this build. The USB stick is still plugged in,
  in its failed state.
