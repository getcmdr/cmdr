# zh-Hant decisions

Distilled rulings: "X over Y because Z". Style: `style.md`; open questions: `review-queue.md`.

Sources: **AP-TW** / **AP-HK** = macOS Finder + AppKit + SystemSettings; **AP live** = installed macOS bundles (macOS
26.6.2; `../reference-pile/how-to-mine.md` § "No pile on this machine"); **MS** = Microsoft zh-Hant TBX; **NAU** /
**DOL** / **THU** = Nautilus / Dolphin / Thunar zh-TW; **TC** / **DC** = Total / Double Commander zh-TW; **AOSP** =
Android `values-zh-rTW`. Reopen only with evidence of that weight.

## The get-it-back words (`menu.edit.undo`, `fileOperations.trash.undoAction`, `askCmdr.renameUndo.*`, `operationLog.dialog.rollBack`/`finishRollBack`, `fileOperations.rollbackConfirm.*`, `fileOperations.transferProgress.rollback*Tooltip*`)

- Undo and Rollback share one dialog, so they differ (`還原` / `復原`); MS's `還原` for restore collides in our catalog.
- "Undo" of a rollback act is `復原`: the act decides. A name change back never `放回原處` (nothing moves); rolling back
  a move is `放回原處`, never `刪除`.
- Finish rolling back `完成復原`: `繼續` is spent on `queue.row.resume`.

## What a cancelled rollback reports (`fileOperations.cancelRollback.*`, `fileOperations.rollbackConfirm.body`, `operationLog.rollback.partiallyRolledBackNotice`, `queue.row.reversalInFolder`)

- Skipped `維持原樣`; the named/counted pair copies `askCmdr.renameUndo.skipReason.*`, so both reason lists read as one
  feature. ❌ Never merge into one plural.
- Removed `刪除`, ❌ `移除` (Apple: takes out of a list), matching the dialog's promise.
- `done*` names the set, `some*` only counts: ❌ don't collapse. `done*` has an `=1` arm: `全部 1 個` reads wrong.
- The rest names its place (`複製過去的地方`): bare "still there" reads as `原處`, the opposite.
- `stagedLeftover.*`: `不完整副本`, cleared `清掉` (Cmdr's files, not the user's); retry `下次連線到那裡時`, never a
  time.
- `in {folder}` is trailing, unquoted `位於 {folder}`: a preverbal `在…中` can't fit, and `位於` marks a place, not the
  target.

## An unfinished move's staging folder (`fileOperations.leftovers.stagingFolderKept`)

