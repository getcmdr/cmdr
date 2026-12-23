# cs decisions

Distilled rulings, edited in place: `docs/i18n/termbase.md`.

## Native macOS menu names (`menu.bar.*`, `menu.app.*`, `menu.edit.*`, `menu.window.*`, `menu.go.*`, `menu.window.zoom`, `menu.view.zoom`)

Bar nouns as Finder (Soubor, Úpravy, Zobrazení, Okno, Nápověda); F3/F4 and context items stay verbs Zobrazit / Upravit.
Go → Otevřít. Window Zoom → Přepnout velikost (Finder) vs the text-size submenu Zvětšení.

## Pane is panel, tab is záložka (`menu.view.leftPane`, `menu.view.rightPane`, `menu.tab.*`, `commands.tab*`)

panel over MS podokno (TC, DC); záložka over karta because macOS calls a window tab panel.

## Volume is svazek, drive is disk (`commands.volumeSelect.label`, `fileExplorer.navigation.groupVolumes`)

svazek over oddíl/jednotka (macOS); disk, as jednotka is the Windows drive letter.

## Windows drive: jednotka in prose, Indexování disků as a name (`settings.indexing.enabled.label`, `settings.section.driveIndexing`, `errors.write.cantTellIfSameFile.message`)

Windows prose says jednotka (systémová jednotka); the feature name stays Indexování disků, which four Windows branches
quote.

## Copy: Kopírovat for files, Zkopírovat for the clipboard (`menu.file.copy`, `commands.fileCopy.label`, `fileExplorer.functionKeyBar.copy*`, `menu.edit.copy`, `ui.copyBox.copy`, `crashReporter.dialog.copy`, `errorReporter.dialog.copy`, `viewer.copyDialog.copy`)

F5 is TC's imperfective Kopírovat; clipboard buttons are Apple's perfective Zkopírovat. Progress Kopírování…, result
Zkopírováno either way.

## Delete is smazat, remove is odstranit (`menu.file.delete`, `menu.file.deletePermanently`, `menu.context.removeDownload`, `menu.context.makeAvailableOffline`, `commands.cloudMakeOffline.label`)

smazat for files (macOS Smazat); odstranit for taking off a list (Odstranit z Docku). iCloud pair as Finder: Stáhnout
nyní / Odstranit stažené.

## Undo, put back, roll back (`menu.edit.undo`, `fileOperations.trash.*`, `fileOperations.transferProgress.undo`, `askCmdr.renameUndo.undo`, `fileOperations.rollbackConfirm.*`, `operationLog.*`)

Edit menu Odvolat akci, buttons Odvolat; put back → Vrátit zpět (Finder), roll back → Vrátit změny (Vracení změn, Nechat
beze změny; reviewed). Never Zpět for undo: that is Back.

## Operation log is Historie operací (`menu.view.operationLog`, `operationLog.dialog.title`, `commands.logOperationLog.label`, `settings.operationLog.*`)

Over Protokol operací (reviewed): protokol is the technical log; this is the user's undoable history.

## Selection words (`menu.select.*`, `commands.selection*`, `commands.navUp.label`, `commands.navDown.label`, `onboarding.stepAi.table.rowSelect`)

TC's vybrat / zrušit výběr / invertovat výběr over Finder's lone Odznačit. Cursor moves are Přejít na…, never Vybrat;
Jump to first/last → Skočit na…. Feature-name rows take Výběr.

## Compare folders: složky over adresáře (`menu.select.compareDirectories`, `fileExplorer.compareDirectories.*`)

TC cs writes Porovnat složky although its English says directories.

## Host is hostitel, guest is host (`errors.listing.hostDown.*`, `servers.sheet.connectAsGuest`)

Czech host means guest (macOS NetAuthAgent), so a network host is hostitel; the list is síťoví hostitelé.

## Go to folder follows Finder (`menu.go.goToPath`, `goToPath.*`)

Otevřít složku… is Finder's Go to Folder…; prose may say přejít do složky.

