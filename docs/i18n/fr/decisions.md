# fr decisions

Distilled rulings behind `terms.json`, one section per surface. Headings keep a plain apostrophe (the `decision`
pointers match them by prefix); values write the catalog's `’`. Voice and the top traps live in `style.md`.

## Réglages : sections et présentation (`settings.section.*`, `navigationAndFileOps.card.*`, `settings.summary.navigationAndFileOps`)

- Section titles are byte-identical wherever named; a cross-reference keeps the source's separator (`Réglages › IA`).
- Navigation & file ops → `Navigation et opérations` (no casual "ops"); the card keeps `Opérations sur les fichiers`.
- `mode Complet`, but `Présentation complète` (each agrees with its noun).

## Licence et visionneuse (`licensing.dialog.*`, `licensing.section.*`, `viewer.saveAs.defaultName`)

- `Active` agrees with `licence`. `viewer.saveAs.defaultName` stays `selection`: a file-name-safe literal.

## La prise en main (`onboarding.*`, `commands.cmdrOpenOnboarding.label`, `shortcuts.scope.onboarding`, `main.upgradeNudge.*`, `settings.onboarding.upgradeNudgeShown.*`, `settings.revealHandler.notProductionBuild`)

- One name on every surface, over `configuration` / `accueil`: the menu item and its window must name each other.
- The stuck banner keeps `Privacy & Security > Full Disk Access` as English literals; only `{systemSettings}` localizes.
- A switch summary reuses its description's noun (`le processus macOS`); a bare `supprimer` would read as erase. A macOS
  permission is quoted verbatim.
- `dumber` → `nettement plus bête` (deliberately blunt).

## Transferts et compteurs (`transfer.*`, `feedback.dialog.counter`, `errorReporter.dialog.counter`, `whatsNew.dialog.title`)

- Participles agree masculine with `fichier` / `dossier`; each `transfer.movedPhrase` branch stands alone.

## Raccourcis (`shortcuts.scope.*`, `shortcuts.system.*`, `shortcuts.section.*`, `downloads.shortcutRow.*`)

- Scope headings are nouns. Logging out of the Mac → `la fermeture de session` (Apple); `déconnexion` reads as a share.
- The Modified filter → `Modifiés` (the shortcuts you changed). Identical on purpose: `Global`, `OK`, `Options`,
  Spotlight, Mission Control, Spaces.

## La file d'attente des opérations (`queue.*`, `commands.queueShow.*`, `transferProgress.queue*`, `transferProgress.background*`, `transferProgress.pause`, `transferProgress.foregroundBusyToast`, `fileOperations.operationConflict.*`)

- `N’a pas pu se terminer` is masculine (the implied operation). Needs your answer → `Réponse requise`, never `attente`
  (the queued status shares the column).
- Row labels are bare verbal nouns (`Copie`, `Placement dans la corbeille`); toasts and titles reuse them; the failure
  headline makes the noun the subject, the `other` arm is bare.
- `Copie vers Backup` takes no `en cours` (it has a complement); don't "fix" it.
  `Modification de l’archive {destination}` dodges the elision. until you answer → `tant que vous n’avez pas répondu`.
- `commands.queueShow.label` is the bare window name. `queueTooltip` keeps `transfert` (it describes one); `queuedToast`
  refers back in the feminine.
- Dismiss all → `Tout ignorer`, like Skip all: fine, they never share a surface.
- Tooltip `{label} de {N} éléments vers …`: `de` keeps the noun from reading as an imperative; optional parts keep their
  leading space inside their branch. Screen-reader percent → `pour cent`.
- Empty-queue button → `En arrière-plan` (MS, DC): bare `Arrière-plan` is a wallpaper, and `Passer en arrière-plan`
  wraps the 580 px row.

## Double-clic sur l'arrière-plan du panneau (`fileExplorer.doubleClickHint.*`, `settings.behavior.doubleClickPaneNavigatesToParent.*`, `settings.behavior.doubleClickOnPaneNotificationSeen.*`, `fileExplorer.breadcrumb.navigateTooltip`)