`還沒完成的移動`: `未完成` is the failed status label. ❌ `留在原處` (the files aren't where they started). They're
complete and the user's own: ❌ not `不完整副本`, never hint they can go.

## Failure-sentence shapes and busy tooltips (`fileExplorer.navigation.ejectBusyTooltip`, `.disconnectBusyTooltip`, `adb.disconnectBusyTooltip`)

- `無法…，因為…。` (default); `因為…，無法…。` when the user can fix the reason; `…，因此無法…。` when a named actor
  blocks. Recovery ends `然後再試一次。` (AP-TW).
- Busy tooltips: `Cmdr 還在處理這個 Y 上的檔案。完成後再X。`

## metadata: `中繼資料` (`errors.listing.attributeNotFound.*`)

AP-TW `後設資料` and AP-HK `元數據` split; MS `中繼資料` is the only form tagged for both.

## Keychain and keyring: `鑰匙圈` (`ai.secretError.*`, `fileExplorer.network.share.credentialsStoredLocally`, `servers.sheet.remember`)

Also a Linux keyring; Apple has zero `金鑰環`. `記住在鑰匙圈中` is quoted verbatim by `servers.sheet.needsStoredSecret`.

## Repository: `存放庫` (`errors.git.*`, `onboarding.stepBeta.checklist.star`)

MS's source-control sense; `儲存庫` claimed GitHub's UI without proof; MS `儲存機制` is a data store.

## Go forward: `往前` (`menu.go.forward`, `commands.navForward.label`)

Finder's Go menu `返回` / `往前`; System Settings' `前進` is a VoiceOver description.

## Classifiers and list compounds (`errors.volume.notConnected`, `main.oldWebkit.body`, `errors.mount.unsupportedProtocol`, `settings.mediaIndex.progress.local`, `commands.tabMcpAction.label`)

`這支手機` (AOSP), `這台電腦` for a computer in general. Pane tab action `動作`: `操作` is file work.

## Selection (`selection.*`, `menu.select.sameKind`/`.allFolders`/`.sameExtension`/`.noExtension`, `commands.selectionSelectSameKind.*`, `menu.context.selection`)

- Recent selections `最近的選取`: `選取範圍` is the SET of selected files (`menu.context.selection`); these rows are
  past queries.
- Tooltips front the locative. Mask spaced; `{mode}` is spaced: it can arrive as `AI`.

## Ask Cmdr looks inside files (`askCmdr.tool.inspectFile.*`, `ai.cloudConsent.askCmdr.item.contents`/`contentsRule`, `askCmdr.empty.hint`, `settings.askCmdr.intro`)

- "Look inside" `查看…裡的內容`; `讀取` only where English says "read".
- Camera details `相機資訊` (Photos), ❌ `EXIF 資料`: consent copy is plain language. Photo place `拍攝地點`, a path's
  `位置`.
- Archive `封存檔`, ❌ zip-only `壓縮檔`.
- Rail, settings intro, and consent make one promise in one wording; `任何檔案`, not `任何東西` (it writes its own
  notes).

## Tool lines name their target (`askCmdr.tool.*.doing`/`.done`/`.tried`, `askCmdr.tool.outcome.*`, `askCmdr.toolGroup.*`)

- A place goes before the verb; `.tried` is `沒能…` (calm, never `失敗`), so it can't read as landed. Outcomes quote the
  settings names. Tool call `工具呼叫`, counted with `次`.

## System Settings pane names (`errors.git.*`, `errors.provider.*`, `*.emailPlaceholder`, `common.attachEmailPlaceholder`)

In a bold path, a trailing `裡` attaches to the last Han pane name, never to the token. `Apple 帳號` spaced against
Apple.

## Blocking and old-OS notices (`main.oldWebkit.*`, `main.oldMacos.*`)

Quit `結束` (AppKit), ❌ zh-CN `退出`. "Look off" `不太對` (casual, dodges `錯誤`).

## Terminal and text editor pickers (`settings.behavior.openTerminalHereApp.*`/`textEditorApp.*`, `settings.navigationAndFileOps.card.terminal`/`textEditor`, `fileExplorer.edit.appMissing`/`launchRefused`)

`選擇 App⋯` (Apple's form with our `App`). `文字編輯器` is a category, ❌ not TextEdit (that arrives in `{app}`).

## git worktrees (`errors.git.orphanedWorktree.*`, `settings.fileExplorer.git.showVirtualGitPortal.description`, `fileExplorer.git.size.linkedWorktrees`)

`worktree` stays Latin (`@key`; every locale keeps it); a generic working tree `工作目錄樹`.

## Sort by relevance: `關聯性` (`fileExplorer.columns.sortByRelevance`)

`依關聯性排序`, like `依名稱排序`. Music's `相關資訊` is "related info".

## Documents and packages (`settings.archives.ooxml.*`)

`文件` and bare `套件` (Finder `顯示套件內容`), wider than `App 套件`, as English contrasts them.

## Servers (`servers.hub.*`, `commands.servers*`, `fileExplorer.navigation.server*Toast`/`.forget*`, `fileExplorer.network.share.*`, `fileExplorer.network.browser.*Host*`)

- Places `位置` (Finder's Locations), ❌ `地點` (geographic).
- Never `從未使用`: AP-TW's bare `永不` is future "never".
- Status cells: `style.md` § Notes and decisions. Signed out is a state: no `無法`.
- A server's classifier `部` (tentative, from `這部 Mac`).
- Signed in as `以 {username} 身分登入`: a bare `以 X 身分` dangles.
- Forget `忘記` everywhere, hosts too. Confirm bodies name the object, never a pronoun on the insert.

## Server sheet and host key (`servers.sheet.*`, `servers.hostKey.*`, `servers.refusal.passwordMissing`/`.export*`/`.reservedPortRequired`, `servers.paneState.signedOut`/`.signIn`/`.notConnected`/`.hostKeyChanged*`/`.retryTotal*`, `goToPath.dialog.opensServer`/`.addsServer`, `commands.serversConnect.label`)

- Button `連線`, command `連接伺服器⋯`: Finder's own split.
- Passphrase `密語` (Apple), ❌ `通行密碼`, ❌ `密鑰`. A server's "key" is always `主機金鑰`, or it reads as an API key.
- Owner `擁有者`, ❌ `管理者` (a home NAS is the user's own). Reinstalled `重新安裝過`, ❌ slang `重灌`.
- Root folder `根資料夾`, ❌ `根目錄`; start folder `起始資料夾`, ❌ `開始位置` (`位置` is Places) or `啟動資料夾`
  (Windows Startup).
- Won't connect `Cmdr 不會連線到 {name}` (a standing refusal, ❌ `停止`). Add anyway `仍要加入` (Apple). Optional `選填`
  (`可選` = a step).
- NFS export `共享資料夾` (Synology), ❌ `匯出`. Privileged port `特殊權限連接埠`; the NAS option quotes Synology.

## Reconnecting and the nothing-to-ask line (`servers.paneState.reconnecting`, `servers.paneState.signedOutNothingToAsk`)

A state is `重新連線` (Apple); Apple's `重新連接` is the "plug it back in" imperative. The user's own login key is bare
`金鑰`, ❌ `主機金鑰`. `重試` only on a short button.

## Pin hint, host keys, ADB page (`menu.network.pinToSwitcher`/`unpin`, `servers.pinHint.*`, `settings.behavior.serversPinHintSeen.*`, `settings.section.servers`/`adb`, `settings.summary.servers`/`adb`, `settings.servers.*`, `settings.adb.*`, `settings.appearance.tintSmb.*`)

- The unpin label is quoted exactly in `servers.pinHint.body`.
- "Getting long" `越來越長了`, ❌ Apple's `過長` (a verdict; this is a nudge). Got it `知道了`, ❌ `瞭解`.
- `已找到，位於 {path}` (long path last). "Watching for phones" by effect: Apple's Watching is video.

## Android pane and USB debugging hint (`adb.connect.*`, `adb.readiness.*`, `adb.hint.*`, `adb.disconnect*`, `settings.behavior.adbHintDismissed.*`)

- Phone-side words follow AOSP, quoted; tap `輕觸`.
- Link "How" `怎麼開啟？` (bare `如何` doesn't stand). "You stopped opening your phone" `你停止了…`, ❌ `取消` (the
  Cancel button).

## A locked server identity (`servers.sheet.accountLocked`, `servers.sheet.identityLockedNfs`)

Verbs match the controls (`忘記`, `加入`). `決定了這是哪個伺服器`: `命名` reads as the Name field.

## Server row menu (`menu.network.open`, `menu.network.edit`, `fileExplorer.navigation.forgetSecretNoneToast`)

Open as `menu.file.open`; edit as `commands.serversEdit.label`; siblings' `已儲存的密碼` verbatim.

## AI copy's subject: `Cmdr` / `AI`, `Ask Cmdr` for the panel only (`suggestedOps.*`, `settings.askCmdr.*`, `askCmdr.error.notConfigured`, `ai.cloud.askCmdrOverrideHint`)

Where English names the agent, follow it: "the built-in agent" `內建代理程式`, "the agent" / "an agent" `代理程式`
(`activity.*`, `suggestedOps.refusal.*.suggestion`, `ui.startedElsewhere.agent`). The dialog is `AI 建議`. Its "Why:"
label `理由：` (❌ `為什麼：`, onboarding's question) stays apart from `Cmdr 知道的事實` (model's claim vs what Cmdr
verified): ❌ don't unify. Chatting `聊天`; the chat as subject `對話`.

## Status-corner AI hints, `同意`, `上下文` (`askCmdr.wake.needsFullDiskAccess`, `settings.askCmdr.proactive.description`, `settings.ai.localContextSize.label`/`tooltipLocal`, `askCmdr.error.localWindowTooSmall`, `askCmdr.event.contextTrimmed`)

Approve `同意` everywhere. `needsFullDiskAccess` contains `search.coverage.setUpFullDiskAccess` verbatim, as its `@key`
asks. Context `上下文`: Apple has no LLM sense, MS the only fit. Tentative.

## AI provider setup wizard (`onboarding.cloudSetup.*`)

The endpoint URL field `端點網址`; `位址` stays an IP or network address. Pull `提取` (MS).

## The Dock nudge and the Dock menu (`main.dockPinNudge.*`, `settings.behavior.dockPinNudgeOfferedAt.*`, `menu.dock.*`)

- Configuration profile `設定描述檔` (Apple), ❌ MS `組態設定檔`.
- On the Dock, Dock.app's items, ❌ `釘選` (Cmdr's own UI): `unpinNote` sends the user to that exact item.
- Results never say `失敗`; `addedButDockDidNotRestart`: icon placed, redraw pending.
- `前往資料夾⋯` stays apart from `前往路徑⋯`.

## Show in Finder takeover (`main.reveal*`, `settings.behavior.reveal*`, `settings.revealHandler.notProductionBuild`)

Quoted, as the card. "For a while now" `有一陣子了`, ❌ a day count. Released `正式發行的 Cmdr 版本` (MS), ❌ `建置`.

## Onboarding checklist and toggles (`onboarding.stepBeta.*`, `onboarding.stepOptional.*`, `onboarding.moreAbout`, `onboarding.wizard.*`)

- GitHub `star` stays Latin, counted `顆星` (MS). Mailing list `郵寄清單`, ❌ `電子報`. Bug `問題`, ❌ `錯誤`.
- `進一步了解「{topic}」`: brackets mark a UI name and settle the spacing.
- `<alpha>` badge `標記`, ❌ `徽章` (achievements) / `標籤` (tag). `{mandatory}+1` is literal.
- Fetch (viewer pulls a temp copy) `取得`, ❌ `下載` (a phone or archive isn't a download).

## The phone's stale-index hint (`fileExplorer.driveStatus.note.phoneUnwatched`, `indexing.staleDialog.*Phone`)

Copies the drive family; only the cause changes: `不會…告訴 Cmdr` (❌ `通知`, the macOS notification), ❌ a disconnect;
no unpromised `即時`.

## Mount and share-list sentences (`errors.mount.*`, `errors.shareList.*`, `fileExplorer.pane.directConnectionShareGoneToast`, `servers.refusal.accountNotPermitted`)

NetAuthAgent's bare `共享` takes `資料夾` here; a Linux distribution `發行版` (tentative).

## A share the server says doesn't exist (`fileExplorer.network.osMountFallback.shareNotOnServer`, `fileExplorer.pane.directConnectionShareNotOnServerToast`)

Waiting can't help: no `現在`, no `再試一次`.

## A drive gone mid-work (`fileExplorer.navigation.driveIndex.driveLeaving`, `indexing.needsFreshScan.afterDisconnect`, `errors.write.deviceDisconnected.*`, `errors.write.moveNotConfirmed.*`)

- Title `中斷連線`, body `斷線了`: the family's split, not drift.
- Sided bodies never label source or target; they say where the files are and `什麼都沒被丟掉`.
- An unconfirmed move isn’t a failure: Cmdr kept the originals on purpose; `原處` fits, since those files never left.

## The favorites menu (`commands.favoritesOpen*`, `commands.favoritesAdd.description`, `fileExplorer.navigation.favorites*`/`.switcherFavorites`/`.favoriteUnreachable.*`, `menu.go.showFavorites`, `shortcuts.scope.favoritesMenu`)

- `喜好項目選單`, `卷宗切換器`, `指令面板` stay apart: ❌ `面板`, `清單`, or `切換器` here.
- `顯示喜好項目` (`開啟` opens files).
- Can't add here: no protocol names.
- Off in Settings names the support: `手機已關閉` reads as powered off.

## Eject refused (`errors.eject.unmountRefusedBy*`, `errors.eject.otherApps`, `.otherProcesses`)

- Names stay bare, against AppKit's `「%@」`: a joined list can't be quoted per item.
- A wrapper may concern a share or a phone: `X 還在使用那裡的某些內容。…，然後再試一次。`, ❌ `這個磁碟機`. Eject all →
  `全部退出` (Finder `N199.1`); Cmdr stays subject, ❌ `我們`.
- `…，分別是 {processes}。`, ❌ `名為…的程序` (the list can end `其他程序`).

## The full-disk-access badge (`onboarding.fdaBadge.*`, `onboarding.stepAi.bannerTitle.denied`)

TW `完全取用磁碟` over HK `完整磁碟取用`, bracketed as the System Settings item.

## The trash refusal dialog (`errors.write.trashRefused.*`, `errors.write.*.title.trash`)

- A count reads `# 個項目` / `有 # 個項目留在原處`, ❌ `…裡有 # 個` (reads as only some); X of Y is
  `# 個檔案中的 {done} 個`. The one `other` branch also reads 1, so no `這些` / `它們` after it (`所以項目留在原處`).
- Badge `警告標記` (tentative), ❌ `標籤`. Its text holds brackets, so a colon introduces it, ❌ nested `『』`.

## Online-only delete warnings (`fileOperations.delete.cloudOnlineOnly*`)

Four facts stay: the Trash downloads first, so only Delete is offered; no copy lands in the Trash; the cloud keeps its
own; the way out.

## Look-alike names on a server (`fileOperations.transferProgress.lookAlikeHint`, `errors.*.ambiguousName*`)

`寫法不同`, ❌ `拼法` (pinyin). `重音符號`, ❌ bare `重音` (stress).

## The cloud AI toggle (`ai.cloudConsent.*`, `askCmdr.gate.*`)

Allow `允許` (TCC's button), ❌ `同意` (approve); mentions quote the label verbatim. `AI 服務` stays apart from
`提供者`.

## Open-with and Share loading rows (`menu.context.openWithLoading`, `.shareLoading`, `.shareNone`)

`沒有分享選項` (macOS `沒有可套用的服務`).

## 移動完成了，原本的檔案卻還在（`errors.write.sourceNotRemoved.*`、`errors.write.permissionDenied.*.source*`、`errors.write.deletePending.message`）

Cmdr's failed step `移除`, the user's `刪除`.

## Managed by organization (`settings.managed.*`, `ai.managed.*`, `updates.status.managedOff`)

`由你的組織管理` (Apple MDM); the card's Off is the state `已關閉`, ❌ the option `關閉`. IT team `IT 人員` (no
possessive).

## Size units (`common.sizeUnit.*`, `settings.appearance.fileSizeFormat.*`)

`KiB` / `kB` stay Latin (DOL, MS), ❌ `KB`.

## Text caret and hover (`multiRename.placeholderHelp.counterEditHint`)

Caret `插入點` (Apple), ❌ `游標` (our pane cursor).

## Spoken counts (`fileOperations.transferProgress.*ValueText`, `viewer.pull.progress`, `settings.sidebar.matchCount`)

X of Y `{doneText}，共 {totalText}`, ❌ `/`. Section `區段`, ❌ `部分` (= partly).

## Tell me about this (`commands.fileTellMeAbout.label`, `aboutThis.verdict.*`, `aboutThis.standardFolder.*`)

AI take `AI 看法`, labeled `由 AI 撰寫`. Standard folders quote Finder's names (`「使用者」` TW over HK `用户`).
Notarization ticket `公證票證` (tentative).

## 開啟多個選取的檔案（`fileExplorer.openSelection.*`）

標題用 `沒有開啟` 而非 `無法開啟`：有些檔案是 Cmdr 刻意不開（程式、指令碼），有些之後仍可能開啟。`reason.*`
省略受詞，下面列一個或多個檔名都通順。

## Extract (`fileOperations.extract.*`, `transfer.extract.*`)

A folder of its own is `解壓縮到…資料夾`, never `把封存檔放進…` (reads as moving the archive). “Next free name” names
the result, `名稱加了編號的新資料夾`.

### Editing remote files (`remoteEdit.*`, `main.quit.*Edits*`, `settings.remoteEdits.*`)

- Save back `存回`, putting back the original `換回原本的版本`: `放回原處` would say that the file moved.
- The person's edit is `改動`, the act `編輯`, somebody else's change `有了更動`, so the two sides never blur.
- "The server's version" is `伺服器上的版本` (`zip 裡的`, `裝置上的`): a bare `的` reads as the server software's
  version.