## Brief and Full view keep TC's names (`menu.view.briefView`, `menu.view.fullView`, `settings.appearance.card.briefMode`)

Seznam / Podrobnosti (TC, DC); in prose zobrazení Seznam with the capital.

## Extract: extrahovat (`askCmdr.decision.verbExtract`, `operationLog.summary.archiveExtract`)

extrahovat (TC Alt+F9, MS) over rozbalit, which prose may use.

## Keychain: svazek klíčů and Klíčenka (`servers.sheet.remember`, `servers.refusal.*`, `ai.secretError.*`)

Store svazek klíčů, app Klíčenka (macOS); off macOS systémová klíčenka, as it isn't Apple's Keychain.

## Reports and feedback (`menu.help.sendFeedback`, `menu.help.sendErrorReport`, `feedback.*`, `crashReporter.*`, `errorReporter.*`)

One noun for every report: zpráva (o havárii, o chybě); feedback → názor (AppKit).

## Toggle commands follow Total Commander (`commands.viewShowHidden.label`, `commands.tabTogglePin.label`, `commands.sortToggleOrder.label`, `commands.selectionToggle*`, `commands.tagsToggle*`)

Two named states → TC's „X nebo Y“ (Zobrazit nebo skrýt skryté soubory); a plain switch → Přepnout; sort direction →
Obrátit pořadí řazení (Nautilus).

## Settings paths and sections (`settings.section.*`, `crashReporter.sentToast.changeSettings`, `commands.handler.openTerminalHere.hint`, `settings.askCmdr.provider.*`)

Nastavení > Sekce with >, never ›; the section name is `settings.section.*` byte for byte. In prose v části {sekce}.

## Sort by takes Finder's genitive (`menu.view.sortBy`, `menu.sort.*`, `multiRename.extensionMask`)

Seřadit podle → Názvu, Velikosti… (Finder): items finish the sentence; column headers and field labels stay nominative.
Vzestupně / Sestupně (Dolphin).

## Search button is Hledat, the feature is Hledání (`queryUi.bar.runLabel`, `search.dialog.title`, `settings.section.search`, `onboarding.stepAi.table.rowSearch`)

The run button is the verb (Finder); dialog, Settings section, and feature row are the noun.

## Modified: Datum změny for dates, Změněné for shortcuts (`fileExplorer.columns.modified`, `queryUi.results.col.modified`, `queryUi.filters.chip.modified`, `shortcuts.section.filterModified`, `shortcuts.section.modifiedTooltip`)

Datum změny (Finder column); the shortcut chip filters what the user changed, no date: Změněné.

## Date filter is od/do (`queryUi.date.comparator.*`, `queryUi.filters.date.summary.*`, `queryUi.recent.modifiedAfter`, `queryUi.recent.modifiedBefore`)

od/do over po/před because the filter includes the boundary date; recent chips repeat it. between → v rozmezí (TC).

## Month presets avoid declining {month} (`queryUi.date.preset.thisMonth`, `queryUi.date.preset.lastMonth`, `onboarding.stepAi.table.searchWithout`)

{month} arrives nominative (květen), so 1. {month} is ungrammatical: 1. den tohoto měsíce ({month}) {time}. Prose says
od 1. tohoto měsíce.

## Prompt: dotaz from Cmdr, výzva from the system (`settings.indexing.*`, `queue.row.awaitingAnswerTooltip`, `fileExplorer.navigation.useSavedPasswordMessage`, `errors.*.notConnected.suggestion`)

Cmdr's own question → dotaz; a macOS or phone prompt → výzva (MS); AI prompt text → zadání (macOS).

## Disconnect names what it disconnects (`adb.disconnectDeviceAriaLabel`, `fileExplorer.navigation.disconnectPlaceAriaLabel`)

Odpojit zařízení {name} / Odpojit server {name}: the head noun carries gender the placeholder can't.

## Selection summary in the genitive (`fileExplorer.summary.*`, `fileExplorer.selectionInfo.noSelection*`)

