# sv decisions

Distilled rulings too long for a `terms.json` line. Voice: `style.md`; open questions: `review-queue.md`. Tiers: macOS
(read live if the pile lacks a bundle), Microsoft, file managers, the catalog.

## Apple translates Quick Look and Keychain (`commands.fileQuickLook.label`, `menu.file.quickLook`, `ai.secretError.title`/`.body`, `servers.sheet.remember`)

- Quick Look → `Överblick` (Finder `TL14`). Store `nyckelring`, app `Nyckelhanterare`; `servers.sheet.needsStoredSecret`
  quotes the checkbox verbatim.

## Apple names are looked up live, never paraphrased (`commands.handler.zoomResetHintMenu`, `main.upgradeNudge`, `errors.listing.ioSerious.suggestion`, `onboarding.stepOptional.*`)

- `Full skivtillgång`, `Lokalt nätverk` (❌ `Lokal nätverksåtkomst`), `Startobjekt och tillägg` (❌
  `Inloggningsobjekt …`). A paraphrase sends users hunting, and `{full_disk_access}` in `errors.*` resolves from the OS.

## Git: worktree kept, working tree translated (`errors.git.*`, `settings.fileExplorer.git.showVirtualGitPortal.description`, `fileExplorer.git.size.linkedWorktrees`)

- git's `worktree` stays (en-word: `en länkad worktree`); working tree `arbetsträd`, working directory `arbetskatalog`.

## Parent folder and the double-click hint (`settings.behavior.doubleClickPaneNavigatesToParent.*`, `fileExplorer.doubleClickHint.*`, `fileExplorer.breadcrumb.navigateTooltip`)

- `överordnad mapp` (Finder); a list row `filrad`.

## FAT32 files too large for the drive (`errors.write.filesTooLargeForFilesystem.*`, `fileOperations.errorDialog.tooLargeAndMore`)

- "and N more" front-loads `och ytterligare {countText} …` so nothing trails to agree.

## Transfer dialog fields (`fileOperations.transferDialog.*`, `queue.row.label`)

- Active `Cmdr skapar den under kopieringen` over passive `skapas`; `flytten`, ❌ `flyttningen`. Queue-row arms are
  finite verbs (`Kopierar`), fallback `Arbetar`.

## Archives (`fileExplorer.archiveEnterMenu.*`, `settings.archives.*`, `fileOperations.delete.archiveWarningStrong`)

- `arkiv` is neuter and never meets the menu title `Arkiv` in one string. App bundle `Appaket`; the OOXML row says
  `Dokument` and bare `paket`. Out of a zip: `ta bort … ur`.

## Open in app (`commands.navOpenInDefaultApp.label`, `fileExplorer.archiveEnterMenu.open`, `*EnterBrowsesWithoutKey`)

- `Öppna i tillhörande app` over `Öppna i appen`, because `I appen` already means in-Cmdr (`downloads.*.inApp*`). Prose
  quotes it in `”…”`. A joined `{extensions}` list takes `filer som slutar på {extensions}`, never `{extensions}-filer`.

## Paste clipboard as a file (`settings.fileOperations.pasteClipboardAsFile.*`, `fileExplorer.clipboard.pastedAsFile*`)

- Active `Klistrade in … som {filename}` over `Inklistrad`; `{kind}` arms carry their article, `från urklipp` covers all
  three, and the sentence ends on `{filename}`.

## Archive password and compression (`fileOperations.archivePassword.*`, `commands.fileCompress.*`, `settings.archives.compressionLevel.*`)

- `archivePassword.message` agrees with the file (`lösenordsskyddad`); after `arkivet`, neuter. Slider ends `Snabbare` /
  `Mindre` (TC) mean packing speed and size.

## Operation log labels (`operationLog.*`, `commands.logOperationLog.*`)

- Chips copy `queue.row.status`. Initiators `Du` / `AI-klient` / `Agent` (justified same-as-source).

## Shortcut conflicts and the macOS features they name (`shortcuts.system.*`, `shortcuts.conflict.*`, `downloads.shortcutRow.*`)

- Spotlight, Mission Control, Spaces stay English; `Teckenvisare`, `Avsluta tvingat` are unverified (review queue).

