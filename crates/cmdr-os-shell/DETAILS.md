# cmdr-os-shell details

## Why its own crate

The file tools (`cmdr-file-tools`), and later the drives' life, need the Shell without the app (#2562,
`docs/specs/2562-volumes-out-of-the-app.md`). The app's icons, drag and drop, "Go to Recycle Bin", jump list, and eject
use the same calls, so it sits below them all.

**Why not in `cmdr-fs`**: everything is rebuilt when `cmdr-fs` changes, it also builds for the browser demo, and other
apps are no part of a filesystem's vocabulary.

It depends on `cmdr-fs` alone, for app paths, their native spellings, and poison-free locks.

## What each module answers

- **`windows/apartment.rs`**: the COM apartments, in three shapes: around one call, for a pooled thread's life, and the
  multithreaded one that a virtual drag's objects live in.
- **`windows/shell.rs`**: open in the default app, show in File Explorer, and the threads both run on. Its waits answer
  `ShellWait`, its refusals `ShellRefusal`, typed.
- **`windows/files.rs`**: the system folder, and whether a program path names something that starts.
- **`windows_shell_path.rs`**: an app path as the Shell takes it, or a typed refusal.
- **`windows_assoc_rules.rs`**: which listed handler is a type's default, and which types run when opened.
- **`xdg_mime/`**: a file's MIME type and the app set for it, straight from the freedesktop files, with the command its
  `Exec` line spells. Tested against `xdg-mime query default` where that's installed.
- **`xdg_user_dirs.rs`**: the standard folders from `user-dirs.dirs`, re-read when the file changes.
- **`macos_icons.rs`**: extension to type, to default app, to where that app keeps its icons, past Launch Services' icon
  cache.
- **`cf_plist.rs`**: Core Foundation property lists as `plist::Value`, for every CFPreferences reader (the Dock, managed
  policy, Finder's saved tags).
- **`macos_version.rs`**: whether this Mac runs at least a given version, for a framework call an older one lacks.
- **`apple_languages.rs`**: the languages the person reads, in their order.
- **`subprocess.rs`**: runs a child, and stops it once its time is up. For anything that can reach a network host or
  wait on the person; a local tool that answers from its own state (`sw_vers`) needs none.

## The public surface

Capped at what the app and the file tools ask. `testing` (a feature, off in every shipped build) adds
`cf_plist::ScratchDomain`, a preferences domain that belongs to nobody.
