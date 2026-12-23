# cmdr-explorer-command: details

Up: `CLAUDE.md`. The manifest that registers it: `apps/desktop/packaging/msix/DETAILS.md`. What a click does once Cmdr
has it, and the Windows checklist: `apps/desktop/src-tauri/src/shell_open/DETAILS.md`. Why it exists: #1800.

## The flow

`right-click → Explorer asks COM for the class → dllhost.exe loads the DLL → DllGetClassObject → Factory → OpenInCmdr → GetTitle, GetIcon, GetState → click → Invoke → CreateProcessW(Cmdr.exe --open "<path>" …)`

- **Which folders**: the selection's items, by their file system path. With no selection handed over, the folder the
  window shows, through the site Explorer set (`IObjectWithSite` → `SID_SFolderView` → `IFolderView::GetFolder`).
  Windows 11 passes a background click's folder as the selection, and Windows 10 is known not to always (Windows
  Terminal's handler has the same fallback, `OpenTerminalHere.cpp`, read 2026-12-23; not verified on a machine).
- **One process for the whole selection**, one `--open` per folder in the selection's order, where the registry verb
  starts one process each. So the tabs open in order, and a cold start doesn't race several Cmdrs for the instance lock.
- **At most `MAX_PATHS` (64)**, the cap `request.rs` reads up to. A pane holds 10 tabs, and the app says what it left
  out.
- **A path that can't be passed whole is left out, never cut**: `CreateProcessW` takes 32,767 units for the line.
- **With nothing left to open, Cmdr starts with no argument**, so the running one comes forward, as it does when an
  installer verb hands it a place that's no path (`shell_open`'s `dispatch`). The usual case is This PC and Quick
  access, whose background shows the `Directory\Background` item too (`microsoft/terminal#10421`, read 2026-12-23; not
  seen on a machine with Cmdr).

## Decision/Why: `windows` and `windows-core`, not hand-written vtables

The two crates are Microsoft's own, already in the app at this version, and compile down to the few interfaces used.
Their `#[implement]` writes the vtables, `QueryInterface`, and the reference count, which is the part of COM that goes
wrong by hand. What's left to review is one SAFETY comment per call. The app's version line (0.62) on purpose: a newer
one would compile a second copy of both.

## Decision/Why: the text follows Windows, not Cmdr's language setting

Like the Finder item (`apps/desktop/finder-extension/DETAILS.md` § Translation), from the same catalog key
(`settings.finderExtension.card`). Following the setting would mean reading Cmdr's settings file while Explorer waits.
The rule is the app's (`src-tauri/src/intl/resolve.rs`: same language, same script) minus the regional walk, which no
text needs; the generator refuses a regional text, so that can't drift quietly. The script table comes from the same
CLDR data, and `apps/desktop/src-tauri/src/intl/explorer_labels_test.rs` holds the text to the catalogs and the pick to
the app's, over every region.

## Decision/Why: always enabled

`GetState` never looks at the selection: reading a thousand items through a cross-process proxy, or an item on a dead
share, is exactly the wait a menu can't have. Microsoft's docs ask the same: no method of `IExplorerCommand` talks to
the network, since Explorer calls them on its UI thread (`nn-shobjidl_core-iexplorercommand`, read 2026-12-23).

The cost is the item on This PC, where it only brings Cmdr up. Windows Terminal hides its own there: its `GetState` asks
the first item, or the window's folder, for `SFGAO_FILESYSTEM` (`OpenTerminalHere.cpp`, read 2026-12-23). That's the
model to copy if it ever bothers people.

## Decision/Why: `CreateProcessW` on the exe beside the DLL

- Its path comes from the DLL's own (`GetModuleHandleExW` on an address inside it), so no search path or registry value
  can point it at another program.
- The surrogate should run with the package's identity, and a child inherit it. Windows Terminal starts its exe the same
  way, from a surrogate declared the same way (`OpenTerminalHere.cpp` and its `Package.appxmanifest`, read 2026-12-23).
  ❗ Never seen with Cmdr on a machine. If Cmdr ever starts without it, Settings reads as a portable build; the way out
  is `IApplicationActivationManager::ActivateApplication` with the package's app id.
- No working folder is named, so Cmdr doesn't hold the chosen folder open. No handle is inherited.
- `AllowSetForegroundWindow` passes the right to come forward on to the new Cmdr, which hands it to the running one. If
  Explorer never gave it to the surrogate, the taskbar button flashes instead.

## Unloading

`DllCanUnloadNow` says yes at zero `Alive`s and zero server locks, two counts of their own. The surrogate then exits by
itself. Always saying no would be simpler and would leave a `dllhost.exe` running, holding files an update must replace.

## The build

`scripts/windows-package.sh msix` compiles it (`buildHandler`), with `crt-static`: a DLL that needs `vcruntime140.dll`
silently doesn't load on a Windows without it. The packager checks the imports and the two COM exports. Nothing about it
needs a workflow step.

## Testing

- `cargo nextest run -p cmdr-explorer-command` runs the pure half anywhere, and everything on Windows (CI's Windows
  lane).
- The Windows half also runs from Linux under Wine: `apt-get install mingw-w64 wine64 wine`,
  `rustup target add x86_64-pc-windows-gnu`, then
  `CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUNNER=wine LC_ALL=C.UTF-8 cargo test -p cmdr-explorer-command --target x86_64-pc-windows-gnu`.
  Wine 9.0 passes all of it (2026-12-23). It aborts with `free(): invalid pointer` when `/run/user/<uid>` is missing:
  make that folder.
- `tests/dll.rs` drives the DLL in its own process. Not covered: the registration, `dllhost.exe`, and Explorer, which
  need an installed package on a desktop.

## The public surface is capped

Four root promises (`scripts/check/checks/index-crate-isolation-ceilings.go`): `command_line`, `label_for`, `OPEN_FLAG`,
and `MAX_PATHS`. They're public so the pure half isn't dead code off Windows, and the last two so the app's tests can
hold them to its own. ❌ The app never links this crate outside tests: it exports `DllGetClassObject`.
