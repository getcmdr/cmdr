# ru decisions

Distilled rulings behind `terms.json`, edited in place: `docs/i18n/termbase.md`.

## Lowercase вы

Over Apple's `Вы`: letter etiquette; MS, Google, Yandex write lowercase.

## `е` over `ё`

macOS 27 ru writes zero `ё`; recast an ambiguous `все` / `всё`.

## Selection: выделение over выбор (`*elect*`, `commands.queue*`)

Product-owner call: TC's `Выделить` / `Снять выделение` (TC, DC, Nautilus, Dolphin, MS) over macOS `Отменить выбор`.
Picking an option, volume, server, or queue row stays `выбрать` (`Выбрано: #`); cursor moves name the file. Remembered
selections are `недавние выделения` (`выборов` reads as elections, `выборка` as a DB sample).

## Terminal: Терминал (`*erminal*`, `errors.listing.*.suggestion`, `mtp.ptpcameradDialog.*`, `*macFuse.serious`, `*gitDirPermissionDenied.suggestion`)

Product-owner call: macOS (`Открыть в Терминале`), inflected, unquoted; commands stay English code spans.

## Ask Cmdr stays verbatim (`*skCmdr*`)

A product name; `Спросить Cmdr` blurs into the ask verb. Masculine, never inflects; a head noun takes the case.

## Full Disk Access: row label vs prose (`*Fda*`, `*fda*`, `*FullDiskAccess`)

Row `Доступ к диску` (SecurityPrivacyExtension `ALL_FILES`, 26A428); prose `полный доступ к диску`. ❌
`Доступ ко всему диску`: an older label.

## Quit & Reopen: Перезапустить (`onboarding.stepFda.step3`)

The TCC button (`QUIT_APP`, 26A428); `Завершить и открыть заново` names no real button.

## Click and double-click: нажать over щелкнуть (`*oubleClick*`, `viewer.binaryWarning.body*`, `*navigateTooltip`)

macOS writes zero `Щелкните`: `нажмите`, `дважды нажмите`. One verb per catalog.

## Full and brief view: Подробный / Краткий режим (`menu.view.*View`, `commands.view*Mode.label`, `*fullMode`, `*briefMode`, `*stripedRows.description`)

TC and DC pair `Краткий` with `Подробный`; `полный` reads as complete. Commands name the mode, no `Переключить на …`.

## No «ошибка» in error copy (`*enericError*`, `*.error.generic`, `askCmdr.error.provider`, `*serverError.title`, `askCmdr.decision.result`, `*tooltipFailed`, `*status.error`)

Mapping in `style.md`; extra forms: status cell `Проблема`, "hit a snag" `Что-то помешало Cmdr…`.

## Cmdr couldn't: Cmdr не удалось (`*RefusedToast`, `*refusedUpgradeFailed`, `*launchRefused`, `errors.*`)

Over `Cmdr не смог`: reads as macOS's `Finder не удается`, genders nothing. Past masculine where Cmdr already acts.

## AI provider: поставщик over провайдер (`*rovider*`, `ai.translateError.*`, `askCmdr.error.*`, `*pickerTitle`)

MS keeps `провайдер` for internet providers, `поставщик (услуг)` for a service company; macOS agrees. A vendor's billing
page is `личный кабинет`.

## Advanced: Дополнения (`*dvanced*`, `ai.cloudConsent.logsNote`, `*settingsLine`)

Every Apple tab says it; `Расширенные` is Windows, `Дополнительно` an adverb. Prose: `дополнительные настройки`.

## Delete permanently: безвозвратно (`*eletePermanently*`, `*permanentlyLabel`)

Over Finder's `Удалить немедленно` (timing, not permanence).

## Custom: Пользовательский / Настроить… (`*ustom*`)

macOS has no `Свой`. Opens an editor → `Настроить…`; a stored value → `пользовательский`.

## Apple silicon: Mac с чипом Apple (`*clip.notSupported`, `*ocalDisabled`, `*localTooltip`, `ai.local.notInstalled`, `*parallelism.description`)

Apple's form: `Нужен Mac с чипом Apple`.

## Option labels and toggles: standing behavior (`settings.archives.opt.*`, `*.opt.neither`, `*.opt.smart`, `*GoToLatestShortcut.enabled.label`, `settings.behavior.*App.label`)

