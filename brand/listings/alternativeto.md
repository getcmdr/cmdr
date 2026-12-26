# AlternativeTo listing

Live: https://alternativeto.net/software/cmdr/about/. Edit it while signed in; changes go through an admin approval
queue, and the "Note about your changes" field at the bottom speeds that up.

Status: the 2026-09-18 v0.46.0 edit is live (checked 2026-09-24: description, tags, and the single $59 price all match
this file). The v0.53.0 edit (submitted 2026-10-15) went live by 2026-11-14. The fields below are the v0.64.0 edit (see
below), submitted 2026-12-10; check the live page in a week or two. Edit the fields here first when refreshing, then
paste. Refresh cadence and what to update per release: `docs/guides/releasing.md` § "Refreshing the app-directory
listings".

v0.47.0 changed nothing here (checked 2026-09-24): AlternativeTo shows no version or changelog, and nothing in the
description, tags, or features became false. Its new features (the viewer's long lines, favorite letter shortcuts, the
"Allow cloud AI" switch) are too small to buy room under the 3,000-character cap.

v0.48.0 and v0.49.0 changed one line (checked 2026-10-01): Latin American Spanish raised the language count, a
same-length edit. Their other additions (hex and binary viewer modes, tab drag and drop, streaming compression, SFTP
free space) don't make anything false and are too small to buy room under the cap.

v0.53.0 rewrote the description (2026-10-15) in the voice of David's MacUpdate rewrite: labeled bullets, plainer claims,
and the newer features (multi-rename, VoiceOver, S3, on-server SMB copies). It also fixed the language count, which had
missed Russian (shipped in v0.50.0).

v0.54.0 and v0.55.0 changed nothing here (checked 2026-10-22), so there's nothing to submit for them. No line became
false: the language count still held, and the alpha features the description names are still alpha
(`feature-status.json`). Restic backups (new, alpha), Markdown in the viewer, WebDAV trusting a NAS's self-signed
certificate, and the data-safety sweep add to what's there without contradicting it, and with 8 characters left under
the cap, adding any of them means cutting something else. The Features box "Command line interface" stays unchecked: the
new `cmdr <path>` command only opens a folder in the app, which isn't what that box promises.

v0.65.0 changed nothing here (checked 2026-12-18), so there's nothing to submit for it. No line became false: the
17-language count holds, the description names no feature whose status moved ("Tell me about this" went beta but isn't
in it), and the Archives, Operations, and Basics lines still hold. Its new features (F-keys without Fn, Change
attributes, archives inside archives, byte search in the viewer) add to what's there, and with 8 characters left under
the cap, any of them would need a cut. No reshoot since 2026-11-28, so the screenshots and captions stay.

**v0.64.0 edit submitted 2026-12-10, awaiting admin approval** (the fields below carry it). On top of what was prepared,
David ticked **FTP Client** as a fourth application type and set the **Homebrew cask** field to `cmdr` (see Application
type and More info):

- **Two Features boxes the releases made false**: "Support for themes" gets ticked (custom themes shipped stable in
  v0.64.0, user-authored TOML), and so does "AES-256 encryption" (v0.63.0 started creating AES-256 password-protected
  zip and 7z archives; v0.63.0 got no pass here, so this catches it up).
- **Description**: a "Sync and compare (alpha)" line for Synchronize folders and Compare by content, and "themes" in
  Basics. To stay under the cap, the closing "With AI off, Cmdr is a complete Total Commander-style file manager!" line
  went: the AI header ("optional, off by default") and the opening paragraph already say it. 2,992 of 3,000 after it.
- **Unchanged on purpose**: no line became false otherwise. The 17-language count holds, and 0.63.0's archive formats
  (RAR, LZH, .cab) and 0.64.0's e-books, iOS apps, and wheels add to the Archives line without contradicting it, with no
  room left to name them. The screenshots are still the 2026-11-28 set (no reshoot since), so their 0.62.0 captions
  stay. File Sync Tool stays off (see Application type).

**Screenshots-only edit submitted 2026-11-28, awaiting admin approval**: the eight 2026-11-28 masters (shot after the
v0.62.0 release) replaced the 0.61.0 set, captioned "… Cmdr 0.62.0 (…)". Nothing else changed. The form showed the
v0.61.0 edit live (Source available + BUSL-1.1, 0.61.0 captions).

**Submitted with v0.64.0 (2026-12-10)**: the SMB line's speed claim (2026-12-03) matches the measured note
`docs/notes/smb-vs-macos-bench-2026-12-03.md` (its stock-config run) and the site's `apps/website/src/lib/smb-speed.ts`;
the live page says "4–200x" until the edit goes in. Change the number only together with that note.

