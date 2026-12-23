# zh decisions

"X over Y because Z" rulings, each defending a choice against a well-meant "fix". Voice and typography: `style.md`.
Tiers: macOS zh-CN (1), Microsoft zh-Hans (2), file managers (3); pile `_ignored/i18n/zh/` in the main clone.

## Settings vocabulary (`settings.section.*`, `settings.appearance.*`, `settings.summary.*`)

- Labels take full-width parens and `、`.
- Navigation `导航` (Finder's `导览` is the verb); tint `着色` (macOS; Microsoft's `淡色` is another sense); hidden
  developer strings open `内部：`.

## Views, columns, scopes (`shortcuts.scope.*`, `shortcuts.section.*`, `fileExplorer.columns.*`, `fileExplorer.navigation.group*`, `queryUi.*`)

- Places `共享位置` over bare `位置` (file system) and `地点` (photos); tentative.

## macOS names in the reserved-shortcut list (`shortcuts.system.*`)

macOS's own names (`聚焦`, `字符检视器`, `调度中心`); `Finder 搜索窗口` stays Latin.

## Error-copy conventions (`errors.*`)

- A bare `{system_settings}`-style token takes a space on both sides (it may arrive CJK or Latin); in a bold path the
  trailing `里` follows the last pane name, never the token. Untokened panes: `Apple 账户`, `通用`, `登录项与扩展`.
- "Here's what to try:" `可以这样试试：`; "if it keeps happening" `如果一直这样` (`；` for an English "or");
  `errors.mutation.unexpected` = `errors.eject.unexpected`.
- A runtime name the English leaves unquoted stays unquoted; quote where the English does, or where a Han/Latin name
  meets Han text with no fixed spacing (a destination).

## Conflict-policy buttons and small dialog words (`fileOperations.transferDialog.policySkip`/`.policyOverwrite`, `fileOperations.transferDialog.operationAria`)

`全部跳过` / `全部覆盖` even for one conflict (the policy acts on the set). `operationAria` `操作`, no colon.

## Licensing, AI, and viewer vocabulary (`licensing.*`, `ai.*`, `viewer.*`)

- AI `费用未知` over Microsoft's `成本费`.
- `viewer.saveAs.defaultName` stays ASCII `selection` (a filename base).

## Indexing, downloads, reporter, MTP (`indexing.*`, `downloads.*`, `errorReporter.*`, `mtp.*`)

Index entry `条目` (`个`); `ptpcamerad` / `udev` verbatim; "boring folders" stays playful, `无聊的文件夹`.

## Operation queue catalog (`queue.*`)

- `操作队列` over `传输队列`: it lists deletes, renames, and creations too; same head noun as `操作日志`, so the
  View-menu items pair.
- `后台` over `背景` (a visual backdrop); resume `继续` over `恢复` (macOS: restore a version).
- Queued `等待中`, never `已排队`. Reorder never `移动` (reads as a move operation).

## Double-click the pane background (`settings.behavior.doubleClickPaneNavigatesToParent.*`, `fileExplorer.doubleClickHint.*`)

`窗格背景` in the label, `空白区域` in the description (DC uses both).

## FAT32 too-large-file error (`errors.write.filesTooLargeForFilesystem.*`)

`驱动器` over Finder's `磁盘` (the English says "drive").

## Copy and delete dialog labels and the scan spinner (`fileOperations.shared.scanningTooltip`, `fileOperations.transferDialog.targetWillBeCreatedCopy`/`.targetWillBeCreatedMove`, `queue.row.label`)

`自动` reassures. `queue.row.label` arms all `正在[动词]`; `创建` is the act, `新建文件夹` the menu label.

## Archive browsing (`fileExplorer.archiveEnterMenu.*`, `fileExplorer.readOnly.archive*`, `settings.archives.*`, `errors.mutation.archive*`)

- `压缩文件` over Finder's `归档` (every file manager browses INTO a `压缩文件`; `归档` means filing away). `解压` over
  Nautilus's `提取`.
- Full screen `全屏幕` (AppKit).

## Paste clipboard as a file (`settings.fileOperations.pasteClipboardAsFile.*`, `fileExplorer.clipboard.pastedAsFile*`)

`什么都不做` over Microsoft's `不执行任何操作`. The toast takes the shape of `已将路径拷贝到剪贴板：`; no possessive for
the one clipboard.