## Ask Cmdr chat (`askCmdr.*`, `settings.askCmdr.*`, `settings.advanced.logLlmCalls.*`, `commands.askCmdrToggle.*`)

- "this one" / "the reply" → `Svaret …`: a bare pronoun has no neutral antecedent. A pronoun for Cmdr is fine only
  inside one sentence.
- `token` stays English (the pile's `säkerhetstoken` is another sense).
- Tool lines: tool call → `verktygsanrop`; "it" (the AI) → `AI:n` or a pronoun-free form; a folder insert takes its
  noun; stopped answer → `Stoppat` (agrees with `svaret`).

## Ask Cmdr names only the chat panel (`askCmdr.wake.needsFullDiskAccess`, `settings.ai.tooltipOff`, `settings.askCmdr.proactive.description`, `ai.cloudConsent.askCmdr.proactive`)

- `Ask Cmdr` only where the key's English keeps it; else `Cmdr` / `AI:n`. `needsFullDiskAccess` copies
  `search.coverage.setUpFullDiskAccess`, as `@key` requires.

## Allow cloud AI (`ai.cloudConsent.*`, `askCmdr.gate.*`)

- `moln-AI` is neuter (`Moln-AI är avstängt`), `Ask Cmdr` takes `den`. Quoted `”…”` after `Slå på` in
  `settings.ai.cloudConsent.lockedHint`. `tjänst` and `leverantör` stay distinct.

## Ask Cmdr looks inside files (`askCmdr.tool.inspectFile.*`, `ai.cloudConsent.askCmdr.item.contents`, `ai.cloudConsent.askCmdr.contentsRule`)

- A photo's location → `var den togs`: after `en bilds`, `plats` reads as where the file lives.
- `kamerauppgifter` (`detaljer` is the technical-details section).
- ❌ `skrivskyddad`: Cmdr writes notes and proposes renames; say it changes no file without approval.

## Image indexing: network drives, scope, badges, progress (`settings.mediaIndex.*`, `fileExplorer.imageIndex.*`, `search.imageResults.networkOff`/`.paused`, `askCmdr.renameReview.*`, `askCmdr.tool.proposeRenamePlan.*`, `askCmdr.tool.searchPhotos.*`, `askCmdr.tool.imageFacts.*`)

- photo → `bild` (Apple's `Bilder`); only `onboarding.stepOptional.mtp.desc` says `foton` (phone photos).
- exclude → `utesluta` (❌ `undanta`: `undantag` is exception).
- rename noun `namnbyte`, ❌ `filbyte`. caches → `cachemappar` (no settled plural).
- Badges agree with `bild` (`Indexerad`); drive plurals carry the tail in both branches.
- Network opt-in: `välja in` in prose, `aktivera` on the toggle.

## Delete dialog trash switch, transfer From/To (`fileOperations.delete.trashSwitch`/`.confirmDelete`, `fileOperations.transferDialog.sourceGroupTitle`/`.targetGroupTitle`)

- The switch equals `transferDialog.titleVerbOnly`. Headings `Från` / `Till` (TC); controls keep `mål` (`Målvolym`).

## Drive indexing's master switch (`fileExplorer.navigation.driveIndex.refusedIndexingOff`/`.tooltipIndexingOff`/`.menuIndexingOffNote`, `settings.indexing.masterOffNote`/`.overriddenBadge`, `settings.indexing.enabled.label`, `settings.section.driveIndexing`, `settings.summary.driveIndexing`)

- `<X> indexing` compounds (`enhetsindexering`; zero `indexering av` in the pile).
- Badge `Kräver enhetsindexering`, ❌ `Av med …` (reads "off with it!"). Unindexed → `indexeras inte`, ❌ `oindexerad`.

## Drive index change check (`indexing.run.changeCheck`, `indexing.step.updateFileList`, `fileExplorer.navigation.driveIndex.tooltipCoalescedCheckRunning`)

- Nominal header `Kontroll av ändringar` like its siblings; the running check is `genomsökningen`.

## Stalled transfer (`fileOperations.transferProgress.stall*`, `fileOperations.transferProgress.close`)

- `Inget har hänt på {duration}`; `står stilla`, ❌ `har stannat` (overclaims an end). Neither `förlopp` nor `framsteg`
  fits.
- `Stäng` leaves it running; `Detaljerna finns i loggfilen`, since `åtgärdsloggen` is the other log.

## Copied path (`fileExplorer.clipboard.copiedPath`)

- The path sits on its own line: `…, den finns nu i urklipp:`, no possessive (one clipboard).

## Operation queue (`queue.*`, `commands.queueShow.*`, `fileOperations.transferProgress.queue*`)

- Title and command indefinite, prose definite (`Visa i åtgärdskön`). Order: `i kön` (❌ `rad`).

## Progress chip and failure notice (`queue.row.dismiss*`, `queue.toolbar.dismissAll`, `queue.failureToast.*`, `queue.chip.*`)

- `Avfärda` (AppKit), ❌ `Ta bort`: on an operation row it reads as re-deleting files.
- Headline `Gick inte att slutföra` + definite verbal noun (Finder), byte-identical to the row's failed arm.
- Aria spells `procent`. The `{label}` + count wobble is the English key's shape.

## Standalone conflict prompt (`fileOperations.operationConflict.context`/`.pausedNote`)

- Arms are `queue.row.label`'s verbs + `till {destination}` unquoted (Finder). `Allt annat är pausat` matches the rows.

## Queue button with an empty queue (`fileOperations.transferProgress.background`/`.backgroundAria`)

- `I bakgrunden` (TC), ❌ bare `Bakgrund` (a backdrop); reserve `Kör i bakgrunden`. The aria opens `queueTooltip` byte
  for byte.

## Quit gate (`main.quit.*`)

- Countdown `Cmdr avslutas om …`: active `Avslutar` is Finder's "Finishing".
- `rensar bort`, ❌ `raderar` (the user's delete). ❌ `Avsluta ändå` (the button skips the wait): `Avsluta nu`.

## Usage stats without "anonymous" (`settings.analytics.enabled.label`/`.description`, `settings.updates.emailPrivacyNote`, `onboarding.stepBeta.analyticsLede`/`.analyticsTitle`)

- A stable id: ❌ `anonym`, ❌ `pseudonym(iserad)`: `ett slumpmässigt id`, `kopplad till`.

## Awaiting-answer row and rollback confirm (`queue.row.statusAwaitingAnswer`/`.awaitingAnswerTooltip`, `fileOperations.rollbackConfirm.*`, `fileOperations.transferProgress.foregroundBusyToast`/`.rollbackTooltip`)

- `Behöver ditt svar` (the column already shows `Väntar`). Stop is `Stoppa`: `Avbryt` IS Cancel, which keeps the files.

## Rollback family: `ångra`, not `återställ` (`fileOperations.transferProgress.*`, `operationLog.*`, `commands.logOperationLog.*`, `fileOperations.cancelRollback.*`)

- MS's `återställa` is the database sense; a rollback deletes what it wrote.
- `Ångra resten` (like `Kopiera resten`); both `rollBackRest` keys stay identical.
- A move's rollback `lägg tillbaka`, ❌ `radera` (it deletes nothing).

## Rollback toast (`fileOperations.cancelRollback.*`, `fileOperations.rollbackConfirm.body`)

- Reasons copy `askCmdr.renameUndo.skipReason.*` where English matches; `spotTaken` differs from the name-taken reason.
- Removed → `Raderade`, ❌ `Tog bort`. `one` drops the number.
- `stagedLeftover.*`: `ofullständig kopia`, `nästa gång Cmdr ansluter dit`, never a time.

## Rename toasts: chained (`fileExplorer.rename.chainKeptOriginalNameAndOthers`, `fileOperations.validation.nameNotUsable`)

- `behåller sitt namn` (TC); "and so did" → `, liksom …`. `nameNotUsable` takes no period.

## AI-förslag (`suggestedOps.*`, `commands.suggestedOpsShow.*`)

- Aria `Varför, enligt AI:n:` holds `Varför:`.
- `Godkänn` (❌ AirDrop `Ta emot`) / `Avböj`; tick boxes `Ta med`, ticking `bocka för` (`Markera` selects files).

## Duplicate (`commands.fileDuplicate.*`)

- `Duplicera` (Finder), no clash with `Kopiera` (F5).

## Native menus (`menu.*`, `licensing.windowTitle.*`, `main.instanceLock.*`)

- View → `Innehåll` (Finder AND Safari). `Window > Zoom` → `Zooma`, the text-zoom submenu `Zoom`.
- Tabs `Fäst flik` / `Lossa flik` (❌ Safari's `Nåla fast`). Changelog `Ändringslogg`, apart from Help's `Nyheter`.
- Tags `Lägg till ”{color}”` (Finder); the submenu is the noun `Markering`.
- Dock menu `Öppna Cmdr`, ❌ `Öppna ”Cmdr”` (opens a file).
- The `menu.select.same*` keys and their `commands.selectionSelectSameKind.*` twins change together.
- Justified same-as-source: `menu.view.zoom`, `menu.tag.orange`, `menu.view.askCmdr`.

## System SMB connection fallback (`fileExplorer.network.osMountFallback.*`, `fileExplorer.pane.directConnectionShareNotOnServerToast`)

- native → `inbyggd` (❌ MS's `ursprunglig`); "network" is dropped from a heavy triple compound. Share-not-on-server is
  permanent: no `just nu` or `försök igen`.

## Require SMB encryption (`settings.network.requireSmbEncryption.*`, `*encryptionRequired*`, `*EncryptionRequired*`, `askCmdr.*providerBusy.*`)

- Messages say `inställningen ”…” är aktiverad`, so `aktiverad` agrees with `inställningen`.
- Busy provider: `har fullt upp`, invariant, so nothing agrees with a brand of unknown gender.

## Mutation and volume errors (`errors.mutation.*`, `errors.volume.*`)

- Top folder `rotmapp` (Thunar, TC). No blame: `Ett namnbyte kan inte …`, ❌ `Du kan inte …`.
- `svarade inte i tid` (❌ `tidsgränsen nåddes`); "may still land" → `kan fortfarande gå igenom`.
- `macOS nekade flytten till papperskorgen` names macOS, as English does.

## Crash dialog variants and the reports setting (`crashReporter.dialog.body.keptRunning`/`.unknown`, `settings.updates.crashReports.description`)

- `.keptRunning` / `.unknown` never say crashed, quit, or stopped.
- `stötte på ett problem` keeps `Cmdr` as subject; kept running → `fortsatte köra` (AppKit).
- All three share `förra gången`; if `.ended` changes, `När Cmdr senast kördes …` is the attested swap for all.

## Eject and disconnect errors (`errors.eject.*`, `fileExplorer.navigation.ejectBusyTooltip`, `fileExplorer.navigation.disconnectBusyTooltip`)

- Values follow a colon in the failed toast: say why and what to do, never repeat `det gick inte att`.
- in use → `används` (Finder; `upptagen` is the menu marker). removable → `borttagbar`, ❌ `flyttbar`. disk image →
  `skivavbild`, ❌ `avbildning`.
- `timedOut` uses the noun `utmatningen`: `så den kan fortfarande matas ut` reads "you can still eject it".
- `unmountRefused*` share `X använder fortfarande något där.`, never `den här enheten` (share or phone). Bare `{app}`,
  unquoted per `@key`; Eject all → `Mata ut alla` (Finder `N199.1`); never `Vi`.

## Trash toast (`fileOperations.trash.*`, `commands.fileGoToTrash.*`, `menu.edit.undoTrash`)

- `lägga tillbaka` (Finder), ❌ `återställa`. Undo → `Ångra flytt till papperskorgen` (MT9).

## Amending a sent error report (`errorReporter.amend.*`, `errorReporter.amendedToast.message`, `errorReporter.autoSentToast.viewOrAddNotes`)

- add to → `lägga till i` (`bifoga` is the email in the same dialog). `från Hjälp-menyn`. `notering` ties to the field.

## Selection dialog (`selection.*`)

- `selection.recent.applyAria` mirrors `search.recent.runAria`.

## One thing, one name: the term-drift audit (`menu.file.delete`, `commands.fileDelete.label`, `settings.mediaIndex.clip.*`, `commands.selectionSelectAll.label`, `commands.selectionDeselectAll.label`, `fileExplorer.errorPane.goHome`, `menu.select.all`, `menu.select.deselectAll`)

- F8 is `Radera` everywhere: `Radera` / `Radera permanent` differ in strength, `Ta bort` / `Radera permanent` don't.
  `settings.mediaIndex.reclaim.*` keeps `ta bort` (index rows).
- Bare `All` → `allt`; with a head noun it inflects (`Stäng övriga flikar`, Safari). Bare "Copied" → `Kopierat`.

## Same concept, different English (`commands.viewShowHidden.label`, `settings.fileViewer.suppressBinaryWarning.label`, `settings.fileExplorer.suppressQuickLookHint.label`)

- `Göm` (Finder, zero `Dölj`); `Visa eller göm dolda filer` avoids `dölj dolda`.

## Boundaries: both forms are right, don't flatten them (`updates.status.checking`, `ai.local.statusRunning`, `operationLog.status.running`, `shortcuts.section.filterModified`, `menu.bar.file`, `menu.bar.view`, `menu.bar.select`, `menu.view.zoom`, `menu.window.zoom`)

- `okänd` agrees with an implied en-word. `Ändrad` for one file's attribute, `Ändrade` on the chip over a set. File,
  View, Select, Zoom: title vs action, as § Native menus.

## Menu and palette twins, System Settings panes (`menu.app.hideOthers`, `commands.appHideOthers.label`, `menu.app.showAll`, `askCmdr.renameUndo.undone`/`.partial`)

- `Göm övriga` in menu and palette (Apple), ❌ `Göm andra`. Restored names agree in both branches; trash stays
  `Lade tillbaka`.

## Old WebKit and old macOS screens (`main.oldWebkit.*`, `main.oldMacos.*`)

- `Programuppdatering` (❌ `Mjukvaruuppdatering`). The last sentence is David speaking.

## Open terminal here (`settings.behavior.openTerminalHereApp.*`, `settings.navigationAndFileOps.card.terminal`)

- `Öppna terminal här` (Finder `Öppna i Terminal`); the card title is justified same-as-source.

## Sort by relevance (`fileExplorer.columns.sortByRelevance`)

- `Sortera efter relevans`, indefinite like its siblings.

## Servers: connection state, refusals, forget dialogs (`servers.paneState.*`, `servers.refusal.*`, `fileExplorer.driveStatus.*`, `fileExplorer.navigation.disconnect*`, `fileExplorer.navigation.forget*`, `fileExplorer.network.browser.*Host*`, `servers.hub.forgetShare*`)

- trust → `lita på`, `betrodd` (SecurityInterface). Host key: bare `nyckel`, `nyckeln från {host}`.
- forget → `glöm`, ❌ `Ta bort`; dialogs copy the menu labels. A browser host is `servern` in prose (`värden` also means
  "the values").
- `{name}` takes no participle: `Servern {name} är sparad`.
- `Den här servern använder en nyckel …`, ❌ `loggar in med`. `retryTotal*` are bare blocks for `retryKeepsTrying`.

## Servers: table and statuses (`servers.hub.*`, `commands.servers*`, `fileExplorer.navigation.serverPinnedToast`/`.serverUnpinnedToast`/`.pinRefusedToast`/`.networkVolume`, `shortcuts.scope.servers`/`.places`)

- Status cells agree with `servern` (`Ansluten`); a gender change rewrites the column. `Platser` is broader than
  `delade mappar` (buckets too). nearby → `i närheten`, ❌ `upptäckt`.
- `Använd gäståtkomst` (❌ `Använd gäst`, a person). Picking a server → `Välj`, ❌ `Markera`.

## Servers: connect sheet, host key, root and start folder (`servers.sheet.*`, `servers.hostKey.*`, `goToPath.dialog.opensServer`/`.addsServer`, `commands.serversConnect.label`, `servers.refusal.startFolderOutsideRoot`/`.rootNotFound`/`.startFolderNotFound`/`.saveUnconfirmed`, `servers.paneState.reconnecting`/`.signedOutNothingToAsk`)

- `lösenfras` (❌ `lösenordsfras`, an OID name). `lita på` needs an object: `Lita på nyckeln och anslut`.
- `Mapp på servern` (❌ `fjärrmapp`). `Lämna fältet tomt`: `Lämna den tom` after `Mappen …` means an empty folder.
- `accountLocked` says `identifierar` (the sheet has a `Namn` field). NFS export → `export`, like Swedish NAS guides.

## Pinned servers, trusted host keys, Android settings rows (`menu.network.*`, `servers.pinHint.*`, `settings.servers.*`, `settings.adb.*`, `settings.fileOperations.adb*`)

- `Fäst i volymväljaren` (the server stays listed). UI names by apposition (`listan Servrar`). Got it → `Uppfattat`
  (`OK` is a default button). `värdnyckel` only for "host key".
- `Hittades: {path}` (the path is the binary). `Sökväg till adb`, ❌ `Plats`. `platform tools` stays (tentative).

## Android over ADB (`adb.*`, `settings.behavior.adbHintDismissed.*`, `fileExplorer.driveStatus.note.phoneUnwatched`, `indexing.staleDialog.titlePhone`/`.bodyPhone`)

- Phone `tryck på`, Mac `klicka`. `Du stoppade öppnandet` (❌ `avbröt`, the Cancel button). How → `Hur?` (tentative).
- The stale index uses passive `görs` (no subject fits).

## Dock offer (`main.dockPinNudge.*`, `settings.behavior.dockPinNudgeOfferedAt.*`)

- Apple's surface says `Behåll i Dock` / `Ta bort från Dock`, ❌ Cmdr's `fäst` / `lossa`.
- profile → `styrs av`, person or org → `hanteras av` (MDM). The did-not-restart line says the icon IS there.
  `Nej tack`, ❌ `Inte nu` (no later ask). No number for a movable threshold.

## Show in Finder offer (`main.revealNudge.*`, `main.revealActivation.*`, `settings.behavior.reveal*`)

- `”Visa i Finder”` quoted as the card; ❌ `tyvärr`. `notProductionBuild`: `släppt version`, unlike `instanceLock`'s
  `kopia`.

## AI provider setup (`onboarding.cloudSetup.*`)

- deployment → `distribution`, endpoint → `slutpunkt` (MS).

## Onboarding rewrite

### Beta-step checklist (`onboarding.stepBeta.checklist.*`)

- `repot` (neuter). An empty `<field></field>` / `<alpha>` / `<chip>` sits where Swedish wants the object.

### Mailing-list signup (`onboarding.stepBeta.signup.*`)

- `e-postlista` (❌ `distributionslista`); typo `stavfel` (TC's `Skrivfel!` is Write error). `rejected` / `.unreachable`
  quote `checklist.emailSave` verbatim.

### AI step (`onboarding.stepAi.*`)

- `dummare` stays blunt (`@key`). `local.tooltip` quotes `cloud.label`. badge → `märke`, ❌ `aktivitetsikon`.

### Optional-step summaries (`onboarding.stepOptional.*`)

- Near English length (they sit beside switches).

## Viewer fetches first (`viewer.pull.*`, `viewer.error.stoppedResponding`)

- Heading like Finder's `Förbereder kopiering av ”^1”`. Stopped arriving → `… står stilla`.

## Mount and share-list errors (`errors.mount.*`, `errors.shareList.*`)

- `den här datorn` (also on Linux). The `hostUnreachable` and `authFailed` pairs stay identical.

## Text editor (`settings.behavior.textEditorApp.label`, `settings.behavior.textEditorApp.description`, `settings.navigationAndFileOps.card.textEditor`, `fileExplorer.edit.appMissing`, `fileExplorer.edit.launchRefused`)

- `textredigerare` (❌ `textredigeringsprogram`; tentative). Shared strings copy the terminal picker.

## Drive disconnected mid-work (`fileExplorer.navigation.driveIndex.driveLeaving`, `indexing.needsFreshScan.afterDisconnect`, `errors.write.deviceDisconnected.sided.*`, `errors.write.moveNotConfirmed.*`, `fileOperations.leftovers.stagingFolderKept`)

- Sided messages end on WHERE the files are (`Dina original är orörda där de låg`); `dit` avoids `{volumeName}`'s
  gender.
- Unconfirmed moves: `hade sparats på` (❌ `skrevs till`), `Titta i målmappen`.
- Staging folder `avbruten` (vs `stagedLeftover`'s `ofullständig`). ❌ Never suggest deleting it: they may be the only
  copies.

## Favorites menu (`commands.favorites*`, `fileExplorer.navigation.favorites*`, `menu.go.showFavorites`, `shortcuts.scope.favoritesMenu`)

- Scope heading `Favoritmeny`, prose `favoritmenyn`. See and Show are one action: `Visa`. Number keys `siffra`.

## Title-bar full disk access badge and the trash refusal dialog (`onboarding.fdaBadge.*`, `errors.write.trashRefused.*`)

- `fdaBadge.label` and `stepAi.bannerTitle.denied` share one English. The aria opens with the label. `märket`, ❌
  `statussymbol` (a file-row overlay).
- The five trash titles share one English. Each plural branch counts the invariant `# objekt`, with `det` / `de`
  agreeing after; ❌ `{count} av objekten du valde` (reads as "only some").

## Online-only warning (`fileOperations.delete.cloudOnlineOnlyMixedWarning` / `fileOperations.delete.cloudOnlineOnlyAllWarning` / `fileOperations.delete.cloudOnlineOnlyHandedBack`)

- Keep all four facts (trashing downloads them; only the WHOLE selection; no trash copy but the service keeps one, ❌
  don't play it down; the ways out), the `<strong>` spans, and `”Radera”` from `confirmDelete`.

## Look-alike names (`errors.listing.ambiguousName.*`, `errors.volume.ambiguousName`, `fileOperations.transferProgress.lookAlikeHint`)

- `stora och små bokstäver` (Finder), ❌ `skiftlägeskänslig`.

## Escape leaves full screen (`main.escapeFullScreenHint.*`, `settings.advanced.exitFullScreenOnEscape*`)

- `lämna helskärmsläge` (AppKit); `Escape` in prose, `ESC` on the keycap; `switchLabel` equals the settings label.

## Flytten vars original låg kvar (`errors.write.sourceNotRemoved.*`, `errors.write.permissionDenied.*.source*`, `errors.write.deletePending.message`)

- Cmdr's step `ta bort originalet`; the user's `Radera originalet själv`. `Ingenting gick förlorat` differs from
  `originalsKeptAside`'s `Ingenting slängdes` on purpose.

## Range editor (`multiRename.rangeEditor.*`)

- Ordinals `#:a` / `#:e` from `selectordinal`; from the end, `sista` (=1), `näst sista` (=2), else
  `det 3:e sista tecknet`.

## Tell me about this (`aboutThis.*`, `commands.fileTellMeAbout.*`, `ai.cloudConsent.aboutThis.*`)

- AI take → `AI-kommentar` (❌ `bedömning`: never a verdict). "Recorded" → `noterade`: a claim, never `registrerad`.
  `{app}` takes `för` / `från`, never a genitive. ticket → `notariseringsintyg`.

## Compare by content (`compare.*`, `commands.compare*`, `commands.fileCompareByContent.*`, `menu.file.compareByContent`, `settings.compare.*`)

- Name `Jämför innehåll` (TC sv 1558/6201) quoted as `”Jämför innehåll”` in prose so it never reads as an imperative.
  change → `ändring`, difference → `skillnad` (TC 1314), whitespace → `blanktecken` (git sv; ❌ `blanksteg`, the space
  key), line ending → `radslut` (git sv), align → `Rada upp` (coined, tentative).

## Color themes (`settings.theme.*`, `commands.viewReloadTheme.*`, `settings.appearance.card.theme`)

- `tema` is the color theme only; the light/dark switch is `Ljust eller mörkt läge` (MS mörkt/ljust läge), ❌
  `Temaläge`, which read as a mode of the theme. starter theme → `temamall`; font → `typsnitt` (macOS); a theme key →
  `nyckel`.

## Change attributes (`fileOperations.attributes.*`)

- `Ändra attribut` (AppKit). Columns `Läsa`/`Skriva`/`Köra` (Thunar), rows `Övriga` (Finder); undo `återställa`.
