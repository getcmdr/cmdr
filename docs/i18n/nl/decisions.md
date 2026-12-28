# nl decisions

Distilled rulings behind `terms.json`; general rules live in `style.md` and aren't repeated here.

## Instellingssecties en kaartnamen (`settings.section.*`, `settings.summary.navigationAndFileOps`, `settings.behavior.doubleClickPaneNavigatesToParent.*`, `settings.appearance.showFunctionKeyBar.label`, `fileExplorer.functionKeyBar.hiddenToast`)

- Section names are identical wherever cited (`settings.section.*`); tentative: Bestandssysteem volgen, Weergavevenster,
  Lijst. "&" → `en`.
- `Navigatie en bewerkingen` mirrors EN's clipped "ops"; the card keeps `Bestandsbewerkingen`.
- `de paneelachtergrond`, explained as `de lege ruimte rondom de bestandenlijst`.

## Voortgang van kopiëren en verplaatsen (`transfer.split.*`, `transfer.fileOnly.*`, `fileOperations.transferProgress.titleActive`, `queue.row.label`, `queue.failureToast.title`, `errors.write.filesTooLargeForFilesystem.*`)

- Participle last (`{phrase} gekopieerd`). Row arms `Bezig met naam wijzigen`; `failureToast.title` drops `Bezig met`
  and appends `niet voltooid`, so the two move together.
- File size → `te groot` (`te lang` is for names).

## De bewerkingenwachtrij (`queue.*`, `commands.queueShow.*`, `commands.queueMove*`, `fileOperations.transferProgress.queuedToast`, `.queuedToastCount`, `.background`, `.backgroundAria`)

- `Bewerkingenwachtrij` pairs with `Bewerkingenlogboek`. Row aria `deze bewerking` (a row can be a delete); `pauseAria`
  keeps `deze overdracht`.
- Reorder `schuif … naar voren` / `naar achteren` over `Verplaats` (F6) and `regel`.
- Dismiss → `Sluit` over `Wis` and `Verwijder uit lijst` (a delete verb on delete rows).
- `queuedToastCount` holds the verb (`gaat # bewerking`) for `Er {countText} deze voor, …`. ⚠️ One unit: never
  re-translate half.
- `Op de achtergrond` over `Achtergrond` (a backdrop) and `Naar achtergrond` (window stacking); its aria contains it, so
  reshape both.

## Het losse conflictvenster (`fileOperations.operationConflict.*`)

`Bezig met kopiëren naar X` matches the queue row; an object goes first (`Bezig met {destination} bewerken`);
`totdat je antwoordt` (`reageren` is for devices).

## Vastgelopen overdracht (`fileOperations.transferProgress.stall*`, `.close`)

`Al {duration} geen voortgang` over bureaucratic `gedurende`; `komt niet meer vooruit` (tentative) over `ligt stil` (too
near `Gepauzeerd`); `het logbestand`, since `logboek` names the feature.

## Stoppen terwijl er werk loopt (`main.quit.*`)

- `one` arm `een bewerking wordt` (`1 bewerking` reads like a tally).
- `opruimen` over `verwijdert`; `Wat al klaar is, blijft klaar.` over `blijft staan` (wrong for a delete).
- `Werk door` (tentative) over `Annuleer` (cancels the work), `Later`, and `Behoud` (keep-file); `herstarten` /
  `uitloggen` (macOS).

## Bewerkingenlogboek (`operationLog.*`, `commands.logOperationLog.*`)

Lifecycle words from `queue.row.status`; You → `Jij`; `vastgelegd` (tentative); `Terugdraaibewerking` over
`Terugdraaiing`.

## Terugdraaien (`fileOperations.cancelRollback.*`, `fileOperations.rollbackConfirm.*`, `queue.row.statusAwaitingAnswer`/`awaitingAnswerTooltip`, `queue.row.reversalInFolder`, `transferProgress.foregroundBusyToast`, `fileOperations.transferProgress.rollbackTooltip`/`.rollbackTooltipStopAndMoveBack`/`.rollbackAlreadyLandedTooltip`, `operationLog.dialog.rollBackRest`, `operationLog.rollback.partiallyRolledBackNotice`)