- Imperfective (`Просматривать`, Mail, DC); `Выключено` over a dangling `Ни один`; Smart → `Оптимально`.
- A switch named after a command keeps it byte for byte. A label read into a dropdown is a noun (`Редактор файлов`).

## Host: хост over узел (`commands.network*`, `fileExplorer.network.*`)

macOS (`подлинность хоста`); MS's `узел` gave one panel two words.

## Network share: общая папка over общий ресурс (`*hareSelectShare*`, `*NetworkShares`, `fileExplorer.network.share.*`, `errors.shareList.*`, `*forgetShare`)

macOS `Общие папки`; `общий ресурс` is Windows. Prose may say `сетевая папка`; mounted is `том`.

## Locked: Защита (`*ileLocked*`, `*d.suggestion.delete`, `*notPermitted`)

Finder checkbox `Защита`; `Разблокируйте` names another thing. Phones, keychains, and archives keep `разблокировать`.

## Incoming item: Входящий over Новый (`fileOperations.transferProgress.new*Label`)

`Новый файл` / `Новая папка` are create commands.

## Home folder: папка пользователя, menu Личное (`*.home`, `*Home`)

Finder's names; never `личная` / `домашняя папка`.

## Drag: перетянуть (`settings.advanced.dragThreshold.label`, `askCmdr.composer.dropHint`)

AppKit and Finder; `перетащить` (Windows) is prose-only. Drop to attach → `Отпустите, чтобы прикрепить`.

## Extract: распаковать (`*verbExtract`, `*parentTraversal`)

`извлечь` is Eject.

## Dismiss: Закрыть vs Скрыть (`*ismiss*`, `*closeTooltip`)

Toast, notice, dialog → `Закрыть` (macOS); a done queue row or one-time hint → `Скрыть`. ❌ `Отклонить` (reject),
`Пропустить` (skip).

## Remove from a list: name the list (`*emove*`)

macOS `Удалить` covers both, so name the list or use `Убрать` / `исключить`.

## Technical details: Технические подробности (`*echnicalDetails*`, `*trashRefused.suggestion.other`, `*readError.suggestion`, `*fallback.suggestion`)

Suggestions point at the label (`проверьте технические подробности ниже`).

## Log: журнал over протокол (`*logLlmCalls.label`, `*sendLog`, `operationLog.*`)

macOS and MS agree; `протокол` collides with the network protocol. `История` is history.

## Permission: права доступа vs разрешение (`*ermissionDenied*`, `*noPermissionErrno.title`)

File rights `права доступа` (Finder); a macOS privacy grant `разрешение`.

## Minimize: Убрать в Dock (`menu.window.minimize`)

Finder and AppKit; `Свернуть` is Windows.

## Onboarding: Знакомство с приложением (`menu.app.onboarding`, `*checklist.title`)

`Начальная настройка` would read as `Настройки…` beside it.

## Model library: библиотека моделей (`onboarding.cloudSetup.step.ollamaModel`)

`каталог` means a folder in TC Russian.

## Git words (`errors.git.*`, `fileExplorer.git.*`, `settings.fileExplorer.git.*`)

`worktree` verbatim, masculine; `рабочее дерево` only generic. Checkout is Pro Git's `извлечь`. Detached HEAD →
`Отсоединенный HEAD: {id}`; pill `(нет ветки)`.

## Toggle: name both states (`commands.selectionToggle*`, `commands.sortToggleOrder.label`, `commands.tagsToggle*`)

`Изменить выбор` reads "change your choice": `Выделить или снять выделение` or `Переключить …`.

## Stalled transfer: замерла (`fileOperations.transferProgress.stall*`, `viewer.error.stoppedResponding`)

Over `остановилась` (stop) and `зависла` (app hang). `Без прогресса уже {duration}`.

## Share menu: Поделиться (`menu.context.share*`)

macOS's menu; empty → `Нечем поделиться`.

## Folder walk: сканирование (`viewer.search.stopTooltip`, `search.walkHandoff.*`)

Not `просмотр` (viewer) or `проверена` (check).

## Running: Работает vs Выполняется (`ai.local.statusRunning`, `operationLog.status.running`)

A server `работает`, an operation `выполняется`.

## Status: состояние (`fileExplorer.navigation.driveIndex.ariaLabel`, `indexing.status.ariaLabel`)

macOS labels; `статус` reads as social standing.