- Pane background → `espace vide` (DC). Never again means the navigation, not the hint; `J’aime bien` (`J’aime` is too
  strong).

## Fichier trop volumineux pour le système de fichiers (`errors.write.filesTooLargeForFilesystem.*`, `errors.listing.notSupportedErrno.suggestion`)

- The overflow line follows Finder's `et ^0 de plus`, noun per branch.

## Les dialogues de copie et de suppression (`transferDialog.*`, `fileOperations.delete.trashSwitch`, `fileOperations.delete.confirmDelete`)

- "Cmdr will create it" → `Cmdr le créera lors de la copie.`, active over Thunar's `sera créé`.
- Trash switch → `Placer dans la corbeille` (Finder). From / To → `De` / `À` (TC, DC) over `Vers`; headings take no
  colon, path labels do.

## Archives, paquets et compression (`settings.archives.*`, `fileExplorer.archiveEnterMenu.*`, `errors.listing.archiveUnreadable.*`, `errors.mutation.archive*`, `fileOperations.archivePassword.*`, `commands.fileCompress.*`, `transferProgress.scanTitleCompress`, `transfer.compress.*`)

- `archive` is feminine; the password body names `L’archive {name}`, so `archive`, never `{name}`, drives the agreement.
- The OOXML row keeps bare `paquets`, broader than `Paquets d’application`.

## Presse-papiers (`fileExplorer.clipboard.*`, `settings.fileOperations.pasteClipboardAsFile.*`)

- saved as → `enregistré sous` (AppKit). The toast hangs `collé` off masculine `Contenu`, the kind in a bare
  parenthetical; don't move the participle after the kind.
- The copied-path toast stands without the path, which has its own line.

## L'historique des opérations (`operationLog.*`, `commands.logOperationLog.*`)

- It pairs with `File d’attente des opérations` in the View menu. Didn't finish → `Non terminé`, never `Échec`.
- Summaries are count-led participles in every branch; archive outcomes are feminine. Provenance identical, justified.

## Ask Cmdr (`askCmdr.*`, `settings.askCmdr.*`, `settings.advanced.logLlmCalls.*`, `commands.askCmdrToggle.*`, `suggestedOps.*`, `commands.suggestedOpsShow.*`, `errors.listing.deviceReconnecting.*`, `navigation.driveIndex.tooltipCoalesced*`)

- Tool lines: verbal noun / `A <participe> …`, no pronoun, outcomes too (`Recherche…` / `A cherché…`). Inserts take a
  type noun (`du dossier {name}`).
- `renameReview.expired` keeps the brand (`Demandez à Cmdr…`).
- rotate (through a cycle) → `permuter`; `faire pivoter` is images.
- "This can't be undone" → `Cette opération est irréversible` (Finder). reason → `raison` (`motif` is a pattern).
- `restaurer` for names, `remettre en place` for the trash.
- `suggestedOps.title` → `Suggestions de l’IA`, as `fileOperations.mkdir.aiSuggestions*`.

## IA dans le cloud et lecture des fichiers (`ai.cloudConsent.*`, `askCmdr.gate.cloudOff.body`, `settings.ai.cloudConsent.lockedHint`, `settings.askCmdr.enabled.label`, `askCmdr.tool.inspectFile.*`)

- As a verb, the switch's words conjugated (`Autorisez-la …`). "X is off" agrees with X. side panel → `panneau latéral`
  (tentative).
- The promise is about approval: `ne modifie jamais un fichier sans votre approbation`.

## Index d'images (`settings.mediaIndex.*`, `search.imageResults.networkOff`, `search.imageResults.paused`, `fileExplorer.imageIndex.*`)

- `photo` feminine. gently → `en douceur` (tentative). Internal lists mirror `settings.indexing.silencedDrives.*`.
- Per-file statuses agree with `image`. Indexing now → `Indexation en cours`, distinct from queued
  `En attente d’indexation`.
- `folder.allIndexed` carries "all" by the missing fraction, never `toutes` ("Toutes les 1 image"). Drive tooltips open
  `Sur ce disque,` (no double `sur`).