The v0.61.0 edit (submitted 2026-11-14) went live by 2026-11-28. On top of the description and languages below, it
switched the license to "Source available" + BUSL-1.1, moved the Source URL to `getcmdr/cmdr`, and replaced all seven
screenshots with the eight 2026-11-14 masters. The form showed the v0.53.0 edit's text, so that one had gone live by
then. What the v0.61.0 edit carried (edited 2026-11-11 and 2026-11-13):

- Ukrainian and Czech raised the language count (2026-11-11), so the Localization line and the Supported languages field
  below changed. The live page keeps the old count until this edit goes in. The `copy-language-count` check keeps the
  count here equal to the shipped catalogs.
- v0.61.0 (2026-11-13) graduated NFS out of alpha (`feature-status.json`: beta), so "More servers" now names it: five
  characters, which the cap had room for (2,997 of 3,000 after it). Restic backups graduated to beta too and would fit
  the list, but there's no room left without cutting something, so they stay out. No line became false: v0.56.0–v0.61.0
  added to what's there (partial rollback, transfers that carry on after an outage, SMB encryption, the faster
  small-file copy) without contradicting it. SFTP is stable now, which only changed the FTP Client note under
  Application type.

## Main info

- **Name**: `Cmdr`
- **Website**: `https://getcmdr.com`
- **Short description** (their hint: one concise sentence on the main purpose):

```
A very fast two-pane file manager for macOS with Total Commander-compatible keyboard shortcuts, SMB, SFTP, WebDAV, and MTP+ADB/Android support. Optional+privacy-first AI features like natural language search and bulk rename.
```

### Full description

Plain text, their own line breaks, **max 3,000 characters** (the form rejects longer). Same substance as the MacUpdate
description (`macupdate.md`), minus the HTML, plus the licensing and pricing lines that MacUpdate's form bans. Measure
it after every edit; there's little room left under the cap.

```
Cmdr brings the Total Commander experience to macOS, and (optionally, only if you enable it) adds AI features that genuinely help. Built with Rust, it's extremely fast and respectful toward your CPU, RAM, and disk.

Cmdr is in open beta. It's well-tested, stable software used every day by the author and hundreds of early adopters. Feedback goes straight to the developer!

Source-available (BSL 1.1) on GitHub. Free for personal use, paid license for work.

Core features:

- Basics: Two panes, tabs, command palette, themes, keyboard-first. F5 to copy, F6 to move, F8 to delete, all remappable.
- Operations: Copy, move, rename, delete, compress with accurate progress bars, ETAs, cancellation. Optimized for data safety, speed, and transparency.
- Advanced operations: Queue ops, background them, pause/resume, browse op log, roll back ops, even days later.
- Sync and compare (alpha): Sync folders anywhere, diff files side by side.
- Multi-rename: With patterns, counters, search and replace, live preview, Undo.
- Archives: Browse zip, tar, and 7z files like folders, and create or extract them.
- Speed: Lists 50,000 files near-instantly, the built-in viewer opens a 10 GB file in 1 sec, with search!
- Accessibility: Follows macOS accessibility settings. VoiceOver, WCAG 2.2 AA and APCA-verified contrasts in dark+light modes, and everything works with the keyboard.
- Localization: Translated into 17 languages.

Extra features:

- Phones: Android phones, Kindles, and cameras over MTP and PTP, up to 4x faster than Android File Transfer. Also ADB over USB, and iPhones natively.
- SMB: Network drives over a custom SMB implementation, which copies small files 25–45x faster than macOS does and lists folders faster too. Copies within a share stay on the server.
- More servers: SFTP, NFS, WebDAV (Nextcloud and others), and S3 (AWS, R2, B2, and more), with cost estimates for S3 transfers.
- Git: Browse Git history, branches, worktrees, and stashes like normal folders.
- Cloud: Supports "Copy Dropbox link", "Share with Google Drive", etc.
- Indexing: (Optional) Keeps a fully local index of your disk for live folder sizes and near-instant search.

AI features (optional, off by default, can stay 100% local with a built-in LLM):

- Models: The default model runs on your Mac. Or bring your own OpenAI, Claude, Gemini, etc. key, or any OpenAI-compatible endpoint (like your ollama server).
- Chat: "Why is my Downloads folder so big?", "Summarize these three docs"
- Natural-language search: "Find my tax report from last year" just works.
- Smart selection: "Select all screenshots in this folder"
- Image indexing: "Find photos where a dog looks into the camera"
- Renaming and organizing: "Rename these screenshots based on their content", "Clean up my Downloads folder". The agent never actually changes stuff: it only suggests, you approve or reject, and you can roll back later.
- Proactive suggestions: "How about moving that vet invoice to your donkey's medical papers?"
```

## More info