- "Leave alone" → `ongemoeid laten`, never `overgeslagen`. ⚠️ `reason.folderNotEmpty.named`/`.counted` stay
  byte-identical to their `askCmdr.renameUndo.skipReason.*` twins.
- Reasons take no pronoun, so `.named` and `.counted` share a sentence; `controleren`, never `nagaan`.
- A move is put back, never deleted; `verwijderen` and `terugzetten` never mix.
- `stagedLeftover.*`: `onvolledig exemplaar`, retry `de volgende keer dat het verbinding maakt met de bestemming`, never
  a time.
- `Behoud de bestanden` (`ze` could mean the replaced ones). `Voltooi terugdraaien` (Finder `NE108`) over open-ended
  `Verder`. ⚠️ Both `finishRollBack` keys identical.
- `Antwoord nodig` over `Wachtend op reactie` (starts like `Wachten`); `Hier is iets anders open.` (the blocker may not
  be an operation).

## Prullenmand en terugzetten (`fileOperations.trash.*`, `commands.fileGoToTrash.*`, `fileOperations.delete.trashSwitch`, `.confirmDelete`, `fileOperations.transferDialog.sourceGroupTitle`, `.targetGroupTitle`)

- `Zet terug` (Finder `N153.1`) over `Herstel` (also Revert, Repair) and `Ongedaan maken` (too long).
- `Ga naar prullenmand` goes there; `Naar prullenmand` moves files (switch and confirm button share it).
- Headings `Van` / `Naar` (TC, DC); `bron` / `bestemming` for controls.

## Alleen-online inhoud (`fileOperations.delete.cloudOnlineOnly*`)

The download is a consequence (`…, worden ze eerst gedownload`). Keep all four facts (trash downloads, whole-selection
delete only, the service keeps its own copy, the ways out).

## Prullenmandweigeringen (`errors.mutation.trash*`, `errors.write.trashRefused.*`, `errors.write.*.title.trash`)

- `dus definitief verwijderen is de enige manier` (no gender guess).
- The five titles share one string: reword all or none. Each plural branch counts its noun:
  `er bleven # onderdelen op hun plek`, never `van de …` or `die je koos` (reads as only some).
- `suggestion.other` names `fileOperations.errorDialog.technicalDetails` and quotes `onboarding.fdaBadge.label`.

## Naam wijzigen en aanmaken geweigerd (`errors.mutation.*`, `errors.volume.*`, `fileOperations.validation.nameNotUsable`, `fileExplorer.rename.chainKeptOriginalNameAndOthers`)

- `de beveiliging opheffen` (Finder); `doelmap` (Finder) over `bestemmingsmap`. `Er staat niets meer op ‘{path}’.` /
  `Er staat al iets op ‘{path}’.` mirror each other.
- A timeout: `de wijziging gaat misschien toch nog door`.
- `Deze bestandsnaam kan niet worden gebruikt` (Finder `RN31`), no period: it's inserted before
  `‘{name}’ behoudt zijn naam.`

## Toon info en Beveiligd (`errors.write.fileLocked.*`, `errors.write.permissionDenied.suggestion.delete`)

`deselecteer ‘Beveiligd’` is Finder's advice (`NE18`); `Vergrendeld` stays for other locks (the git index lock).

## Verplaatsen dat niet afkwam (`errors.write.moveNotConfirmed.*`, `fileOperations.leftovers.stagingFolderKept`, `errors.write.sourceNotRemoved.*`, `errors.write.permissionDenied.*.source*`, `errors.write.deletePending.message`)

- Never "failed": `Kon het verplaatsen niet bevestigen` (never `de verplaatsing`); `Kijk even op …`.
- Files back from an unfinished move are the user's: never suggest deleting the folder. `voltooid` for file operations,
  `afgerond` for scans; `een verborgen map met de naam {folderName}` (Finder, never `genaamd`).

## Een schijf die verdwijnt (`errors.write.deviceDisconnected.sided.*`, `indexing.needsFreshScan.afterDisconnect`, `fileExplorer.navigation.driveIndex.driveLeaving`)

- End on where the files are, in a main clause (`Je originelen zijn onaangeroerd`); the `{total}` plural
  `nadat Cmdr {done} van # bestanden … had gekopieerd`, never `van de`; `er is niets verloren gegaan` (Apple).
