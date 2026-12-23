# uk decisions

Distilled rulings, edited in place: `docs/i18n/termbase.md`.

## Product and names

### David stays «David» (`onboarding.stepBeta.greeting`, `licensing.acknowledgements.signature`, `securityNotices.updateNotGenuine.body`)

Latin «David» over «Давід» / «Давид», as the `@key` notes ask; every case stays the bare name («напишіть про це David»).

### Selection is вибір (`*elect*`, `selection.recent.*`, `settings.selection.recentSelections.*`)

вибір / вибрати over виділення, matching Finder («Інвертувати вибір»). Remembered selections are «шаблони вибору», since
«вибори» reads as elections. Cursor moves name the file («Перейти до попереднього файлу»).

### About = «Про Cmdr» (`licensing.about.srTitle`, `menu.app.about`, `commands.appAbout.label`)

Over «Про програму Cmdr»: the same English stays byte-identical across menu, command, and dialog title.

## Grammar patterns

### `=1` arms for single-item wording (`fileOperations.transferDialog.policy*`, `conflictsSummary`, `mergeQuestion`, `suggestedOps.reversible.*`, `settings.mediaIndex.reclaim.button`, `titleReversal*`)

CLDR `one` also covers 21, 31…, so singular wording lives in `=1`; `one` takes the plural/"all" wording. Count-only
pronouns become a noun («елемент(и)»).

### Counts without a plural param use a counted-label colon (`queue.chip.ariaLabel`, `menu.edit.undoTrashMany`, `errors.write.*`, `errors.eject.unmountRefusedByProcesses`)

«(кількість: {count})», «Файлів, …: {count}» over numeral + noun, which can't agree for 21, 22, 25. With a plural param
(raw `errors.*` blocks too), decline the noun in it (genitive after «з», «для»); wording true of one item only («він»,
«Ваш оригінал») goes in `=1`.

### Inserts that can't decline take a type noun, quotes, or a colon (`errors.mount.*`, `errors.shareList.*`, `errors.write.*`, `fileExplorer.navigation.forget*`, `driveIndex.*`, `queue.row.itemsInFolder`, `downloads.toast.inSubdir`)

«сервер «{server}»», «у папці «{folder}»». An insert that may be a phone, drive, or server stands alone, quoted, in an
impersonal frame. `{system_settings}` paths and other OS tokens follow a colon (`errors.listing.*`,
`fileExplorer.restrictedFolder.tooltip`).

### Fallback inserts stay nominative (`coverage.line.uncovered.*`, `walk.interrupted`, `errors.write.readOnlyDevice.*`)

`{drive}` can be «цей диск», `{deviceName}` «Місце призначення»: accusative object, subject, or colon frame, never a
locative.

### Accusative count parts (`fileOperations.delete.foldersPart`, `fileOperations.transferDialog.foldersPart`, `transfer.movedPhrase`)

Object of the title verb or a `-но` participle («1 папку / 2 папки / 5 папок»); the split from nominative keys is
grammar, not drift.

### Genitive count parts (`fileExplorer.summary.fileNoun`/`.dirNoun`, `queue.row.itemCount`/`.folderCount`/`.fileCount`, `askCmdr.decision.approved`)

After «з» or a verbal noun («Копіювання 2 папок»): «елемента/елементів/елементів/елемента».

### Ungendered user (`onboarding.stepBeta.terms.consent`, `servers.hostKey.changedDisclosure`, `servers.certificate.changedDisclosure`, `settings.askCmdr.toolGroupsOnAnswer.opt.keep`, `settings.mediaIndex.*.description`)

Past tense genders the speaker, so gerund «Прочитавши, я погоджуюся» (Apple), impersonal «Ключ перевірено». Cmdr and ШІ
take masculine past.

### Ask Cmdr tool lines (`askCmdr.tool.*`)

Doing = verbal noun («Перегляд папки»), done = impersonal `-но/-то` («Переглянуто папку»); search keeps the noun plus
«завершено»; tried lines start «Спроба …». Notes are «нотатки про вас».

### Decision verbs are accusative verbal nouns (`askCmdr.decision.verb*`)

«переміщення», «зміну параметрів сервера», after «Ви схвалили / відхилили».

## Errors

### Listing-error frames (`errors.listing.*.suggestion`)

