# es review queue

Open questions for David or a future native Spanish reviewer. Not translator input: every item below already ships a
reasoned value, recorded in `terms.json` or `decisions.md`. Remove an item once it's settled, and move the settled
wording into `terms.json` (and `decisions.md` when the reason is worth keeping).

## For David

- **crash report → `informe de fallos`** (tentative): no canonical source. `fallos` is the gentlest fit for the
  non-alarmist voice; alternatives are `informe de bloqueos` (matches MS/macOS `bloqueo`) or the generic
  `informe del problema`.
- **Android platform tools → `herramientas de plataforma de Android`** (tentative): Google's own string is
  `Herramientas de la plataforma del SDK de Android`, too long for a settings row. Used in
  `settings.fileOperations.adbEnabled.description`, `settings.fileOperations.adbBinaryPath.description`,
  `settings.adb.install.intro`, and `adb.connect.adbNotInstalled`; all move together.

## Terms

- **`Deseleccionar`** has Tier-3 backing only (Total/Double Commander); macOS has no verb, MS says
  `anular la selección`, too long for a title and a button.
- **encrypted → `cifrado`** over the pile's single stale `Encriptado`.
- **merge → `fusionar`** over Nautilus's `Mezclar`.
- **onboarding → `introducción`**: no macOS source.
- **Brief / Full view → `vista breve` / `vista completa`**: Cmdr's own mode names, now lowercase in prose.
- **`Anclar` vs `fijar`** for pin: Safari says `Anclar pestaña`; the catalog shipped `fijar` across five keys.
- **host → `host`** kept as-is (no `anfitrión` in the pile).
- **home folder → `carpeta de inicio`**: composed from macOS `Inicio`.
- **Enter → `Intro`**: Apple's Spanish keyboard labelling, no direct string hit.
- **Windows Archive attribute → `Listo para archivar`** (`fileOperations.attributes.archive`): condensed from Windows'
  `El archivo está listo para archivarse`, not mined from a live Windows checkbox; DC says `Archivo`.
- **macOS flags → `Marcas`** (`fileOperations.attributes.flags`): MS TBX `flag` → `marca`; no macOS source names the
  Locked / Hidden group.
- **zoom in / out → `Aumentar el zoom` / `Reducir el zoom`**: Safari's bare `Ampliar` / `Reducir` only work inside a
  Zoom submenu.
- **redact → `depurar`** and debug → `depuración` share a root; the object tells them apart today
  (`los registros se depuran` vs `nivel de depuración`). Worth a second look if a string ever needs both.