- In progress `wordt losgekoppeld`, gone `werd losgekoppeld`.

## Uitwerpen (`errors.eject.*`)

- Values follow the toast's colon: continue, don't repeat its verb (except `notAnSmbVolume`).
- Never `verwijderbaar` (reads as deletable): `Deze schijf kun je niet uitwerpen`.
- Holders: `X gebruikt daar nog iets.` + `… en probeer het daarna opnieuw.`; `daar`, since it may be a share or a phone.
  No pronoun for an insert; Eject all → `Werp alle uit`, since Finder's `Verwijder alle` reads as delete; never `We`.
- `nog andere` (`andere processen` reads as a name); `Wacht een minuutje` (macOS) vs `Wacht even` (Cmdr).

## Archieven (`fileExplorer.archiveEnterMenu.*`, `fileExplorer.readOnly.*`, `settings.archives.*`, `fileOperations.archivePassword.*`, `errors.listing.archiveNeedsPassword.explanation`, `commands.fileCompress.*`, `fileOperations.transferDialog.*`)

- `elk formaat` (`structuur` is for `archiefstructuur`).
- `Alleen-lezenarchief` closes up, `is alleen-lezen` stays open, `Alleen-lezen git-portaal` avoids a double hyphen.
- `Ontgrendelen` (AppKit); contents are `vergrendeld`. Slider `Sneller` / `Kleiner` (TC). OOXML row: bare `pakketten`,
  broader than `App-pakketten`, as EN splits.

## Klembord (`settings.fileOperations.pasteClipboardAsFile.*`, `fileExplorer.clipboard.pastedAsFile*`, `fileExplorer.clipboard.copiedPath`)

`Klembord-PDF` sits whole in each select branch. `Pad gekopieerd, het staat nu op het klembord:` reads complete without
the path below.

## Schijfindex (`indexing.run.*`, `indexing.eta.*`, `indexing.enrich.queued`, `indexing.staleDialog.titlePhone`/`.bodyPhone`, `settings.mediaIndex.importanceThreshold.waitingForDriveIndex`, `fileExplorer.navigation.driveIndex.*`, `settings.indexing.masterOffNote`, `.overriddenBadge`)

- `Controleren op wijzigingen` (Nautilus); `Volledige herscan` (tentative).
- Paths quote the label (`Zet het aan bij Indexeren > Schijf indexeren.`); terse slots compound
  (`Uit met schijfindexering`).
- Stale phone: `werkt de index bij` (`houdt bij` = keeps a record); never `losgekoppeld`.

## Afbeeldingen indexeren en doorzoeken (`settings.mediaIndex.*`, `fileExplorer.imageIndex.*`, `search.imageResults.*`)

Labels `afbeelding`, warm rows `foto's`, as EN. Progress `Afbeeldingen worden geïndexeerd` (the infinitive reads as the
label).

## Ask Cmdr (`askCmdr.*`, `settings.askCmdr.*`, `commands.askCmdrToggle.*`, `ai.cloudConsent.askCmdr.*`)

- Tool lines: present while doing (`Kijkt in bestanden`), participle when done (tentative), one verb per tool. `limiet`,
  never "budget".
- `cameragegevens` (tentative); `titel en auteur` (MS `functie` is a job). `nooit hele bestanden` keeps the promise
  true.
- `van naam wisselen` over mechanical `roteren`; recent-past status in the perfect.

## AI-suggesties (`suggestedOps.*`, `commands.suggestedOpsShow.*`)

Over `Voorgestelde bewerkingen`; aria `Waarom, volgens de AI:` holds `Waarom:`. `goedkeuren` over macOS `Accepteer`
(granting).

## Cloud-AI toestaan (`ai.cloudConsent.label`, `ai.cloudConsent.description`, `askCmdr.gate.cloudOff.body`, `settings.ai.cloudConsent.lockedHint`, `settings.askCmdr.enabled.label`)

In a sentence `Sta cloud-AI toe`; `cloud-AI` is a de-word. The bare name label is justified.

## Gebruiksstatistieken (`settings.analytics.enabled.label`/`.description`, `settings.updates.emailPrivacyNote`, `onboarding.stepBeta.analyticsLede`/`.analyticsTitle`)

