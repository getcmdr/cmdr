# es decisions

Distilled rulings behind `terms.json` and what defends them against a well-meant "fix". Voice and grammar: `style.md`;
open questions: `review-queue.md`.

## Rulings that have no concept of their own

Small, local, binding (tentative unless sourced).

- **Settings sections**: Apariencia (better title than macOS's Aspecto), Vigilancia del sistema de archivos, Navegación
  y operaciones de archivos.
- **Unsourced option labels**: Inteligente / Dinámico / Contenido / En disco / Arcoíris / Marchitamiento; Western
  (encoding) → Occidental; Detectada/Detectado agrees with its noun.
- **Tight abbreviations**: relative time `hace {count} min/h/d/sem/mes/a`; time left `s` / `min`.
- **Shortcuts**: en la app; registrar a hotkey; Atajos de teclado.
- **Licensing**: perpetua; válida hasta el / caducó el; suscripción; renovar.
- **Viewer**: word-wrap badge `ajuste`; reindexar / Reindexando….
- **Onboarding**: A favor: / En contra:; incidencias (GitHub issues, MS); hacer un fork; reservar una llamada.
- **Search**: comodín; carpetas aburridas (playful on purpose).
- **Misc**: vacío (AppKit); por ADB / por USB in a label, `a través de un cable USB` for the cable; implementación
  (Azure deployment, MS); OK → Aceptar; identificador (file handle); enlace físico; a toggle in a description is the
  action (activar / desactivar), never a noun.
- **Verbatim**: git, worktree, repo (los repos), blob, commit, clone, byte(s), FAT32, exFAT, daemon, udev, ptpcamerad,
  Terminal, Ctrl+C, PTP.

## `worktree` (`errors.git.*`, `fileExplorer.git.size.linkedWorktrees`)

git's linked checkout stays `worktree` (masculine); generic "working tree" is prose: `árbol de trabajo`.

## Transfer toasts (`transfer.*`)

Counted toasts are whole-clause plurals (`Se ha movido 1 archivo`), compress included.

## `Carpeta superior` (`commands.navParent.label`, `menu.go.parentFolder`, `settings.behavior.doubleClickPane*`, `fileExplorer.doubleClickHint.*`)

Finder's `carpeta contenedora` is "Enclosing Folder"; DC uses `carpeta superior` for this feature. Menu = palette. Pane
background → `fondo del panel` (≠ `espacio vacío`).

## Preajustes (`settings.appearance.*`)

preset → `preajuste` (DC). Bare Back → `Atrás`; "Back to X" → `Volver a los preajustes`.

## FAT32 (`errors.write.*`, `errors.listing.notSupportedErrno.suggestion`)

"formatted as X" → `tiene formato X` (macOS's noun, no agreeing `formateada`); "{name} is {size}" →
`{name} ocupa {size}`.

## Copiar y eliminar (`fileOperations.transferDialog.operationAria`, `fileOperations.transferDialog.targetWillBeCreated*`, `fileOperations.transferProgress.stageScanning`)

`Cmdr la creará durante la copia` (`la` = carpeta; the op nouns). Scanning… → `Analizando…`.

## Archivos comprimidos (`settings.archives.*`, `fileOperations.delete.archiveWarning*`, `queue.row.label`)

- encrypted → `cifrado` (RAE, current macOS; ❌ the pile's `Encriptado`).
- extract → `extraer` (tar isn't compressed, ❌ `descomprimir`).
- for good → `para siempre`, warmer than `permanentemente`; the two warning halves concatenate.

## Pegar como archivo (`fileExplorer.clipboard.pastedAsFile`, `settings.fileOperations.pasteClipboardAsFile.*`)

The ICU select supplies article + noun (`la imagen` / `el PDF`); impersonal `Se ha pegado`.

## Comprimir y su contraseña (`fileOperations.archivePassword.*`, `commands.fileCompress.label`, `settings.archives.compressionLevel.*`)

The Compress name field says plain `archivo` (the zip is a file).

## El registro de operaciones (`operationLog.*`, `commands.logOperationLog.*`)

Badges match `queue.row.status`. "Didn't finish" → `No se completó` (❌ `Falló`). Initiators take no gendered noun.

## Ask Cmdr (`askCmdr.*`, `settings.askCmdr.*`, `settings.advanced.logLlmCalls.*`, `commands.askCmdrToggle.*`)

`chat` / `chats` (RAE loan). usage → `uso` (❌ MS `utilización`). token stays (MS's hits are security tokens). A bare
`Preparó…` reads as a third-person subject.

## Las líneas de herramienta (`askCmdr.tool.*`, `askCmdr.toolGroup.*`, `askCmdr.turnStats.*`)

Done and tried lines are all `Se ha …` / `Se ha intentado …`. Outcomes dodge agreement with an unknown count or noun
(`sin resultados`, `pendientes de revisar`). tool call → `consulta`; a stopped answer → `Detenida`.

## Fotos en unidades de red (`settings.mediaIndex.networkVolumes.*`, `search.imageResults.networkOff`/`.paused`)

Status and help lines say `foto`; feature and label names keep `imagen` (as English). photo archive →
`colección de fotos`, dodging both `archivo` senses.

## Revisar los cambios de nombre (`askCmdr.renameReview.*`, `askCmdr.tool.imageFacts.*`, `askCmdr.tool.searchPhotos.*`, `askCmdr.tool.proposeRenamePlan.*`)

`Nombre actual` / `Nombre nuevo` stay parallel (as `suggestedOps.columnNewName`). `Permitir todos` agrees with
`los cambios de nombre`.

## La indexación de imágenes (`fileExplorer.imageIndex.*`, `settings.mediaIndex.scope.*`, `settings.mediaIndex.chosenFolders.*`, `settings.mediaIndex.showFileStatusIcons.*`, `settings.mediaIndex.progressSummary.title`)

- `pasada` (an indexing pass) ≠ `análisis` (the full drive scan).
- "still searchable" → `se puede seguir buscando` (❌ `buscable`).
- `indexada(s)`, `está` / `están` go inside the plural arms; `one` drops "All".

## La búsqueda por descripción (`settings.mediaIndex.cards.*`, `settings.mediaIndex.semanticSearch.label`, `settings.mediaIndex.clip.*`)

`Apple silicon` verbatim (Apple es). `Eliminar modelo (liberar {size})` parallels `Descargar modelo (…)`.

## El interruptor de papelera y Desde / Hacia (`fileOperations.delete.trashSwitch`/`.confirmDelete`, `fileOperations.transferDialog.*GroupTitle`)

`Mover a la papelera`: one move verb. From / To → `Desde` / `Hacia` (DC); a bare `A` reads as a stray letter.

## La indexación de unidades apagada (`fileExplorer.navigation.driveIndex.*IndexingOff*`, `settings.indexing.masterOffNote`/`.overriddenBadge`)

- Path quotes the sidebar: `Indexación > Indexación de unidades`; ❌ `indización`.
- "picks up where it left off" → `continuará donde lo dejó` (❌ `seguirá`, "stay put").
- `overriddenBadge` → `Desactivado con la indexación` (masculine like the off labels).

## Índice de unidades: comprobación de cambios (`indexing.step.*`, `fileExplorer.navigation.driveIndex.tooltipCoalescedCheckRunning`)

`Comprobación de cambios`, a noun phrase beside `Primer análisis completo`.

## Transferencia atascada (`fileOperations.transferProgress.stall*`, `fileOperations.transferProgress.close`)

`Esperando a que X responda` (Finder), ❌ the calque `esperando por`. `stallInFlight` bakes the whole sentence into the
arms.

## Ruta copiada (`fileExplorer.clipboard.copiedPath`)

The path follows: `Ruta copiada, ya está en el portapapeles:` (no possessive).

## Cola de operaciones (`queue.*`, `commands.queueShow.*`, `fileOperations.transferProgress.queue*`, `fileOperations.transferProgress.backgroundedToast`)

It lists deletes and renames too, and pairs with `Registro de operaciones`. `queueShow.label` is the bare title.
Feminine: a swap redoes every `esta`. `transferencia` still names a copy or move.

## El chip y el aviso de operación sin terminar (`queue.chip.*`, `queue.failureToast.*`, `queue.row.dismiss*`, `queue.toolbar.dismissAll`)

- `Descartar todo` parallels `Pausar todo`; `Quitar` edits a list the user built.
- "Couldn't finish <action>" → `No se ha podido completar` + op noun, the row status verbatim; ❌ `terminar de copiar`.
- "to {destination}" → ` a {destination}` (Nautilus; Finder's `en` reads locative after `Moviendo`). ❌
  `a la carpeta {destination}`: it can be a root or share. Optional clauses keep their leading space inside the branch.

## El botón con la cola vacía (`fileOperations.transferProgress.background*`, `fileOperations.operationConflict.context`/`.pausedNote`)

`En segundo plano`: ❌ bare `Segundo plano` (the colour pair in DC and MS), ❌ `Pasar a segundo plano` (too long).
Rewrite `backgroundAria` with it.

## La salida con operaciones en curso (`main.quit.*`)

`en curso` in prose, `En ejecución` the badge. `Seguir trabajando` (❌ `Cancelar`: reads as cancelling the operations).
`se interrumpe donde esté` (❌ `se detiene`). `al reiniciar el Mac`, so it can't mean restarting Cmdr.

## Usage stats: un identificador aleatorio (`settings.analytics.enabled.*`, `settings.updates.emailPrivacyNote`, `onboarding.stepBeta.analytics*`)

A stable random id: ❌ `anónimas`, ❌ jargon `seudónimo`. tied to → `vincularse a`.

## Filas a la espera de respuesta y la confirmación de reversión (`queue.row.statusAwaitingAnswer`/`.awaitingAnswerTooltip`, `fileOperations.rollbackConfirm.*`, `fileOperations.transferProgress.foregroundBusyToast`/`.rollbackTooltip`)

"carries on" → `continuará` (❌ `se reanudará`, the Reanudar button). "Keep them" → `Conservar los archivos` (a clitic
would point at the replaced files).

## Renombrados que no cambiaron (`fileExplorer.rename.chainKeptOriginalName*`, `fileOperations.validation.nameNotUsable`)

`mantener`, ❌ `conservar` (a choice). `nameNotUsable` takes no full stop: it composes into `chainKeptOriginalName`.

## Operaciones sugeridas (`suggestedOps.*`, `commands.suggestedOpsShow.*`)

approve → `Aprobar` (❌ `Aceptar`). Title → `Sugerencias de IA`. `hoy, {time}` (❌ `a las`: 1:00 is `a la`).

## Duplicar (`commands.fileDuplicate.*`)

`Duplicar` (Finder); the description keeps `archivos` (❌ Finder's `ítems`).

## Menús nativos (`menu.*`, `licensing.windowTitle.*`, `main.instanceLock.*`)

Finder decides, Safari for tabs, MS for the rest.

- zoom → `Aumentar el zoom` / `Reducir el zoom` in menu AND palette (Safari's `Ampliar` needs a Zoom submenu).
- changelog stays apart from Help > `Novedades`.
- Tag row → `Añadir “{color}”` / `Quitar “{color}”`: Finder's `Eliminar` would delete nothing.
- `menu.network.open` / `.edit` equal their palette twins byte for byte.

## El aviso de la conexión que macOS presta (`fileExplorer.network.osMountFallback.*`)

`la conexión del sistema` when macOS isn't named. require → `requerir` (macOS), the label quoted in prose after
`Cmdr tiene activado`; `El proveedor {provider}` keeps `ocupado` off the brand.

## Avisos de una línea de renombrar / crear (`errors.mutation.*`, `errors.volume.*`)

Quote the long sibling (`errors.listing.*` / `errors.write.*`) word for word.

- root (of a volume) → `carpeta raíz`, ❌ `carpeta superior`.
- `timedOut` isn't a failure; `deviceSessionReset` isn't a disconnect.
- "Move it instead" → `Usa Mover.` (F6). ❌ formal `a petición tuya`.
- `trashRefused` → `macOS no permitió …` (❌ `rechazó mover`, `no quiso`).

## El diálogo de fallos (`crashReporter.dialog.body.*`, `settings.updates.crashReports.description`)

Only `.ended` may say Cmdr closed. The settings text reuses these pieces in the present (`un informe`, no `de fallos`);
its LABEL stays `Enviar informes de fallos`.

## Expulsar y desconectar (`errors.eject.*`)

Each follows `No se ha podido expulsar {volumeName}: …`. The ejected drive is `disco` (Finder's eject corpus).

- "Unplug it" → `Desconecta el cable` (`Desconéctalo` echoes the command that just didn't work).
- `timedOut` / `volumeNotFound` / `unexpected` copy `errors.mutation.*`.
- `…que tengas abiertos`: the `tener` relative avoids a stranded participle.

## El aviso de la papelera (`fileOperations.trash.*`, `commands.fileGoToTrash.*`)

put back → `devolver … a su sitio`: Finder's `Sacar de la papelera` fits only a menu; `restaurar` is for names.

## Añadir a un informe ya enviado (`errorReporter.amend*`, `errorReporter.autoSentToast.viewOrAddNotes`)

`Ya no se pueden añadir notas a ese informe` (no culprit). "What was sent" is the past of
`errorReporter.dialog.detailsToggle`.

## Seleccionar / deseleccionar (`selection.*`)

deselect → `Deseleccionar` (TC, DC; macOS has no verb, MS's is too long). Every surface names the dialog identically;
popovers copy `queryUi.recent.*`.

## El nombre accesible contiene la etiqueta (`queryUi.scope.toggle.caseSensitiveAria`, `viewer.search.caseSensitive`, `queryUi.recent.caseSensitive`)

The full macOS form; the aria wraps it (`… al buscar`).

## Una palabra inglesa, una española (`commands.helpSendErrorReport.label`, `menu.help.sendErrorReport`, `menu.zoom.in`/`.out`, `commands.handler.zoomResetHintMenu`, `menu.context.toggleSelection`, `fileExplorer.columns.modified`)

`zoomResetHintMenu` points at `Visualización`. Toggle → `Activar o desactivar …`. `Modified` → `Modificación` in all six
keys. Short commands drop the article.

### Fronteras deliberadas (no unificar)

Held in the term-consistency allowlist: `Ambos` / `Ambas`; `Operación cancelada` (pane title) / `Cancelado` (status);
`Edición` / `Visualización` menus vs `Editar` / `Ver` actions; `Modificación` (date) / `Modificados` (shortcuts);
`Buscar` / `Búsqueda`; `restaurar` names / `devolver a su sitio` places. `Connected` / `Connected!` differ in English;
`i18n-terms` groups them because `¡` / `¿` survive its normalizer.

## Palabras que se separaron (`menu.go.parentFolder`, `licensing.dialog.typeCommercial*`, `errors.mutation.cantRenameVolumeRoot`, `askCmdr.renameUndo.applied`, `indexing.scan.counters`, `errors.write.trashNotSupported.suggestion`, `fileExplorer.renameConflict.overwriteTrash`, `settings.mediaIndex.clip.comingSoon`)

`por omisión` with no exceptions (macOS es: zero `predeterminado`). `cambiar el nombre` belongs to the noun only. The
F-key bar keeps `Permanente`.

## Paneles del Mac de quien usa Cmdr (`errors.git.*`, `errors.provider.*`)

`{system_settings}` and siblings come from the user's Mac: a preposition may precede them, an article or contraction may
not. The iCloud keys open `Abre {system_settings}, …` to avoid `en … en …`.

## `Restaurar` el nombre anterior (`askCmdr.renameUndo.undone`/`.partial`)

The verb agrees with the names, in every branch.

## Terminar la reversión (`operationLog.dialog.rollBackRest`, `operationLog.rollback.partiallyRolledBackNotice`, `fileOperations.rollbackConfirm.titleRest`/`.rollBackRest`, `queue.row.reversalInFolder`)

`Revertir el resto` everywhere. `en “{folder}”` quoted.

## El aviso de una reversión que no lo pudo todo (`fileOperations.cancelRollback.*`, `rollbackConfirm.body`)

Cmdr did the careful thing: no apology, no alarm.

- Reasons copy `askCmdr.renameUndo.skipReason.*`; the two `folderNotEmpty` keys match their twins word for word.
- `todos los {countText} elementos` separates `done*` from `some*`; lose it and the partial notice promises a clean
  destination.
- Rolling back a copy `elimina`, a move `devuelve … a su sitio`.
- `stagedLeftover.*` retries `la próxima vez que se conecte a ese sitio`, never a time; `es-419` forks only the tense
  and `lugar`.

## Avisos de macOS y WebKit antiguos (`main.oldWebkit.*`, `main.oldMacos.*`)

supported → `compatible` (❌ `soportado`); best effort → `hace lo que puede`.

## Mirar dentro de un archivo (`askCmdr.tool.inspectFile.*`, `ai.cloudConsent.askCmdr.item.contents`, `ai.cloudConsent.askCmdr.contentsRule`, `askCmdr.empty.hint`, `settings.askCmdr.intro`)

`Mirando dentro de los archivos` (`contenido` promises more). `la lista de archivos que contiene un archivo comprimido`
breaks up the `archivo` echo. The guarantee: `nunca cambia un archivo sin tu aprobación` (Ask Cmdr isn't read-only).

## Los textos del botón Revertir (`fileOperations.transferProgress.rollbackTooltipStopAndMoveBack`, `.rollbackAlreadyLandedTooltip`)

Moved files go back to their place: undoing a move deletes nothing.

## “Abrir terminal aquí” (`settings.behavior.openTerminalHereApp.*`, `settings.navigationAndFileOps.card.terminal`)

`terminal` and Apple's `Terminal` are one loan; built on Apple's `Abrir en Terminal`, identical in menu and palette.

## Columnas y filas sueltas (`fileExplorer.columns.sortByRelevance`, `settings.archives.ooxml.*`, `settings.appearance.showFunctionKeyBar.label`, `commands.queueMoveEarlier/Later.label`, `queue.reorder.*`)

- The OOXML row covers Office documents AND app packages: bare `paquetes`, broader than the `Paquetes de apps` card.
- `Adelantar` / `Retrasar en la cola` (❌ `Subir` / `Bajar`): it's about starting sooner.

## Servidores (`servers.*`, `fileExplorer.driveStatus.*`/`disconnect*`/`forget*`/`server*Toast`/`pinRefusedToast`/`networkVolume`, `commands.servers*`, `shortcuts.scope.servers`/`places`, `goToPath.dialog.opensServer`/`addsServer`, `menu.network.pinToSwitcher`/`unpin`, `settings.section.servers`/`adb`, `settings.summary.servers`/`adb`, `settings.servers.*`, `settings.adb.*`, `settings.appearance.tintSmb.*`)

- **Servers**: `Servidores` names the row, `Red` only the group. Places → `Ubicaciones` (Finder; it covers buckets).
  `Último uso` (❌ `Última conexión`). discovery → `detección` (❌ `descubrimiento`, a finding).
- **Pin**: `fijar` / `desfijar` (❌ Safari's `anclar`; move all five together). Trusted → `de confianza` (❌ `fiable`, a
  certificate verdict).
- **Keys**: SSH key → `clave` (❌ `llave`: passkeys, `llavero`); fingerprint → `huella digital` (❌ bare `huella`, Touch
  ID); compromised → `comprometida` (❌ `filtrada`, a concrete leak). `Trust and connect` names what. Owner →
  `quien posee el servidor`; no MITM jargon.
- **Forget**: confirmations name the type first (`¿Olvidar el recurso compartido {name}?`) so `lo` / `montado` agree.
- **Account**: `Sin conexión con {name}`: no participle on `{name}`. `hub.status.notConnected` → `No conectado` (❌
  `Sin conexión`: a lost link).
- **Sheet**: titles infinitive. Locked identity → `son los que identifican este servidor` (the sheet has a `Nombre`
  field).
- **Folders**: start folder → `Carpeta inicial` (❌ `carpeta de inicio`, home). Naming `la carpeta` makes `Déjalo vacío`
  read "empty the folder".
- **Pane**: retry durations are bare pieces of `retryKeepsTrying`. `Cmdr no se conectará a {name}` (❌
  `dejó de conectarse`, an interrupted attempt).
- **ADB settings**: `Cmdr detecta los teléfonos en cuanto los conectas` (❌ `Buscando teléfonos`).
- **S3**: `el bucket` (AWS es; ❌ MS `cubo`); cold storage → `archivado`, `restaurar`.
- **NFS**: export → `exportación`, feminine (QNAP es), ❌ `recurso compartido` (the SMB share). The port switch is
  quoted as Synology es writes it. Nothing points back at `{host}`.

## El teléfono Android por ADB (`adb.*`, `settings.behavior.adbHintDismissed.*`)

AOSP's Spanish decides what the user reads on the phone: `Depuración por USB`, `tocar`, `Permitir`. wake → `activar` (❌
`despertar`). `Abrir Ajustes` the window, `Abrir los ajustes` the concept: move the three together.
`Has detenido la apertura de tu teléfono.` (❌ `Cancelaste`, the button). No string says `error`, `fallo`, or
`no se pudo`.

## «¿Dejamos Cmdr en el Dock?» (`main.dockPinNudge.*`, `settings.behavior.dockPinNudgeOfferedAt.*`)

`fijar` (❌ the Dock menu's `Mantener en el Dock`). Result keys state facts; `managedDock` →
`Quien administre este Mac`.

## El menú del icono en el Dock (`menu.dock.*`)

`DockMenus.strings`: verb + app name, no article (`Abrir Cmdr`).

## «Mostrar en el Finder» (`main.revealNudge.*`, `main.revealActivation.*`, `settings.behavior.reveal*`)

Quoted, the card's exact name. "for a while now" → `un tiempo`. The first-time notice isn't an apology.

## La introducción (`onboarding.*`)

- star → `dar una estrella`, button `Estrella` (GitHub es); like → `dar un me gusta`.
- typo → `errata` (dodges `error`); handler → `proceso`, keeping `controlador` for a driver.
- this computer → `ordenador` (macOS es). `Local Network` → `“Red local”`, Apple's label.
- `superprivada` agrees with `la IA`; dumber → `más torpe`.

## El visor mientras llega el archivo (`viewer.pull.*`, `viewer.error.stoppedResponding`)

Fetching → `Obteniendo` (❌ `Descargando`: a local archive isn't downloaded);
`…el archivo {fileName} para previsualizarlo`, so `lo` agrees.

## El índice desactualizado de un teléfono (`fileExplorer.driveStatus.note.phoneUnwatched`, `indexing.staleDialog.titlePhone`/`bodyPhone`)

The phone is still plugged in: no disconnect. `{name} no avisa a Cmdr`.

## Por qué no se monta un recurso compartido (`errors.mount.*`, `errors.shareList.*`)

NetAuthAgent words these. this computer → `este ordenador`, ❌ `Mac` (also Linux). `cuando quieras` (❌ `listo/lista`).
Same English, same Spanish across both families.

## F4 y su editor de texto (`settings.behavior.textEditorApp.*`, `settings.navigationAndFileOps.card.textEditor`, `fileExplorer.edit.appMissing`/`launchRefused`)

text editor is the category, ❌ TextEdit (that arrives in `{app}`). `Editar archivos con` takes a bare app name.

## Una unidad que se va (`fileExplorer.navigation.driveIndex.driveLeaving`, `indexing.needsFreshScan.afterDisconnect`, `errors.write.deviceDisconnected.*`)

- Reflexives (`se desconectó`) don't agree with `{name}`.
- Mid-transfer, the sentence exists to say where the files are. It's `unidad` (❌ the eject family's `disco`);
  `así que no has perdido nada` (❌ `no se pierde nada`, which hides whose files).
- X of Y: `cuando Cmdr ya había copiado {done} de # archivos`, the noun on the total's plural (❌
  `{done} de # copiados`, a participle agreeing with `{done}`).

## Un movimiento que no se pudo confirmar (`errors.write.moveNotConfirmed.*`, `fileOperations.leftovers.stagingFolderKept`)

- Neither failure nor loss: Cmdr couldn't prove the copies landed. kept → `ha conservado` (❌ `ha dejado`,
  carelessness).
- The staging folder: ❌ never imply its files can be deleted (maybe the only copy). `un movimiento sin terminar` (❌
  `parcial`, `interrumpido`). `una carpeta oculta` is mandatory.

## Favoritos (`commands.favorites*`, `fileExplorer.navigation.favorites*`, `fileExplorer.navigation.favoriteUnreachable.removeFavorite`, `menu.go.showFavorites`, `shortcuts.scope.favoritesMenu`)

`favoritos` (❌ `marcadores`). `Quitar de favoritos` mirrors `Añadir a favoritos`.

## Quién retiene el disco (`errors.eject.unmountRefusedBy*`, `errors.eject.other*`)

- These may be a share or a phone: one skeleton, `X todavía está usando algo ahí.` + `… y vuelve a intentarlo.`, ❌
  `este disco`, `vuelve a expulsarlo`.
- `{app}` opens with no article; no pronoun for an insert. Eject all → `Expulsar todo` (Finder `N199.1`). Cmdr stays
  subject, ❌ `No tenemos`.

## Seleccionar lo de la misma clase (`menu.select.*`, `commands.selectionSelectSameKind.*`, `menu.context.selection`)

`menu.context.selection` is the noun `Selección`. Twins match bar the apostrophe (RAW single, ICU doubled).

## La insignia de acceso total al disco (`onboarding.fdaBadge.*`, `onboarding.stepAi.bannerTitle.denied`)

Every NAME uses Apple's pane name. `fdaBadge.label` and `bannerTitle.denied` share one English: reword both or neither.

## El rechazo de la papelera (`errors.write.trashRefused.*`)

The title is shared with four `errors.write.*.title.trash` keys: reword all five. The count is a bare `# elementos` (❌
`# de los elementos`, which reads as only some), with `se ha quedado` / `se han quedado donde estaban` inside each
branch. The pill is quoted as `onboarding.fdaBadge.label`.

## El aviso de contenido solo en línea (`fileOperations.delete.cloudOnlineOnly*`)

Four mandatory facts: the trash would download the files; so only deleting the whole selection is offered; no copy stays
in the trash (❌ don't soften); the ways out. `AllWarning` drops the deselect way out.

## El recurso compartido que no existe (`fileExplorer.network.osMountFallback.shareNotOnServer`, `fileExplorer.pane.directConnectionShareNotOnServerToast`)

Retrying is useless, so nothing sounds temporary (❌ `ahora mismo`, `vuelve a intentarlo`).

## Nombres que se ven iguales (`fileOperations.transferProgress.lookAlikeHint`, `errors.listing.ambiguousName.*`, `errors.volume.ambiguousName`)

No jargon (`Unicode`, `normalización`). Quote the button. `el elemento que ya está ahí` (bare `el que` agrees with
`nombres`).

## “Permitir IA en la nube” (`ai.cloudConsent.label`/`description`, `askCmdr.gate.cloudOff.body`, `settings.ai.cloudConsent.lockedHint`, `settings.askCmdr.enabled.label`)

The `Permitir <objeto>` mould; conjugated where English uses a verb.

## Esc y pantalla completa (`main.escapeFullScreenHint.*`, `settings.advanced.exitFullScreenOnEscape*`, `menu.context.openWithLoading`, `.shareLoading`, `.shareNone`)

`Salir de pantalla completa` (macOS, no article). `la tecla Esc` as subject, bare `Esc` in labels.

## Coherencia del termbase (`goToPath.dialog.removeFromList`, `askCmdr.wakeDigest.removed`, `errors.write.fallback.message.*`, `onboarding.stepFda.con.body`, `indexing.staleDialog.body`, `indexing.rescan.*`)

- `askCmdr.wakeDigest.removed` → `elementos que ya no están` (trashed, deleted, or moved out).
- Cmdr is BSL: `su código fuente es público`, ❌ `de código abierto`.

## El original se quedó (`errors.write.sourceNotRemoved.*`, `errors.write.permissionDenied.*.source*`, `errors.write.deletePending.message`)

`elimina tú el original` (❌ `tú mismo`).

## Lo que gestiona tu organización (MDM) (`*.managed.*`, `multiRename.*Help.*`)

Nothing agrees with the reader; `*Off` agrees with its row, as System Settings does. caret → `cursor de texto` (bare
`cursor` is the pane's).

## El editor de rangos (`multiRename.rangeEditor.*`, `multiRename.presets.moveUp/Down`)

- A position in prose is a cardinal after the noun (`el carácter 3`); `el 3.º carácter` would need the `3.er` apocope. A
  bare option label keeps `#.º`.
- Presets reorder with `Subir` / `Bajar`: a place in a list, not run order, so not the queue's `Adelantar`.

## Háblame de esto (`aboutThis.*`, `commands.fileTellMeAbout.*`, `ai.cloudConsent.aboutThis.*`)

- AI take → `comentario de la IA` (❌ `veredicto`/`valoración`). A record is a claim: `Según macOS, …`, `según consta`,
  noun `anotación` (❌ `registro`, the log).
- `{what}` / `{kind}` / `{folder}` get no participle. `{who}` nests `{kind}` so the verb conjugates. Finder folder names
  from live `SystemFolderLocalizations` (es-419 differs). Ticket → `ticket de notarización` (tentative).

## Comparar por contenido (`compare.*`, `commands.compare*`, `commands.fileCompareByContent.*`)

- Name `Comparar por contenido` (DC `Comparar por contenidos`; singular matches the catalog's `Contenido`), quoted
  mid-sentence. Chips: `Ignorar espacios en blanco` (DC, git), `Ignorar finales de línea` (git, MS `Final de línea`); a
  toggle command quotes its chip (`Activar o desactivar “Alinear cambios”`).
- Row status words are masculine like the catalog's git statuses (`Eliminado`, `Añadido`, `Modificado`); a removed diff
  line is `eliminado` (termbase exception); the selection is `vaciar` (❌ `borrar`, reads as deleting files).

## Sincronizar carpetas (`sync.*`, `commands.synchronizeFolders*`, `settings.sync.*`, `menu.file.synchronizeFolders`)

- Name `Sincronizar carpetas` (DC `Sincronizar carpetas…`), quoted mid-sentence; side → `lado`; set aside → `apartar`;
  modes `Solo comparar` / `En ambos sentidos` / `Actualizar →` / `Espejo →` (a mirror in prose: `el modo Espejo`).
- Verdicts dodge gender (`Iguales`, `Diferentes`, `Más reciente`): a row can hold files or folders. `Izquierdo:` /
  `Derecho:` match `compare.text.side.*`.