- **`Encontrado cerca`, `Último uso`, `De confianza desde`**: composed; the last is three words in a narrow row.
- **`Cómo se hace`** (the ADB hint's link) over `Más información`.
- **`apertura`** in `adb.connect.cancelled` (`Detuviste la apertura de tu teléfono.`): no other key uses the noun.
- **`typo` → `errata`**, **`dumber` → `más torpe`**, **`signup server` → `servidor de altas`**: unsourced.
- **Terminal's article**: the catalog writes `En la Terminal` 24 times and `en Terminal` five; Apple's Spanish help says
  `Abrir en Terminal` with no article. Settle one form.

- **`Se ha ido a una carpeta`** (`askCmdr.tool.navToPath.done`, es-419 `Se fue a …`): follows the `Se ha …` line rule,
  but `irse` can read as "left". A native eye may prefer another verb across the go-to lines.
- **`Mail`, `Mensajes`, `Notas`** (`ai.cloudConsent.askCmdr.protectedContents`): Apple's Spanish app names, not in the
  pile's macOS folders; composed from general knowledge.
- **`Se oculta`** for masked secrets (`ai.cloudConsent.askCmdr.item.settings`): no catalog or pile word for "masked".

## Surfaces

- **`a {destination}` with no object** (`fileOperations.operationConflict.context`): "Copiando a Ana" can momentarily
  read as a personal `a`.
- **The online-only delete banner** (`fileOperations.delete.cloudOnlineOnly*`): long, in a narrow strip above the file
  list; never reviewed by a human. Check for overflow.
- **`Cmdr no pudo revertir {name}`** (`fileOperations.cancelRollback.reason.failed.named`): reverting a single item
  stretches the verb; the fallback is `Cmdr no pudo deshacer lo hecho con {name}`.
- **`En segundo plano`** (the empty-queue button): if a reviewer finds it too elliptical, `Pasar a segundo plano` is the
  reserve (21 characters on a button whose other state says `Cola`).
- **`Entrar como invitado`** (`fileExplorer.network.share.useGuest`): English "Use guest" has no macOS twin;
  `Usar acceso de invitado` is the reserve if `Entrar` reads as a fresh sign-in rather than a switch back.
- **`Sin conexión con {name}`** (`servers.paneState.notConnected`): must not read as an error;
  `Aún no te has conectado a {name}` is the reserve.
- **`herramientas de plataforma de Android`** (`settings.adb.install.intro`,
  `settings.fileOperations.adbEnabled.description`, `adb.connect.adbNotInstalled`): Google's Spanish docs
  (machine-translated) say `Herramientas de la plataforma del SDK`; a native reader should say whether the catalog
  should follow that wording.
- **S3 console labels** (`servers.sheet.s3AccountIdHelp`, `servers.sheet.s3GcsKeyHelp`, `servers.sheet.s3PathStyle`):
  `página de información general` (Cloudflare's Overview), `pestaña Interoperabilidad` /
  `configuración de Cloud Storage` (Google), and `direccionamiento de estilo de ruta` (AWS's path-style) weren't checked
  against the live Spanish consoles; a reviewer with access should confirm them.
- **Renombrado múltiple** (`multiRename.*`): `Quitar diacríticos` (`multiRename.removeDiacritics`, the preset of the
  same name) is accurate (ž, ß too) but bookish; `Quitar acentos` is the casual reserve if a reader finds it clear
  enough. `marcador` for a mask token (`Insertar marcador`, `A un marcador le falta el ] de cierre`) is tentative;
  Microsoft's full `marcador de posición` is the reserve.
- **Counter popover** (`multiRename.counterEditor.*`): the preview line `Numera así: 1, 3, 5…` (and
  `…, que aparecen como 001, 003, 005`) dodges `Cuenta 1, 3, 5…`, which reads as the noun "account"; a native reader
  should say whether it sounds natural. `Inicio` for the counter's start field is Total Commander's own label
  (`6617="Inicio:"`); if a reader takes it as "Home", Finder's `Iniciar números en el:` is the reserve.
- **A selection that straddles a read-only view** (`errors.write.sourcesSpanVolumes.title` / `.suggestion`): `vista`
  mirrors the English "view" but is also the word for `la vista breve` / `la vista completa`; a reader should say
  whether `Parte de tu selección está dentro de una vista` is clear, or whether `carpeta virtual` reads better (pending
  the English rewording in `source-queue.md`).
- **The Jump badge's × button** (`fileExplorer.typeToJump.clear`): `Borrar salto` copies the frame of `Borrar filtro`,
  but a jump isn't something you normally clear; a reader should say whether it's clear to a screen-reader user, or
  whether `Borrar texto` reads better.
- **Windows and Linux words from the keymap batch** (`shortcuts.system.*`,
  `settings.fileExplorer.typeToJump.mode.description`, `errors.write.homeFolderRename.suggestion.isHome*`): `Retroceso`
  for Backspace, `el menú de la ventana` for Alt+Space, `la pantalla de seguridad` for Ctrl+Alt+Supr, and
  `Papelera de reciclaje` capitalized mid-sentence are tentative (no Windows es UI in the pile); the macOS pane
  `“Usuarios y grupos”` comes from the shipped catalog, not the pile.
- **`Entrar o salir de pantalla completa`** (`commands.viewToggleFullScreen.label`): built from macOS's own pair rather
  than the catalog's `Activar o desactivar …`; a reader should say whether it reads naturally in the palette.
- **Tell me about this** (`aboutThis.*`): `Háblame de esto` as the command name, `comentario de la IA` for the AI take,
  `ticket de notarización` (no Apple term in the pile), and `Firmado por` as a fixed label (agrees with an implied
  `programa`) want a native read.
- **License page copy** (`licensing.section.included*`, `licensing.section.commercialNeeded`): `Todos tus Mac`
  (invariable plural, as Apple es writes it), `trabajos por encargo` for contract work, and `hasta 14 días` for the
  evaluation want a native read, since the last line carries a licensing meaning.
- **Synchronize folders** (`sync.*`): `Espejo →` for the Mirror mode (FreeFileSync-style; DC says `Reflejar` only for
  images), `En ambos sentidos` for Both ways, `horas de subida` for S3 upload times (Finder's badge says `cargar`), and
  `Desfase del reloj de la derecha` for the right clock offset want a native read.
- **Cloud AI consent notices** (`ai.cloudConsent.changed.*`, `askCmdr.gate.consentChanged.*`): "the terms" is
  `lo que envía Cmdr`, consent is `tu visto bueno`, "pls" is `porfa`, and an office document is `documento ofimático`.
  Confirm the tone, and that `porfa` and `ofimático` also work in Latin America (`es-419` shares them).
- **Several files on Enter** (`fileExplorer.openSelection.reason.*`): each reason heads one or many names, hence the
  neutral `Lo que se ha movido…`, `lo que no es un archivo normal…`, and `la apertura aún es posible`. No pile lookup.
  Confirm they read naturally in a small toast.
- **Filter by tag** (`fileExplorer.tagFilter.*`): tentative, settled from the catalog with the reference pile absent.
  `Desmarcar etiquetas` for "Clear tags" (`Borrar` or `Quitar` would read as taking the tags off the files), and
  `Alguna de 3 etiquetas` for "Any of 3 tags" (at least one), want a native read.