3 z 10 souborů: fileNoun/dirNoun carry genitive branches, unlike the nominative `fileOperations.*.scanFile`.

## Errors and retries (`errors.listing.*.title`, `errors.listing.*.suggestion`, `errors.write.*`, `errors.eject.*`, `servers.hub.status.notConnectedYet`)

Errno titles reuse macOS ErrnoErrors; Host is down → Hostitel nereaguje; Connection reset → Připojení bylo přerušeno.
Retry bullet Zkuste sem přejít znovu; Here’s what to try → Co můžete zkusit:. Raw plural blocks put # before the noun in
the case its slot needs (na # položku, z # souborů), never z vybraných položek (reads as "some of"); Zatím není
připojeno / Už není připojeno.

## macOS app and pane names (`errors.listing.diskReadProblem.suggestion`, `errors.write.permissionDenied.suggestion.*`, `errors.write.fileLocked.suggestion`, `settings.behavior.fileSystemWatching.lowDiskSpace*`, `settings.appearance.appColor.*`)

Quote macOS byte for byte (**Disková utilita**, **Záchrana**). balík for bundles, balíček for packages; Apple silicon →
čip Apple.

## System default is Podle systému (`settings.appearance.language.opt.*`, `settings.appearance.dateTimeFormat.opt.system`, `settings.theme.mode.opt.system`, `settings.behavior.textEditorApp.systemDefault*`)

Over Výchozí systémový: no gender agreement needed.

## No singular gendered past about the user or the assistant (`askCmdr.tool.*`, `askCmdr.decision.*`, `askCmdr.renameReview.evidence.userEdited`, `errorReporter.dialog.notePlaceholder`, `onboarding.stepBeta.terms.consent`, `fileOperations.cancelRollback.reason.*`, `commands.handler.openTerminalHere.*`)

Tool lines: reflexive passive while running (Kontrolují se…), noun then participle when done (Složka vypsána; reviewed).
Cmdr as subject, ručně over sám/sama. The plural -li is neutral, so the user's act takes jste + -li (Schválili jste:,
Tento název jste zadali vy). In use → active: něco ji používá.

## Two-pane and dialog wording from Total Commander (`fileOperations.transferDialog.*`, `fileOperations.delete.foldersPart`, `multiRename.*`, `viewer.toolbar.*`, `queryUi.ai.patternLabel.*`)

Odkud / Kam headings; count parts accusative (složku); TC's Multi-rename and Lister labels; glob → Maska, pattern →
Vzor.

## Typing modes are Skok and Filtr (`fileExplorer.typeToJump.*`, `fileExplorer.quickFilter.*`, `settings.fileExplorer.typeToJump.mode.opt.*`)

Nouns over verbs because the indicator prefixes (Skok: , Filtr: ) reuse the Settings option word.

## Network and servers (`fileExplorer.pane.directConnection*`, `fileExplorer.pane.openLocalNetworkSettings`, `settings.network.localNetworkAccessLabel`, `servers.sheet.signInTitle`, `servers.sheet.editTitle`, `servers.hostKey.*`, `menu.volume.*`, `onboarding.cloudSetup.title`)

systémové vs přímé připojení; sheet titles Přihlášení: {name}; host key → klíč serveru {host}, revoked kompromitovaný;
busy suffix (probíhá operace), gender-free. {localNetwork} goes in quotes behind a noun (Oprávnění „{localNetwork}“).

## SMB encryption, busy provider (`*requireSmbEncryption.*`, `*providerBusy.*`)

require → vyžadovat (macOS); prose quotes the label. Poskytovatel {provider} so zaneprázdněný agrees with a noun.

## Git (`errors.git.*`, `fileExplorer.git.*`)

repozitář (úložiště is storage), větev, značka; worktree, stash, HEAD verbatim. Dirty chip → necommitováno (neuloženo
claims unsaved files).