- **Supported languages**: English, Czech, German, Spanish, French, Hungarian, Dutch, Portuguese, Russian, Swedish,
  Ukrainian, Vietnamese, Chinese. (The locales the app ships, `apps/desktop/src/lib/intl/messages`, with British and
  Australian English folded into English and Latin American Spanish into Spanish. Traditional/Simplified Chinese split
  is not supported in their list.)
- **Pricing**: `Free for personal use`. Model `Purchase`, min `$59`, max `$59`. One figure in both fields, so the page
  renders a single price rather than a range: v0.46.0 retired the $59/year subscription and the $199 perpetual, leaving
  Commercial at $59 paid once (a year of updates included, $39/year after that to keep getting them). Enterprise
  publishes no number, so it contributes none here.
- **Source code**: `Source available`, License `Business Source License 1.1 (BUSL-1.1)`, Source URL
  `https://github.com/getcmdr/cmdr`. (The form had only an "Is Opensource?" checkbox until late 2026; the three-way
  Proprietary / Open source / Source available choice appeared by 2026-11-14, and the Source URL stays visible with
  "Source available".)
- **Homebrew cask**: `cmdr` (Cmdr is in Homebrew's main catalog). **Homebrew formula**: empty, since none exists.

## Tags

Current tags: `total-commander`, `ai`, `finder-alternative`, `built-in-file-manager`, `macos`, `offline-access`,
`svelte`, `finder`, `dual-pane`, `ad-free`, `no-registration`, `lightweight`, `rust`, `privacy-focused`,
`built-in-viewer`, `tauri`, `two-pane`, `portable`, `file-management`, `file-manager`, `live-preview`, `rust-based`,
`rust-lang`, `night-mode`, `smb`, `mtp`, `git`, `file-search`, `batch-rename`, `batch-renamer`, `archive-manager`,
`keyboard-driven`, `keyboard-shortcuts-support`, `semantic-search`, `sftp`, `sftp-clients`, `webdav`, `nextcloud`,
`adb`, `android`

## Application type

Check **File Manager**, **File Search Utility** (the full-disk index and instant search), **File Archiver** (zip, tar,
and 7z browsing and extraction, zip and 7z writing), and, since the v0.64.0 edit, **FTP Client** (Cmdr connects to SFTP,
WebDAV, S3, SMB, and NFS servers, the way ForkLift, Commander One, Mountain Duck, and Cyberduck tick it; it does no
plain FTP, and the admin note said so).

Leave unchecked: File Compressor, File Sync Tool. File Sync Tool stays off while Synchronize folders is alpha; once it
graduates, weigh it as a fifth.

## Features

Check: No registration required, Portable, Privacy focused, Lightweight, Ad-free, Works offline, Dark mode, Built-in
viewer, Live preview, plus the three the live listing is missing: **Batch rename files** (natural-language bulk rename),
**File tagging** (Finder tags, `crates/cmdr-file-tools/src/tags.rs`), and **Supports zip files**. Since the v0.64.0
pass, also:

- **Support for themes**: custom themes (stable since v0.64.0) are user-authored TOML files with your own colors and
  fonts, plus the built-in Retro blue and Classic gray.
- **AES-256 encryption** (appears once File Archiver is ticked): since v0.63.0, Cmdr creates AES-256 password-protected
  zip and 7z archives, besides opening them.

Leave unchecked, deliberately:

- **Full-text search**: the index covers names and metadata, not the text inside documents.
- **No tracking**: Cmdr sends anonymous analytics.
- **Extensible by plugins/extensions** and **Windows Explorer extension**: not a thing.
- **Command line interface**

## Platforms

`Mac`. No Mac App Store link, no platform note. (Linux is alpha and deliberately not listed.)

## Author and social

- **Company / author**: `vdavid`, country of origin `Sweden`, website `https://getcmdr.com`
- **X username**: `vdavid`. No Facebook URL.

## Icon and screenshots

- **Icon**: the current app icon.
- **Screenshots**: all eight masters, in this order, each captioned with the version they show. David wants the version
  in the caption, so bump it with every reshoot. Upload the new set first (they land on top), then mark every old one
  for removal with its trash icon. That toggles it greyed out with an undo, and no confirm dialog appears.
  1. `brand/screenshots/app-main-light.webp` — "Cmdr 0.62.0 (light)"
  2. `brand/screenshots/app-main-dark.webp` — "Cmdr 0.62.0 (dark)"
  3. `brand/screenshots/search-light.webp` — "Search, Cmdr 0.62.0 (light)"
  4. `brand/screenshots/search-dark.webp` — "Search, Cmdr 0.62.0 (dark)"
  5. `brand/screenshots/chat-light.webp` — "AI chat, Cmdr 0.62.0 (light)"
  6. `brand/screenshots/chat-dark.webp` — "AI chat, Cmdr 0.62.0 (dark)"
  7. `brand/screenshots/settings-light.webp` — "Settings, Cmdr 0.62.0 (light)"
  8. `brand/screenshots/settings-dark.webp` — "Settings, Cmdr 0.62.0 (dark)"

  Limit is 3 MB each; JPEG, PNG, or WebP, so the lossless WebP masters upload as they are. If their uploader ever balks:
  `magick app-main-light.webp app-main-light.png`. Reshoot per `docs/guides/screenshots.md`. YouTube videos can be added
  by URL.

## Note about your changes

Their optional box for the reviewing admin. The note that went with the v0.64.0 edit (2026-12-10):

```
Hi! A small refresh for v0.64.0: Cmdr can now sync folders and compare files (both alpha), and it has custom themes, so I've added a line for those and ticked "Support for themes". It also creates AES-256 password-protected zip and 7z archives now, so I've ticked "AES-256 encryption" too. I've also ticked "FTP Client": Cmdr connects to SFTP, WebDAV, S3, SMB, and NFS servers (no plain FTP, though), like ForkLift and Commander One. And Cmdr is now in Homebrew's main catalog, so I've added the cask (cmdr). Thanks!
```

The note that went with the screenshots-only edit (2026-11-28):

```
Hi! Fresh screenshots for v0.62.0: I've replaced the eight old ones (0.61.0) with new shots of the same views. Nothing else changed. Thanks!
```

The note that went with the v0.61.0 edit (2026-11-14):

```
Hi! A small refresh for v0.61.0: Cmdr now speaks 17 languages (Ukrainian and Czech added to the list), NFS joined the supported servers, and the screenshots are fresh. I also switched the license to the new "Source available" option with BUSL-1.1, which is what Cmdr really is, and updated the source URL to the repo's new home. Thanks!
```

The note that went with the v0.53.0 edit:

```
Hi! I've refreshed the description for v0.53.0: Cmdr now works with VoiceOver, got multi-rename and S3 support, and speaks 15 languages (Russian added to the list). Thanks! <!-- language-count-ignore: 15 (as sent) -->
```

The note that went with the v0.46.0 edit, kept for reference (it's where the licensing mislabel ask went in):

```
Hi! Cmdr got a bunch of new stuff since my last edit (2026-08-13), so I've:
- refreshed the desc (SFTP, WebDAV, and ADB support, cloud provider right-click menus, AI file organization),
- added Traditional Chinese to the supported languages,
- added four tags: sftp, webdav, adb, android,
- and corrected the price: it's one $59 purchase now, not a range. I retired the old $59/year subscription and the $199 perpetual, so "between $59 and $199" no longer describes anything I sell.

Also, my ask from last time (if it's not done already): Cmdr is source-available under BSL 1.1, not OSI open source. I keep the "Is Opensource?" box ticked because unticking it hides the Source URL field, and the code really _is_ public, but the page summary at https://alternativeto.net/software/cmdr/ calls Cmdr "open-source", which isn't strictly true in the OSI sense. If you can change that wording to "source available", I'd appreciate it. Otherwise never mind, most people don't know the diff anyway. :)
```

## Still pending after this pass

- **The page summary still says "open-source"** (checked 2026-11-28), although the v0.61.0 edit is live and the license
  badges read "Source Available (BUSL-1.1)": "Ultra-fast, open-source two-pane file manager for macOS…". The admins
  generate that summary, so their contact form is the next step.

## Settled calls

So they don't get re-litigated at the next edit pass:

- **The full description sits at 2,992 of their 3,000-character cap** (measured 2026-12-10, Python `len()` of the block,
  which matches the form's UTF-16 count here). Every addition has to be paid for by a cut, so measure before and after;
  the form rejects an over-long one outright. Nothing in v0.46.0 made the description false (no feature graduated out of
  alpha, no claim broke, and the description names no prices), so that release changed nothing here, per
  `docs/guides/releasing.md` § "Refreshing the app-directory listings".

- **Four application types, FTP Client included** (David, 2026-12-10). Four is fine even though the form hints two to
  three, and FTP Client fits the way peers use it (ForkLift, Commander One, Mountain Duck, and Cyberduck tick it) for an
  app that connects to SFTP, WebDAV, S3, SMB, and NFS, plain FTP or not.
- **Homebrew cask `cmdr`, formula empty**: Cmdr ships as a cask only.
- **Source code is "Source available" + BUSL-1.1**, which keeps the Source URL field. The description's third paragraph
  still states the BSL license too.
- **Keep the `portable` tag and the Portable feature.** True in the only sense the tag can mean on macOS: a `.app` runs
  from wherever you put it, a USB stick included. Settings and the index stay in `~/Library` and Full Disk Access is per
  machine, but that's every Mac app, and nobody reads the tag as a promise about state.