«Що можна спробувати:», «Знову перейдіть сюди, щоб спробувати ще раз». Typed keys copy their errno twins byte for byte.
First Aid is named, not inflected: «програму **Дискова утиліта** … натисніть **Швидка допомога**».

### Provider frames (`errors.provider.*`)

«Цією папкою керує **{name}**» keeps the insert nominative; `{app}` follows «програма», `{name}` in needs-action lines
follows «сервіс».

### Git vocabulary from git's uk.po (`errors.git.*`, `fileExplorer.git.*`)

uk.po terms («неглибокий клон», «робоче дерево»), but «Bare-репозиторій» over «порожнє сховище», which reads as "empty".

### Cold storage (`errors.listing.coldStorage.*`, `viewer.error.coldStorage`, `fileExplorer.archivedFile.tooltip`)

«в архівному сховищі», so "archived" never reads as a zip archive.

### Eject reasons start capitalized (`errors.eject.*`, `fileExplorer.rename.needsOwnMoveDialog`)

Over the usual lowercase after a colon: reasons can be two sentences and MCP reads them standalone. Eject all →
`Вийняти всі` (Finder).

### Raw-error suggestion with technical details (`errors.write.writeError.suggestion`, `readError.suggestion`, `ioError.suggestion`)

«…перевірте розділ «Технічні деталі» нижче», quoting the disclosure label as `errors.listing.*` does.

## File list and operations

### Type-to-jump «Перехід», quick filter «Фільтр» (`fileExplorer.typeToJump.prefix`, `fileExplorer.quickFilter.*`, `settings.fileExplorer.typeToJump.*`, `downloads.toast.summary*`)

«Перехід» over the calque «Стрибок» and TC's «Швидкий пошук» (collides with Search); download toasts reuse it.

### Column headers use Get Info's short forms (`fileExplorer.columns.modified`/`.created`/`.added`, `suggestedOps.columnModified`)

«Змінено / Створено / Додано» (Finder Get Info) over «Дата змінення», too wide for a column. `<DIR>` is «<папка>» /
«ПАПКА» (`fileExplorer.dirSize.dirPlaceholder`, `fileExplorer.selectionInfo.dir`).

### Favorite in prose (`fileExplorer.navigation.*avorite*`)

Headings «Улюблені» (Finder); in a sentence «улюблена папка», since bare «улюблене» reads as a liked thing.

### Compress with counts (`fileOperations.transferDialog.titleWithCounts`, `suggestedOps.approve.compress`)

«Стиснути {phrase}» because «Створити архів» can't take the counted files as object; verb-only titles and buttons keep
Finder's «Створити архів».

### Put Back, move back, rollback (`fileOperations.trash.*`, `fileOperations.transferProgress.titleReversal*`, `rollback*`, `askCmdr.renameUndo.*`, `fileOperations.cancelRollback.reason.*`)

Put Back «Повернути назад»; moving back «Повернення … на місце»; renaming back «Повернення старих назв». Rollback: prose
«відкат», title «Відкочування…», button «Відкотити». Skip reasons «Залишено як є: {name}. …». "No longer in the Trash"
is «зник(ли) зі Смітника», which agrees after any count. In use is active («щось використовує, можливо, інша програма»):
a -ся verb names no actor.

### Existing / incoming (`fileOperations.transferProgress.existing*Label`, `new*Label`)

«Наявний» over «Існуючий» (macOS); same-type labels name the noun («Наявний елемент:»).

### ETA fragments take «ще» (`indexing.eta.*`)

«ще 3 хв» over «залишилося 3 хв»: it fits after «приблизно» or «Загалом:» and stands alone.

## Menus, settings, and dialogs

### Menu bar copies Finder (`menu.bar.*`, `menu.view.sortBy`, `menu.window.zoom`, `menu.app.services`, `menu.file.view`)

Файл, Редагування, Перегляд, Перейти, Вікно, Довідка, Сортування, Оптимізувати, Сервіси. F3 View is the verb
«Переглянути», since «Перегляд» is the menu title. Go to folder is «Перейти до папки» in the dialog title too
(`goToPath.dialog.title`).

### Finder tag colors are quoted names (`commands.tagsToggle*.label`)

«Перемкнути тег «Бузковий»» over an agreeing adjective; color names from AppKit.

### Options agree with their label (`settings.appearance.*.opt.system`, `settings.appearance.uiDensity.opt.*`, `settings.theme.mode.opt.*`, `settings.behavior.textEditorApp.systemDefault*`, `queryUi.*.comparator.any`, `queryUi.*.customCell`, `settings.managed.summary.*Off`)