## Settings values (`settings.tint.*`, `settings.appearance.appColor.opt.cmdrGold`, `settings.managed.summary.*`, `settings.updates.emailPlaceholder`, `common.attachEmailPlaceholder`, `onboarding.stepBeta.emailPlaceholder`, `licensing.*`, `indexing.eta.*`)

Tints agree with barva (Azurová, Zlatá (Cmdr)); Off → Vypnuto; email jmeno@example.com; perpetual → časově neomezená;
ETA zbývá {n} min, lowercase; price 59 $.

## Status words that must not collide (`queue.row.statusAwaitingAnswer`, `queue.toolbar.selectedCount`, `downloads.shortcutRow.*`, `fileOperations.transferProgress.existing*`, `onboarding.stepFda.*`)

Potřebuje odpověď (Čeká is queued); Existující / Příchozí (nový is the create command); Zamítnout for deny. A bare count
is Vybráno: #.

## Address is the neutral vy-plural (`onboarding.stepBeta.greeting`, `licensing.dialog.mailtoBody`, `askCmdr.limit.continueMessage`, `onboarding.stepAi.table.renameWith`, `onboarding.stepAi.table.selectWith`, `common.attachEmailPlaceholder`, `operationLog.initiator.user`, `fileOperations.transferProgress.background`, `fileOperations.backgroundStart.background`, `errors.listing.*.suggestion`)

vy-plural, lowercase (`../formal-informal-decisions.md`); David's Hi → Zdravím, the user’s mail Hi → Dobrý den; You as
initiator → Vy. Buttons stay infinitive (Přesunout na pozadí for a running operation, Spustit na pozadí in a confirm
dialog, where přesunout reads as moving files). Only words the USER types to the AI stay ty (Pokračuj prosím…;
reviewed).

## Search coverage fallback is toto umístění (`search.coverage.*`)

The unnamed {drive} may be a drive or a server; every {drive} frame keeps it bare with no head noun.

## Kept after native review (`menu.tab.*`, `menu.app.acknowledgements`, `menu.app.changelog`, `menu.app.onboarding`, `menu.help.whatsNew`, `fileExplorer.quickFilter.intro.gotIt`, `settings.mediaIndex.importanceThreshold.*`, `onboarding.wizard.step*`, `askCmdr.thinking`, `servers.refusal.hostKeyRevoked`, `viewer.statusBar.badge.streaming*`, `viewer.toolbar.tail.*`, `commands.paneLeftVolumeChooser.label`, `settings.appearance.dateColors.opt.wilting`, `ai.local.installStep*`, `commands.aboutOpenUpgrade.label`)

Confirmed as shipped: záložka, Poděkování, Seznam změn, Co je nového, Úvodní průvodce, Rozumím, Krok {step} z {total}
(ze before a literal 4), Přemýšlí…, streamování, Sledovat, přepínač svazků, Vadnutí. Rejected: modul runtime → běhové
prostředí, upgradu → s nákupem licence.

## Synchronize folders is Synchronizovat složky (`sync.*`, `commands.synchronizeFolders*`, `menu.file.synchronizeFolders`)

Double Commander cs names the tool Synchronizovat složky (its mode verbs Zrcadlit, filters stejné/samostatné); Cmdr
takes the name and writes Na obou stranách / Na jedné straně for the filters, plainer than DC. Running label
Synchronizace, sides vlevo/vpravo (no gendered adjective before an unknown noun).

## Open in app is Otevřít v přiřazené aplikaci (`commands.navOpenInDefaultApp.label`, `fileExplorer.archiveEnterMenu.open`, `*.enterBrowsesWithoutKey`)

Over Otevřít v aplikaci, which Finder and Cmdr already give Open With (`menu.context.openWith`); přiřazená covers both
the rule's app and the system's, as the English leaves open. Prose quotes it „…“.

## Theme mode is Světlý nebo tmavý režim (`settings.theme.mode.label`)

Over Režim motivu, now that motiv names the color theme file, and over Vzhled, the section the row sits in. The options
Světlý / Tmavý / Podle systému agree with režim.