A stable random id, so never `anoniem` or `pseudoniem`: `een willekeurige id` (MS), `gekoppeld aan`. Label and title
share one string.

## Crashrapporten (`crashReporter.dialog.body.ended`/`.keptRunning`/`.unknown`, `settings.updates.crashReports.description`)

`.keptRunning` / `.unknown` never say Cmdr crashed; `een probleem tegengekomen` (tentative) over
`een fout aangetroffen`. The description says `een rapport` (crashes and background problems).

## Een foutrapport aanvullen (`errorReporter.amend.*`, `errorReporter.amendedToast.message`, `errorReporter.autoSentToast.viewOrAddNotes`)

`notitie`, as `dialog.noteLabel`.

## Selecteren (`selection.*`, `menu.select.*`, `commands.selectionDeselectFiles.label`, `commands.selectionSelectSameKind.*`, `menu.context.selection`)

- `Selecteer` / `Deselecteer` (Finder `NE18`); `Deselecteer alles` over Finder's `Maak selectie ongedaan` (no object, no
  rhyme). The title matches its menu item.
- `extensie` over `achtervoegsel`. Menu/command twins share one string: reword both.

## Eén ding, één naam (`queue.row.dismiss`, `menu.edit.undo`, `fileOperations.trash.undoAction`, `askCmdr.renameUndo.*`, `shortcuts.section.filterModified`, `commands.navBack.label`)