«типовий» needs a noun («Типова мова системи»). Density is adverbs (Компактно); size vs date cells «будь-який» vs
«будь-коли»; off rows «Вимкнено». Splits are allowlisted.

### Size display "Smart" = «Оптимальний» (`settings.listing.sizeDisplay.opt.smart`)

Over «Динамічний» (collides with sizeUnit «Динамічна») and «Розумний» (not macOS's word).

### Dropdown labels are nouns (`settings.behavior.textEditorApp.label`, `settings.behavior.openTerminalHereApp.label`)

«Програма для редагування файлів» over "Edit files in [X]", which needs a locative on the value.

### Settings vocabulary (`settings.section.listing`, `settings.operationLog.enabled.label`, `settings.mediaIndex.parallelism.*`, `settings.mcp.portInUse*`, `settings.network.timeoutUnit`, `shortcuts.system.appWindows`)

«Список файлів» (display options); «операції з файлами» over «файлові операції» (catalog 7:0); «Паралельні потоки»; unit
«с» after a free number.

### Placeholders and wizard (`common.attachEmailPlaceholder`, `settings.updates.emailPlaceholder`, `onboarding.stepBeta.emailPlaceholder`, `onboarding.wizard.finish`, `onboarding.stepAi.table.row*`)

Email samples «name@example.com». Wizard Finish «Готово» avoids quit's «Завершити». Table rows are nouns under
«Функція».

### Org fallback is genitive (`licensing.about.fallbackOrg`, `licensing.expiration.orgName`)

«вашої організації», since every host has «для {org}»; `orgName` uses «Власник ліцензії: {org}» so real names stay
nominative.

### Rename tool (`multiRename.counterEditor.start`, `multiRename.rangeEditor.*`)

«Початок» for both Start labels. Ordinals agree with «символ» («3-й», «з кінця»); `=1` «останній».

### Viewer modes (`viewer.toolbar.viewMode.*`, `viewer.toolbar.tail.label`, `commands.viewerViewAs*.label`, `commands.viewerToggleTail.label`)

«Двійкові дані» over «Бінарний» (matches the catalog and its command); «Шістнадцятковий вигляд»; tail «Стеження».

### Queue window and Servers list are quoted (`queue.failureToast.action`, `queue.handoffToast.action`, `queue.chip.*`, `servers.pinHint.*`, `servers.sheet.addedToast`)

«у вікні «Черга операцій»», «у списку «Сервери»», so the names never inflect.

### Date presets (`queryUi.date.preset.*`)

Intl month and weekday names stay nominative; `{date}` arrives declined («1 травня»), so «{date}, {time}»; `yearStart`
writes «1 січня».

### Drop hint (`askCmdr.composer.dropHint`)

«Відпустіть» over «Перетягніть»: the hint shows mid-drag.

### "Tell me about this" (`commands.fileTellMeAbout.label`, `aboutThis.continueInAskCmdr.draft`, `menu.file.tellMeAbout`, `aboutThis.verdict.*`)

«Розкажіть про це» (ви: words to Cmdr take Cmdr's register) over ти or an infinitive; the AI take is «коментар ШІ».
Standard folders quote Finder's names («папка «Бібліотека»»).

### Synchronize folders (`sync.*`, `commands.synchronizeFolders*`, `settings.sync.*`)

Name «Синхронізувати папки» (TC/DC verb, Finder-style infinitive). Sides are adverbs «ліворуч / праворуч», «з обох
боків», which dodge agreement with file vs folder; modes «Лише порівняти», «В обидва боки», «Оновити →», «Віддзеркалити
→» (GNOME `_Mirror`); set aside «відкласти».

### Open in app (`commands.navOpenInDefaultApp.label`, `fileExplorer.archiveEnterMenu.open`, `settings.openRules.enterBrowses*`, `fileExplorer.open.ruleSet.messageEnterBrowses*`)

«Відкрити в програмі» (Finder «Відкрити в новому вікні», DC «Відкрити у редакторі») over «типовою програмою», which the
English dropped; a named app takes a type noun («Відкрити в програмі «{appName}»»). Enter browsing is «Клавіша Enter
переглядає вміст», after `commands.navBrowseInside.label` «Переглянути вміст».
