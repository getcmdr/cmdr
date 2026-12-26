# cmdr-os-shell

How Cmdr asks the system about other apps: which one opens a type of file, how to start it, and where the person's
standard folders are. No `tauri` and no app. The file tools stand on it, and so do the app's icons, drag and drop, and
eject.

- `src/platform/`: `windows/` (the Shell's calls and their COM apartments), `windows_shell_path.rs` and
  `windows_assoc_rules.rs` (pure text), `xdg_mime/` and `xdg_user_dirs.rs` (freedesktop), `macos_icons.rs` (Launch
  Services), `macos_version.rs`, `cf_plist.rs`, `apple_languages.rs`.
- `src/subprocess.rs`: a child process with a deadline.

## Must-knows

- **`platform/` here is no seam.** Its modules answer different questions per OS, so a caller names one from its own OS
  arm.
- **Every Shell call needs an apartment and an 8 MB stack**, since the Shell loads other people's code into the caller:
  go through `shell::on_shell_thread` or `blocking_on_shell_thread`. ❌ Never on the main thread or a pool thread.
- **A path reaches the Shell only through `windows_shell_path`**, which refuses one whose plain spelling would name a
  different file. ❌ Never strip `\\?\` by hand.
- **❌ Never `explorer.exe /select,…`**: a comma in the path splits its argument.
- **What reads only text compiles on every OS**, so its tests run everywhere. Keep it that way.
- **Log lines keep the targets `file_actions` and `subprocess`**: filters and past reports know them.
- **The public surface is capped** (`index-crate-isolation`): a new item is argued in `DETAILS.md` first.

Why, and what each module is for: `DETAILS.md`. Read it before any non-trivial work here.