- Search by description stays apart from the card's `Recherche sémantique`.

## Index de disque (`navigation.driveIndex.*`, `settings.indexing.masterOffNote`, `settings.indexing.overriddenBadge`, `search.coverage.toast.deferredUntilSearchEnds`, `indexing.*`, `settings.indexing.enabled.label`, `settings.section.driveIndexing`)

- Windows label → `Indexation des lecteurs` (`lecteur`, plural like its prose); Windows pointers quote it.
- The master switch in prose → bare `l’indexation`; the scope marker (`pour ce disque`) carries the per-drive sense.
- `dès la fin de cette recherche` (`dès qu’elle sera terminée` could bind to `l’indexation`).
- Checking for changes → `Recherche des changements`, nominal; `analyse` is a full check.
- Stale phone: never mention disconnecting (still plugged in).
- Leaving → `{name} est en cours de déconnexion` (nominal); unplugged agrees with `disque`.

## Le dialogue d'incident (`crashReporter.dialog.*`, `settings.updates.crashReports.description`)

- `a quitté inopinément` (attested). kept running → `a continué son exécution` (AppKit); `a continué de fonctionner` is
  compatibility, `est resté ouvert` a window.
- `.keptRunning` holds no closing word; `.unknown` asserts neither. The setting's label keeps
  `Envoyer les rapports d’incident`.

## Réseau : connexion, identification et partages (`fileExplorer.network.*`, `errors.listing.authRequiredEauth.explanation`, `errors.listing.authRequiredEneedauth.explanation`, `errors.provider.*`, `errors.mount.*`, `errors.shareList.*`, `fileExplorer.pane.directConnectionShareNotOnServerToast`)

- Connected → `Connecté`, Logged in → `Identifié` (one column, two words). Participles agree with the host.
- Signing in to an app follows Apple's `Se connecter à`, never as a participle on the reader: an action or the session.
- macOS fallback: `la connexion réseau SMB native de macOS` (MS); "for most connections" → `dans la plupart des cas` (no
  fourth `connexion`).