## Archive-password dialog and Compress (`fileOperations.archivePassword.*`, `commands.fileCompress.*`, `settings.archives.compressionLevel.*`)

Slider ends `更快` / `更小` (TC's poles as comparatives). `pathErrorNotArchive`: `“.zip”` hugging Han.

## Operation log catalog (`operationLog.*` + `commands.logOperationLog.*`)

Status words are `queue.row.status` verbatim. `再加载 50 条` (`条` for records).

## Network-drive image indexing catalog (`settings.mediaIndex.networkVolumes.*`, `settings.mediaIndex.alwaysIndex*`, `search.imageResults.networkOff/paused`)

`照片` for the user's pictures, `图像` for the feature, the English's own warm/technical split. "gently" `很克制` over
`温和地` (the promise is restraint).

## Ask Cmdr catalog (`askCmdr.*`, `settings.askCmdr.*`, `settings.advanced.logLlmCalls.*`, `settings.section.askCmdr`, `commands.askCmdrToggle.*`)

The list `聊天记录` (WeChat). `token` Latin with `个` (tentative). Usage `用量` over Microsoft's `使用情况`.

## Tool lines (`askCmdr.tool.*`, `askCmdr.toolGroup.*`)

`<place>` names stay bare and spaced (the link marks them). "and N more" → `和另外 N 个` (`等 N 个` would count the
first).

## Rename review + index scope (`askCmdr.renameReview.*`, `settings.mediaIndex.scope.*`)

"needs attention" `需要先处理` (tentative). Importance `重要性` everywhere. `改动` matches the watcher. `重命名循环`
(`周期` is a time period).

## Image-index status badges (`fileExplorer.imageIndex.*`, `settings.mediaIndex.showFileStatusIcons.*`)

Badge `标记` over jargon-y `角标` (tentative).

## Image-index settings + semantic search (`settings.mediaIndex.cards.*`, `.progressSummary.*`, `.semanticSearch.*`, `.clip.*`, `fileExplorer.imageIndex.file.indexing`)

The feature mid-sentence is quoted; the toggle IS the label, unquoted. `搭载 Apple 芯片的 Mac` (apple.com.cn), never
`Apple 硅`. No `约` for a flat size. `file.indexing` = `progressSummary.title`.

## Trash switch + From/To headings (`fileOperations.delete.trashSwitch`/`confirmDelete`, `fileOperations.transferDialog.sourceGroupTitle`/`targetGroupTitle`)

- `来源` / `目标` (TC) over `从` / `到`: coverbs need an object, and the path sits below. In a sentence `目标位置` (bare
  `目标` is "goal").
- `移到废纸篓` and `删除` equal `transferDialog.titleVerbOnly`'s arms.

## Drive-indexing master-switch strings (`driveIndex.*IndexingOff*`, `settings.indexing.masterOffNote`/`overriddenBadge`)

- One quoted pair `在“索引 > 驱动器索引”中开启` over Apple's per-element quotes, for consistency.
- Badge `已随驱动器索引关闭` (a state; bare `随…关闭` reads as an instruction).
- `开启` for a Settings toggle, `打开索引` for the per-drive menu: pick by which switch the string points at.

## Drive-index change check (`indexing.run.changeCheck`, `indexing.step.findFilesChangeCheck`)

Header `检查更改` without `正在`, like its siblings.

## Stalled-transfer notice (`fileOperations.transferProgress.stall*`, `close`)

- `进度`, never `进展`. "stopped moving" `停住不动了`: never `已暂停` (user-caused) or alarming `卡住` (tentative).
- `目标位置` / `来源` asymmetry is fine: they never render together.
- `可以取消它，也可以让它在后台继续运行。` (a bare imperative pair reads as an order).

## Corner progress chip + failure notice (`queue.chip.*`, `queue.failureToast.*`, `queue.row.dismiss*`, `queue.toolbar.dismissAll`)

- Dismiss `关闭` over `清除` / `移除` (both read as deleting). Aria `关闭这项操作的记录`: `关闭这项操作` would mean
  stopping it.
- `完成` wants a noun, so `无法完成拷贝操作`; `other` `无法完成这项操作`.
- The tooltip's `·` is spaced (unspaced joins a name, `史蒂夫·乔布斯`); the count is its own fact, since four `{label}`
  arms can't take an object. Destination `到“{destination}”`, quoted and glued.

## Standalone conflict prompt (`fileOperations.operationConflict.context`/`.pausedNote`)

- `正在移动到“{destination}”` over Finder's `移到` (must match `queue.row.label`; `移到` is for `移到废纸篓`).
- `archive_edit` splits. Generic arm `正在“{destination}”中进行操作` (`处理` wants an object).
- `做出选择` over `回答`, since the title `文件已存在` isn't a question.

## Progress dialog F2 button (`fileOperations.transferProgress.background`/`backgroundAria`)

`后台运行` over bare `后台`: an action like `加入队列`, same width. The aria keeps the label a verbatim substring; don't
"restore" the tooltip's order.

## Quit-while-running gate (`main.quit.*`)

- Finder's quit refusal shape, question last; the heading repeats `仍在进行` on purpose, `进行中` labels a row.
- `清理掉` over `清除` (an index or search) and `删除` (user-asked). `系统重新启动或退出登录` (`系统` keeps it from
  reading as Cmdr's sign-out; never `注销`).
- `继续工作` (never `稍后`, `取消` which cancels the operations, or cold `不退出`) and `立即退出`.

## Usage stats (`settings.analytics.enabled.label`/`.description`, `settings.updates.emailPrivacyNote`, `onboarding.stepBeta.analyticsLede`/`.analyticsTitle`)

No `匿名` (a stable random id isn't anonymous); `一个随机标识符` over an `ID` loan. ❌ Never `假名化` / `匿名化`.

## Awaiting-answer row + rollback confirm (`queue.row.statusAwaitingAnswer`/`.awaitingAnswerTooltip`, `fileOperations.rollbackConfirm.*`, `fileOperations.transferProgress.foregroundBusyToast`/`.rollbackTooltip`)

`需要你回答`, never opening `等待` (the queued status). The prompt `那个问题` (`提示` is the hint banner). `保留文件`
(bare `保留` could mean the operation). The rollback tooltip's Stop `停止`, ❌ `取消` (Cancel keeps finished files).

## Unusable name + rename chain (`fileOperations.validation.nameNotUsable`, `fileExplorer.rename.chainKeptOriginalName*`)

- Chain toast: `{reason}` last after `：`, hung on `“{name}”…也一样` alone (macOS's merged form would bind it to every
  file).
- `nameNotUsable` (Finder) takes no `。`: composed into `{reason}。`

## Suggested ops dialog (`suggestedOps.*`, `commands.suggestedOpsShow.*`, `menu.view.suggestedOps`)

`AI 建议` (the mkdir hints) over `建议的操作`. Approve `批准` over macOS's `接受` (AirDrop). Why `原因：` over
`为什么：`.

## Duplicate (`commands.fileDuplicate.*`)

Finder's own File-menu pair keeps the commands apart: `复制` Duplicate, `拷贝` Copy.

## Native menus (`menu.*`, `licensing.windowTitle.*`, `main.instanceLock.*`)

- Finder's own labels; the Select menu `选择` (Nautilus/Dolphin; no Finder counterpart).
- ⚠️ Finder stays Latin across the whole catalog: switching to `访达` means changing every key at once.
- Changelog `更新日志` in `menu.app.changelog` and `whatsNew.dialog.seeFullChangelog` (one document; Microsoft's
  `更改日志` split them). Busy `（占用中）` over Microsoft's `忙碌`.

## OS-mount fallback notice (`fileExplorer.network.osMountFallback.*`)

Native `内建` (`内置` is built-in hardware); then `系统连接`. `试试直接连接` over `尝试` (keeps Try's "might not work").
Reassure: the share works, only slower.

## Rename/create refusals (`errors.mutation.*`, `errors.volume.*`)

- Top folder `顶层文件夹` (the volume's top), distinct from the chosen `根文件夹`. `因为` over Apple's `由于`.
- timeout `也许仍会生效` (⚠️ still waiting, not a failure); reset `设备的连接已重启` (never the device).
- Across an archive boundary `移出` / `移入`, never `移到`. Vague `东西`, like the English. No-trash names the command.
  `macOS 拒绝把这个项目移到废纸篓。` (`它` has no antecedent under the name field).

## Crash dialog (`crashReporter.dialog.body.*`, `settings.updates.crashReports.description`)

- ⚠️ `.keptRunning` / `.unknown` never say Cmdr crashed or quit: `出现了问题` (AppKit), not `遇到问题`.
  `之后一直在运行`, never present-tense `仍在后台运行`.
- The second sentence drops `崩溃`; `.ended` keeps `崩溃报告`. The setting says `一份报告` for both, label
  `发送崩溃报告`.

## Eject / disconnect error copy (`errors.eject.*`)

- These continue the eject/disconnect failed toast after the colon, so they don't echo its verb.
- Unplug `拔下线缆` (subject `设备`); a timeout isn't failure.
- Either wrapper may be a share or a phone: `X 还在使用那里的某些内容。…，然后再试一次。`, never `这个驱动器` or
  `再次推出`. Eject all → `全部推出` (Finder `N199.1`). Cmdr stays subject, never `我们`.
- A disk image `还开着` (English "open", unlike `挂载着`). Cmdr's bug `发送一份报告`, never `发送错误报告`. Processes
  last, `分别是 {processes}` (`名为…的` can't hold `其他`).

## Trash toast (`fileOperations.trash.*`, `commands.fileGoToTrash.*`, `menu.edit.undoTrash*`)

Undo `撤销`, not `回滚`; the undo label follows Finder's `撤销将…` shape.

## Error-report notes (`errorReporter.amend.*`, `errorReporter.amendedToast.message`, `errorReporter.autoSentToast.viewOrAddNotes`)

`添加到` over bookish `补充`; `已发送的内容` pairs `即将发送的内容`; `查看` reads contents (`显示` would sound like the
View menu).

## Select/deselect dialog (`selection.*`)

- Tooltips front the location: a tooltip needn't open on the button's words, whose accessible name comes from the label.
- `最近的选择` twins `最近的搜索`; `{query}` last so any input reads right.

## Converged drift (`queue.row.dismiss*`, `ui.toast.dismissAria`, `commands.navBack.label`, `fileExplorer.errorPane.goBack`, `askCmdr.decision.verbCopy`, `fileExplorer.summary.fileNoun`)

- Dismiss never `忽略`: macOS keeps it for real ignoring, and on a success toast it told users to ignore what they just
  did.
- `示例：` for "Example:", `例如` only for "e.g."; on disk `占用磁盘` (DC), since `占用空间` also fits logical size.
- Back `返回`, never `后退` (zero macOS hits); home `前往…`, never `打开`. `askCmdr.decision.verbCopy` `拷贝` (`复制`
  collides with Duplicate).

## Deliberate splits (`shortcuts.scope.app`, `onboarding.wizard.back`, `indexing.step.statusDone`, `shortcuts.section.filterModified`, `askCmdr.renameUndo.undone`, `viewer.search.regex`, `ai.local.statusRunning`, `fileOperations.transferProgress.stageScanning`, `ui.select.placeholder`, `fileExplorer.tabBar.unreachableAriaLabel`)

One English word, two Chinese renderings; don't merge:

- Back: navigation `返回`, wizard `上一步`. Done: announced step `完成`, status `已完成`.
- Modified: date `修改日期`, user-changed shortcut `已修改`.
- Put back: trash `放回原处`; an undone rename `已恢复…原来的名称` (nothing moved, so `原处` would lie).
- Regex: chip `正则`, accessible name `正则表达式`. Running: a local server `运行中`, a task `进行中`. Select: command
  `选择`, unset dropdown `请选择`.

## Finish rollback (`operationLog.dialog.rollBackRest`, `operationLog.rollback.partiallyRolledBackNotice`, `fileOperations.rollbackConfirm.titleRest`/`.rollBackRest`, `queue.row.reversalInFolder`, `fileOperations.transferProgress.rollbackTooltipStopAndMoveBack`/`.rollbackAlreadyLandedTooltip`)

- `回滚其余项目` (title byte-matched) over `继续回滚` (`queue.row.resume`).
- `in {folder}` is a trailing `位于 {folder}` (as `downloads.toast.inSubdir`), so the cell never reads as the folder
  being deleted.
- Rolling back a move deletes nothing: `…放回原处`, ❌ `删除`.

## Rollback-done notice (`fileOperations.cancelRollback.*`, `fileOperations.rollbackConfirm.body`)

- `reason.*` shares `askCmdr.renameUndo.skipReason.*`'s shape (`style.md`); only `failed.*` breaks it (the drive
  refused).
- Count `个项目` (created folders count too). Remove what it wrote `删除`; `移除` is out of a list or zip; moving back
  `放回`, never `挪回`.
- `done*`'s all `全部`, with a `=1` arm `这一项` (never `全部 1 个`); ⚠️ never `全部` on `some*`.
- The staged leftover is Cmdr's file: `不完整副本`, `清掉`; retry `下次连接到那里时`, never a time.

## Old WebKit / macOS (`main.oldWebkit.*`, `main.oldMacos.*`)

Frank and light: no apology, no warning. "look off" `不太对`.

## Inspect-file consent (`askCmdr.tool.inspectFile.*`, `ai.cloudConsent.askCmdr.item.contents`, `ai.cloudConsent.askCmdr.contentsRule`)

- No "contents are never sent" promise, because the English dropped it.
- Camera details `相机信息` (Photos.app; `摄像头` / `照相机` are devices). `文本` is file content, `文字` is text in a
  photo.
- `未经你批准，绝不会更改任何文件`.

## Open terminal here (`settings.behavior.openTerminalHereApp.*`, `settings.navigationAndFileOps.card.terminal`)

Identical in menu, palette, and settings; `选取 App…` (a picker).

## git worktree (`errors.git.orphanedWorktree.*`, `settings.fileExplorer.git.showVirtualGitPortal.description`, `fileExplorer.git.size.linkedWorktrees`)

`worktree` (the git feature) Latin, as the `@key` asks, one name everywhere; generic prose `工作树`.

## OOXML row (`settings.archives.ooxml.*`)

`文稿` (Apple), never `文档`; packages `软件包`, wider than the card below's `应用程序包`, as the English contrasts
them.

## Server rows (`servers.*`, `fileExplorer.navigation.connectionTooltip*`/`disconnect*`/`forget*`)

- Try again `重试`, never `再试一次` (`zh-Hant`'s call). Compromised `已泄露` over `已失陷` (tentative).
- Forget saved password `清除保存的密码`, not Apple's Wi-Fi `忽略此网络`. Every Forget alert's button is `忘记`.
  "Nothing gets unmounted" `卸载`: `推出` would read as disconnecting.

## Servers list (`servers.hub.*`, `commands.servers*`, `fileExplorer.navigation.*Pin*`, `shortcuts.scope.servers`/`places`)

- `上次使用时间` (Keychain Access). Type `类型` (protocol), never `种类` (file kind). Signed out never `被拒绝` /
  `认证失败`.
- `等你核对主机密钥` over log-like `等待用户确认`; never `从未`, not `永不` (a setting's "never again").
- Show → `显示` (`前往` only for Go to); `断开服务器连接`, never `推出`. Pin toasts don't say `固定`, like the English.
- Account suffix is a noun label, `身份：{username}`.

## Add-server sheet + host key (`servers.sheet.*`, `servers.hostKey.*`, `servers.paneState.signedOut`/`.signIn`/`.hostKeyChanged*`, `goToPath.dialog.opensServer`/`.addsServer`, `commands.serversConnect.label`)

- `登录 {name}`, no preposition. Passphrase `密码短语` (bare `密码` is the account's).
- Guest `客人` (macOS; `来宾` is Microsoft's): `servers.sheet.connectAsGuest`, `errors.shareList.signingRequired` change
  together.
- `连接方式` over NetAuthAgent's `连接身份` (asks whether to use an account). Never `中间人攻击`.
- Owner `所有者`, not `管理员`; `仍然添加` (like `仍然使用`); a cancelled connect is a state.

## Reconnect + nothing-to-ask (`servers.paneState.reconnecting`, `.signedOutNothingToAsk`)

The subject is the sign-in ("the server signs in" reads as the server logging in); no `认证` / `验证身份`. The shapes
are in `style.md`.

## Pin, trusted keys, ADB settings (`menu.network.pinToSwitcher`/`.unpin`, `servers.pinHint.*`, `settings.servers.*`, `settings.adb.*`, `settings.section.servers`/`.adb`, `settings.appearance.tintSmb.*`)

- Pin `固定`, ❌ `置顶` (move to top); Apple uses `固定` this way. `servers.pinHint.body` quotes the unpin label whole.
- `正在留意接入的手机` (`等待` reads as stuck; tentative); no ADB server or sockets.

## ADB phone states (`adb.*`, `settings.behavior.adbHintDismissed.*`)

- `部` sits deliberately beside `这台服务器` / `这台 Mac`. `Cmdr 找不到 X。` over `无法找到` (absence, not refusal).
- Three unreachable states, three verbs: they show in one spot in turn.
- `等你允许 USB 调试`, not `正在等待用户授权`; `你停止了打开手机。` (`取消` points at Cancel).

## Locked server identity (`servers.sheet.accountLocked`, `fileExplorer.navigation.forgetSecretNoneToast`)

The hint uses the buttons' exact words; `决定了这是哪台服务器`, never `命名` (the form has a Name field). No `过`
("never saved") in the no-password toast.

## Retry totals + server-row menu (`servers.paneState.retryTotalSeconds`/`.retryTotalMinutes`, `menu.network.open`, `menu.network.edit`)

The retry totals keep the `plural` shell, no preposition or `。` (parts of `retryKeepsTrying`). `Cmdr 不会连接到 {name}`
(standing), never `已停止`.

## AI subject (`suggestedOps.agentReason`, `suggestedOps.reversible.moveBack`, `askCmdr.error.notConfigured`, `settings.askCmdr.provider.none`)

The rule is in `style.md`. `AI` in `suggestedOps.*` keeps what the model said apart from what Cmdr checked; ❗ don't
unify.

## Review verb (`askCmdr.wake.*`, `askCmdr.wakeToast.*`)

`复查` (AppKit) is ONLY the approval gate; the why-link `看看原因`, onboarding's `检查后应用`.
`askCmdr.wake.needsFullDiskAccess` contains `search.coverage.setUpFullDiskAccess` verbatim.

## AI provider wizard (`onboarding.cloudSetup.*`)

Endpoint `端点` over Windows' `终结点`; `地址` over `网址` (catalog and macOS ~7:1); `拉取` (`请求` is half of "pull
request").

## Dock nudge + menu (`main.dockPinNudge.*`, `settings.behavior.dockPinNudgeOfferedAt.*`, `menu.dock.*`)

- Dock's `在程序坞中保留` shape; `固定` / `取消固定` (the Dock's items don't pair). `下次登录 Mac 时` (not a server).
- Not reloaded: the icon is placed, only not refreshed, ⚠️ never "not pinned". A managed Dock is lasting.
- `前往文件夹…` (Finder), not `前往路径…`.

## Reveal nudge (`main.revealNudge.*`, `main.revealActivation.*`, `settings.behavior.reveal*`)

Quoted as the settings card names it; the notice explains what happened and where the switch is, ❌ no apology.

## Onboarding (`onboarding.stepBeta.checklist.*`, `onboarding.stepOptional.*`, `onboarding.wizard.stepTooltip`, `onboarding.stepFda.*`, `onboarding.stepAi.*`)

- `加星标` (GitHub zh docs); `仓库`, not `存储库`. `邮件列表`, ⚠️ not the TBX's `邮寄列表` (postal).
- `“本地网络”` quoted with `访问` outside. `第 {step} 步，共 {mandatory}+1 步` (the literal `+1` flags the optional
  step).
- "dumber" `笨不少` (keep the bluntness); `正式发布的 Cmdr 版本`, not `构建`.
- `获取` over `抓取` (crawling) and `下载` (a phone isn't a download); `{doneText} / {totalText}` spaced because the
  units are.

## ADB stale index (`fileExplorer.navigation.driveIndex.tooltipStalePhone`, `indexing.staleDialog.titlePhone` / `.bodyPhone`)

❌ No disconnect (the phone stays plugged in). Never `让索引保持最新` (it may NOT be current). `才` = not before then.

## Root and start folder (`servers.sheet.rootFolder*`, `.startFolder*`, `.nameHelp`, `servers.refusal.startFolderOutsideRoot`/`.rootNotFound`/`.startFolderNotFound`/`.saveUnconfirmed`)

`根文件夹`, never `顶层文件夹` (the volume's top); `起始文件夹` (Safari `起始页`), never `启动文件夹` (Windows
autostart); not `上层文件夹` (a command name; tentative).

## Mount and share-list errors (`errors.mount.*`, `errors.shareList.*`)

`这台电脑`, never `Mac` (Linux too); `发行版` tentative.

## F4 and its text editor (`settings.behavior.textEditorApp.label`, `settings.behavior.textEditorApp.description`, `settings.navigationAndFileOps.card.textEditor`, `fileExplorer.edit.appMissing`, `fileExplorer.edit.launchRefused`)

`文本编辑器` (the class), never the `“文本编辑”` app; `编辑文件时使用` + app, the terminal picker's shape (tentative).

## Drive left mid-operation (`fileExplorer.navigation.driveIndex.driveLeaving`, `indexing.needsFreshScan.afterDisconnect`, `errors.write.deviceDisconnected.sided.destination.copy`, `errors.write.moveNotConfirmed.title`, `fileOperations.leftovers.stagingFolderKept`)

- `{volumeName} 断开了连接，这时 Cmdr 已往…拷贝了 {done} 个文件（共 # 个）` (Finder's `共`). Which drive left rides the
  preposition, not stiff `来源` / `目标位置`.
- Reassurance keeps `都`, else it reads as an aside; `所以什么都没丢失` is the point.
- ❗ `无法确认这次移动`, never "failed": the files may have arrived. The staging folder holds the USER's files: ❌
  `不完整` or a delete; `…原处，也就是在…里` keeps Cmdr from seeming to move them.

## Favorites menu (`commands.favoritesOpen.label`/`.description`, `commands.favoritesOpenByNumber.label`, `commands.favoritesAdd.description`, `fileExplorer.navigation.favoritesAddCurrent`/`.favoritesAlreadyAdded`/`.favoritesCantAddHere`, `menu.go.showFavorites`, `shortcuts.scope.favoritesMenu`)

- One name, `个人收藏`, never `收藏夹` / `书签`; never `…选择器` / `…面板`; classifier `项` (`个个人收藏` doubles).
- `前往` needs an object; fold state `展开`, never `打开`. `favoritesCantAddHere` pairs `favoritesAlreadyAdded`, reason
  after `：`, no `。`.

## Select all of the same kind (`menu.select.sameKind`/`.allFolders`/`.sameExtension`/`.noExtension`, `commands.selectionSelectSameKind.*`, `menu.context.selection`)

Kind `种类` (Finder); `menu.context.selection` the noun `选择`, same as the menu.

## A press that left the selection alone (`fileExplorer.selection.stillUpdatingToast` / `fileExplorer.selection.neverReadyToast`)

`选中状态没有变化`, ❌ not `选中的项目没有变化`: that also reads as "the selected files themselves didn't change". The
rest matches `fileOperations.transferProgress.rowsStillSettlingToast` and its sibling.

## The title-bar full-disk-access badge (`onboarding.fdaBadge.*`)

`没有` over `无` (must equal `onboarding.stepAi.bannerTitle.denied`; the aria opens with it); no feature name.

## The trash refusal dialog (`errors.write.trashRefused.title` + its `message.*` / `suggestion.*` siblings)

The count reads `# 个项目` / `有 # 个项目留在了原处`, ❌ `…里有 # 个` (reads as "only some"). The one `other` branch
also reads 1, so no `它们` / `这些项目` after it (`所以项目留在了原处`). The badge is quoted from
`onboarding.fdaBadge.label`.

## Cloud-only delete warning (`fileOperations.delete.cloudOnlineOnlyMixedWarning` / `fileOperations.delete.cloudOnlineOnlyAllWarning` / `fileOperations.delete.cloudOnlineOnlyHandedBack`)

- Prose `只在云端`; names keep Finder's `仅存在云端`.
- Four facts stay: trash downloads first; so only Delete is offered; no copy in the trash but the cloud keeps one (❌
  never "still in the trash"); the ways out. The all-online variant drops "deselect"; both `<strong>` stay.

## Share not on server (`fileExplorer.network.osMountFallback.shareNotOnServer`, `fileExplorer.pane.directConnectionShareNotOnServerToast`)

Retrying can't help: no `暂时`, no `再试一次`; over system-fault `不会自动恢复`; no ratio.

## Look-alike names (`fileOperations.transferProgress.lookAlikeHint`, `errors.listing.ambiguousName.explanation`, `errors.volume.ambiguousName`)

❌ `编码` / `规范化` / `Unicode` (tentative). Error prose keeps spoken `改名` / `上一级文件夹`.

## Cloud AI consent (`ai.cloudConsent.*`, `askCmdr.gate.*`)

`允许使用云端 AI` (`使用` supplies the verb); quote it verbatim wherever referenced. `AI 服务` stays distinct from
`提供方`.

## Open With / Share loading rows (`menu.context.openWithLoading`, `.shareLoading`, `.shareNone`)

The empty row takes macOS's `没有服务可应用` shape.

## Apple app and product names Apple localizes (`settings.advanced.showSafeSaveFiles.description`, `errors.provider.iCloud.*`, `errors.listing.emptyRootICloud.*`, `shortcuts.system.finderSearch`)

Third-party "Drive" products keep their Latin names; Apple's are in `style.md`.

## Whole-catalog wording rules (`viewer.saveAs.*`, `viewer.copyDialog.*`, `settings.onboarding.completed.label`, `onboarding.wizard.restart`, `onboarding.stepFda.postAction.body`, `queryUi.results.live.foldersScanned`)

`存储` only for data on a drive. Restart buttons `重新启动` (Apple), quoted to match; prose may say `重启`. Scanned
folders `已扫描`, not `已查看`.

## Source not removed (`errors.write.sourceNotRemoved.*`, `errors.write.permissionDenied.*.source*`, `errors.write.deletePending.message`)

Cmdr's failed step `移除`, the user's `删除`; `什么都没丢失` repeats `deviceDisconnected.sided.destination.copy`, not
`originalsKeptAside`.

## Managed settings (`settings.managed.*`, `ai.managed.*`, `updates.status.managedOff`, `errorReporter.dialog.managedOff`)

`由你的组织管理` (Apple MDM); plain, no apology. Off card value `关闭` (`settings.ai.provider.opt.off`).

## Multi-rename (`multiRename.*`, `commands.fileMultiRename.*`, `menu.file.multiRename`)

TC zh-CN labels: mask `名称规则` (not DC's `掩码`). `查找` / `替换为` (Finder BulkRename, TC), not `搜索`; status
`状态`, not `备注`.

## NFS export (`servers.sheet.nfs*`, `servers.refusal.export*`, `servers.refusal.reservedPortRequired`, `servers.sheet.identityLockedNfs`)

- Export `共享文件夹` (Synology DSM zh-CN) over `导出` (a data-export button); the port switch quotes Synology.
- uid/gid `用户 ID` / `群组 ID` (Finder Get Info; `分组` is rows).

## Range editor (`multiRename.rangeEditor.*`)

- Range editor: `起点` / `终点` (a position, not the counter's `起始值`); ordinals `第 # 个` / `倒数第 # 个`, `=1` →
  `最后一个`.
- Media fields (`multiRename.mediaField.*`): music names follow Music.app zh_CN, photo ones Photos/Spotlight; a field is
  TC's `字段`. Camera model is `型号`, never the AI `模型`.

## Security notices (`securityNotices.updateNotGenuine.*`, `updates.failure.notGenuine`, `servers.paneState.guestSessionRefused*`)

- Genuine `真正的`: a real release, never `正版` (piracy). Guest session `客人会话`, pairing `以客人身份连接`. Both
  await a native read (`review-queue.md`).

## Tell me about this (`aboutThis.*`, `commands.fileTellMeAbout.*`, `menu.file.tellMeAbout`, `ai.cloudConsent.aboutThis.*`)

- Command `介绍一下这个` (a spoken request); AI take and deeper read share `解读`.
- Recorded claims `据 macOS 记录，…`; Finder folder names quoted; notarization ticket `公证票据` (Apple CN developer
  docs), tentative.

## Compare by content (`compare.*`, `commands.compare*`, `commands.fileCompareByContent.*`, `menu.file.compareByContent`, `settings.compare.*`)

- Command `按内容比较` (like `按名称选择`; Double Commander `比较文件内容`). A change block and a difference are one
  thing: both `差异`, counted `处` (Double Commander `下一处差异`).
- Whitespace `空白` (macOS TextFinder); line ending `换行符` (macOS / Microsoft line break), tentative.

## Themes (`settings.theme.*`, `commands.viewReloadTheme.*`, `settings.appearance.card.theme`)

- `主题` is only the color theme; the light/dark/system row is `浅色或深色模式` over `主题模式` (reads as a mode of the
  theme file) and `外观` (the section name). The card heading stays `主题`. Cmdr's own look is `样式`, never `外观`; a
  problem in a file is counted `处` (like `差异`); a TOML section `节`, a key `键`.

## 打开多个选中的文件（`fileExplorer.openSelection.*`）

标题用 `没有打开` 而不是 `没能打开`：有些文件是 Cmdr 有意不打开的（程序、脚本），有些稍后仍可能打开。`reason.*`
省略宾语，下面列一个或多个文件名都通顺。
