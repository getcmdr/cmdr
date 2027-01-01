# Source queue

Translators log English-side problems here while translating: ambiguous or inconsistent English, a weak `@key`
description, a missing screenshot, or a rule every language should follow. One bullet per item, at most two lines: the
key(s), what's wrong, the suggested fix. The lead fixes the English, the description, or the shared docs (promoting a
rule into `translation-principles.md` or `translator-instructions.md`), then deletes the entry; git keeps the history.
Process feedback (a translator's homemade scripts and workarounds) goes under its own heading at the end.

## Open

- `errors.write.sourceChangedInCompress.suggestion` is a plain value that names a download, and Ukrainian says
  "викачати" on macOS but "завантажити" on Windows, so it ships the macOS verb everywhere; make it per-OS. (uk)
- Synchronize folders batch (#1721), English side: `sync.guard.emptySideWouldMirror` says "Check that the right drive is
  connected", where "right" reads as the right side (hu, cs); `commands.synchronizeFoldersSkip.label` "Skip or plan
  again" is unclear (hu, cs, nl); `sync.timeOffset` "Right clock offset" reads as "correct" too (cs). David reviews the
  copy.
- `sync.warning.s3DatesAreUploadTimes` recommends "Size only", which the Compare by option now calls "Compare size"; and
  `sync.deviation.removes` names `{mode}` unquoted, where the refusals quote mode names. (zh-Hant)
- `sync.content.progress` and `sync.guard.tooManyRemovals` have no plural driver for their totals ("of 1 pairs"); add a
  `{total}` count. `sync.guard.tooManyRemovals` also writes "{limitText} %" spaced. (de, es, fr, pt, ru, uk)
- `sync.column.side`: `{column}` arrives lowercased, wrong for German nouns and odd sentence-initially; pass the header
  as displayed, or say in the description whether case matters. (de, es, vi)
- The `background` and `queue` rulings in several `terms.json` files still name `backgroundAria` and `queueAria` keys
  the English catalog no longer has. (all but cs, uk)
- `sync.filter.label` asks for a noun ("Filter"), but `term-consistency` pulls it to the quick filter's verb (de, sv).
  `sync.refresh` and `sync.mode.updateRight` both come out "Atualizar" in pt; the arrow tells them apart.
- `transfer.leftOutByFilter` points at `sync.filter.label` for its word, but that label is a verb or a verbal noun in
  de, sv, hu, es, and fr. Point it at the `filter` concept's noun.
- "Left out" (files the person's own patterns keep out) and "skipped" (files that already existed) are kept apart by two
  `@key` notes alone. Widen `exclude` in `concepts.json` to filters, with key-scoped matches for
  `fileOperations.transferDialog.onlySomeFiles.leftOut`, `fileOperations.transferDialog.onlySomeFiles.hint`, and
  `transfer.leftOutByFilter`. Hungarian's shipped `sync.filter.tooltip` says "leave out" with its word for skipped.
- A key-scoped sense split for `sync.start` (the verb, vs Multi-rename's range and counter start, the noun) would
  replace the six per-locale "Start" entries in `apps/desktop/scripts/i18n-term-consistency-allowlist.json`. (cs, es,
  fr, pt, ru, uk)
- `notMatch` proposals from the sync batch, each carried as a locale exception meanwhile: `network-share` on "this share
  of the items" (`settings.sync.maxRemovalPercent.description`, a proportion); `ask` on `sync.guard.actionOutsideMode`;
  `sync` on the folder name `.cmdr-sync` (`sync.review.setAsideNote`); `swap-panes` on `sync.swapSides` (it swaps the
  folders); `remove` on `settings.sync.noTrashTarget.description` (delete sense); `move` on "Move to the Trash"
  (`sync.review.trash`); daylight saving and memory cards (`sync.ignoreHourShift.tooltip`). (de, fr, es, sv, uk, vi, zh)
- Screenshots: `mtp-browse.png` doesn't show the `mtp.readiness.connecting` row, and the AI suggestions dialog keys ship
  without any (the pills and fact lines need them most). Width budgets need pictures too: the Servers list's F-key bar
  (`fileExplorer.network.servers.addServerKey`) and the slot under the progress bars
  (`fileOperations.transferProgress.outgrewCount`), and the error screen's action row
  (`fileExplorer.errorPane.connectThroughServers`). Needs a `pnpm i18n:shots` run with the Mac left alone. (all, de)
- `operating-system`'s `match` "the system" hits "The system-wide combo"
  (`settings.behavior.fileSystemWatching.globalGoToLatestShortcut.binding.description`), a global shortcut, not the OS.
  Add "the system-wide" to its `notMatch`, then drop the key exceptions es, pt, and uk carry. (es, pt, uk, zh, zh-Hant)
- `onboarding.stepOptional.indexing.title` ("Drive indexing") is a plain value while its Settings twins gained a
  `windows` branch, so Windows shows two names; fr and pt allowlisted the split in `term-consistency`. Give it the same
  branch. Those twins and `errors.write.cantTellIfSameFile.message` also have byte-identical branches with no stated
  reason. (fr, pt, cs, nl, sv)
- `askCmdr.wake.providerRefusing` (and `askCmdr.providerNotice.*`) write "in Settings" where every sibling pointer
  writes "in settings"; pick one casing. (fr, hu, nl, sv, vi, zh)
- Descriptions: `settings.adb.pathPlaceholder` doesn't say what "it" is (fr, nl, sv); the `placeholders` of
  `operationLog.dialog.checkedCount` and `operationLog.tree.backfillProgress` are empty (de, hu, ru, es, nl, vi, zh,
  zh-Hant); `fileExplorer.functionKeyBar.hiddenToast` and `whatsNew.optOutToast` miss a space after a period (de, ru);
  `errors.write.trashRefused.suggestion.trashNotWritableWithKey` still says "the Mac's main drive" (hu).
- Remote edits (#2577): the `placeholders` of `operationLog.summary.editNamed` say nothing about `{fileName}`, and
  `compare.version.*` have no screenshot, so nobody can judge the width of the two headers. (all)
- `operationLog.tree.backfillProgress`: "Read" reads as a verb or a participle, and `count` is the total, so a
  participle can't agree with the done count. "{doneText} of {totalText} items read", driven by the done count? (es, sv)
- `errors.listing.nfsMountRefused.*`: no `windows` branch ("this PC"), unlike `servers.refusal.exportRefused`. The
  suggestion's description could say "mount" means the system attaching the share as a volume (cs, ru fold it into
  "connect") and point "privileged ports" at `servers.refusal.reservedPortRequired`. A `windows` branch would also let
  Windows take its own word for mounting (zh-Hant 掛接 vs Linux 掛載). (de, uk, cs, ru, pt, zh-Hant)
- `licensing.section.includedAi` is a plain value whose description says on-device means the Mac, so cs ships "na Macu"
  to Windows too. Make it per-OS or neutral. (cs)
- `ai.secretError.removeBody`: the Linux branches say "Unlock your keyring and try again" (copied from `.body`) where
  macOS and Windows say to delete the entry by hand. Deliberate? Then the description should say so. (zh-Hant)
- `commands.shareMountBack.label`: "its list" is terse, and the `go-back` concept (history navigation) hits it. (uk)
- GNOME "Preferences" capitals: the note should say to capitalize only where the language writes the window title as a
  name in prose (ru keeps «в параметрах»). (ru)
- `ai.local.status*` / `*Detail`: the descriptions don't say WHAT each status is about. "Stopped" / "stays off until you
  start it" is the server, "Unloaded to save memory" / "loads on next use" is the model, and gendered languages need the
  subject (ru, uk, cs, es, pt, fr agree a participle or pronoun with it). Name it in each `@key`. (all)
- `ai.local.statusFailed` ("Couldn’t start"): the `start` concept (a task starting) hits a server starting up, which is
  closer to `start-up`; cs had no `start` ruling and got a tentative `spustit` from this key alone. Scope the concept or
  add a `notMatch`. (cs, all)
- `ai.local.statusUnloaded`: "to save memory" hit the `save` concept (storing); a key-scoped `notMatch` now holds it
  out. "to free memory" would read the same and match nothing. (all)
- `settings.fileOperations.mtpEnabled.description`: "File transfer / Android Auto" is an OEM label AOSP lacks, so every
  locale composed it from AOSP's `usb_use_file_transfers`. Say so in the `@key` (es-419 is AOSP `values-es-rUS`). (all)
- `fileExplorer.shareParentRow.hint`: "Don't want it here?" leaves "it" (the `..` row) to the description; fr, ru, and
  sv named the row. English could say "Don't want the “..” row here?" (fr, ru, sv)
- Custom-headers editor (`onboarding.cloudSetup.headers.*`, `ai.secretError.authorizationHeader*`): no screenshot, and
  the hint's "Cmdr sends them" points at the heading in another key; every locale wrote "these headers". (all)
- `onboarding.cloudSetup.headers.problem.authorizationWithApiKey`: "to send your own" leaves "own what" open; every
  locale but es, fr, and pt added "value". "to send your own Authorization value" would settle it. (all)
- `compare.text.row.removed` / `.added` / `.changed`: say whether they're status words (like git's) or agree with
  "line"; agreeing (pt `Adicionada`) trips `term-consistency` against `fileExplorer.git.status.added`. (es, fr, pt,
  zh-Hant)
- `remove` concept: add a key-scoped `notMatch` for `compare.text.row.removed` and `compare.text.notice.coarse` (deleted
  text, not a list edit), then drop the exceptions es, fr, and vi carry. (es, fr, vi, zh)
- `clear` concept: "clear the selection" (`compare.entry.tooMany`) is the deselect sense; add a `notMatch`, then drop
  the exceptions cs, de, es, fr, and ru carry. (cs, de, es, fr, ru)
- `compare.window.fallbackTitle`, `compare.window.heading`, `shortcuts.scope.compareWindow`: say whether a title must be
  byte-identical to the command (a verb in nl, ru, uk) or may take a noun/infinitive. (nl, ru, uk)
- `settings.compare.*.label` and `compare.entry.directory` / `.unsupportedPane` splice "Compare by content"
  mid-sentence; "… in the Compare by content window" would give every locale one frame. Most locales quote it. (cs, de,
  es, pt, ru, sv)
- `compare.open.compareBytes`: say "instead" may drop, since the message carries it; most locales dropped it. (all)
- Descriptions: `compare.text.side.left` / `right` don't say the filename follows with no separator (cs, hu);
  `compare.binary.verdict.firstDifference`'s number is a 0-based offset, not an ordinal (zh-Hant);
  `compare.binary.mode.hex` / `.binary` say "keep it short" but the viewer's same-English keys are long (fr, uk);
  `compare.entry.unsupportedPane`'s "the server list" should name the surface (de, fr); whitespace's common "spaces"
  word is fine (de).
- New concepts merged from this batch: `compare-by-content`, `whitespace`, `line-ending`, `diff-change`; only cs, de,
  fr, and zh-Hant have rulings so far. The other locales' choices are in their `decisions.md` § Compare by content:
  write their rulings. (all)
- `settings.archives.ooxml.enterDescription` says "app package" (.apk, .ipa) right beside the "App bundles" row; in de,
  fr, hu, nl, pt, ru, sv, uk it collides with the app-bundle word, so they wrote the row's bare package word. Say
  "document or package", matching the row label. (all; `app` concept now has a `notMatch` for "app package")
- `errors.write.cantTellIfArchiveIsASource.message` ends "Cmdr didn’t start the compress": "compress" as a noun reads
  odd; "didn’t start compressing" is plainer. Translations used each locale's compress noun or verb. (all)
- Open-with rules batch (#1764), English side: `{extensions}` in `settings.openRules.editor.editRuleLabel` and
  `.announce.removed` is a list of one or more with no count, so nothing can agree with it; say so in the descriptions.
  (cs, ru, vi, nl, uk)
- `settings.openRules.card.title` "Opening files" reads as a command in most languages; its description could allow "How
  files open". `fileExplorer.open.ruleAppMissing.message` could say Cmdr CHOSE not to open the file ("didn't", never
  "couldn't"). `stateRecovery.openWithRules.title` would translate more cleanly as "your rules for opening files". (vi,
  nl, pt, sv, zh)
- `menu.context.openWithAlwaysOther` pins the ellipsis to U+2026; say "keep a trailing ellipsis" and leave the glyph to
  each locale's mechanics (zh-Hant uses ⋯). (zh-Hant)
- Unrelated, found in passing: es-419 `settings.ai.provider.localUnavailable` (windows) says "esta PC" against 25 uses
  of "este PC"; zh-Hant `menu.context.openWithChooseAnother` reads 應用程式 against the `App` ruling. (es, zh-Hant)
- Open-in-app batch (#1778): "Open in app" (`commands.navOpenInDefaultApp.label`) comes out identical to the Open With
  submenu (`menu.context.openWith`) in several languages; cs ("přiřazené aplikaci") and sv ("tillhörande app") dodged
  it, ru and pt kept the clash. David's copy review: check both in the real menu. The command id still says
  `DefaultApp`, which invites the old reading. (ru, pt, cs, sv, zh, fr, uk)
- `fileExplorer.quickLookHint.enterOpens` still says "default app" though Enter now follows open rules; reword it like
  the command. The `enter-key` concept's `match` misses "Enter" as a subject ("What Enter does", "Enter browses"), and a
  German separable verb (`durchsehen` → `siehst … durch`) can't pass the termbase check. (zh-Hant, de)
- `errors.write.landsOnItsOwnArchive.*` (#881): the descriptions say "a zip archive", but the refusal covers any archive
  Cmdr edits; say "an archive (zip, tar, 7z)" if so (zh-Hant picks 封存檔 vs 壓縮檔 on it). The suggestion's "for it"
  has no antecedent on its own line, so most locales wrote "the item"; the message's "here" names no folder. (all)
- `fileExplorer.fileIcon.sync.alwaysKept` (#942, Windows' pinned OneDrive badge): no termbase concept covers the state;
  add `always-available` beside `available-offline` and `online-only` once a second key needs it. cs is the weakest.
  (all)
- Per-OS menu words (#1638): plain keys now disagree with the split menu rows on Windows and Linux; make them per-OS
  blocks: `commands.editPaste.label` (de, nl), the undo buttons `fileOperations.trash.undoAction`,
  `askCmdr.renameUndo.undo`, `fileOperations.transferProgress.undo` (de), and prose quoting a menu title (zh-Hant Help).
- `@menu.bar.go`: Windows has no Go menu, so translators took each locale's Linux word for the `windows` branch
  (tentative); say in the description what Windows should read. (all)
- `fileExplorer.navigation.driveIndex.refusedCloudDrive` is a plain value naming "system drive" (and "this computer"):
  every locale wrote its macOS startup-disk term, so make it a per-OS block like `lowDiskSpace.toast.message`, then drop
  the key-scoped `system-drive` notMatch in `docs/i18n/concepts.json` and de's `drive` exception. (all)
- `updates.pickerRefused.message`: "to use this" leaves "this" without an antecedent in the toast; several locales had
  to write "this feature". Name the thing ("to open this window") or say "to do that". (fr, vi, zh, zh-Hant)
- Custom themes (#1632), copy for David: `settings.summary.colorsAndFormats` lists "Theme" but neither the light/dark
  switch nor Language, both on that page (de, vi); `settings.theme.status.problemCount` ends in a colon right after
  `{fileName}`, a double colon where the name sits in a colon slot (hu used parentheses; drop the colon?). (de, vi, hu)
- Custom themes, `settings.theme.problem.reservedKey`: "<code>{key}</code> is reserved" makes a participle agree with a
  code insert (sv: "the key `{key}`"), and "per-type colors" reads vaguely (pt: "per-file-type"). Proposed rule: name
  the noun before an insert that a participle or adjective must agree with. (sv, pt, nl)
- Custom themes, `settings.theme.unsupported`: the `other` branch says "system web view"; naming WebKitGTK (Linux is the
  only OS that reaches it, per the description) would be concrete, as `main.oldWebkit.title` is. (sv, uk, zh-Hant, hu)
- Custom themes, concepts: TOML "section" and "key" (`settings.theme.problem.badValue`,
  `settings.theme.problem.notAllowedInSection`) have none, nor "Cmdr's own look", the house theme
  (`settings.theme.status.oneMode`, `settings.theme.problem.missingAtStartup`, `settings.theme.option.house`); propose
  concepts for the TOML section, the TOML key, and the house theme. (zh, zh-Hant, cs)
- Custom themes, sv: the font keys (`settings.theme.problem.badFontStack`, the fontStack branch of
  `settings.theme.problem.badValue`, `settings.theme.problem.fontNotInstalled`) are plain values, but sv's OSes split:
  macOS and GNOME `typsnitt`, Windows and KDE `teckensnitt`. A per-OS block would let Windows read its word. Low
  priority. (sv)
- F-keys batch (#1932): `main.functionKeysNudge.accept` asks for "F-keys as in the title" and about four words; fr can't
  do both (`Oui, utiliser les touches de fonction`, six words). Check the button fits, or loosen one ask. (fr)
- F-keys batch (#1932): `settings.keyboard.card.functionKeys` shares "Function keys" with
  `fileExplorer.functionKeyBar.toolbarAriaLabel` but means the physical keys, not the bar (zh-Hant `功能鍵` vs
  `功能鍵列`); a distinct English for the toolbar aria ("Function key bar") would end the clash. (zh-Hant)
- Nested-archive batch: `errors.volume.nestedArchiveTooLarge`'s description says a copy/move/extract toast or dialog,
  but its `screenshotNote` says the red line under the rename/new-folder name field. Align the note. (all)
- Trash-location refusal (`operationLog.rollback.refusalTrashLocationUnknown`): "restore them from the trash yourself"
  hits the `restore` concept, but the user's act there is the desktop's own Put Back / Restore, which hu's `put-back`
  ruling keeps apart (`visszaállítás` avoided for trashed items). hu shipped `visszaállíthatod` per the `restore`
  ruling; decide whether trashed-item recovery by the user is `restore` or `put-back`, and add a notMatch if the latter.
  (hu, all)
- Nested-archive batch: the `extract` concept matches `unpack` but not `unpacks` / `unpacking` / `unpacked`, so
  `ui.loadingIcon.unpackingArchive` and its aria escape the termbase check; add the forms (sv's runtime exception).
  (all)
- Change attributes (#2055), per-OS splits under plain values: `fileOperations.attributes.readOnly` (plus
  `readOnlyNoFiles`, `readOnlyFilesOnly`, which quote it) is File Explorer's checkbox, whose word differs from macOS (hu
  `Írásvédett` vs `Csak olvasható`, cs `Jen pro čtení` vs `Jen ke čtení`); `.hidden` (de Windows `Versteckt`, macOS
  `Verborgen`); `.owner`, `.ownerAndGroup`, `.lockOutCaution` (de `Besitzer` vs `Eigentümer`); and every plain
  "permissions" (uk Windows `дозволи`, macOS `привілеї`). Make them `{platform, select, …}` blocks. (de, hu, cs, uk)
- Change attributes: `fileOperations.transferDialog.titleWithCounts`'s `other` branch puts `{phrase}` after the verb
  select; de, zh, and zh-Hant moved it into each arm (old arms render the same), and ru needs the genitive after
  "attributes" (shipped `Изменить атрибуты: {phrase}`). Put `{phrase}` inside each arm in English, as `windows` does, or
  give the `attributes` arm a count-free title. (de, ru, zh, zh-Hant)
- Change attributes `@key` gaps: `.flags` (no OS names the group; say any plain word fits), `.sticky` (say "usually kept
  as is" like Setuid/Setgid; locales split between `Sticky` and a translation), `.nameMixed` / `.nameUnknown` (one word
  fills both Owner and Group, so it must be agreement-free; say it reads "Owner: mixed"), `.skipped.notOwner` (allow the
  item as subject, which dodges gendering the user), `.insideBoth` (name the implied noun), `.smartExecute` /
  `.lockOutCaution` (say they quote the grid's column headings), `.skipped.unavailable` ("nothing like this" is vague),
  `.readOnlyFilesOnly` (reads as "changes" the verb). (cs, de, es, fr, hu, nl, pt, ru, uk, vi, zh-Hant)
- Change attributes: `fileOperations.transferProgress.titleDone`'s `{count}` description lists copied/moved/… files but
  not the `attributes` arm's items; the `attributes` arms of `titleVerbOnly` / `titleWithCounts` don't say when they
  show beside `fileOperations.attributes.title`; `operationLog.summary.attributes` (like its siblings) has empty
  placeholder descriptions. (fr, nl, all)
- Change attributes: the toast Undo says "Putting the attributes back…" (`fileOperations.attributes.undoing`) and the
  rollback "Putting the old attributes back" (`queue.row.reversalRestoringAttributes`); locales whose trash and tag
  families differ (fr `Remise en place` vs `Restauration`) end up with two verbs for one idea. Align or document. (fr)
- Pile gap: no source carries File Explorer's attribute checkboxes (Read-only, Hidden, System, Archive), so pt, ru, sv,
  and vi chose those labels from memory or the TBX and recorded them `tentative`. Add Windows' shell32/attrib strings to
  the pile. (pt, ru, sv, vi)
- `errors.git.notARepo.suggestion` says "the repo chip", but the setting it points to is labelled "Show repository chip"
  (`settings.fileExplorer.git.showRepoChip.label`); say "repository chip". sv and vi realigned their values. (sv, vi,
  zh)
- `settings.behavior.openAtLogin.needsApproval`: the description still quotes "System Settings > General > Login Items"
  while the value says "Login Items & Extensions"; its `other` branch ("your system settings") could name Windows'
  Settings > Apps > Startup. (cs, de, es, fr, hu, nl, sv)
- "at login" plain values (`settings.behavior.openAtLogin.label`, `.unavailable`, `settings.summary.background`, and
  `needsApproval`'s `other` branch) need a `windows` branch: Windows has its own sign-in word (nl `aanmelden`). (nl)
- `main.backgroundClose.body` / `settings.behavior.keepRunningInBackground.description`: "To stop it, choose Quit there"
  trips the `stop` concept (it means quit) and names `menu.tray.quit` ("Quit Cmdr" / "Exit Cmdr") loosely; "To quit it,
  choose Quit Cmdr there" fixes both. Locales carry `stop` exceptions meanwhile. (cs, de, es, pt, vi)
- Concepts proposed this wave, waiting to merge: `ai-activity` (the window's one name) and `status-area` (menu bar /
  notification area / system tray, per-OS; de, hu, sv, zh identical, vi staged `notification-area` + `system-tray`,
  zh-Hant asked for `tray-area`), plus nl's `ai-protected-files` (ru: `protected-content`), `distinct` from `locked`.
  Then add "notification area" to `notification`'s `notMatch` and drop the exceptions locales carry. (all)
- `note` concept hits the one-time notice in `settings.behavior.backgroundCloseSheetShown.*` (Cmdr's notice, not a
  person's note): add a key-scoped `notMatch` or say "notice". de, nl, and zh carry exceptions. (de, nl, zh)
- `update` concept hits `menu.tray.transfer.archiveEdit` ("Updating an archive"), which the queue row calls an archive
  edit; "Editing an archive" or a `notMatch`. (de)
- `activity.gap` / `activity.store.*`: `{stores}` is the object of "open", so case languages need accusative names, and
  the Latin-led `Ask Cmdr’s own record` (now "the built-in agent’s own record") breaks CJK spacing; cs, zh, zh-Hant
  moved it behind a colon. "…couldn't open these records just now: {stores}." would do it everywhere. Descriptions
  should name the list joiner, say the plural only steers "there/those" (es, pt dropped it), that article-less languages
  drop "the", and that a record (a store) isn't an entry (one word in cs). (cs, de, es, fr, hu, pt, ru, uk, vi, zh,
  zh-Hant)
- `activity.morePaths` shares English with `fileOperations.lockedSources.moreItems`, so `term-consistency` forces the
  sibling's "items" noun onto paths; "and {countText} more paths" if they should differ. (de, pt, sv, uk, zh)
- `activity.filter.*`: "Quiet checks" (`quietWakes`) is opaque ("Checks with no suggestion"?), "Reads" has no natural
  plural noun in nl and differs from its entries' "Looked inside files" (hu); a chip-row screenshot would help. (de, fr,
  hu, nl, zh)
- `activity.emptyFiltered.body`: "Turn a chip off" reads as hardware in de ("Turn a filter off"?); its lowercase "show
  everything" echoes `activity.filter.clear`: say whether it's a quoted label. (de, zh-Hant)
- `activity.proposal.interrupted` (a status tag) shares "Interrupted" with `errors.listing.interrupted.title` (an error
  title); es wrote `Operación interrumpida` in both, fr, pt, and zh allowlisted the split. "Operation interrupted" for
  the title would free the tag. (es, fr, pt, zh)
- `settings.section.background` shares "Background" with the progress dialog's button
  (`fileOperations.backgroundStart.background`); uk allowlisted the split, hu forced one form. "Background mode"? (hu,
  uk)
- `activity.security.*` descriptions should name the subject: `mcpOn` / `mcpOff` can sit beside Cmdr at launch, not only
  "You" (fr); `rejectionsStarted` / `refusalsStarted` have no subjectless past in ru (named Cmdr); `rejectionReason`'s
  "It" is the app for tokens, the request for `foreignOrigin` (sv). (fr, ru, sv)
- `menu.tray.noTransfers` ("No transfers running") also covers deletes, compress, tag, and sync, so vi used its
  "operation" word against `transfer`; "No operations running"? `activity.filter.proposals`' "same word as the
  suggestions dialog uses": its title or the word inside? (vi)
- `settings.behavior.backgroundCloseSheetShown.label` quotes "keeps running" loosely from `main.backgroundClose.title`;
  zh-Hant reshaped its title so the quote is a substring. (zh-Hant)
- File-list columns batch (#2129), English side: `fileExplorer.attributes.appendOnly` / `.noDump` have no OS-localized
  name in any pile (macOS doesn't localize chflags names), so every language coins them `tentative` (cs, es, fr, hu, nl,
  pt, ru, uk, zh, zh-Hant); a native review wanted. Add to their `@key` that an effect-describing name ("skipped by
  backups") is fine since "dump" is jargon, and say up front in the brief that the expected evidence is chattr/chflags
  man-page translations. (all)
- `fileExplorer.attributes.tooltipFlags`: its names come from `fileOperations.attributes.locked` and `.hidden`, which
  side by side in one comma list can mix forms (uk «Замкнено, Прихований»); note in the `@key` that they appear
  together, so translators align them. (uk)
- `fileExplorer.list.rowTags` ("tagged {tags}"): a participle must agree with an unknown item noun (sv en/ett); sv wrote
  a noun, `taggar {tags}`. Consider a noun-shaped English. (sv)
- Missing concepts: `date` (the bare Date column label, `menu.view.column.date`, `commands.viewToggleColumnDate.*`; nl,
  vi each used the Finder "Sort by Date" word) and `total` (`commands.viewToggleColumnSize.description`; nl `totaal`,
  matching `fileExplorer.selectionTooltip.ofTotal`). Add both so each language rules them once. (nl, vi)
- Genitive-sort locales (Finder's `Seřadit podle` + genitive) need `menu.sort.tags` / `menu.sort.attributes` entries in
  the term-consistency allowlist like `Size`; cs is done, check pl, ru, uk when their reviews land. (cs)
- `settings.archiveExtensions.{zip,ooxml,bundle}.description` say "Separate them with commas", where "them" can reach
  the files or archives just before it; name the extensions. Every locale already does. (cs, de, es, fr, hu, nl)
- `settings.archiveExtensions.problem.reserved` says Cmdr "already browses" .exe files, a capability phrased as an
  ongoing act; "can already browse inside" would say it. de, vi, zh, and zh-Hant wrote "can"; cs, es, hu, pt, ru, uk,
  vi, zh, and zh-Hant added "inside" or "the contents", after `fileExplorer.open.ruleSet.messageEnterBrowses`. (all 13)
- `fileOperations.archive.signedPackageWarning` (#2134): its "removes" trips the `remove` ruling (taking an item out of
  a list), so uk, vi, zh, and zh-Hant took that verb where "loses its signature" reads more naturally (uk `видалено`, vi
  `làm mất`, zh `使签名失效`). Add a key-scoped `notMatch`. The `signature` ruling defines SMB reply signing only; widen
  it to code signing. "Run" (an app or program) has no ruling, so each locale picked its own verb. (all)
- `settings.network.smbInAppOnly.keywords`: the English list carries "finder" (a brand) and "only in cmdr", though the
  keywords instruction says brands match in every language already; drop both from the English. (all 13 locales)

- Columns and tags batch (13 translators), English side, still open: write the `one` arms of the tag strings as `=1`
  (`fileExplorer.tagEditor.addTo`, `removeFrom`, `pending`, `unreadable`, `applied`, `fileExplorer.tagRename.found`,
  `mergeWarning`, `confirm`, `fileOperations.transferProgress.titleDoneTagRename`, `tagRenameSkipped`), since "one" fits
  only 1 and Slavic `one` also covers 21 and 101. (uk)
- `fileExplorer.tagEditor.addTo` and `removeFrom` ("Add to one", "Remove from 3"): the descriptions don't say whether
  the note is a staged-state label or a command; add a line, or a screenshot of the staged row. (nl, sv)
- `fileExplorer.tagRename.confirm` and `fileOperations.transferProgress.titleDoneTagRename` ("Rename on 3 items") read
  as renaming the items themselves in some languages; say in the descriptions that the tag is renamed. (sv)
- `fileExplorer.tagEditor.colorNone` vs `fileExplorer.tagRename.mergeWarning`'s `{colorName}` ("No color"): say in both
  descriptions whether `{colorName}` reuses the `colorNone` string. (uk)
- `fileExplorer.tagEditor.ariaLabel`: `{subtitle}` is a file name or the `selectedCount` text, so a possessive frame
  reads oddly; the description could say a colon frame is fine. (es, zh)
- `fileExplorer.tagRename.where` ("Where") is terse to translate; say whether a noun reading ("Scope") is fine. (vi)
- `fileExplorer.tagRename.scopeSpotlightNote` and siblings: the descriptions say keep "Spotlight", but zh follows the
  macOS name (聚焦); say "use the name your macOS shows". (zh)
- `menu.view.column.*` ("Show … column", checkable): say which verb aspect a checkable menu item takes, as the View menu
  mixes `Show hidden files` and `Show menu bar` (ru). A shared `return-key` concept is moot now that the English says
  Enter. (ru, vi)
- Termbase leftovers once the `move` notMatch for `fileExplorer.columns.movedAnnouncement` landed: drop the now-needless
  `move` exceptions for it in `docs/i18n/de/terms.json` and `docs/i18n/es/terms.json`. A bare `欄` in
  `settings.fileExplorer.git.showStatusColumn.label` and `settings.listing.showExtensionInName.label` (zh-Hant) wants a
  later pass to align with the `直欄` the column menu uses. (de, es, zh-Hant)
- Cloud AI consent notices: `ai.cloudConsent.changed.fileFacts.body` says "docs content", which reads as text documents
  only, and `changed.documents.body` ends its purpose in "etc."; `askCmdr.gate.consentChanged.body` "see what changed in
  Settings" can mean "which settings changed". David's wording: ask before changing. (all)
- The `documents` concept doesn't match "docs", so its ruling never shows for the consent notices. (hu, de)
- `onboarding.stepAi.table.searchWith` says `bài trình bày` for presentations where macOS and the new `presentation`
  ruling say `bài thuyết trình`. (vi)
- Screenshots: none shows the consent-changed notice, its sidebar gate, or the spend pause card. (hu)
- Move-into-archive and Use-the-trash batches: `captionTrash` and `settings.fileOperations.useTrash.*` share one `other`
  branch between macOS and Linux, but nl (`prullenbak`), pt (`Lixeira`), and zh (`回收站`) name Linux's trash
  differently; kept the macOS word. Split out a `macos` branch: on GNOME and KDE the delete banner
  (`fileOperations.delete.trashTurnedOffWarningStrong`) already says the Linux word, unlike the switch it points to.
  (nl, pt, zh)
- `settings.fileOperations.useTrash.keywords`: "the windows branch must not contain your language’s word for the
  macOS/Linux trash" can't apply where both OSes share it (cs, de, fr, ru, sv, vi); say "leave the shared word out of
  both branches" for those. (cs, de, fr, ru, sv, vi)
- `fileOperations.delete.trashTurnedOffWarningRest` is a plain value naming "undo", which de splits per OS (macOS
  `widerrufen`, Windows `rückgängig machen`); make it per-OS with the undo buttons. (de)
- "Undo and Rollback can’t restore them either" (`settings.fileOperations.useTrash.turnOffConfirm`) assumes two words:
  sv and vi use one for both, so they name the operation log as the second place. In fr and ru, Undo is also the word on
  the Cancel button beside it. Say in the description that a locale may do this. (sv, vi, fr, ru)
- File-clash comparison (#1739): the six new keys (`fileOperations.transferProgress.compareRunning` through
  `.showDifferences`) have no `screenshot`; couple them to `conflict-dialog.png` once it's reshot with two same-size
  files. `compareRunning`'s description could add "a status, so keep it distinct from the Compare by content command":
  in sv the two read the same (`Jämför innehåll…`), so the status took the definite `Jämför innehållet…`. (all, sv)
- `errors.write.archiveTooBigToOpen.message.items` puts a raw `{max}` before a counted noun, so a language whose noun
  form follows the number can only match it to today's 2,000,000. Safe until the limit moves. (cs, pt, ru, uk)
- `fileExplorer.tagFilter.clear` "Clear tags" can read as taking the tags off the files, where it only unchecks picks,
  so every locale wrote "uncheck" and carries an exception to `clear`. "Uncheck all" would say it without the warning in
  its description. David approved the draft's wording, so it's his call. (cs, de, es, fr, hu, nl, pt, ru, sv, uk, vi,
  zh)
- No concept covers "matches a filter" as a verb, which `search-match` excludes: `fileExplorer.pane.tagFilterMatches`,
  `fileExplorer.list.noFilterMatch`, `settings.sidebar.matchCount`. Add `filter-match`. (de, uk)
- The tag filter's popover, badge hints, and empty pane have no screenshot. Needs a `pnpm i18n:shots` run. (ru)
- `host-key` in `concepts.json` matches "ssh key(s)", but `servers.sheet.useSshAgent`, `servers.sheet.sshKeysOnly`, and
  their siblings mean the person's own keys, the other end of the connection. Give those their own `ssh-key` concept and
  drop "ssh key(s)" from `host-key`, then drop the wider accept forms in sv and zh-Hant. (sv, zh-Hant)
- Open, View, and Edit apps batch (#2093), English side: `fileExplorer.open.ruleAppMissing.viewMessage` and
  `.editMessage` make the rules do the viewing and editing; "Your rules use {appName} to edit .{extension} files" would
  carry over word for word (de, sv). `settings.openRules.empty` has the file using the app; "so Cmdr uses your usual
  apps for every file" would be easier (hu, vi).
- `settings.openRules.editor.noRule.view` and `settings.openRules.refusal.noApp` name the Open, View, and Edit labels
  without quotes, beside a row that quotes "Edit files in"; quote them all. (es, fr, pt)
- `commands.fileViewInApp.label` and `menu.file.viewInApp`: pairing with "Open in app" and keeping "app" from reading as
  Cmdr itself pull apart where the pair needs an article (es, fr, pt), and "View" shares its verb with "Show in Finder"
  (nl, sv). Say in the description which one wins.
- `settings.openRules.editor.noRule.edit` only quotes the label "Edit files in"; a key-scoped `notMatch` on `file` would
  spare a locale whose label has no such word its exception. (hu)
- `commands.fileExtract.description`: "the selected archives into the other pane" calques as archives selected in the
  other pane; say in the description that "into the other pane" goes with the verb. (es, fr, pt)
- `fileOperations.backgroundStart.startedToast` ships in cs as "started in the background", where English says "sent";
  the new `fileOperations.extract.startedToast` says "sent", so the two differ. (cs)

## For the next translator pass

Locale-side fixes translators found, beyond the stale and missing keys the checks list:

- pt: `settings.fileOperations.mtpEnabled.summary` quotes “Transferência de arquivos”, but AOSP (and the description
  beside it) says “Transferência de arquivo”. (pt)
- nl: `fileOperations.transferTree.treeLabel` ships `bewerking` against the `transfer` ruling (`overdracht`); realign it
  or record an exception. (nl)
- Every locale: other `errors.*` keys outside this batch may still carry the "{count} of the items" subset frame that
  this batch removed from `trashRefused`. Sweep them. (cs, fr)
- ru: one disk-full message's `macos` branch says "открыть файл в {appName}", a bare name after a preposition; its
  `windows` and `other` branches rightly say "в приложении {appName}". cs: `fileExplorer.archiveEnterMenu.ariaLabel`
  says `balíček` for a bundle against the app-bundle ruling (`balík`). de: `decisions.md` sits at its byte budget, so
  the next entry needs distilling. (ru, cs, de)
- Per-OS undo and paste sweep (#1638): de `goToPath.dialog.inputPlaceholder`'s `windows`/`other` say `einsetzen` (should
  be `einfügen`); de `menu.edit.undoTrash*`, `commands.editUndoTrash.*`, `suggestedOps.reversible.trash` keep
  `widerrufen` on Linux, and nl `Herstel` likewise. Check every locale's undo and paste keys. (de, nl)
- Per-OS Undo, re-weighed under the align-to-the-pile rule: the pile splits for zh-Hant (Windows `復原`, which this
  catalog spends on rollback), uk (Windows `Скасувати`, GNOME `Повернути`; `Скасувати` is Cancel here), and zh (Windows
  and GNOME `撤消`). Decide per OS for `menu.edit.undo` and `commands.editUndo.*` together. (zh-Hant, uk, zh)
- Linux Minimize and hu Windows `Kis méret` are tentative: the pile has no GTK, libadwaita, or KWin catalog; add them.
  Native look wanted: cs undo `Vrátit zpět`, uk `Відмінити`, zh `撤销`, zh-Hant `還原` on Windows. (cs, hu, uk, zh)
- Custom themes (#1632): `commands.handler.themeReloadNoFile` is stale in all 13 locales: its path gained a level
  (Settings > Appearance > Colors and formats); add it from each locale's `settings.section.colorsAndFormats`, which
  also clears the `format` termbase drift it raises. Sweep every locale's `theme` ruling for leftover light/dark forms
  now that `theme-mode` holds them (nl had `Themamodus`, zh accepted `浅色` / `深色`). (all, nl, zh)
- cs: the tray rows (`menu.tray.transfer.*`) share English with `fileOperations.transferTree.state.*`, so one menu mixes
  reflexives (`Kopíruje se`) and verbal nouns (`Komprimování`); make the family uniform. (cs)
- `go-back` concept: `commands.sortToggleFolderPin.description` ("go back to the sort your other folders use") is no
  history navigation; add a key-scoped `notMatch`, then drop the exceptions cs, uk, zh, and zh-Hant carry. (es, fr, cs,
  uk, zh, zh-Hant)
- `always` misses "always sort" and `sort` misses "sort this folder", "current sort", and "a sort for" in their `match`,
  so the brief printed no ruling for `menu.sort.pinFolder` and its siblings. (ru, uk, vi, zh, zh-Hant)
- `fileExplorer.columns.sortPinnedNote`: "undo" drops a setting there, not ⌘Z's action; de carries an `undo` exception.
  (de)

## Process feedback

- Reject-with-reason batch (`--lang all`): `i18n:apply --lang all` is one call, but the check is still 13 calls; an
  `i18n:check-locale all` reading each tag's newest `keys.txt` would match apply. (all)
- Find-copies batch (`askCmdr.tool.findCopies.*`): `i18n:apply --lang all` ran past 120 s and the harness moved it to
  the background (it finished and wrote all 13); still 13 separate `i18n:check-locale` calls. The `check` ruling's
  accept lists lacked the past of their own progress forms (fr `a cherché`, sv `sökte efter`); added both. "exact" has
  no concept and the pile holds only Microsoft's "exact dupe", so each language took its everyday adjective. (all, fr,
  sv)

- Open-in-new-tab batch (`--lang all`): still 13 `i18n:check-locale` calls (one tag each). The uk `tab` ruling missed
  the locative `вкладці` (added the stem `вкладц`); a stem check across case forms when a ruling is written would catch
  these. (all, uk)

- F-keys batch (#1932): the termbase fired on four English senses outside their concepts in every locale ("brightness
  and volume" as `volume`, "keys go back" as `go-back`, "top row" as `row`, "Function keys" card as `function-key-bar`);
  one `concepts.json` notMatch patch fixed all 13, but `pnpm i18n:term --key` before writing would have shown it. Still
  13 separate `i18n:check-locale` calls (see the jump-list entry below). (all)
- Never-ready toast batch (`rowsNeverReadyToast`): the 13 checks in one shell loop ran past 180 s and the harness moved
  it to the background, breaking "foreground only"; a multi-language `i18n:check-locale` would avoid that too. (all)

- Jump list heading batch (`menu.jumpList.recentPaths`): `i18n:apply` takes a comma list of languages, but
  `i18n:check-locale` takes one tag, so 13 locales meant 13 check calls; a `--lang a,b` (or `all`) form that reads each
  language's newest run directory would make it one. (all)
- Open-in-app batch (#1778): the `i18n:*` scripts only run as `pnpm --dir apps/desktop …` (the worktree guard refuses a
  `cd` chain, and an absolute `--keys-file` path trips it too); the brief should print that form (nl, uk, de). The
  termbase check read "picks" as the `choose` concept in three locales, costing each an apply round (ru, uk, zh, hu).
  Adding forms to a ruling means rewriting its whole `forms` string; an `{ add }` merge would be safer (hu, fr).
- Eject refusal + kept-unsent toast batch (`--lang all`): the brief's "Regional overlays" block names `ordenador`-style
  forms but not `informe` → `reporte`, so the first es-419 fork failed `i18n-es-overlay.test.ts`; listing every fork
  pair from `docs/i18n/es-419/style.md` in the brief would save the round trip. `pnpm i18n:*` only runs from
  `apps/desktop` (`--dir apps/desktop` from the root). No concept exists for "build" (a test or dev build); each
  language took the Microsoft TBX form in prose, unrecorded. (all)
- Cloud-drive, SMB1, and picker-refused batch (`--lang all`): `i18n:check-locale` still takes one tag, so 14 check calls
  (13 + es-419); the 95k-token brief took six ranged reads plus a heading grep; the es-419 fork file again had no slot
  in a run directory. A plain value whose English names a per-OS term (system drive) has no clean path: the check wants
  the Windows ruling, the rule wants the macOS term, so a notMatch had to stand in. (all)

- Archive Enter batch (`--lang all`): `i18n:check-locale` stays red on the sync batch's known `term-consistency` splits,
  so no locale outside that run can finish green; a `--keys-file` scope for `term-consistency` would fix it. The
  87k-token brief took four ranged reads plus a heading grep; the es-419 forks need their own values file, which the run
  directory has no slot for (it went beside the es one). (all)
- Open-with rules batch (#1764): in a parallel wave, `i18n:apply-terms` and `i18n:term` don't see a concept another
  locale just proposed, so all 13 translators re-proposed the same `open-rule` (fr, zh-Hant, sv, vi); uk held its ruling
  back for fear the check would call it an orphan. Seed a wave's shared concepts before the fan-out, or let both tools
  read sibling `concepts-proposed.json` files. `term-consistency` and `termbase` run only after a real apply, so a
  `--dry-run` that ran them would save a round (hu). The scoped check couldn't go green on a plain-English key whose
  same-English siblings are per-OS (`fileExplorer.open.ruleSet.settings`, fixed at the source); a brief warning for that
  shape would help (fr, pt). A ruling's `accept` can't express a form split around a placeholder (zh `用 * 打开`).

- Custom themes (#1632): `pnpm i18n:apply --help` fails while `i18n:apply-terms --help` works (de, nl). `i18n:apply`
  silently writes a key outside the batch's `keys.txt` (52 written, 51 expected); welcome here, but name each
  out-of-batch key in the summary and say in the brief that extra keys are fine (de, fr, hu, pt, zh, zh-Hant, sv, uk,
  vi, nl). The lead's "also recheck" keys, and the option siblings a renamed label forces to agree (ru
  `settings.theme.mode.opt.light`), belong in `keys.txt` so the scoped check judges them; when a ruling changes, pull in
  every key its concept matches (vi `settings.summary.colorsAndFormats`). (ru, zh, zh-Hant, vi)
- Custom themes: `i18n:check-locale` runs 2–3 min, past the Bash tool's 120 s default, and a piped `tail` loses its
  output once backgrounded; say so in the brief or print progress (de, es). It has no `--keys a,b` form for two extra
  keys (hu). `i18n:apply-terms` refuses `confidence: "medium"`, and the brief doesn't list `confirmed`, `high`,
  `tentative` (de). `decisions.md` budget: print the bytes left before an append (pt).
- Custom themes, values edits: six locales fixed their own `values.json` after a termbase finding with `sed`, `perl`, or
  `node -e` (perl without `-Mutf8` silently matched nothing); an `i18n:apply --set key=value` would cover it. (fr, ru,
  vi, zh, zh-Hant, de; again in the AI activity wave: cs, es, sv)
- Custom themes, matcher: Dutch and German separable verbs (`Werk macOS bij` against accept `werk bij`) need a
  split-particle form; a word-start anchor in `accept` would stop uk `тем` from also matching `систем` (ru asks the
  same); an inflected ruling form (de `im dunklen Erscheinungsbild`) drifted from the chosen nominative. (nl, uk, ru,
  de)
- Custom themes, es-419: the forks this batch needed (`Ajustes`, `sitio`, `no se ha podido`, `añadir`) surfaced only
  when `i18n-es-overlay.test.ts` failed; an es `--dry-run` naming the values that need a fork would save the cycle. The
  overlay run's 45 "not covered" keys read like a warning. (es)
- Sync batch (#1721): no locale can clear a `term-consistency` split from a parallel run, since the allowlist is shared;
  a per-locale allowlist under `docs/i18n/<tag>/` would let each translator finish green (fr, es, cs, pt, ru, uk, vi).
  No tool edits `mechanics.json` (fr hand-edited its `!` pattern for glob negation). Briefs of 290–320 KB took seven or
  eight ranged reads; a section index or `--section keys` would help (de, fr). Mining a whole dialog's strings from one
  `.po` context needed a raw grep; an `i18n:pile --context` flag would make it a tool call (es). Translators log here
  every script they wrote and every workaround they needed (the report's Process feedback section,
  `translator-instructions.md`): one bullet per item, the tool or step that was missing, and the locale. The lead reads
  it after each wave. Two locales logging the same kind of script is a missing tool: build it or fix the brief, then
  delete the entries (`docs/guides/multi-agent-refactors.md` § Fan-out sweeps).

- Brief size: per-OS and new-feature briefs still run 60–160k tokens. A keys-only first read (`--compact`), and no
  Translation memory when every key is a per-OS restale, would fit them in one or two Reads. (cs, hu, de, es, fr, nl,
  sv, uk, zh, zh-Hant; a 20-key batch was still 110 KB, four Reads)
- Plural values: a per-OS plural key repeats three platforms × every CLDR branch, with `many` often a copy of `other`; a
  values shorthand (or `i18n:apply` filling an omitted category from `other` on request) would save the typing and the
  copy-paste risk. (es, fr, pt; 2026-12-04 raw-plural batch)
- `pnpm i18n:values --help` fails with "Unknown option". (ru, again in the #804 batch)
- Overlays in batches: `--lang all` briefs and `i18n:values` leave out `es-419`, which gets no run directory (its
  2026-12-04 forks went to the `es` run's `values-es-419.json`). The brief could pre-list the Spain-only forms a batch's
  `es` values would need a fork for (including tense: `es-419` forks the compound perfect to the preterite), and flag a
  new key whose sibling is forked. A check could also flag an overlay fork with a branch byte-identical to English. (es,
  es-419; the 2026-12-04 damaged-archive batch hit the tense fork only when the es check failed, a second round)
- `pnpm i18n:check-locale` takes several tags positionally (`cs de es …`), but not the `--lang all` that `i18n:apply`
  has, and a `--lang all` brief prints 13 separate check commands; print one. (all, 2026-12-07 count-stopped batch)
- "count" / "counting" has no concept, and one matching the bare word would hit dozens of unrelated keys ("aren’t
  counted", "exact count", plural selectors' prose), so the 2026-12-07 count-stopped batch settled it per key from the
  pile (KDE Dolphin "Counting folders: %1", git "Counting objects") without a ruling. A narrow concept (the pre-delete
  and pre-copy item count only) would need key-scoped `match`es. (all)
- The `cut` concept matches "cut short" (a download cut off) and needed a key-scoped `notMatch` on
  `errors.write.archiveEntryDamaged.suggestion`; if the phrase recurs, a pattern-level `notMatch` on "cut short" beats
  one per key. (all)
- Batch selection: a `--untranslated` brief selector (coverage's definition, so a second locale needs no hand-built
  `keys.txt`), `i18n:apply --keep-rest`, and a way to add keys to a run's batch. (de, nl, sv, fr, cs, ru, uk, hu)
- "No ruling" terms: show how the catalog already words each one, and any `style.md` / `decisions.md` hit, beside the
  pile, so a first ruling doesn't flag shipped keys; a dry run of `i18n:apply` or `apply-terms` that reports
  catalog-wide drift before writing; read a ruling's `forms` targets as accepted. (es, pt, nl, vi, fr, zh, zh-Hant; the
  `idle` rulings of the 2026-12-03 local-AI batch flagged seven shipped keys in seven locales on the next check)
- `i18n:values`: a `--json` mode, a `--ref <rev>` that prints a past value with escapes, a filter for branches still in
  English, and an `i18n:grep --lang <tag> <regex>` for "how did we ship this word", able to emit a values file. (fr, hu,
  de, uk, all)
- Term-consistency allowlist: `i18n-terms` reports a stale entry but never rewrites
  `i18n-term-consistency-allowlist.json`, unlike the shrink-wrapping allowlists; the zh-Hant "Starting" entry was
  dropped by hand. (es, pt, zh-Hant)
- Pile gaps worth adding to `i18n:pile-fetch`: AOSP Settings `strings.xml` (Android labels; all 13 locales curled it by
  hand on 2026-12-03, and the `usb-preferences` concept still says no pile source has it), xdg-user-dirs `po/`, 7-Zip's
  `Lang/*.txt` (archiver dialog terms), and a localized source for Windows shell labels ("This PC", "Empty Recycle Bin",
  "Associated Handles", "Storage"), which every locale now records `tentative`. (all)
- Per-OS rulings: a form scoped to `linuxKde` (beside `windows` / `other`), and per-OS forms that judge block branches
  only, so a Linux-only verb doesn't make plain values drift. Checks could warn when a `windows` branch still uses the
  base form, or when a "no ruling" concept is hit only in a Windows branch. (de, nl, sv, fr, vi)
- Matcher: strip a filename-shaped token (`.fuse_hidden*`) like dotted names, and exempt brand words in the mechanics
  check (`SDKMAN!` needed lookbehinds in es and fr). (all, es, fr)
- `i18n:apply` noise: it asks to add a `sameAsSourceJustification` a key already has, `--dry-run` after a real apply
  reports dropped forks as failures, an overlay run lists never-forked keys as "Not covered", and the write summary
  prints before that list, so a piped `tail` hides it. (es, nl, sv, zh-Hant, es-419)
- Concept hits: settling an unruled concept needs every key its `match` hits beside the locale's value (and which would
  drift); every translator in the 2026-12-03 batch wrote that lookup by hand. Build
  `pnpm i18n:term <concept> --hits --lang <tag>`. (all)
- Brief scope: concepts the lead asks to settle outside the batch, and keys outside the batch that quote a batch label
  (a label that gained a per-OS branch dragged four Windows pointers along), appear nowhere in the brief. List both. A
  register fix pulled seven such keys in through `term-consistency`. (hu, sv, pt, uk, fr, cs, vi)
- `--help` fails on `i18n:term`, `i18n:values`, and `i18n:apply` (unknown option); `i18n:values --keys` aborts on one
  unmatched glob (again in the custom-themes wave: cs, hu, zh, and the AI activity wave: fr, uk, vi), `--lang` aborts on
  one locale without a catalog (sv `nb`, vi `ja`), and it has no `--grep <English text>`; the scoped `check-locale`
  doesn't print the locale-wide drift count a translator must not grow; the brief doesn't say `i18n:apply` takes keys
  outside `keys.txt`, nor how to keep an empty per-OS branch. (all, nl, uk, de, cs)
- Parallel runs: the `--parallel` block doesn't say whether `i18n-term-consistency-allowlist.json` counts as shared;
  this batch let each translator add a reasoned entry for its own locale. (fr)
- `decisions.md`: no tool edits it, so es, nl, sv, vi, and zh replaced entries with one-off Python or `sed`. An
  `i18n:apply-terms` decision mode, or a `note` append form (nl restated a whole note), would cover it. (es, nl, sv, vi,
  zh)
- `i18n:apply` `keep`: warn when the English diff adds a ruled concept the kept value lacks; ru's keep passed until the
  termbase check caught the missing `transfer`. (ru)
- "No concept yet": the brief lists 15 keys hitting "header" but doesn't say whether to create the concept; this run
  added `http-header` plus 13 rulings, which took 13 `apply-terms` calls (no shell loop allowed). An
  `apply-terms --lang all --patch <file keyed by tag>` would make it one. (all, batch four)
- Stem accepts and spelling alternations: fr `replace` accepted `remplace`/`remplacé` but not the imperfect `remplaçait`
  (c → ç before a/o), so the first imperfect in the catalog drifted; added `remplaç`. The matcher could fold `ç`/`c`
  (and similar orthographic alternations) when matching a ruling's stems. (fr, #881 batch)
- Stem accepts, again: plain inflections of a ruled verb drifted on first use and needed an `apply-terms` accept each:
  de `komprimierst`, fr `compressez`, ru `сожм` (сожмите), uk `почав` (`start`). Seeding each verb ruling with its
  second-person and imperative stems would save the round trip. (de, fr, ru, uk; 2026-12-07 cantTell move/archive batch)
- Parallel runs: say whether `i18n-term-consistency-allowlist.json` is shared (pt edited its own section, es avoided
  it), and tell translators to check sibling locales' `concepts-proposed.json` for IDs first. No tool appends a
  `decisions.md` or `review-queue.md` entry (hu, vi used `printf >>`, es hand-wrapped). (pt, es, de, hu, vi; compare
  batch)
- Relative `--patch` / `--keys-file` paths resolve from `apps/desktop`; the brief should say so.
  `apply-terms --proposed` refuses a capitalized `match`. (fr, cs)
- Pile: `i18n:pile --term "line ending"` misses DC's "end of line" (synonyms), `--target "比對(&"` chokes on the
  bracket, and the orthodox catalogs need a `--context` to read neighboring IDs. (uk, zh-Hant, sv)
- Translation memory missed identical-English siblings in other families (`compare.open.progress` vs
  `viewer.pull.progress`), costing a `term-consistency` round trip. (hu, zh)
- A key rename leaves `source-queue.md` citing the old key, which fails `i18n-citations` in every translator's
  `i18n:check-locale` run; a rename could flag or rewrite those citations. (all; compare `toolbar.changes` rename)
- A 5-key `--lang all` brief was 191 KB: the 13 style digests alone (~43k tokens) overflow one Read, so the digests took
  two ranged reads. `i18n:check-locale <13 tags> --keys <list>` worked as one call. (all, #881 own-archive batch)
- The pile has no OneDrive or Windows cloud-file strings, so `alwaysKept` came from Microsoft's machine-translated
  OneDrive support pages via the web; the OneDrive client's or Windows' localized strings would be stronger. (all, #942)
- Per-OS menu batch (#1638): `i18n:pile` has no `--help`, and its Linux section reaches KDE's standard menu titles
  (`kxmlgui6.po`, `kconfigwidgets6.po`) only with a high `--limit`; a `--sources microsoft,linux --exact` filter would
  replace the hand filters. No tool writes `i18n-term-consistency-allowlist.json`. A new per-OS form in a termbase
  re-judges every per-OS key of that concept, which the termbase doc could warn about. (all)
- Milestone-announcement batch (task 64, `--lang all`): the worktree guard refused `i18n:pile --term "complete"` (it
  reads the word as the shell's `complete` builtin), so the lookup went in as "Completed". Running the 13 scoped checks
  as parallel calls once reported sv `coverage` as "missing" for a key the catalog held; a lone rerun passed, so the
  checks likely race on a shared file. The brief could print the one-call `i18n:check-locale <13 tags> --keys-file`
  form. (all)
- Host-not-found toast batch (`--lang all`): the brief's overlay block again omitted a fork pair (`no se ha podido` →
  `no se pudo`), so es failed `i18n-es-overlay.test.ts` until a separate es-419 apply; `i18n:apply` could flag a
  Spain-only form at write time. The es-419 values file still has no slot in a run directory. (es)
- Nested-archive batch (`--lang all`, cloud container): the reference pile isn't in a cloud session's main clone, so
  nesting words ("nested", "levels deep") came from the rulings and catalog only, unmined; `i18n:pile` could say so.
  (all)
- Nested-archive batch: `i18n:check-locale` reports `citations (repo-wide)` as ✗ in a main clone (the Go runner wants
  `-m`); it should pass `-m` through. Wrote 13 `terms-patch.json` inputs with a one-off Python script. (all)
- Trash-location refusal batch (`--lang all`): vi termbase flagged `đưa chúng trở lại` (an object pronoun splitting the
  `put-back` ruling `đưa trở lại`); fixed by adding it to `accept`, but the termbase match could allow a short gap for
  separable or pronoun-split verbs. The es-419 values file again had no slot in a run directory (wrote
  `es-419-values.json` in the es one). Ran 14 separate `i18n:check-locale` calls; no scripts written. (vi, es)
- Change attributes batch (#2055, 13 parallel translators): a same-English sense split (Windows Archive attribute vs a
  zip) left `term-consistency` red in nine locales, since its only levers (a `concepts.json` key-scoped `notMatch`, the
  shared allowlist) are off-limits in a parallel run; `terms.json` exceptions and `concepts-proposed.json` don't feed
  it, and ru hand-edited the shared allowlist instead. The lead added the notMatches. Let the check read a locale's
  proposed key-scoped `notMatch`, or have the brief warn when a batch key hits a concept's other sense. (cs, es, hu, pt,
  ru, uk, vi, zh, zh-Hant)
- Same batch: `pnpm i18n:pile` with 10+ terms overflowed the tool output (38–50 KB, mostly TBX and git.po noise), and
  six translators grepped the saved file; add `--exact-only` or a `--sources` filter and a lower multi-term `--limit`.
  `decisions.md` budgets were full in cs, de, nl, pt, and sv, so entries were cut; the brief could print the room left.
  `i18n:apply --help` is unsupported; es-419 apply lists un-forked keys as if missing. Old ru allowlist reasons
  ("System", "Both") silently covered new divergences they never argued for. No scripts written. (cs, de, es, fr, hu,
  nl, pt, ru, sv, vi, zh, zh-Hant)
- AI activity batch (13 parallel translators): an `en` key synced mid-wave (`settings.mcp.listeningForAgents`) kept
  every scoped check red on `coverage`, and `--changed-since` can't drop a key; an `--exclude-keys` brief flag, or
  `coverage` scoped to the batch with out-of-batch misses labelled, would let a batch end green. (nl, pt, sv, uk, vi,
  zh, zh-Hant)
- Same batch, `i18n:apply-terms`: `forms` must be a string while `accept` is a list, and the brief lists them together
  (es, ru); a ruling for a just-proposed concept fails with "add it to concepts.json first", which points at a shared
  file: say "or `--proposed` first" (de). Writing a first ruling for an unruled term flags out-of-batch keys
  catalog-wide, again (de, sv, vi, pt).
- Same batch, matcher: rulings match case-sensitively as whole forms (pt `Interrompido` missed `interrompida`), and hu
  vowel lengthening before a suffix (`tálca` → `tálcán`) needed a truncated stem; fold both. (pt, hu)
- Same batch, smaller: an `i18n:apply` follow-up lists the batch's other keys as "missed" (hu); `i18n:pile` doesn't
  search termbase forms ("Login Items" found nothing though `system-settings-pane` rules it) (zh-Hant, cs); a later `es`
  edit stales an es-419 fork, restamped with `{ "keep": true }`, which the brief could mention, and the overlay test
  could catch `Se ha(n) <participle>` (es); `decisions.md` had 3 bytes of slack in ru and nl backed out an entry (ru,
  nl); four locales hand-edited the shared term-consistency allowlist again (fr, pt, uk, zh); the lead's prompt said
  `i18n:check-locale --lang de`, which takes a positional tag (de).
- File-list columns pilot (#2129, de): a node one-liner diffed the `en` catalogs against `main` to build the keys file;
  `i18n:brief --changed-since main` picks the same 36 keys with no file. The termbase drift check ignores `proseAccept`
  (the term docs suggest it for prose synonyms), so `Markierungen` had to go in `accept`. Every `pnpm -s` call prints
  the api-server `prepare` output first. (de)
- File-list columns batch (#2129), parallel run (13 translators): `i18n:check-locale` can't go green for a locale whose
  fix needs the shared term-consistency allowlist, which parallel translators are told not to touch; a per-locale
  allowlist file (like `terms.json` exceptions) would let a translator finish green alone. (cs)
- Same batch: `es-419` apply lists all un-forked batch keys as "Not covered by this batch", which is noise for an
  overlay (es). A new ruling (`file-flag`) flagged a shipped key outside the batch
  (`transfer.metadataClass.lockedAndHidden`); the brief could list such pre-existing hits up front (pt, ru, zh).
  `i18n:apply-terms` wants `forms` as one string while `accept` is a list; the brief should say so (vi). The 65 KB brief
  overflows one read; read it in ranges (hu, pt, sv). (es, hu, pt, ru, sv, vi, zh)
- Columns and tags batch (13 parallel translators): the shared `concepts.json` is off-limits in a parallel run, so cs
  and pt wrote per-locale exceptions for a `notMatch` the lead had to add (the same gap as the earlier batches).
  Separable verbs (`merge`: de `führt … zusammen`, nl `voegt … samen`) and present-tense hint forms (fr `annule`, uk
  `скасовує`) needed `accept` additions after the drift check; the brief could say so. A first `cat` of the brief
  truncated (nl, ru). (cs, de, es, fr, nl, pt, ru, uk)
- Archive-extensions batch (#1736, two parallel translators, cloud container): `i18n:apply --lang es` could say a value
  needs an es-419 fork (an `añadir` they keep), which cost a second apply round; and a catalog-wide "English word →
  every language's shipped value" lookup would replace the ad hoc `grep` over `messages/<tag>/` the missing pile forced.
- Archive-extensions re-translation (#1736, one translator, 13 locales): the termbase matcher misses a split separable
  verb (de `sieht … durch` for `durchsehen`), so the value went to `kann … durchsehen`; writing 14 `values.json` files
  took a one-off Python writer, where `i18n:apply` taking one multi-language values file would do;
  `i18n:values --lang all` was the catalog-wide lookup the previous entry asks for, worth naming in the brief.
- Signed-package warning batch (#2134, one translator, `--lang all`): the termbase matcher misses a split verb whose
  object sits inside it (sv `tas signaturen bort`), as with de and nl separable verbs, which forced a rewording; and
  `i18n:apply` reports "restamped" for a value it actually changed, which reads like a keep. (sv, all)
- Every brief repeats about 200 lines of shared instructions, a third of its length; a translator taking several
  languages rereads them each time. Print them once to a shared file, or offer a multi-language brief. (de, es)
- `pnpm i18n:values` refuses the whole call when one `--keys` glob matches nothing, and `pnpm i18n:apply --help` fails
  with "Unknown option". (de, hu)
- `pnpm i18n:apply` on an overlay checks it against another locale's `keys.txt` and lists keys as not covered. (hu)
- A new ruling can flag an older key outside the batch; list a "no ruling" term's existing catalog uses in the brief.
  (vi)
- Move-into-archive and Use-the-trash batch (`--lang all`): the reference pile was absent on the machine, so "no ruling"
  words came from the rulings and shipped neighbors. A mid-run scope cut (two keys dropped) meant hand-trimming each
  `keys.txt` with `sed`; an `i18n:apply --skip-keys` would do it. `termbase` and `term-consistency` aren't batch-scoped,
  so the dropped keys' English skeletons kept firing in 13 locales. One `i18n:check-locale` call with all 16 tags and
  one `--keys-file` worked. es-419 again wrote `es-419-values.json` in the es run dir. No scripts written. (all, es-419)
- Trash-turned-off warning batch (`--lang all`): one throwaway script fanned a table out into 14 `values.json` files,
  since six per-OS keys in 13 languages repeat most text per branch; `i18n:apply` taking one file keyed by locale would
  replace it. (all)
- `settings.network.smbInAppOnly.*` (`--lang all`, 13 locales): no scripts written. The reference pile is absent on this
  machine (`pnpm i18n:pile` finds no `_ignored/i18n/` in the main clone), so "appear" (no concept) went unmined; every
  other term had a ruling. `i18n:apply --lang es-419 --values` warns "Not covered by this batch" for keys an overlay
  correctly doesn't fork; it could stay quiet when the `es` value has no Spain-only form. The overlay test also needs
  `gestor` forked to `administrador` (es-419), which the brief's overlay note doesn't list; add it there.
- File-clash comparison batch (#1739, one translator, `--lang all`): `i18n:brief` wrote the same 168 KB brief 13 times,
  one per language directory; one shared copy would do. The new `difference` concept took 13 `terms-patch.json` files,
  written with a small shell helper: again a case for `i18n:apply-terms --lang all --patch <file keyed by tag>`. (all)
- Archive follow-ups batch (three translators, 13 locales): an English value that changed mid-run left the briefs stale
  with no warning, so `i18n:apply` could refuse a value translated from older English. Also wanted: a dry run of the
  termbase check on a `values.json`, and a "same as this key" value for keys that share a sentence. The reference pile
  was absent, so the new terms came from rulings and shipped neighbors. (all)
- Switched-off direct connections batch (#2336, four translators): a sentence added to a per-OS value needs every branch
  retyped, so three of them scripted it; an "append to each branch" form in `values.json` would do. (all)
- Open-all-selected-files batch (#2192, four parallel translators, no reference pile): "program" (an executable, apart
  from "app") and "script" have no concept, so 13 locales chose them from shipped neighbors (`aboutThis.kind.*`,
  `ui.toolAsk.*`). Parallel translators sharing one scratch folder overwrote each other's scripts; the brief should send
  throwaway files to the run directory. (all)
- Shipped Russian `fileExplorer.open.noPlainPath` and `fileExplorer.reveal.noPlainPath` write `нём` where the style
  guide wants `е`, and `mechanics` doesn't catch it. (ru)
- "Only some files" batch (#707, three parallel translators, cloud container without a reference pile):
  `term-consistency` isn't scoped to `--keys-file`, so a clean batch still exits 1 on "Indexing", "Managed by your
  organization" (es, pt), or "Skipped" (sv). `i18n:check-locale` passes two minutes when several run at once. (all)
- "Run file operations in the background" batch (#1631, three parallel translators, cloud container without a reference
  pile): `term-consistency` isn't scoped to `--keys-file`, so a clean batch still exits 1 on older divergences like
  "Indexing", and on "Skipped" (sv). No tool searches shipped values by English text, so one was scripted again. (all)
- Tag filter batch (#2130), translated with no reference pile on the machine: wordings without a ruling rest on the
  shipped catalog and are marked `tentative`; mine the pile for them once. (all)
- Several translators measured text widths with one-off scripts: a width check for keys that share a row would replace
  them. `pnpm i18n:check-locale` outlasts a two-minute limit when several run at once, and its citations line can't pass
  in a main clone. (cs, de, es, hu, uk, ru, sv)
- SSH sign-in batch (three translators, 13 locales): `i18n:brief` refuses `es-419`, so its nine forks had no brief or
  run directory. An `accept` form typed with a plain space never matches a no-break space, and nothing says why. (cs,
  es-419)
- Open, View, and Edit apps batch (#2093, five parallel translators, 13 locales, cloud container): `i18n:check-locale`
  can't end all ✓ outside a worktree, since its `citations` step refuses without `-m`; a read-only mode would let a
  translator finish. `i18n:values --keys` refuses the whole call when one pattern matches nothing. No reference pile
  there, so "View in app" follows each language's shipped "Open in app" and is `tentative`. (all)
- Extract batch (#728, five parallel translators, 13 locales, cloud container): no reference pile there, so the wording
  rests on the shipped `extract` rulings. `i18n-check-coverage` warns on de `fileOperations.extract.listLabel`, whose
  plural "Archive" is the English singular: its plural-branch signal ignores `sameAsSourceJustification`. Two wishes:
  `i18n:apply` filling `many` from `other`, and `i18n:values --grep <English regex>`. (all, de)
- Editing files in your own apps batch (#2577, 13 parallel translators):
  - `main.quit.editPlace`, `remoteEdit.toast.opening`, and `remoteEdit.toast.keptOne` put a server, a phone, or a zip
    into one `{server}`. Case and preposition languages work around it with "place: X"; pass the kind of place. (cs, de,
    es, fr, ru, uk)
  - `settings.remoteEdits.keepOriginalsForHours.unit` follows a typed number with no plural, so English says "1 hours"
    too; pass the count. (cs, ru, sv)
  - `remoteEdit.state.saved` and its zip and device siblings: `{time}` is a time or a date, and some languages need a
    different word before each; an `{isToday}` select would do. (fr, pt)
  - Values that need a branch per OS: `*.row.ownerChanged` (de), `remoteEdit.state.downloading` and its kin (uk).
  - "Edit" is both the act and the changed content; the descriptions should say which. S3 tags match the Finder `tag`
    concept. "Save back" had no source in the pile, so every locale coined its word: first in line for a native reader.
    (all)
  - Process: the brief repeats a feature's intro in every note (341 KB for 284 keys, over `Read`'s limit); print it once
    per family. Eight translators scripted `values.json` for keys that come in server, device, and zip versions: a
    template form in `i18n:apply` would replace that. A guide line should send working files to the run directory, since
    the shared scratchpad got overwritten again. (all)
- Open-in-other-pane batch (#2094, `--lang all`, cloud container): the brief's header prints one `i18n:check-locale`
  call per language, though one call takes several tags; print the combined one. "Indexing" (a settings section and a
  drive status) reads as a divergent term in six languages, so it wants an allowlist reason. (all)
- Folder sort batch (#713, cloud container): the half-translated-plural warning in `coverage` ignores a
  `sameAsSourceJustification` (de `fileOperations.extract.listLabel`). 16 of the 24 keys were one sentence frame times
  eight columns and two directions, so all three translators generated `values.json` with a script; a frame input to
  `i18n:apply` would replace it, and `i18n:values --en-match <regex>` a script that searched the shipped values. (all)
- Next and previous file in the viewer batch (#1136, cloud container): Dutch and French name Back and Forward
  (`menu.go.back`, `menu.go.forward`) with their words for "previous" and "next", so the viewer's Go menu lists two
  look-alike pairs; a viewer-specific Back and Forward would keep them apart. `viewer.step.*` are toasts, but their
  screenshot shows the find bar. (nl, fr, ru, uk, vi, zh, zh-Hant)
  - Process: `i18n:check-locale` can't end all ✓ in the main clone, because `citations` wants a worktree or `-m` and the
    command can't pass it. The reference pile isn't in a cloud container, so the menu labels rest on shipped pairs.
    (all)
- Rename-raced-a-save batch (`errors.volume.sourceChangedCopyStays`, `--lang all`, M1 `agents` account): the reference
  pile isn't on that machine, so wording rests on the termbase and shipped neighbors. `term-consistency` and `termbase`
  sweep the whole locale, so older drift keeps every language red and hides a batch's own finding; scope them to
  `--keys-file` as `stale` is. The values file was written by a script, for 13 `values.json` files at once. (all)
- Tab completes a path batch (`goToPath.dialog.folderNoAnswer` and four more, #2673, cloud container): the key names
  rest on shipped strings, since the reference pile isn't in a cloud container; es "Tabulador" and fr "Tab" are the ones
  most worth a look in macOS. (all)
  - Process: `i18n:check-locale` takes minutes per language when translators run side by side, and a way to run its
    termbase step alone would help; `i18n:term` taking several words, and `i18n:values` searching by value, would
    replace the small lookups each translator wrote. (all)
- Search by words batch (#2674, cloud container): "its folders" in `search.placeholder.filename` can be read as the
  name's folders, so most languages say "parent folders" or "the folders it's in". A placeholder that has to fit a field
  wants a character budget in its description. The `mechanics` rule against a space before `?` catches a wildcard that
  ends a value, so pt put both in parentheses and vi swapped them; exempt a literal wildcard there. (all, pt, vi)