## One Просмотр, scoped in prose (`viewer.window.fallbackTitle`, `*ileView*`, `settings.viewer.*.description`, `*PreviewLabel`, `*QuickLook.other*`, `*viewAs*`)

TC F3 and Finder Preview are both `Просмотр`; prose `окно просмотра`, View menu `Вид`. Non-macOS Preview is
`Предпросмотр` so two commands never share a name. View as → `Показать как текст` (keeps `как` nominative).

## Service: служба vs сервис (`settings.advanced.serviceResolveTimeout.*`)

Bonjour network services `службы`; online services `сервисы`.

## Roll back: откатить, even in prose (`operationLog.rollback.*`, `commands.operationLog.*`)

`Отменить` is Undo and Cancel.

## Undo and Cancel are both Отменить (`menu.edit.undo`, `fileOperations.trash.undoAction`)

As Russian macOS. Putting trashed files back → `Восстановить` / `Вернуть`.

## Sidebar vs side panel (`settings.askCmdr.enabled.description`)

Finder's sidebar is `боковое меню`, so Ask Cmdr's is `боковая панель`.

## Left alone: Оставлено как есть (`fileOperations.cancelRollback.reason.*`, `askCmdr.renameUndo.skip*`)

`Без изменений: {name}. Объект изменился…` contradicts itself; `пропустить` is skip.

## Staged leftovers (`fileOperations.cancelRollback.stagedLeftover.*`)

`…когда в следующий раз подключится туда`: no time, and `туда` avoids `к тому {volumeName}`.

## Hedges and totals stay honest (`errors.write.trashRefused.message.*`, `errors.write.insufficientSpace.*`)

The count can be all of them (`# объект остался на месте`), ❌ `часть`. Space is an estimate: `Возможно`,
`Может потребоваться до {required}`, ❌ `только`.

## Counts without a plural param (`queue.chip.ariaLabel`, `*TimeoutUnit`, `queryUi.age.*`, `transfer.fileOnly.*`, `*chatMemoryChanged`)

Counted label colon, a unit fitting every number (`сек.`, `Б`), or a real ICU plural (chat memory `{tokens}`).

## Fragments fit their hosts (`indexing.*eta*`, `indexing.*Eta`, `*readOnlyDevice*`, `search.coverage.*`)

ETAs lowercase, "roughly" after (`{eta} (примерно)`). Drive hosts say `диск {drive}`, so the fallback is `без названия`;
read-only lines `{deviceName}: доступ только для чтения.` (a device, archive, or `.git` history).

## Disconnect mid-transfer (`errors.write.deviceDisconnected.sided.*`)

`{done} из # файла` / `файлов` in the `{total}` plural; singular wording (`Оригинал`, `Файл`) only in `=1`, since `one`
covers 21. `на том {counterpart}` (accusative = nominative).

## Cloud folders: active voice (`errors.provider.*`)

`Этой папкой управляет **{name}**`, keeping `{name}` nominative.

## Managed by the organization (`*anaged*`)

Front the object (`Этим параметром управляет ваша организация`) so indeclinable `ИИ` isn't read as the subject. IT staff
→ `ИТ-отдел` (MS `ИТ-службы` reads institutional).

## Require SMB encryption (`settings.network.requireSmbEncryption.*`, `*encryptionRequired*`, `*EncryptionRequired*`)

Messages quote the label as `в Cmdr включен параметр «…»` (agrees with `параметр`). Busy provider:
`Поставщик {provider} сейчас занят`.

## Servers (`servers.paneState.*`, `*autoReconnect*`, `*needsStoredSecret`, `*editNearbyHint`, `*addedToast`, `*timedOut`, `*.timeout`)

- `Всего попытки продлятся {duration}.`: `в течение` needs a genitive.
- `Автоматически подключаться снова`: `Подключаться автоматически` reads as at startup.
- `Сервер {name}`, not `Объект` / `Хост`, so the noun carries the masculine. SSH keeps `ключ хоста`.

## Busy marker: (занято) (`menu.volume.*Busy`)

The neuter state word after the unchanged label, on all four.

## Size unit symbols: Cyrillic (`common.sizeUnit.*`, `*fileSizeFormat.*`, `*refuseBody`)

Finder. IEC `КиБ`…`ПиБ`; SI `кБ`, lowercase per GOST 8.417 (`К` reads as 1024).