- Share not on the server: nothing temporary (retrying can't help). The toast's `qui` binds to `ce partage`.
- require → `exiger` (macOS); in prose `l’option « … » est activée dans Cmdr`.

## Transferts à l'arrêt et déplacements incomplets (`transferProgress.stall*`, `transferProgress.close`, `errors.write.deviceDisconnected.*`, `errors.write.moveNotConfirmed.*`, `errors.write.sourceNotRemoved.*`, `errors.write.permissionDenied.*`, `errors.write.deletePending.message`, `fileOperations.leftovers.*`)

- Close → `Fermer` (the transfer keeps running), distinct from `Annuler` / `Ignorer`. `stallInFlight` pulls "may already
  be partly written" into the branches.
- Drive pulled: the reassurance stays last. X of Y: `{done} sur # fichiers`, the noun on the total's plural
  (`{done} fichiers sur …` gives "1 fichiers").
- Unconfirmed move is no failure: `Impossible de confirmer le déplacement`, never `Déplacement impossible`;
  `… et a donc laissé vos originaux là où ils étaient` (an `il` would bind to `{volumeName}`).
- Original kept: `le dossier qui le contient` (no pronoun agreeing with the item).
- Leftovers: never suggest deleting them (maybe the only copy). unfinished → `incomplet`, `interrompu` for interrupted;
  `issus d’un déplacement` (tentative; `d’un` reads as ownership); Cmdr the subject.

## La visionneuse récupère d'abord le fichier (`viewer.pull.*`, `viewer.error.stoppedResponding`)

- `{doneText} sur {totalText}` (Finder); so far → `pour l’instant` (`reçus` would agree with an unknown unit).

## La barrière de sortie (`main.quit.*`)

- Concessive `alors que` over `pendant que`. "stays done" → `Tout ce qui est déjà terminé le reste.` (true for deletes
  too).
- Countdown `Cmdr quitte dans …` (`se ferme` collides with `fermeture`). `Continuer à travailler` (bare `Annuler`
  cancels the operations, bare `Continuer` is macOS's go-ahead).

## Statistiques d'usage (`settings.analytics.enabled.*`, `settings.updates.emailPrivacyNote`, `onboarding.stepBeta.analyticsLede`, `onboarding.stepBeta.analyticsTitle`)

- `relié à` `un identifiant aléatoire`, over `anonymes` (false) and `pseudonyme` (jargon); `identifiant` over MS
  `identificateur`.

## Retour en arrière (`transferProgress.rollback*`, `transferProgress.conflictRollback`, `transferProgress.titleRollingBack`, `operationLog.rollback.*`, `operationLog.tree.rollupRolledBack`, `operationLog.dialog.rollBack`, `operationLog.dialog.rollBackRest`, `commands.logOperationLog.description`, `settings.operationLog.intro`, `fileOperations.rollbackConfirm.*`, `fileOperations.cancelRollback.*`, `queue.row.reversalInFolder`)

- A rollback DELETES what the operation wrote, so `restaurer` promises the opposite; `annul-` collides with Cancel and
  `Annulé`. Always with `en`: `retour arrière` is Backspace and a rewind.
- Both `rollBackRest` keys identical. `dans {folder}`, or the folder seems deleted.
- Confirm: carries on → `continuera` (`reprendre` is resume); `Arrêter et …`, never `Annuler`. Undoing a move deletes
  nothing: `remettre en place`.
- Interrupted: `reason.*` reuse `askCmdr.renameUndo.skipReason.*`; `élément` in both. Totality → `tout`, count after a
  colon. `Retour en arrière arrêté après …` (`Cmdr s’est arrêté` is quitting); `ce qui n’a pas bougé` (`en place` is put
  back). Retry `la prochaine fois qu’il se connectera à cet endroit`.

## Renommage et création (`fileExplorer.rename.*`, `fileOperations.newEntry.stillCreating`, `fileExplorer.clipboard.stillPasting`, `fileOperations.validation.nameNotUsable`, `errors.mutation.*`, `errors.volume.*`)

- "and so did “{name}”" → `ainsi que « {name} » : {reason}` (Finder's "X et N autres"), the name by the colon.
- Slow volume: `<Nom verbal> de « X » toujours en cours.`, never `il` / `elle` for X. `nameNotUsable` takes no period
  (it fills `{reason}`).
- SIP in Finder's `en raison de …`. Out of / between archives → `sortir` / `faire passer` (`Déplacer` is the command
  named next).
- `Ce mot de passe n’est pas le bon.` (tentative; softer than macOS `incorrect`). `errors.mutation.timedOut` is no
  failure; `errors.volume.deviceSessionReset` is no unplug.

## Corbeille (`errors.mutation.trashNotSupported`, `errors.mutation.trashRefused`, `fileOperations.trash.*`, `commands.*Trash.*`, `menu.edit.undoTrash`, `errors.write.trashRefused.*`, `errors.write.*.title.trash`, `fileOperations.delete.cloudOnline*`)

- `macOS a refusé de placer…` (`a refusé` for "wouldn't").
- Undo → `Annuler le placement dans la corbeille` (Finder). Put back → `remettre en place` (Finder). `de retour` is
  invariable; the partial result agrees via `{skipped}`.
- The five titles share one string. A bare `# éléments` per branch, ❌ `# des éléments` (reads as a subset). Never
  suggest retrying (a permission refusal repeats); `suggestion.other` names `Détails techniques`; the badge quote is
  `onboarding.fdaBadge.label` verbatim.
- Online-only: `en ligne uniquement` (Finder, tentative). Keep all four facts: trashing would download first, so only
  deleting it all is offered, leaving NO copy in the trash (don't soften), plus the ways out. available offline →
  `disponibles hors connexion`.

## Éjection et déconnexion refusées (`errors.eject.*`)

- Each value follows `Impossible d’éjecter {volumeName} :`: capitalized, never a second `Impossible de …`.
- Cmdr drops a device → `déconnecter`; leaving a server → `se déconnecter`. A second `il` would bind to `cet appareil`.
  `timedOut` is no failure.
- Who holds it: a disk, share, or phone, so `y` (never `ce disque`) and `puis réessayez` (never `éjectez-le à nouveau`).
  `{app}` is a bare subject; no pronoun for an insert; never `Nous`. `d’autres apps` lowercase, no period
  (`Intl.ListFormat` joins); `envoyez un rapport`, never `un retour`.

## Compléter un rapport déjà envoyé (`errorReporter.amend*`)

- `Ajouter à…` (Apple's `Ajouter à X`) over `Compléter`. `Ce qui a été envoyé` mirrors `Ce qui va être envoyé`.

## Sélection (`selection.*`, `menu.select.*`, `commands.selectionSelectSameKind.*`, `menu.context.selection`)

- `Sélectionner` / `Désélectionner` (Finder, TC, DC); every surface names the window alike. Tooltips start with the
  button text. The two `Recent selections` keys stay identical.
- kind → `Type` (Finder). `…fichiers d’extension *.{extension}` (TC, DC), so nothing agrees with the mask.

## Un mot anglais, un mot français (`commands.fileView.label`, `menu.file.view`, `fileExplorer.functionKeyBar.viewLabel`, `fileExplorer.summary.dirNoun`, `settings.control.resetToDefault`, `settings.advanced.resetAll`, `fileOperations.scanPhase.fromLabel`, `settings.appearance.language.opt.system`, `settings.appearance.dateTimeFormat.opt.system`, `indexing.scan.counters`, `commands.viewFullMode.label`, `commands.viewBriefMode.label`, `commands.fileDuplicate.*`, `fileExplorer.columns.sortByRelevance`)

- Deliberate splits, don't unify: Back → `Précédent` (Go menu) / `Retour` (buttons); Edit → `Édition` / `Modifier`;
  Unknown agrees; App → `App` (a color source) / `Application` (a scope); Running → `En cours d’exécution` (a process) /
  `En cours` (a task); Canceled → `Opération annulée` (a title) / `Annulé` (a status); `Rechercher` / `Recherche`; Put
  back → `restauré` (names) / `remis en place` (places).
- Send feedback: title `un retour`, button `le retour`.
- System default → `Par défaut du système`, never `Réglages Système`.

## Apps externes (`settings.behavior.openTerminalHereApp.*`, `navigationAndFileOps.card.terminal`, `settings.behavior.textEditorApp.*`, `navigationAndFileOps.card.textEditor`, `fileExplorer.edit.appMissing`, `fileExplorer.edit.launchRefused`, `menu.context.openWithLoading`, `menu.context.shareLoading`, `menu.context.shareNone`)

- `Modifier les fichiers avec` continues into the menu; `avec` / `dans` take any app name bare. Option and button labels
  copy their twins verbatim.

## Menus natifs (`menu.*`, `licensing.windowTitle.*`, `main.instanceLock.*`)

- Beyond `style.md`'s list: text zoom stays `Zoom`. Select menu → `Sélectionner` (Linux; Finder has none).
- changelog stays apart from Help > `Nouveautés`; tabs follow Safari (`Épingler l’onglet`). Server row edit =
  `commands.serversEdit.label`.
- Identical on purpose: `menu.app.services`, `menu.sort.extension`, `menu.view.zoom`, `menu.tag.orange`,
  `menu.tag.rowLabel`, `menu.view.askCmdr`.

## Les noms de sous-fenêtres viennent du Mac de la personne (`errors.git.*`, `errors.provider.*`)

- The `{system_settings}`-style tokens become the Mac's own names: a plain `dans` before them, never elision or
  agreement. Untokenized names are macOS text.

## macOS et WebKit trop anciens (`main.oldWebkit.*`, `main.oldMacos.*`)

- supports → `prend en charge` over `supporte`; never contract French. The last sentence is David in the first person.

## Les serveurs : la table et le panneau (`servers.hub.*`, `servers.paneState.*`, `servers.refusal.*`, `servers.pinHint.*`, `settings.servers.*`, `settings.section.servers`, `commands.servers*`, `navigation.groupNetwork`, `navigation.forget*`, `navigation.disconnect*`, `menu.network.*`, `shortcuts.scope.servers`, `shortcuts.scope.places`, `settings.appearance.tintSmb.*`)

- Places → `Emplacements` (Finder), broader than `Partages`. Type is Finder's Kind.
- States: `Enregistré` (never `Inactif` / `Hors ligne`: verdicts); `En attente de votre vérification de la clé`
  (`examiner` is looking at a key).
- `Épingler au sélecteur` shortens `sélecteur de volume` where English says "switcher"; `pinHint.body` quotes it.
  Trusted <date> agrees with `clé`. Host key → `la clé du serveur {host}` (`de` would elide; tentative).
- Confirm titles repeat the menu labels; forget confirmations name the object. `Se déconnecter de {name}` contains the
  visible label (never Finder's `Déconnecter`). The disabled tooltip copies `ejectBusyTooltip`; `(occupé)` is menus
  only.
- Toasts after an insert take a colon or a verb, never an agreeing participle (`Serveur oublié : {hostName}`); a missing
  password is a fact, no apology.
- `en tant que « {username} »` (no `qu’` elision); `S’identifier en tant que…` over Finder's `Se connecter comme…`;
  `Utiliser l’accès invité` (tentative).
- "signs in with a key" → `Ce serveur vous identifie par une clé…` (the server proves itself). enter → `saisir`
  (Finder), never `taper`.
- `{seconds}` / `{minutes}` only select; `{secondsText}` shows; the values are bare fragments of `retryKeepsTrying`.

## Les serveurs : la feuille (`servers.sheet.*`, `servers.hostKey.*`, `goToPath.dialog.opensServer`, `goToPath.dialog.addsServer`, `commands.serversConnect.label`)

- passphrase → `phrase secrète`. remote → `distant`, postposed.
- Sheet titles are infinitives. Username and password spelled out over the ambiguous `identifiants`.
  `Cmdr ne se connectera pas à {name}` (permanent).
- `Ajouter quand même` (Apple's `Enregistrer quand même`). Go-to-path previews are third person.
- Locked identity: "name this server" → `identifient ce serveur` (the sheet has its own `Nom`).
- start folder → `dossier initial` (tentative).

## Le stockage S3 (`servers.sheet.s3*`, `servers.sheet.accessKeyId`, `servers.sheet.secretAccessKey`, `*.coldStorage*`)

- bucket → `compartiment` (AWS FR console, MS); cold storage → `stockage froid`.

## Les serveurs NFS (`servers.sheet.nfs*`, `servers.sheet.identityLockedNfs`, `servers.refusal.export*`, `servers.refusal.reservedPortRequired`, `servers.refusal.noNfsV3`, `stateRecovery.nfsPlaces.*`)

- export → `partage` (tentative): Synology and QNAP say `dossier partagé`, and `export` reads as `exportation`. Never
  `ses partages` after `{host}`.
- The `insecure` switch quotes Synology DSM FR. "Guessed" → `Déduits` (agrees with the IDs).

## Le Dock, le Finder et Aller au dossier (`menu.dock.*`, `main.dockPinNudge.*`, `settings.behavior.dockPinNudgeOfferedAt.*`, `main.revealNudge.*`, `main.revealActivation.*`, `settings.behavior.reveal*`, `menu.go.goToPath`, `goToPath.dialog.*`, `commands.navGoToPath.label`)

- keep in the Dock / unpin → `garder dans le Dock` / `supprimer du Dock` (Dock.app's menu) over `épingler`.
  `addedButDockDidNotRestart` never says the add failed.
- `Aller au dossier` (Finder); the Go button → `Aller` (Finder `FR24`). `{name} ({parent})` identical, justified.
- `« Afficher dans le Finder »` quoted as the settings card; the first-time notice explains, never apologizes.

## Le menu des favoris (`navigation.favorites*`, `menu.go.showFavorites`, `commands.favorites*`, `shortcuts.scope.favoritesMenu`)

- `favori` (Finder), never `signet`. Number vs digit: `ce numéro` / `un chiffre`.
- Can't add here: no protocol names, the reader can't tell which.

## La pastille « accès complet au disque » (`onboarding.fdaBadge.*`)

- `Pas d’accès complet au disque` (calmer than `Aucun accès`; = `onboarding.stepAi.bannerTitle.denied`). The tooltip has
  no `obligé` agreeing with the reader.

## Le téléphone Android (`adb.*`, `settings.adb.*`, `settings.section.adb`, `settings.behavior.adbHintDismissed.*`)

- `activez son écran` (Android, not `réveiller`); button names unquoted, like the English. Phone first: no double `sur`.
- `Cmdr a perdu la connexion…` (`perdre` is suffered, `interrompre` chosen). `Comment faire` (bare `Comment` dangles).
  `Regardez votre téléphone` (tentative). Never a daemon or protocol.
- Settings: `Trouvé : {path}` (Apple's `<mot> : %@`); `Android (ADB)` identical, justified.

## Les noms « sosies » (`transferProgress.lookAlikeHint`, `errors.listing.ambiguousName.*`, `errors.volume.ambiguousName`)

- `majuscules et minuscules` over `casse` and `Unicode`. `l’élément voulu` (a pronoun would bind to the plural).

## Échap et le plein écran (`main.escapeFullScreenHint.*`, `settings.advanced.exitFullScreenOnEscape*`)

- `Quitter le mode plein écran avec Échap` (Finder), identical in notice and setting. `la touche Échap` at first mention
  (MS).

## Parlez-moi de ceci (`aboutThis.*`, `commands.fileTellMeAbout.*`, `ai.cloudConsent.aboutThis.*`, `askCmdr.tool.aboutItem.*`)

- AI take → `commentaire de l’IA` (❌ `avis`, `verdict`: never a judgment).
- "Recorded" → `noter`, record → `trace`: a claim, never `enregistré`. `{what}` and `{kind}` have unknown gender, so
  headlines and kind rows use nouns, never a participle.
- `{app}` takes a type noun (`données de l’app {app}`): `de` would elide. Startup-disk root → `dossier racine` (so
  `créé` agrees). Ticket → `ticket de notarisation` (tentative). Reasons list after a colon, since `En raison de` would
  elide.

### Synchroniser les dossiers (`sync.*`, `commands.synchronizeFolders*`, `commands.fileSynchronizeFolders.*`, `settings.sync.*`)

- Name `Synchroniser les dossiers` (Double Commander's `Syn&chroniser les dossiers`). Sides → `à gauche` / `à droite`,
  `{side}` selects `de gauche` / `de droite` after `le dossier`. A row's copy direction → `direction` (`sens` reads as
  meaning in `n’a pas de sens`). Modes `Comparer seulement`, `Dans les deux sens`, `Mettre à jour →`, `Miroir →`.
- S3 upload times → `celles du chargement` (Finder's badge). Glob `!*.tmp` keeps its bare `!` (mechanics exempts `!*`).

## Thèmes (`settings.theme.*`, `commands.viewReloadTheme.*`)

- `thème` names the color theme; the light/dark row → `Mode clair ou sombre` (`Mode de thème` reads as a theme's
  setting, `Apparence` is its section). Problem lines say `<code>{key}</code> attend …` for "takes"; last good theme →
  `votre dernier thème valide`.

## Arrière-plan et activité de l’IA (`main.backgroundClose.*`, `menu.tray.*`, `settings.behavior.keepRunningInBackground.*`, `settings.behavior.openAtLogin.*`, `activity.*`)

- Icon home per OS: `barre des menus` (macOS), `zone de notification` (MS TBX), `barre d’état système` (KDE
  kcm_keyboard; GNOME has none). keeps running → `reste actif`; open at login → `Lancer … à l’ouverture de session`.
- Status pills agree with la suggestion (`Interrompue`); subjectless titles take `A <participe>` (as Ask Cmdr's tools),
  person-or-Cmdr ones a noun + participle (`Serveur MCP activé`).
