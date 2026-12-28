# hu decisions

Distilled rulings behind `terms.json`, edited in place: what a term ruling can't hold (sentence frames, placeholder
handling, family alignment). Voice is in `style.md`, open questions in `review-queue.md`.

## A macOS-vs-Windows hasadások

macOS wins because Finder users see its word: `Kuka` over `Lomtár` (MS reserves it for the Recycle Bin), `szerver` over
`kiszolgáló`, `Mégsem` over `Mégse`. Bookmark → `könyvjelző` (tentative); favorites stay `kedvenc`.

## A Beállítások szakaszai (`settings.section.*`)

Quote a section name verbatim from `settings.section.*`.

## A kötetválasztó csoportcímei (`fileExplorer.navigation.group*`)

The Network group stays `Hálózat`, its Servers row `Szerverek`; don't collapse them.

## Gép vagy gazdagép (`fileExplorer.network.*`, `errors.listing.host*`)

The network browser says `gép`, connection-failure prose `gazdagép`, deliberately. `kiszolgáló` in `errors.json` is the
participle "serving".

## Git-szavak (`errors.git.*`, `fileExplorer.git.*`, `settings.fileExplorer.git.*`)

`munkafa` is only the generic working tree; a linked checkout is `worktree` (`worktree-eket`). Dirty `piszkos állapot`
(tentative).

## Relatív időcímkék (`fileExplorer.*.ago*`)

`{count} p/ó/n/h/hó/é ezelőtt`, just now `most`; ETA `mp` / `p`, roughly `kb.`.

## Egyeztetés több fájlon át

`Don't show again` → `Ne jelenjen meg többé`. A failed update check is whole sentences, no `Hiba:` / `Probléma:` prefix
(`updates.failure.check`).

## Státuszcellák (`queue.row.status`, `operationLog.status.*`, `fileExplorer.status.*`)

Fallback cells `Probléma` (the `@key` asks). The backgrounding Queue button `Sorba` (DC, shortened).

## Átviteli többesszámok (`transfer.*`)

`{verb, select, …}` opens with `Másolás` / `Áthelyezés`, inline `másolva`; `{phrase}` follows a colon.

## Dupla kattintás a panel hátterén (`*doubleClick*`)

`szülőmappa` over Finder's `tartalmazó mappa`: the catalog uses it everywhere, and switching is one whole-catalog
migration, never piecemeal.

## FAT32-korlát (`errors.write.filesTooLargeForFilesystem.*`, `tooLargeAndMore`, `errors.listing.notSupportedErrno.suggestion`)

