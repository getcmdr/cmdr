Strict review of `holiday/559-settings-file` (export and import of settings, 11,000 lines). The builder's brief is the 559 one in `briefs/`, its report the branch's last commit. David's decision: everything, but no passwords, keys, license, history, or chats.
- ❗ Read an import as an attack: somebody gets a file from a stranger. It must not open access, send data anywhere, pick a program to run, point a known server name at another address (a saved password would go there), or weaken a protection, also not through a theme, a favorite's path, a shortcut, a preset, or a value that's valid alone and harmful with another. S3 endpoints and "use the SSH agent" belong here.
- ❗ Read an export as a leak: no secret in any store, also not inside a URL, a host with `user:password@`, or a free-text field.
- Kill the app at every step of `apply`: the next start gives the old settings or the new ones, never a mix, and never loses what the person changed meanwhile.
- Close the named gap: a store folder that's only named through a constant escapes the sorting test.
- 11,000 lines is a lot: name what could go, and take out what's clearly not needed.
- The five questions: the builder's recommendations are all fine.
- Say what a Mac and a hands-on test have to show. Report at most 40 lines.