Not drift: `Vorige`/`Volgende` vs a lone `Terug` (`navBack` → Finder's `Ga terug`); `Laatst gewijzigd` (tooltip) vs
`Gewijzigd` (changed shortcuts); `Actief` (server) vs `Bezig` (task); `Gereed` (status) vs `Klaar` (after a step);
`Selecteer` (files) vs `Kies` (option); `Zoek` (button) vs `Zoeken` (feature).

## Native menu's (`menu.*`, `licensing.windowTitle.*`, `main.instanceLock.*`, `commands.fileDuplicate.*`, `fileExplorer.columns.sortByRelevance`)

- Finder names (`Dupliceer`, tags `Voeg ‘{color}’ toe` / `Verwijder ‘{color}’`, color names).
- `Werp uit` (Nautilus, Thunar, DC) because macOS's `Verwijder` is Cmdr's delete.
- MS: `Wijzigingenlogboek` (distinct from `Wat is er nieuw`), `Tekstterugloop`.

## Het Dock (`main.dockPinNudge.*`, `settings.behavior.dockPinNudgeOfferedAt.*`, `menu.dock.*`)

`vastzetten` / `losmaken` over `Permanent in Dock`; `een paar dagen`. Dock menu from `DockMenus.strings`.

## Het Toon in Finder-aanbod (`main.revealNudge.*`, `main.revealActivation.*`, `settings.behavior.reveal*`)

`‘Toon in Finder’` quoted; `al een tijdje`; the notice explains, never apologizes.

## Oude WebKit en oude macOS (`main.oldWebkit.*`, `main.oldMacos.*`)

`Software-update`; `doet het zijn best zonder garanties`; the last line is David speaking.

## Escape en de schermvullende weergave (`main.escapeFullScreenHint.*`, `settings.advanced.exitFullScreenOnEscape*`)

`Schermvullende weergave uitschakelen met Escape` (AppKit's `uitschakelen` for Exit); the notice reuses it verbatim.

## Rechtgezet Engels (`askCmdr.renameUndo.undone`/`.partial`, `settings.updates.emailPlaceholder`, `common.attachEmailPlaceholder`, `onboarding.stepBeta.emailPlaceholder`)

`undone` names its object, so the whole sentence sits in the plural branches. Panes use Apple's Dutch; `Apple Account`
stays English as a pane, `Apple-account` in prose.

## Onboarding (`onboarding.*`, `settings.revealHandler.notProductionBuild`)

Never `ster` (a rating) or `vind ik leuk` (Facebook); the Star and Like rows share a shape. `checklist` over
`controlelijst`; `mailinglijst`; `‘Lokaal netwerk’` is the pane row, never `Lokale netwerktoegang`.

## Terminal en teksteditor (`settings.behavior.openTerminalHereApp.*`, `settings.navigationAndFileOps.card.terminal`/`.textEditor`, `settings.behavior.textEditorApp.*`, `fileExplorer.edit.appMissing`/`.launchRefused`)

`terminal` / `Terminal` are one word (Finder `N67`), so the card is justified. `teksteditor` (MS), never TextEdit.

## Het favorietenmenu (`commands.favorites*`, `fileExplorer.navigation.favorites*`, `menu.go.showFavorites`, `shortcuts.scope.favoritesMenu`)

`nummer` names a favorite, `cijfer` the key. `favoritesCantAddHere`: reason after a colon, `netwerkshares`
(`gedeelde mappen` would repeat `mappen`).

## De badge voor volledige schijftoegang (`onboarding.fdaBadge.*`, `onboarding.stepAi.bannerTitle.denied`)

`Geen volledige schijftoegang` (System Settings `ALL_FILES`), shared by `bannerTitle.denied`;
`bestanden die macOS voor zichzelf houdt`, ❌ never a feature name.

## Namen die er hetzelfde uitzien (`fileOperations.transferProgress.lookAlikeHint`, `errors.listing.ambiguousName.title`, `errors.volume.ambiguousName`, `ai.secretError.body`)

`onderdeel` even in Keychain Access; `item` only for non-files. `slaat ze anders op` over `spellen`.

## Het weergavevenster haalt op (`viewer.pull.*`, `viewer.error.stoppedResponding`)

`{fileName} ophalen om te bekijken` (Finder `Ophalen…`); no `komt niet meer vooruit` (no transfer shown).

## Servers (`servers.*`, `commands.servers*`, `fileExplorer.navigation.server*Toast`, `fileExplorer.driveStatus.*`, `.disconnect*`, `.forget*`, `shortcuts.scope.servers`/`.places`, `goToPath.dialog.opensServer`/`.addsServer`, `menu.network.open`/`.edit`)

- macOS: `Verbinden met {name}…` (Finder `MN1`, unquoted), `Blader…` (not Safari's `Bladeren`), `Log in bij {name}`.
- `Locaties` (Finder sidebar); `Type`, never `Soort`.
- `wachtzin` (Apple), never `wachtwoordzin`; "host key" → `serversleutel` (tentative, over `hostsleutel`).
- `hoofdmap` (MS, Dolphin) over `rootmap`; `beginmap` (tentative, DC) over `startmap` (Start menu).
- Forget: title = menu item; `Cmdr koppelt niets los`.
- `Gebruik gasttoegang` (tentative; `Gebruik gast` uses a person).
- `Cmdr verbindt niet meer met {name}` (present: the pane waits) vs `Cmdr maakt geen verbinding met {name}` (never
  worked). `Open de server opnieuw` (`hem` could mean `de sleutel`); `retryTotal*` are bare blocks.
- Locked identity: `bepalen welke … dit is` (the form has a `Naam` field). Coined (tentative): `Sleutelbestand`,
  `Manier van verbinden`, `de servereigenaar`.

## NFS-exports en ID-velden (`servers.sheet.nfs*`, `servers.refusal.export*`, `servers.refusal.reservedPortRequired`, `servers.refusal.noNfsV3`, `stateRecovery.nfsPlaces.title`)

`export` (tentative loanword) over `gedeelde map`, which blurs it with the SMB share in the same form.
`bevoorrechte poort` follows Synology nl; `insecure` stays English. `Afgeleid van` over `Geraden` (sounds random).

## Vastzetten, serversleutels en ADB-instellingen (`menu.network.pinToSwitcher`/`.unpin`, `servers.pinHint.*`, `settings.servers.*`, `settings.adb.*`, `settings.section.servers`/`.adb`, `settings.summary.servers`/`.adb`, `settings.appearance.tintSmb.*`)

`Maak vast in volumekiezer` (Apple's order); `Gevonden: {path}` (tentative) dodges `op` vs `in`; `pinHint.body` and
`adb.install.intro` quote labels.

## Het telefoonpaneel via ADB (`adb.*`, `settings.behavior.adbHintDismissed.*`)

AOSP: `USB-foutopsporing`, `‘Toestaan’`. `Verbreek`, never `Werp uit` (still cabled);
`Je hebt het openen van je telefoon gestopt.` over `geannuleerd`; never name a diagnosis.

## Gedeelde mappen die niet aankoppelen (`errors.mount.*`, `errors.shareList.*`, `servers.refusal.accountNotPermitted`, `fileExplorer.network.osMountFallback.shareNotOnServer`, `fileExplorer.pane.directConnectionShareNotOnServerToast`)

`gedeelde map` in the pane, `netwerkshare` for "isn't a network share"; twins match. Not on server:
`Dit lost zichzelf niet op`, no retry.

## SMB-terugval (`fileExplorer.network.osMountFallback.*`)

`systeemeigen` (MS) to introduce, `de systeemverbinding` once SMB is clear; `Probeer direct te verbinden` echoes
`Verbind direct`.

## SMB-versleuteling vereisen (`settings.network.requireSmbEncryption.*`, `*encryptionRequired*`, `*EncryptionRequired*`)

Elsewhere quote the label plus `staat aan` (the `… staat uit` pattern), never paraphrase "is set to". Managed value
`Altijd vereist`.

## S3 (`servers.sheet.s3*`, `servers.refusal.s3*`, `*ShareLink*`, `*.coldStorage*`, `fileOperations.s3Cost.*`)

MS `bucket`, `regio`, `toegangssleutel-ID`; `deellink`; `koude opslag`; restore → `herstellen` (`terugzetten` is
put-back).

## Wijzig meerdere namen (`multiRename.title`, `commands.fileMultiRename.label`, `menu.file.multiRename`)

Over TC `Uitgebreid hernoemen` (Finder `Wijzig naam van ^0 onderdelen…`). TC field labels; `tijdstip` (`de hele tijd` =
constantly).

## Range editor (`multiRename.rangeEditor.*`)

- `multiRename.rangeEditor.*`: ordinals `#e` (CLDR nl ordinal is `other` only); from the end → `#e vanaf het einde`
  (TC), never `#e-laatste`.
- `multiRename.mediaField.*`: Spotlight's `nl.lproj/schema.strings` names, except focal length → `Brandpuntsafstand`
  (Apple's `Scherptediepte` is depth of field); song → `nummer`.

## Vertel me hierover (`aboutThis.*`, `commands.fileTellMeAbout.*`, `menu.file.tellMeAbout`, `ai.cloudConsent.aboutThis.*`)

- "Recorded (as)" → `geregistreerd (als)`: the system wrote it down, not that Cmdr checked it. AI take →
  `AI-commentaar`.
- Standard folders use Finder's names in `je map ‘…’`; `{what}`/`{kind}` stand before a colon or a non-inflecting
  participle, so no `de`/`het` agreement.

## Vergelijk op inhoud (`compare.*`, `commands.fileCompareByContent.*`, `commands.compare*`, `menu.file.compareByContent`, `settings.compare.*`, `shortcuts.scope.compareWindow`)

- Name `Vergelijk op inhoud` everywhere, titles too (DC `Vergelijken op inhoud`, imperative like `Vergelijk mappen`);
  one name, no infinitive title variant.
- change → `wijziging`, difference → `verschil` (DC `Vorige/Eerste verschil`), whitespace → `witruimte` (macOS
  TextFinder), line ending/break → `regeleinde` (macOS, MS). Option chips infinitive-last (`Witruimte negeren`); their
  commands `Zet … aan of uit` like the viewer.

## Synchroniseer mappen (`sync.*`, `commands.synchronizeFolders*`, `commands.fileSynchronizeFolders.*`, `menu.file.synchronizeFolders`, `settings.sync.*`)

- Name `Synchroniseer mappen` everywhere, title and shortcut group too (DC `Synchroniseer mappen`, macOS
  `synchroniseer`), like `Vergelijk op inhoud`. Modes are infinitive names (`Alleen vergelijken`, `Bijwerken →`,
  `Spiegelen →`, DC/GNOME `Spiegelen`); a run in prose is `de synchronisatie`. Sides: `links` / `rechts`, `linkermap`.

## Wijzig kenmerken (`fileOperations.attributes.*`, `commands.fileChangeAttributes.*`, `menu.file.changeAttributes`)

`kenmerk` (macOS, MS) over DC `attribuut`; one name, titles too, like `Synchroniseer mappen`. Undo `Zet terug`.