## Space key: Пробел (`settings.*suppress*.description`, `*spaceSelects`)

macOS ru names it so (`⇧Пробел`).

## Global shortcut marker (`*globalShortcutHint`, `downloads.shortcutRow.*`, `*modifiedTooltip`)

`(глобальное)` everywhere, so hint and list quote each other. Modified → `Отличается от значения по умолчанию`
(`Изменено значение…` says the default changed).

## Don't assign a chore (`updates.toast.readyDetail`, `suggestedOps.reversible.removeCopies`)

`…или просто откройте Cmdr в следующий раз`; `Это можно отменить: Cmdr удалит копии`, ❌ `Для отмены удалите…`.

## AI suggestions (`suggestedOps.title`, `menu.view.suggestedOps`, `suggestedOps.agentReason*`)

`Предложения ИИ`, matching the mkdir hints. `Почему:` (a cause) over `Зачем` (a purpose).

## Two transfer-time plurals (`transfer.fileOnly.allDone`, `transfer.*DuringMove`)

One tense per branch set; one folder is `в папке {folderName}`.

## Search result wording (`search.imageResults.similarTo`, `search.walkHandoff.*`)

`Похожие на {name}` (`Похоже на` = seems like); `По запросу «{label}»` over `для {label}`.

## Eject toasts: the holders lead (`errors.eject.*`, `fileExplorer.navigation.eject*VolumeAriaLabel`)

`{apps} еще что-то там используют.` (present, no gender); Eject all → `Извлечь все тома` (Finder `N199.1`). Labels quote
the volume: `Извлечь «{name}»`.

## Keychain apps (`ai.secretError.key*Body`, `servers.refusal.certificateUntrusted`)

`Откройте приложение «Связка ключей»`; two Linux apps are two quoted names, never slashed.

## Download vs load in memory (`ai.toast.downloadingTitle`, `ai.local.downloadModel`, `ai.toast.startingDescription`)

Names keep `Загрузить`; prose with both senses: `скачать` for the fetch, `загрузка в память` for the load.

## Operation context names the folder (`fileOperations.operationConflict.context`)

`Копирование в папку {destination}`.

## Regex and Hex in chips (`*.regex*`, `*.hex`)

Short slots say `Regex` / `Hex`; prose keeps `регулярное выражение`.

## Open with and Reopen closed tab (`menu.context.openWith`, `menu.tab.reopenClosedTab`, `commands.tabReopen.label`)

`Открыть в приложении` (Finder); `Открыть закрытую вкладку` (Chrome ru).

## Example email (`*mailPlaceholder`)

`name@example.com`: nobody types a Cyrillic local part.

## NFS export is `общая папка` (`servers.*xport*`, `*LockedNfs`, `*nfsStartFolderHelp`)

Over `экспорт` (reads as exporting), as Synology DSM ru says.

## Tell me about this card (`aboutThis.*`, `*TellMeAbout*`, `*aboutThis*`)

Command `Расскажите об этом`, a polite request, over an infinitive. `{what}`/`{kind}` rows take nouns
(`записана загрузка`), never a participle guessing the gender.

## Compare by content (`compare.*`, `*CompareByContent*`, `commands.compare*`)

`Сравнить по содержимому` (TC, DC) for the command, window title, and shortcut group alike; DC titles its diff window
with an infinitive too. difference → `отличие` (DC differ), change → `изменение`, whitespace → `пробелы` (DC
`Не учитывать пробелы`).

## Synchronize folders (`sync.*`, `*SynchronizeFolders*`, `*synchronizeFolders*`)

`Синхронизировать папки` (DC `Синхронизировать каталоги`, папка over каталог) for the command, menu, title, and shortcut
group, as Compare by content does. Modes are nouns quoted in prose (`Только сравнение`, `В обе стороны`, `Обновление →`,
`Зеркало →`); side → `сторона`, `слева` / `справа` for locations.

## Where the background icon lives (`main.backgroundClose.*`, `settings.behavior.keepRunningInBackground.*`, `settings.behavior.openAtLogin.description`)

macOS `строка меню` (MS, catalog); Windows `область уведомлений` (MS TBX notification area); Linux `системный лоток`
(KDE kcm_keyboard, plasma-desktop) over MS/DC `системный трей`. The window: `Действия ИИ`.