`{maxSize} méretnél nagyobb`: suffix the base noun (a unit's vowel is unsafe). `%` reads `százalék`, so `{size}%-ra`.

## A célmappa még nem létezik (`fileOperations.transferDialog.targetWillBeCreated*`)

`Ez a mappa még nem létezik.` (TC, DC), then one literal sentence per key, no ICU select.

## Archívumok böngészése (`settings.archives.*`, `errors.listing.archive*`, `fileOperations.delete.archiveWarning*`)

Cells nominal. `Konfigurálás…` over `Beállítás…`, which collides with `Beállítások`.

## Vágólap beillesztése fájlként (`*pasteClipboardAsFile.*`, `fileExplorer.clipboard.pastedAsFile`)

The branch words carry the possessive (`képe`, `PDF-je`, `szövege`); the filename follows a colon.

## A Műveletnapló (`operationLog.*`, `commands.logOperationLog.*`)

One name for the dialog and its Settings card. `settings.operationLog.intro` says `visszavonhatod` because its English
says undo.

## Ask Cmdr (`askCmdr.*`, `settings.askCmdr.*`, `commands.askCmdrToggle.*`)

Placeholders nominal, a standalone welcome a `te` imperative. Tool chips: verbal noun (doing) + `-va/-ve` (done) on one
object; `searchPhotos` → `A fotóid átvizsgálása` (`X keresése` reads as searching FOR the photos). `{provider}` arrives
localized.

## Hálózati képindexelés (`settings.mediaIndex.networkVolumes.*`, `search.imageResults.network*`/`.paused`)

Section labels `kép`, per-drive strings `fotó`, as English. `mindig` + bare verbal noun is ungrammatical:
`Ez a meghajtó mindig legyen indexelve`.

## Kizárás a képindexből (`askCmdr.renameReview.*`, `settings.mediaIndex.excludedFolders.*`, `fileExplorer.imageIndex.*`)

excluded → `kizár` over `kihagy` (`kihagyva` is the transfer's skipped).

## A képindex jelvényei (`fileExplorer.imageIndex.*`, `settings.mediaIndex.showFileStatusIcons.*`)

`Nem sikerült indexelni`, never Finder's `Hiba`; `file.excluded` → `Nem szerepel a képkeresésben` (`kizárva` would claim
a user choice).

## Képindex-beállítások (`settings.mediaIndex.*`, `fileExplorer.imageIndex.file.indexing`)

`Ezzel felszabadul {size}` keeps `{size}` unsuffixed.

## Forrás / Cél (`fileOperations.delete.trashSwitch`/`.confirmDelete`, `fileOperations.transferDialog.*GroupTitle`)

From / To headings → `Forrás` / `Cél` (TC, DC) over `Innen` / `Ide`, which dangle; `Innen:` stays the inline scan-phase
label.

## A meghajtó indexelésének kikapcsolása (`*IndexingOff*`, `settings.indexing.masterOffNote`/`.overriddenBadge`)

`(a) meghajtó indexelése`, never `meghajtó-indexelés`; bare `indexelés` per drive. `Az indexeléssel együtt ki` (`együtt`
forces the comitative in 25 chars).

## Változásellenőrzés (`indexing.run.changeCheck`, `indexing.step.updateFileList`, `*tooltipCoalesced*`)

Nominal like the sibling run headers; a full check is `átvizsgálás`.

## A megtorpant átvitel értesítése (`fileOperations.transferProgress.stall*`/`.close`)

`Várakozás a cél/forrás válaszára` over `nem reagál` (a fault). `Az átvitel megállt` (tentative) over `leállt` (ended).
`részben ki van írva` over `kiírásra került`. `close` = `Bezárás` beside `Mégsem`: window vs operation.

## Másolt útvonal (`fileExplorer.clipboard.copiedPath`)

The path renders on its own line: `…, most már a vágólapon van:`.

## A műveleti sor (`queue.*`, `commands.queueShow.*`, `fileOperations.transferProgress.queue*`)

`Műveleti sor` pairs with `Műveletnapló` (one head noun for the View-menu pair).

## Sarokchip, elvetés (`queue.chip.*`, `queue.failureToast.*`, `queue.row.dismiss*`, `queue.toolbar.dismissAll`)

Toolbar `Mindet elveti` (finite like `Mindet szünetelteti`). `Nem sikerült befejezni` + accusative, verb first in all
nine arms, so toast and row agree. Screen-reader `{percentText} százalék`.

### `queue.chip.tooltip`: the dot-separated fact line

`{label}` arrives as a verbal noun, so each optional clause carries its own `·` inside its branch.
` · ide: {destination}` (macOS `Áthelyezés ide: %@`).

## Ütközési kérdés (`fileOperations.operationConflict.*`)

`Másolás ide: {destination}`; an archive `{destination} szerkesztése`. `pausedNote` uses the row's word.

## A progress-párbeszéd gombja üres sornál (`fileOperations.transferProgress.background*`)

The aria (from `queueTooltip`) contains `Háttérben` (WCAG 2.5.3).

## A kilépési kapu (`main.quit.*`)

Quit now → `Kilépés most` (macOS `<Noun> most`). The heading `Még folyamatban` is verbless since `Még fut/futnak` breaks
between one and many. Keep working → `Munka folytatása` (tentative), also over `Később`: the countdown is deleted, not
deferred. `eltávolít` over `törli` (it reassures).

## Usage stats (`settings.analytics.enabled.*`, `settings.updates.emailPrivacyNote`, `onboarding.stepBeta.analytics*`)

`egy véletlenszerű azonosító`.

## Visszagörgetés-megerősítő (`fileOperations.rollbackConfirm.*`, `queue.row.statusAwaitingAnswer`/`.awaitingAnswerTooltip`, `transferProgress.foregroundBusyToast`/`rollbackTooltip`)

`Válaszolnod kell` (tentative). Keep them → `Fájlok megtartása` (bare `Megtartás` could point at the overwritten files).
`rollbackTooltip` is not a plain Cancel (the `@key`). `Itt valami más van nyitva`: the blocker may not be an operation.

## Átnevezés-lánc (`fileExplorer.rename.chainKeptOriginalName*`)

`{reason}` stands last after a colon. `… megtartotta a nevét, és „{name}” is: {reason}`: the gapped `is` puts the named
file before the colon, since `{reason}` covers only it.

## Nem használható név (`fileOperations.validation.nameNotUsable`)

macOS wording, no period: it's embedded.

## AI-javaslatok (`suggestedOps.*`, `commands.suggestedOpsShow.*`, `menu.view.suggestedOps`)

`AI-javaslatok` (same English as `fileOperations.mkdir.aiSuggestions*`) over `Javasolt műveletek`; `Why:` → `Miért:`
like `Miért?`. Facts `Forrás` / `Cél` (transfer dialog); tick box `belefoglalás` (Finder).

## Megkettőzés (`commands.fileDuplicate.*`)

`Megkettőzés` (Finder `Fájl > Megkettőzés`).

## Natív menük (`menu.*`, `licensing.windowTitle.*`, `main.instanceLock.*`)

Finder's wording wins (macOS 26.5.2). `Felnagyítás` / `Lekicsinyítés` (Safari) free `Nagyítás` for the submenu.
`Módosítási napló` (apart from `Újdonságok`), `Megnyitás szerkesztésre` (tentative). `Kilépés a cmdrből` keeps English's
lowercase; `menu.zoom.percent*`, `menu.view.askCmdr` match English.

## busy (`menu.volume.*Busy`)

Base label unchanged + ` (foglalt)`; one marker for every busy key.

## SMB-rendszerkapcsolat (`fileExplorer.network.osMountFallback.*`)

`Próbálkozás közvetlen kapcsolattal` (tentative) keeps "try": the direct connection already failed once. `smbNativeNote`
quotes its label.

## Átnevezés/létrehozás elutasításai (`errors.mutation.*`, `errors.volume.*`)

- `{path}` in a colon slot (`itt: „{path}”`) or leading bare and quoted.
- `Oldd fel a zárolását` (Finder); SIP `… védelme alatt áll` (no repeated `véd-`). `nem válaszolt időben` over
  `nem reagál`. `Ez a jelszó nem jó.`
- `timedOut` isn't a failure. `deviceSessionReset` never says unplugged. `A macOS nem engedte …`: a refusal, not
  `nem sikerült`.

## Ha a Cmdr nem állt le (`crashReporter.dialog.body.keptRunning`/`.unknown`)

`problémába ütközött` (Finder), not `egy probléma miatt` (needs a verb saying it stopped). Never say it stopped;
`.unknown` doesn't name the background either. `összeomlási` only where there was a crash.

## Jelentésküldés beállítása (`settings.updates.crashReports.description`)

The description uses both dialog verbs; the label stays `Összeomlás-jelentések küldése`.

## Kiadás és leválasztás (`errors.eject.*`)

Each follows `Nem sikerült kiadni: {volumeName}: {message}`, so it's a sentence after a colon. `használatban van`
(Finder); network share `hálózati megosztás` over `szerverkötet` (the mounted volume). `unexpected` stays apart from
`errors.mutation.unexpected`: after the wrapper, `Valami nem sikerült` would repeat itself.

## A macOS-panelnevek magyarul (`errors.write.fileLocked.suggestion`, `errors.write.permissionDenied.suggestion.delete`, `errors.listing.*ermission*.suggestion`)

Apple translates them: `„Zárolt”` (quoted, as Apple), `Megosztás és jogok`, `Indítóelemek és bővítmények` (macOS 26.6.2
`.loctable`, 2026-08-30). A menu item is a `parancs`, never a `menü`. `{system_settings}` and its siblings take no
suffix or article: `itt: {system_settings}`.

## A Kuka-értesítés (`fileOperations.trash.*`, `commands.fileGoToTrash.*`)

`Ugrás a Kukába` (Finder). `Ezen a meghajtón nincs Kuka.`: a fact, not `nem támogatja`.

## A már elküldött jelentés kiegészítése (`errorReporter.amend*`, `errorReporter.autoSentToast.viewOrAddNotes`)

note → `megjegyzés` over `jegyzet` (MS: Notes items). `Mi került elküldésre` mirrors `Mi kerül elküldésre`.

## Kijelölés törlése (`selection.*`)

`kijelölés törlése` (Finder) over the orthodox `megszüntetése`. Titles match the menu items. The tooltip needn't contain
the label. `selection.recent.*` twins `queryUi.recent.*`.

## Egy fogalom, egy név

`desktop-i18n-term-consistency` holds one form per English value: `Kapcsolódás szerverre` (Finder), Connecting
`Csatlakozás…` (`SavePanel`).

### A határvonalak, amiket NEM szabad elsimítani

`Nézet` menu / `Megtekintés` viewer; `Nagyítás` text / `Méretezés` window; `Kijelölés` files / `Válassz` placeholder;
`Bájtok` beside `Fájlok` / `Bájt` beside `kB`; `Bíbor` Finder tag / `Lila` Cmdr tint; `Visszagörgetés…` window /
`Visszagörgetés folyamatban` log cell; `Elküldöd a jelentést?` title / `Jelentés küldése` button; `memória` RAM /
`jegyzet` Ask Cmdr's memory.

## Az angol önellentmondásai (`askCmdr.renameUndo.undone`/`.partial`, `settings.indexing.enabled.description`, `menu.app.showAll`/`.hideOthers`, `commands.app*.label`)

Names `visszaállítva` (the Trash keeps `visszahelyezve`). `Összes megjelenítése` / `Többi elrejtése` (Finder).

## Félbehagyott visszagörgetés (`*finishRollBack`, `operationLog.rollback.partiallyRolledBackNotice`, `*titleFinish`, `queue.row.reversalInFolder`)

`Visszagörgetés befejezése` (Finder `Másolás befejezése`), identical in both keys. `még egy kör` (tentative) over
`átfutás` / `menet`.

## A megszakított visszagörgetés eredményértesítése (`fileOperations.cancelRollback.*`, `fileOperations.rollbackConfirm.body`)

- `<alany> változatlan maradt: <indok>.` in every reason row (the `skipReason.*` frame). ❌ Not `békén` /
  `érintetlenül hagyja` (zero pile hits).
- Result rows `visszahelyez`, progress rows `visszavitel` (`visszavíve` doesn't read); `eltávolítva`, never `törölve`.
- Full vs partial lives in the sentence (`mindent eltávolított, amit létrehozott: …` vs `… elem eltávolítva.`).
- `ellenőriz` apart from `megerősít`; `odatette` (tentative).

### `cancelRollback.stagedLeftover.*`

`hiányos másolat` (macOS `LA33`); `újra megpróbálja, amikor legközelebb kapcsolódik oda`, never a time.

## Régi WebKit (`main.oldWebkit.*`)

`Szoftverfrissítés`.

## Régi macOS (`main.oldMacos.*`)

`valami elromlottnak tűnik` (out of the `hiba` register). The last sentence is David, `te`.

## Belenézés a fájlokba (`askCmdr.tool.inspectFile.*`, `ai.cloudConsent.askCmdr.*`)

`kameraadatok`, not `EXIF`. `az archívumban lévő fájlok listája` over `az archívum tartalma` (would clash with "whole
files never leave"). Prose `belenéz`; chips `Fájlok átnézése` / `átnézve` (tentative): `belenéz` has no `-va/-ve`,
`átvizsgálás` is `searchPhotos`'. `egy korlátozott részét`: English promises a limit, not a size.

## A Rollback gomb súgói (`*rollbackTooltipStopAndMoveBack`, `*rollbackAlreadyLandedTooltip`)

`… áthelyezett fájl visszahelyezése`; ❌ not `törlés`: a move rollback deletes nothing.

## Terminál megnyitása itt (`settings.behavior.openTerminalHereApp.*`, `settings.navigationAndFileOps.card.terminal`)

The kind is `terminál`, Apple's app `Terminal` (`a Terminalban`, Finder `N67`).

## Sort by relevance (`fileExplorer.columns.sortByRelevance`)

`relevancia` (tentative) over `Fontosság` / `Találati pontosság` (neighboring ideas).

## Documents and packages (`settings.archives.ooxml.*`)

Bare `csomagok` stays wider than `Alkalmazáscsomagok`, as English splits them.

## A szerverlista: kapcsolódás (`servers.*`, `fileExplorer.driveStatus.*`/`.disconnect*`/`.forget*`)

- `Kapcsolódás ide: {name}…` (Finder `MN1`); quote only where English does.
- Pane buttons are dialog buttons: `Mégsem`, even `servers.paneState.cancel`.
- Trust statement `megbízhatónak tekint`, ❌ never `elfogad` (hides the decision).
- Open X to Y → a `-hoz/-hez` purpose noun (`a kapcsolódáshoz`), never `hogy`.
- The browser keeps `gép` and unquoted `{hostName}`.
- `{username} felhasználóként`; `Bejelentkezés másként…` (`Mentés másként`); `Hozzáadás mindenképp` (AppKit).
- Not connected → `Nem kapcsolódik: {name}` (AppKit), ❌ not `Nincs csatlakoztatva`. Optional field `Nem kötelező` (MS);
  an optional step `választható`.

## A szerverlista táblázata (`servers.hub.*`, `commands.servers*`, `fileExplorer.navigation.server*Toast`/`.pinRefusedToast`/`.networkVolume`, `shortcuts.scope.servers`/`.places`)

Found nearby → `A közelben felfedezve` (IOBluetoothUI). `kötetválasztó` for both English names. `Macet` (macOS),
`NAS-t`.

## A szerverlap (`servers.sheet.*`, `servers.hostKey.*`, `servers.paneState.signedOut`/`.signIn`/`.hostKeyChanged*`, `goToPath.dialog.*Server`, `commands.serversConnect.label`)

- Trust button `Beállítás megbízhatóként` (UsersGroups). `valami beékelődött közéd és a szerver közé` (no attack named).
- ⚠️ The pane line keeps `kapcsolód-`, the sheet `csatlakoz-`. Keep them apart.
- `Megjegyzés a kulcskarikában`, no `jelszó` (SFTP may save a passphrase).
- `Kijelentkezve innen: {name}` keeps the pane lines nominal.

## Az automatikus újracsatlakozás (`servers.paneState.reconnecting`, `.signedOutNothingToAsk`)

`Újracsatlakozás ide: {name}…`: the frame from the pane lines, the stem from the family. The server stays subject.

## Rögzítési tipp, szerverkulcsok, ADB-állapot (`menu.network.pinToSwitcher`/`.unpin`, `servers.pinHint.*`, `settings.servers.*`, `settings.adb.*`, `settings.section.servers`/`.adb`, `settings.summary.servers`/`.adb`, `settings.behavior.serversPinHintSeen.*`, `settings.appearance.tintSmb.*`)

`Rögzítés a kötetválasztóban` (WorkflowUI). Trusted date label `Megbízhatóként jelölve` (SecurityInterface), ❌ not
`Jóváhagyva`. watch → `figyel` with `A Cmdr` as subject. `settings.summary.servers` states, never negates.

## Android-telefon (`adb.*`, `settings.behavior.adbHintDismissed.*`)

AOSP button names. `Android-fejlesztőeszközök`, never `Android-eszköz`. `Hogyan?` (tentative) over `Bővebben` (Learn
more). `Leállítottad…` (`leállít`, as `search.coverage.walk.cancelled`).

## Zárolt szerveridentitás (`servers.sheet.accountLocked`)

The hint uses the buttons' own verbs; `azonosítja ezt a szervert` (the form has its own `Név` field).

## Időtartam és névutó (`servers.paneState.retryKeepsTrying`)

A bare `{duration}` reads as a subject, so it takes a postposition; before `ideig`, `-nyi` (`2 percnyi`).

## Nem volt mentett jelszó (`fileExplorer.navigation.forgetSecretNoneToast`)

`Nem volt mentett jelszó ehhez: „{name}”.`: nothing went wrong.

## Újrapróbálkozás hossza (`servers.paneState.retryTotal*`, `servers.hostKey.*`, `adb.connect.unauthorized`)

Both plural branches read the same. `A Cmdr nem kapcsolódik ide: {name}`: present, a standing refusal.

## A szerversor helyi menüje (`menu.network.open`, `menu.network.edit`)

Open like `menu.file.open`; Edit server… byte-identical to `commands.serversEdit.label`.

## Funkcióbillentyű-sáv (`fileExplorer.functionKeyBar.hiddenToast`)

As `settings.appearance.showFunctionKeyBar.label`.

## A Dockba kerülés egyszeri ajánlata (`main.dockPinNudge.*`, `settings.behavior.dockPinNudgeOfferedAt.*`)

`Nem, köszönöm` (tentative) over `Most nem` ("maybe later"; Cmdr never asks again). `Igen, kerüljön a Dockomba`: the
subjunctive names no actor. No outcome is an error; `… csak a Dock nem töltődött újra.` (`de` would suggest failure);
`managedDock` blames no one.

## A Dock helyi menüje (`menu.dock.*`)

Mined live from `Dock.app/Contents/Resources/hu.lproj/DockMenus.strings` (not in the pile; macOS 26.6.2, 2026-09-09):
bare name + nominal action, no article. `Ugrás mappához…` (Finder), ❌ not `Ugrás útvonalra…` (`menu.go.goToPath`).

## Megjelenítés a Finderben (`main.reveal*`, `settings.behavior.reveal*`)

Quoted as the Settings card names it; `már egy ideje`, ❌ never a number. The notice never apologizes.

## A bevezető átírt lépései (`onboarding.*`)

- `kedvel` (MS), ❌ not `lájkol`. ❌ Not `adattár` / `tároló`. typo → `elgépel` (tentative).
- `Helyi hálózat` (`LOCAL_NETWORK`), ❌ not `… elérése`.
- `stepOptional.*.summary` stay within English's length; `local.tooltip` quotes `stepAi.cloud.label` (change together).
  `butább` (the `@key` asks). `kiadott verzió` over `példány`.

## A megjelenítő betöltése (`viewer.pull.*`, `viewer.error.stoppedResponding`)

The name after a colon. `{doneText} / {totalText}` (Foundation `Progress`).

## A telefon elavult indexe (`*StalePhone`, `indexing.staleDialog.*Phone`)

`telefon`, ❌ not `okostelefon` / `eszköz`; the drive siblings' words.

## A szerver gyökérmappája és kezdőmappája (`servers.sheet.rootFolder*`/`.startFolder*`/`.nameHelp`, `servers.refusal.startFolderOutsideRoot`/`.rootNotFound`/`.startFolderNotFound`/`.saveUnconfirmed`)

`kezdőmappa` (tentative) over TC's `induló mappa`: one word, paired with `gyökérmappa`. account and host →
`a fiók és a cím` (the field is `Cím`).

## Megosztás csatolása, megosztáslista (`errors.mount.*`, `errors.shareList.*`)

`{server}` as subject goes bare; share connect `csatlakoz-`; `ez a számítógép` (also on Linux); `disztribúció`
(tentative). Identical English stays identical across both families.

## F4 és a szövegszerkesztő (`settings.behavior.textEditorApp.*`, `*card.textEditor`, `fileExplorer.edit.*`)

`Szerkesztésre használt app` (tentative): a label can't run on into an unknown app name.

## Leválasztódó meghajtó (`*driveLeaving`, `indexing.needsFreshScan.afterDisconnect`, `errors.write.deviceDisconnected.sided.*`)

`leválasztódott` (tentative): agentless and name-bare, `leválasztás` because the drive left the mount table.
`semmi sem veszett el` over `nincs adatvesztés`.

## A move that could not be confirmed (`errors.write.moveNotConfirmed.*`)

`ellenőrizni`, ❌ not `megerősíteni` (reads as user approval). `Az eredetiek nem mozdultak el.`, apart from
`a helyükön hagyta`, as English varies.

## Maradék munkamappa (`fileOperations.leftovers.stagingFolderKept`)

Never suggest deleting (they may be the only copies); the actionable fact is that the folder is hidden. `félbemaradt`
(tentative), ❌ not `hiányos` (a half-written file). `találta` over `megtalálta` (implies searching).
`egy rejtett, „{folderName}” nevű mappában`: quoted so the 45-char id can be found, `rejtett` first so it isn't lost.

## A kedvencek menüje (`commands.favorites*`, `fileExplorer.navigation.favorites*`, `menu.go.showFavorites`, `shortcuts.scope.favoritesMenu`)

❌ Never `könyvjelző`. Title `Kedvencek menü` (like `Apple menü`), prose `a kedvencek menüje`. `favoritesCantAddHere`:
`lévő` over `-ra/-re mutat`, a symlink reading.

## Ki fogja a meghajtót (`errors.eject.unmountRefusedBy*`, `errors.eject.other*`)

- Skeleton `X még használ ott valamit.` + `…, majd próbáld újra.`, active over Apple's passive; `ott`, never
  `ezt a meghajtót` (a share or phone may be meant).
- `{app}` leads bare, unquoted; `{apps}` takes a plural verb; never `nem ismerjük`.
- `egyéb alkalmazások` (Thunar) over `más`; `még nyitva van` over `csatolva van`; `küldj jelentést`, never
  `hibajelentést`. `Várj egy percet` (system) vs `Várj egy pillanatot` (Cmdr). Eject all → `Összes kiadása` (Finder
  `N199.1`).

## Azonos fajta kijelölése (`menu.select.*`, `commands.selectionSelectSameKind.*`, `menu.context.selection`)

`Fajta` (Finder's Kind). `Összes *.{extension} fájl kijelölése` (DC, TC). Menu / command twins stay identical.

## The title-bar full-disk-access badge (`onboarding.fdaBadge.*`, `onboarding.stepAi.bannerTitle.denied`)

The badge names Apple's row, identical in `bannerTitle.denied`. The aria opens with the label (WCAG 2.5.3). Prose may
say `teljes lemezhozzáférés`.

## Önálló darabszám (`errors.write.trashRefused.*`, `errors.write.*.many`, `errors.eject.unmountRefusedByProcesses`)

Raw plural blocks: `# elem` with a singular verb in both branches (a later clause may go plural); "{done} of # file" →
`# fájlból {done} darabot`, so no suffix lands on an insert. Never `a kiválasztott elemek közül {count} darab`: it reads
as "only some of them". The trash-refusal title matches four `*.title.trash` keys.

## Csak online tartalom (`fileOperations.delete.cloudOnlineOnly*`)

Keep all four facts: the Trash would download them; so only deleting the whole selection is offered; no copy in the
Trash but the service keeps one (❌ never "it goes to the Trash anyway"); the ways out. Tentative.

## Nincs ilyen megosztás (`*shareNotOnServer*`, `*ShareNotOnServer*`)

No `most` or `próbáld újra` (retrying can't help). The reason sentence stands alone (the opener ends on a colon slot).
`sokkal lassabb`, no multiplier.

## Egyformának látszó nevek (`*lookAlikeHint`, `errors.listing.ambiguousName.*`, `errors.volume.ambiguousName`)

`eltérő írásmóddal tárolja őket` (tentative), ❌ never `Unicode` / `normalizálás`. `illik` over DC's `illeszkedik`. One
`hogy` per sentence.

## A „Felhő-AI engedélyezése” kapcsoló (`ai.cloudConsent.label`/`.description`, `askCmdr.gate.cloudOff.body`, `settings.ai.cloudConsent.lockedHint`, `settings.askCmdr.enabled.label`)

Quoted when named; verb `engedélyezd a felhő-AI-t`. `oldalpanel` (tentative).

## Teljes képernyő és Escape (`main.escapeFullScreenHint.*`, `settings.advanced.exitFullScreenOnEscape*`)

`az Escape billentyűvel`.

## Almenü-helyőrzők (`menu.context.openWithLoading`, `.shareLoading`, `.shareNone`)

`megosztási lehetőségek` (tentative) over `beállítás`.

## Visszamaradt eredeti (`errors.write.sourceNotRemoved.*`, `errors.write.permissionDenied.*.source*`, `errors.write.deletePending.message`)

`engedély` over `jogosultság`, like `permissionDenied.message.*`.

## Archívumfájl megnyitása ezzel (`fileExplorer.openWith.copyRefused.*`)

`nem nyitható meg ezzel: {appName}`.

## S3 (`servers.sheet.s3*`, `servers.refusal.*`, `servers.hub.*Account*`, `errors.*.coldStorage*`, `*shareLink*`)

`bucket` with front suffixes: no console ships Hungarian, and tech prose writes `S3 bucketbe`. `Megosztási link` (macOS
`Link másolása`); the submenu stays nominal.

## NFS (`*nfs*`, `*Nfs*`, `servers.refusal.export*`, `servers.refusal.reservedPortRequired`)

- export → `megosztás` (tentative): Hungarian NAS apps say `megosztott mappa` / `NFS megosztás`; ❌ not `export` (MS
  knows only the data-export verb).
- `{host}` leads bare; "its exports" avoids a possessive back to it.

## MDM (`*.managed.*`, `*managedOff`, `updates.status.heldByPolicy`, `errors.serverRequest.blockedByPolicy`)

`A szervezeted kezeli` (MS); Off → `Ki`. require → `kötelező` (macOS `Kötelező megadni`); prose quotes the label:
`be van kapcsolva a „…” beállítás`.

## Csoportos átnevezés súgói (`multiRename.placeholderHelp.*`, `multiRename.searchOptionHelp.*`)

`ezen a helyen: {at}`, the example file after `esetén` or before `nevű`, the date before `időpontban`.

## A karaktertartomány-szerkesztő (`multiRename.rangeEditor.*`)

- An ordinal's article goes on `elölről`/`hátulról` (`az elölről 3. karakter`), never on the number: CLDR's ordinal
  `one` (1, 5) misses `az 50.`–`az 59.`. Start/End → `Eleje`/`Vége`, not `Kezdőérték`.

## Az átvitel élő fájlfája (`fileOperations.transferTree.*`)

"X of Y" aria → `X kész ennyiből: Y` (a size can't take `-ból/-ből`). `Követés` (the viewer's tail toggle).

## A Windows- és Linux-ágak szavai (`errors.listing.*.suggestion`, `errors.write.homeFolder*`, `errors.write.*.trash`)

- Windows: Microsoft's Hungarian UI names (`Fájlkezelő`, `Feladatkezelő`, `Lomtár ürítése`; ms handle → leíró,
  tentative); the quoted checkbox `„Írásvédett”` beside prose `csak olvasható`.
- PC → `a géped` / `ez a gép`, user folder → `felhasználói mappa` (tentative).
- Linux: `Jogosultságok` lap (GNOME, KDE, Xfce), unmount → `leválaszt`, mount → `csatol`.

## Mesélj erről (`aboutThis.*`, `commands.fileTellMeAbout.*`, `menu.file.tellMeAbout`, `settings.aboutThis.*`)

- `Mesélj erről` (a `te` request), AI take → `AI-vélemény`, record → `feljegyzés`. Folder names from macOS
  `SystemFolderLocalizations`.
- `cmdrOperation.done`: `Általad / … által indított Cmdr-művelet:`, since one `{who}` select can't carry verb agreement.

## Összehasonlítás tartalom alapján (`compare.*`, `commands.compare*`, `commands.fileCompareByContent.*`, `menu.file.compareByContent`, `settings.compare.*`)

- Name `Összehasonlítás tartalom alapján` (Double Commander), difference → `eltérés` (DC `Első eltérés`), change →
  `változás`, whitespace → `térköz` (macOS TextFinder, ms), line ending → `sorvég` (tentative, no pile hit), View
  options → `Nézetbeállítások` (Finder). Toggles follow the `„X” be-/kikapcsolása` family.

## Mappák szinkronizálása (`sync.*`, `commands.synchronizeFolders*`, `settings.sync.*`, `menu.file.synchronizeFolders`)

- Name `Mappák szinkronizálása` over DC `Könyvtárak szinkronizálása`, because UI copy says `mappa`. Modes:
  `Csak összehasonlítás`, `Mindkét irányba`, `Frissítés →`, `Tükrözés →` (DC/GNOME `Tükrözés`). Side → `oldal`; `{side}`
  selects only `bal`/`jobb` after a fixed `A … oldali`; set aside → `félretétel`; upload → `feltöltés` (Finder
  AXBADGE7).

## Védett helyek (`errors.write.*Protected.*`, `ui.toolAsk.pathWrite.*`)

private data → `bizalmas adatok`; start by themselves → `maguktól indulnak el`.
