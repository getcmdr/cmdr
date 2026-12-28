# vi decisions

Distilled rulings behind `terms.json`, each defending a form against a well-meant "fix". Evidence tiers: macOS (pile or
live bundles) over Microsoft over GNOME / Thunar / Dolphin / Total Commander; catalog consistency over a pile-ideal form
that would fork a term.

## Tên mục Cài đặt (`settings.section.*`, `shortcuts.scope.*`, `fileExplorer.navigation.group*`)

- Naming a section, group, or scope copies these labels verbatim; two-part names join with `&`. The AI family
  (`ai.translateError.*`, `ai.cloudConsent.*`, `askCmdr.gate.*`) and `fileExplorer.quickLookHint.configurable` keep EN's
  `>` (their `@key`).

## Giọng lỗi: các cụm đã chốt (`errors.*`, `updates.failure.*`, `licensing.error.*Hint`)

- The style digest's error phrases beat the word-for-word `Đây là những cách để thử:`, the MS-register
  `Đã xảy ra sự cố không mong muốn`, and the bureaucratic `Vui lòng`. "fixes" → `việc khắc phục`, except David's
  `sửa lỗi` (`onboarding.stepBeta.openBeta`).

## Trạng thái hàng đợi (`queue.row.status`, `operationLog.status.*`, `operationLog.tree.status*`, `operationLog.initiator.*`, `indexing.eta.*`)

- Queue and log share the queue's status set; "Couldn't finish" → `Chưa hoàn tất được` (macOS). AI client →
  `Máy khách AI` (pairs with `máy chủ`).

## Nhãn macOS khi thiết lập (`onboarding.stepFda.*`, `onboarding.stepOptional.*`, `onboarding.stepAi.*`)

- Copy Finder / System Settings exactly. `Chấp nhận kết nối đến` has no pile source: best effort.

## Bấm đúp vào nền khung (`fileExplorer.doubleClickHint.*`, `settings.behavior.doubleClickPaneNavigatesToParent.*`)

- "I like it" → `Tôi thích` (the user speaking). Pane background → `nền khung`.

## Tệp quá lớn cho hệ thống tệp (`errors.write.filesTooLargeForFilesystem.*`, `fileOperations.errorDialog.tooLargeAndMore`)

- A drive holding files → `chứa` over `lưu trữ` (reads as archiving); too large for X → `quá lớn đối với X` (GNOME).

## Hộp thoại sao chép (`fileOperations.transferDialog.*`, `fileOperations.delete.trashSwitch`, `.confirmDelete`, `queue.row.label`)

- `transferDialog.policy*` keep an `=1` arm because the WORDING changes ("Skip" vs "Skip all").
- `delete.trashSwitch` reads exactly like `titleVerbOnly`'s trash arm. From / To → `Từ` / `Đến` (TC).

## Duyệt và chỉnh sửa tệp nén (`fileExplorer.archiveEnterMenu.*`, `fileExplorer.readOnly.*`, `settings.archives.*`, `fileOperations.archivePassword.*`, `errors.listing.archiveUnreadable.*`)

- zip / tar / 7z → `tệp nén` over GNOME `kho lưu trữ` and macOS `Bộ lưu trữ` (both read as backup storage).
  `settings.archives.*.description` share one frame.

## Nén (`commands.fileCompress.*`, `fileOperations.transferDialog.toggleCompress`, `.confirmCompress`, `.pathErrorNotArchive`, `settings.archives.compressionLevel.*`)

- The NEW archive Compress writes is `tệp lưu trữ` (Finder `Tệp lưu trữ Zip`); a browsed archive stays `tệp nén`: two
  objects.

## Dán thành tệp (`settings.fileOperations.pasteClipboardAsFile.*`, `fileExplorer.clipboard.pastedAsFile*`)

- "as a file" → `thành tệp` over `dưới dạng`: tighter, and it says "turn into".

## Nhật ký thao tác (`operationLog.*`, `commands.logOperationLog.*`)

- Every rollback state uses `hoàn tác`, so the column is one scale.

## Ask Cmdr (`askCmdr.*`, `settings.askCmdr.*`, `settings.advanced.logLlmCalls.*`, `commands.askCmdrToggle.*`)

- Archive a chat → `Lưu trữ` (Finder), never `tệp nén`. free → `miễn phí` over MS `tự do`; estimate → `ước tính` over
  `báo giá` (a quote).
- The "file history" tool reads the operation log → `lịch sử thao tác`. Consent items take no final period.

## Lập chỉ mục hình ảnh (`settings.mediaIndex.*`, `fileExplorer.imageIndex.*`, `search.imageResults.*`)

- A photo NAS → `kho ảnh`, never `tệp nén`. `drive.indexing` fronts `Trên ổ đĩa này, …` to avoid a double `trên`.

## Xem lại việc đổi tên hàng loạt (`askCmdr.renameReview.*`)

- needs attention → `cần được xem lại` (macOS never says `chú ý`). Ask Cmdr to → `nhờ Cmdr` over `yêu cầu` (formal,
  makes the brand an object).
- cycle → `chu trình` (graph sense) over `chu kỳ` / `vòng tròn`.

## Lập chỉ mục đang tắt (`fileExplorer.navigation.driveIndex.refusedIndexingOff`, `.tooltipIndexingOff`, `.menuIndexingOffNote`, `settings.indexing.masterOffNote`, `.overriddenBadge`)

- A flat state. "Off with X" → `Tắt theo X`.

## Tên tiện ích macOS, mục chia sẻ, liên kết mềm, beta công khai (`errors.listing.*`, `settings.network.*`, `settings.behavior.*Seen.*`, `queryUi.results.live.*`, `settings.mediaIndex.*`)

- Utility names verified on macOS 27.0 (each app's `.loctable`, 2026-09-24). A search-walk scan → `quét`, walking →
  `duyệt`.

## Lẻ (`commands.handler.zoomResetHintMenu`, `askCmdr.error.notConfigured`, `askCmdr.wake.needsApiKey`)

- macOS sidebar → `thanh bên`; Cmdr's side panel → `khung bên`. preset → `giá trị đặt trước` (bare `đặt trước` reads
  "reserved").
- Azure deployment / resource: MS's own product, so MS outranks macOS. `View > Zoom > 100%` stays English (its `@key`).

## Kiểm tra thay đổi (`indexing.run.changeCheck`, `indexing.step.updateFileList`, `fileExplorer.navigation.driveIndex.tooltipCoalescedCheckRunning`)

- Run-kind headers are verb phrases (`Kiểm tra thay đổi`, like `Cập nhật nhanh`).

## Lần truyền bị đứng yên: thông báo trên hộp thoại + hàng đợi (`fileOperations.transferProgress.stall*`, `fileOperations.transferProgress.close`)

- no progress → `không có tiến triển` over macOS `tiến trình` (an OS process here) and MS `tiến độ`; the bar stays
  `tiến trình`. stopped moving → `đang đứng yên` over `đã dừng` (it hasn't) and `treo` (a crash). still open →
  `vẫn đang mở` over `đang được sử dụng` (something ELSE holds it).

## Đường dẫn đã sao chép (`fileExplorer.clipboard.copiedPath`)

- The path sits on its own line, so the sentence ends in a colon, no `nó`.

## Hàng đợi thao tác: "operation queue" (`queue.windowTitle`, `queue.heading`, `queue.list.aria`, `queue.row.*`, `commands.queueShow.*`, `fileOperations.transferProgress.queue*`)

- It lists every job kind, so `Hàng đợi thao tác` (pairs with `Nhật ký thao tác`); the copy / move dialog keeps
  `lần truyền`.
- Bare plural heading → `Các thao tác`: a bare `Thao tác` collides with `transferDialog.operationAria`. The queued toast
  repeats `thao tác` because a `nó` would bind to the jobs ahead.

## Huy hiệu tiến trình ở góc + thông báo chưa hoàn tất (`queue.chip.*`, `queue.failureToast.*`, `queue.row.dismiss*`, `queue.toolbar.dismissAll`)

- dismiss → `Bỏ qua` over `Xóa` (on a delete row reads "delete again") and `Gỡ`; it also renders Skip, never on the same
  surface.
- "Couldn't finish <verb>" → `Chưa hoàn tất được thao tác <verb>`: without the noun, `được` + verb is passive. to
  {destination} → `vào`, never `sang`.
- `chip.tooltip` pairs `=0 {}` with `other`; each optional clause carries its leading space.

## Lời nhắc xung đột (`fileOperations.operationConflict.context`/`.pausedNote`)

- Copy and move both take `vào` (over Finder's `đến`); the generic arm says `trong`. "Everything else is paused" →
  `Các thao tác khác đã tạm dừng` over `Mọi thứ khác` ("Cmdr froze").

## Nút "Chạy nền": trạng thái hàng đợi trống của nút Hàng đợi (`fileOperations.transferProgress.background`/`.backgroundAria`)

- A bare `Nền` (TC) names a backdrop here (`nền khung`). `backgroundAria` contains the label; keep that on any
  rewording.

## Hộp thoại thoát khi thao tác đang chạy (`main.quit.*`)

- Quit now → `Thoát ngay` over `Vẫn Thoát` (overrides an objection; this skips a timer). Keep working →
  `Tiếp tục làm việc` over `Hủy` (cancels the running ops) and `sau` (nothing is deferred).
- clears away → `dọn dẹp` over `xóa` ("deletes your file") and `Dọn sạch` (Empty Trash).
- ❌ The body never opens on `Chỉ mục …` ("the index"); `Những gì đã xong`, not `Mọi thứ`. restart → `khởi động lại máy`
  (bare = the app).

## Usage stats: bỏ "ẩn danh" (`settings.analytics.enabled.label`/`.description`, `settings.updates.emailPrivacyNote`, `onboarding.stepBeta.analyticsLede`/`.analyticsTitle`, `onboarding.stepBeta.emailNote`)

- A stable per-install id, so ❌ `ẩn danh`, `bút danh`, `giả danh`. `một mã định danh ngẫu nhiên` over `mã ngẫu nhiên`
  (a coupon or PIN).

## Câu hỏi làm dừng một hàng trong hàng đợi + hộp thoại hoàn tác (`queue.row.statusAwaitingAnswer`/`.awaitingAnswerTooltip`, `fileOperations.rollbackConfirm.*`, `transferProgress.foregroundBusyToast`/`.rollbackTooltip`)

- Needs your answer → `Cần bạn trả lời`, ❌ never opening `Đang chờ` (the queued status). The prompt is a `câu hỏi`,
  over `lời nhắc` (a reminder).
- Stop in the rollback tooltip → `Dừng lại`, ❌ never `Hủy` (Cancel keeps the files).

## Đổi tên liên tiếp (`fileExplorer.rename.chainKeptOriginalNameAndOthers`)

- and so did → `“{name}” cũng vậy: {reason}`: `{reason}` describes ONE file, a merged subject would spread it.

## Tên không dùng được (`fileOperations.validation.nameNotUsable`)

- No final period (joined into a toast), no guessed `không hợp lệ`.

## Thao tác được đề xuất (`suggestedOps.*`, `commands.suggestedOpsShow.*`, `askCmdr.decision.*`)

- approve → `Phê duyệt` over macOS `Chấp nhận` (receiving AirDrop).
- Name `Gợi ý AI`, as `fileOperations.mkdir.aiSuggestions*`. `Why:` → `Lý do:` (labels an answer; `Tại sao?` asks).

## Nhân bản (`commands.fileDuplicate.*`)

- `Nhân bản` (Finder), distinct from F5 `Sao chép`.

## Menu gốc (`menu.*`, `licensing.windowTitle.*`, `main.instanceLock.*`)

- Source: Finder `vi.lproj`, Safari for tabs (macOS 26.5.2); the English side is `en_GB.lproj` (`Base.lproj` holds only
  nibs).
- Zoom → `Thu phóng`, Minimize → `Thu nhỏ`: Tier 1 despite clashing with zoom values elsewhere. changelog (a document)
  stays apart from Help's `Có gì mới` (news).
- Tag row `Gỡ bỏ “{color}”` over Finder `Xóa “^0”`: nothing is deleted. `menu.zoom.percent*` and `menu.view.askCmdr` are
  same-as-source.

## Dự phòng SMB của macOS (`fileExplorer.network.osMountFallback.*`)

- native → `tích hợp sẵn` over MS `riêng` (`riêng của macOS` reads "macOS-only"). The `chậm hơn N lần` multiplier is
  `tentative`.

## Lỗi khi đổi tên / tạo mới (`errors.mutation.*`, `errors.volume.*`)

- SIP: Apple localizes it (Finder `ET6`). can't hold that name → `Đích không dùng được tên đó` over `không hợp lệ`
  (claims a rule).
- `mutation.timedOut` isn't a failure. `volume.deviceSessionReset` isn't an unplug: ❌ `rút` / `tháo`.
  `mutation.notFound` and `volume.notFound` share one value.

## Lỗi khi chuyển vào Thùng rác (`errors.mutation.trash*`)

- has no Trash → `không có Thùng rác, nên …` over `không hỗ trợ` (`volume.notSupported`'s claim). The refusal stays
  short: the reason sits in the details.

## Ba biến thể phần thân của hộp thoại báo cáo sự cố (`crashReporter.dialog.body.*`)

- `.keptRunning` says `nhưng vẫn tiếp tục chạy` (AppKit). The second sentence is shared.

## `thoát bất ngờ`, `ở chế độ nền`, và hai hướng đã loại (`crashReporter.dialog.body.ended`, `crashReporter.dialog.privacyNote`, `crashReporter.dialog.title*`, `settings.updates.crashReports.description`)

- `thoát bất ngờ` (AppKit) over the unsourced `thoát đột ngột`. `title.report` and the description say a bare `báo cáo`;
  the setting LABEL keeps `Gửi báo cáo sự cố` (a name).
- ❌ `ngầm` (every pile hit means underground) and ❌ `hậu trường` (no source).

## Lỗi khi tháo ổ đĩa / ngắt kết nối (`errors.eject.*`)

- in use → `đang dùng`, the everyday form of Finder's. not removable → the TYPE frame `… không phải loại có thể tháo`
  over `không tháo được` (a one-time refusal).
- idle → `khi không còn bận` (`rảnh` is for the user). `eject.timedOut` isn't a failure; `eject.unexpected` shares
  `mutation.unexpected`'s value.

## Apple CÓ dịch "Get Info" và "Locked" sang tiếng Việt (`errors.write.fileLocked.suggestion`, `errors.write.permissionDenied.suggestion.delete`, `errors.listing.noPermissionErrno.suggestion`, `errors.listing.permissionDenied.suggestion`)

- Locked → `“Đã khóa”` (Finder); Sharing & Permissions takes `phần` as Apple writes it (macOS 26.5.2, 2026-08-24).

## Toast thùng rác (`fileOperations.trash.*`, `commands.fileGoToTrash.*`, `commands.editUndoTrash.*`, `menu.edit.undoTrash`)

- put back → `đưa trở lại` (Finder) over `đặt lại` (names) and Nautilus `khôi phục` (broader).
- Undo → `Hoàn tác thao tác chuyển vào thùng rác` (Finder), so it never reads as text undo.

## Thêm ghi chú vào báo cáo đã gửi (`errorReporter.amend.*`, `errorReporter.amendedToast.message`, `errorReporter.autoSentToast.viewOrAddNotes`)

- `Để nhóm nhận được …` over `chuyển` (Move) and a doubled `gửi … gửi`. "What was sent" twins
  `errorReporter.dialog.detailsToggle`; the reference-ID line matches `errorReporter.sentToast.message`.

## Chọn và bỏ chọn: hộp thoại Select / Deselect (`selection.*`)

- focused pane → `khung đang hoạt động` over `khung đang chọn` (three `chọn`, ambiguous).
- Tooltips open with their label anyway. `selection.recent.*` mirror `queryUi.recent.*`; `{query}` sits last.

## Rà soát trôi thuật ngữ toàn catalog (`menu.go.back`, `commands.navBack.label`, `onboarding.wizard.back`, `shortcuts.section.filterModified`, `licensing.about.srTitle`)

Tier 1 counts from the live bundles (macOS 26.6.2, 2026-08-30) behind the `terms.json` rulings that beat the catalog's
drift:

- `kích cỡ` 33 vs `kích thước` 0; `tải về` 35 vs `tải xuống` 0 (MS's form is a Windows convention).
- Tag and accent colors are one Apple set; Cmdr-only colors have no source.
- `gỡ bỏ` even with an object, so `settings.mediaIndex.chosenFolders.removeAria` contains its label.
- Unreachable → `không tới được` (`tentative`) over `không kết nối được` (connect) and `không truy cập được`
  (permission). Low disk space → `Sắp hết dung lượng đĩa` (Photos) over `Thiếu …` ("not enough").
- Modified as a date → `Đã sửa đổi`; a user-changed shortcut → `Đã thay đổi`.

## Menu wording, System Settings panes (`menu.app.hideOthers`, `commands.appHideOthers.label`, `errors.git.*`, `errors.provider.*`, `settings.updates.emailPlaceholder`, `common.attachEmailPlaceholder`, `onboarding.stepBeta.emailPlaceholder`, `askCmdr.renameUndo.undone`/`.partial`)

- Hide others → `Ẩn các mục khác` (Finder), matching the row macOS shows above it. Localized panes stay vi; prefer a
  token where one exists.
- Sample email → `ban@` (like MS `ai_do@`). Old names back: only the name changes.

## Thao tác mới hoàn tác được một nửa: làm tiếp cho hết (`operationLog.dialog.rollBackRest`, `operationLog.rollback.partiallyRolledBackNotice`, `fileOperations.rollbackConfirm.titleRest`/`.rollBackRest`, `queue.row.reversalInFolder`)

- `Hoàn tác phần còn lại` over `Tiếp tục hoàn tác`: EN says "the rest". Checked items → `mục đã chọn`, never `kiểm tra`.

## Toast sau khi hoàn tác thao tác đang chạy (`fileOperations.cancelRollback.*`, `rollbackConfirm.body`)

- Where English matches `askCmdr.renameUndo.skipReason.*`, values match word for word.
- after Cmdr put it there → `đưa nó tới đó` over `ghi nó vào đó` (copy only). `failed.*` leaves the frame (the drive
  refused).
- `leftBehind` and the four `rollbackConfirm.body*` share one sentence; `stayed` is its second half alone.
  `stagedLeftover.*` retries `vào lần kết nối tới đó tiếp theo`, never a time.

## WebKit quá cũ (`main.oldWebkit.*`)

- `Safari`, `Mac`, and `15.4` stay verbatim.

## Thông báo về macOS cũ (`main.oldMacos.*`)

- best effort → `chỉ cố hết sức thôi`, deliberately not literal; the closing line is David's `mình`.

## Ask Cmdr xem bên trong tệp: hai nhãn công cụ + hai khóa đồng ý (`askCmdr.tool.inspectFile.*`, `ai.cloudConsent.askCmdr.item.contents`, `ai.cloudConsent.askCmdr.contentsRule`, `askCmdr.empty.hint`, `settings.askCmdr.intro`)

- camera details → `thông tin máy ảnh` over `chi tiết` (macOS's expand button). `một bức ảnh` is `tentative`.
- whole files → `toàn bộ tệp`: the consent no longer promises "no contents", so ❌ don't restore `chỉ đọc` /
  `không bao giờ đọc nội dung tệp`.

## Hai chú giải của nút Rollback (`fileOperations.transferProgress.rollbackTooltipStopAndMoveBack`, `.rollbackAlreadyLandedTooltip`)

- Rolling back a move deletes nothing: `đưa trở lại`, ❌ never `xóa`.

## Mở terminal tại đây (`settings.behavior.openTerminalHereApp.*`, `settings.navigationAndFileOps.card.terminal`)

- macOS vi keeps `Terminal` (Finder) and the loanword `terminal`, so the card title is same-as-source.

## `Sort by relevance` (`fileExplorer.columns.sortByRelevance`)

- `mức độ liên quan` (WorkflowKit, Automator) over AppStoreKit's `Độ phù hợp`.

## `Documents and packages` (`settings.archives.ooxml.*`)

- packages → a bare `gói`, wider than the `Gói ứng dụng` row below, as English splits them.

## Trung tâm máy chủ (`servers.*`, `fileExplorer.driveStatus.*`, `fileExplorer.navigation.disconnect*`, `fileExplorer.navigation.forget*`, `fileExplorer.navigation.server*Toast`, `commands.servers*`, `shortcuts.scope.servers`, `shortcuts.scope.places`, `menu.network.pinToSwitcher`, `.unpin`, `settings.servers.*`, `settings.adb.*`, `goToPath.dialog.opensServer`, `goToPath.dialog.addsServer`)

Evidence: macOS 26.6.2 live bundles, 2026-09-06/07; richest is `NetAuthAgent.app`.

- Servers take `tới` over macOS `với`, so the pane's states pair. Cmdr giving up → `đã dừng kết nối tới`, ❌ never
  `ngắt`.
- sign-in method → `cách đăng nhập` over `Phương thức xác thực` (English chose the everyday word). certificate →
  `chứng nhận` (macOS) over MS `chứng chỉ`. compromised → `bị xâm phạm`, not `bị thu hồi`.
- The identity hint names actions as their buttons. pin / unpin → `Ghim` / `Bỏ ghim` (AppKit) over `Gỡ ghim` /
  `Hủy ghim`.
- as {username} / as guest → `với tư cách`, over `bằng tài khoản` (can't carry `khách`). Optional placeholder →
  `Không bắt buộc`; a bare `Tùy chọn` reads "Options". Passphrase stays apart from the account password.
- check X against Y → `đối chiếu`; bare check → `kiểm tra`, so the answer button pairs with the waiting state. No MITM
  jargon.
- `servers.hostKey.changedBody` and `servers.paneState.hostKeyChangedHint` share one middle sentence; where `Hãy mở lại`
  could mean the app, name `máy chủ`. Got it → `Đã hiểu` (`Đã rõ` only inside `whatsNew.optOutToast`).
  `settings.adb.status.*` say `theo dõi để phát hiện điện thoại` (bare `theo dõi điện thoại` = surveillance).

## Android qua ADB (`adb.*`, `settings.behavior.adbHintDismissed.*`, `settings.fileOperations.adbEnabled.*`, `settings.summary.adb`)

- Sources: AOSP `enable_adb`; platform tools from Google's vi docs. `adb.hint.text` capitalizes `Gỡ lỗi qua USB` (the
  exact switch); prose keeps it lowercase, as AOSP does.
- You stopped opening your phone → `dừng`, ❌ not `hủy` (the Cancel label). The busy tooltips share one frame.

## Không có mật khẩu đã lưu (`fileExplorer.navigation.forgetSecretNoneToast`)

- Nothing went wrong, so no `không thể` / `lỗi`; reuses its siblings' `mật khẩu đã lưu`.

## Thử lại, khóa máy chủ (`servers.paneState.retryTotalSeconds`/`.retryTotalMinutes`, `servers.paneState.hostKeyChanged`, `adb.connect.unauthorized`)

- The retry totals are bare fragments of `retryKeepsTrying` (no preposition, no period) and keep the one-arm plural so
  the placeholder set matches. Won't connect → `Cmdr sẽ không kết nối tới {name}` (a standing refusal) over `đã dừng`.

## Menu hàng máy chủ (`menu.network.open`, `menu.network.edit`)

- `menu.network.edit` copies `commands.serversEdit.label`; open is `menu.file.open`'s `Mở` (Finder uses one verb).

## Lời mời ghim Cmdr vào Dock (`main.dockPinNudge.*`, `settings.behavior.dockPinNudgeOfferedAt.*`)

- ❌ Not MS's `thanh dock` / `đế cắm`. The title borrows Dock's `Giữ lại trong Dock`.
- decline → `Không, cảm ơn`, ❌ never `Để sau` (Cmdr doesn't ask again). Timing stays vague, ❌ never a number.
- `addedButDockDidNotRestart`: the pin HAPPENED, so `chưa tải lại`, positive fact first. `managedDock` keeps `của bạn`
  (it informs).

## Menu chuột phải trên biểu tượng Dock (`menu.dock.*`)

- Source: `Dock.app/Contents/Resources/vi.lproj/DockMenus.strings` (macOS 26.6.2, 2026-09-09), not in the pile.
- Connect to Server… label takes `với` (Finder), prose `tới`. `{name} ({parent})` stays as English, ❌ no preposition
  inside.

## Hiển thị trong Finder (`main.revealNudge.*`, `main.revealActivation.*`, `settings.behavior.reveal*`)

- Quoted everywhere, like its card. The first-time notice explains, ❌ never apologizes.

## Thiết lập ban đầu (`onboarding.*`, `settings.revealHandler.notProductionBuild`)

- Learn more → `Tìm hiểu thêm` over `Thông tin khác` (macOS's More Info button).
- star → `gắn sao` (shipped, over Nautilus `đánh sao`). `repo` stays a loanword.
- Quote Apple's `Mạng cục bộ` as is, ❌ not `Truy cập mạng cục bộ`. dumber → `kém thông minh hơn hẳn` over `dốt hơn` (an
  insult).
- `stepAi.local.tooltip` quotes `stepAi.cloud.label`; `onboarding.wizard.stepTooltip` keeps `+1` and the `select` arm
  names. come and go → `chỉ tồn tại tạm thời` (`tentative`).

## Trình xem tải tệp từ điện thoại, máy chủ hoặc tệp nén (`viewer.pull.*`, `viewer.error.stoppedResponding`)

- Fetching → `Đang tải` over Finder's `Đang tìm nạp…` (metadata) and `Đang tải về` (an archive member isn't downloaded).
- `{doneText} trên {totalText}` (Foundation `Progress`); `/` is for dense counters.

## Chỉ mục lỗi thời của điện thoại (`fileExplorer.driveStatus.note.phoneUnwatched`, `indexing.staleDialog.titlePhone`, `.bodyPhone`)

- The phone is still plugged in, so ❌ `ngắt kết nối`; each value swaps one noun of its drive sibling.

## Thư mục gốc và thư mục bắt đầu của máy chủ đã lưu (`servers.sheet.rootFolder*`, `servers.sheet.startFolder*`, `servers.refusal.startFolderOutsideRoot`, `.rootNotFound`, `.startFolderNotFound`, `.saveUnconfirmed`)

- start folder → `thư mục bắt đầu` (Shortcuts, `tentative`) over `thư mục khởi động` (startup). host in `nameHelp` →
  `địa chỉ` (the field label): host and server are both `máy chủ`.
- Where the server opens → describe what the user sees, over `Nơi máy chủ mở ra` (booting). `saveUnconfirmed` says
  `chưa lưu gì` (a retry is safe).

## Gắn kết mục chia sẻ (`errors.mount.*`, `errors.shareList.*`)

- Source: `NetAuthAgent.app` (macOS 26.6.2), not in the pile. Identical English shares one value. Linux distribution →
  `bản phân phối` (`tentative`).

## F4 and its text editor (`settings.behavior.textEditorApp.label`, `settings.behavior.textEditorApp.description`, `settings.navigationAndFileOps.card.textEditor`, `fileExplorer.edit.appMissing`, `fileExplorer.edit.launchRefused`)

- text editor → `trình soạn thảo văn bản` (MS), never TextEdit (which arrives in `{app}`). Chooser rows reuse
  `openTerminalHereApp.*`.

## Ổ đĩa rời đi giữa chừng (`fileExplorer.navigation.driveIndex.driveLeaving`, `indexing.needsFreshScan.afterDisconnect`, `errors.write.deviceDisconnected.sided.*`)

- A user's disconnect takes `được`, a drop takes `bị`. X of Y → `{done} trên # tệp`.
- all your files → `mọi tệp của bạn` (`toàn bộ tệp` is "whole files").

## A move that could not be confirmed (`errors.write.moveNotConfirmed.title`, `errors.write.moveNotConfirmed.*`)

- Cmdr kept the originals BECAUSE it's unsure, so `chưa xác nhận được` over `không thể xác nhận`. haven't moved →
  `vẫn ở nguyên chỗ cũ` over `chưa di chuyển` (still waiting).

## Thư mục làm việc còn lại (`fileOperations.leftovers.stagingFolderKept`)

- The USER's files, maybe the only copy: ❌ never suggest `dọn dẹp` / `xóa` (unlike `stagedLeftover.*`). unfinished move
  → `chưa hoàn tất` (a task) over `chưa hoàn chỉnh` (an object); kept → `giữ nguyên chúng ở đó` (`ở chỗ cũ` would be
  false). `ẩn` stays: the reader must act on it.

## Menu mục ưa thích (`commands.favoritesOpen.*`, `commands.favoritesOpenByNumber.label`, `commands.favoritesAdd.description`, `fileExplorer.navigation.favoritesAddCurrent` / `.favoritesAlreadyAdded` / `.favoritesCantAddHere`, `menu.go.showFavorites`, `shortcuts.scope.favoritesMenu`)

- `mục ưa thích` (AppKit) over MS `yêu thích`.
- Row `0` quotes `favoritesAddCurrent`, apart from `commands.favoritesAdd.label`. `favoritesCantAddHere` names no
  protocol.

## macOS từ chối tháo ổ đĩa (`errors.eject.unmountRefusedBy*`, `errors.eject.otherApps`, `errors.eject.otherProcesses`)

- Shared ACTIVE frame `… vẫn đang dùng thứ gì đó ở đó. Hãy …, rồi thử lại.` over AppKit's passive (needs quotes);
  `{app}` bare. A share or phone may be meant, so `ở đó`, never `ổ đĩa này` / `tháo lại`.
- Eject all → `Tháo tất cả` (Finder `N199.1`); a volume beside its drive → `phần của ổ đĩa`, since both are `ổ đĩa`.
- stored there → `nằm ở đó` over `lưu trữ`. Busy tooltips keep `một phút` / `một chút` apart.

## Select all of the same kind (`menu.select.sameKind`/`.allFolders`/`.sameExtension`/`.noExtension`, `commands.selectionSelectSameKind.*`, `menu.context.selection`)

- `menu.context.selection` is a NOUN → `Lựa chọn`, ❌ not `Chọn`. Twins stay identical bar apostrophe escaping.
  extension → `đuôi` over TC `phần mở rộng`.

## The title-bar full-disk-access badge (`onboarding.fdaBadge.*`, `onboarding.stepAi.bannerTitle.denied`, `settings.onboarding.fullDiskAccessChoice.label`)

- A NAME (badge, aria, settings labels) is Apple's pane name, however long: it exists to be found. Prose may say
  `quyền truy cập toàn bộ đĩa` (`proseAccept`); its two status titles are `exceptions`.
- `bannerTitle.denied` matches the badge; `fdaBadge.ariaLabel` opens with the label: ❌ reword neither alone. ❌ No
  feature name for what macOS keeps to itself.

## The trash refusal dialog (`errors.write.trashRefused.title` + its `message.*` / `suggestion.*` siblings)

- Shares English with four `errors.write.*.title.trash`, so all five match, lowercase `thùng rác`;
  `errors.mutation.trashRefused` capitalizes it (the location).
- The count is a bare `# mục`, and the one `other` arm also reads 1, so no `chúng` / `các mục đó` after it
  (`thư mục chứa`, `# mục vẫn nằm nguyên chỗ cũ vì …`); ❌ `# trong số các mục` reads "only some of them".

## Nội dung chỉ có trực tuyến (`fileOperations.delete.cloudOnlineOnlyMixedWarning` / `fileOperations.delete.cloudOnlineOnlyAllWarning` / `fileOperations.delete.cloudOnlineOnlyHandedBack`)

- Keep all four facts, ❌ none softened: trashing would download; so only deleting the whole selection is offered; no
  copy lands in the trash; the ways out. `“Xóa”` quotes `confirmDelete`.

## Không có mục chia sẻ đó (`fileExplorer.network.osMountFallback.shareNotOnServer`, `fileExplorer.pane.directConnectionShareNotOnServerToast`)

- ❌ Nothing temporary (`hiện`, `thử lại`). The server `cho biết` over `nói`. Apple's bare `chia sẻ` stays `mục chia sẻ`
  here.

## Tên trông giống hệt nhau trên máy chủ (`fileOperations.transferProgress.lookAlikeHint`, `errors.listing.ambiguousName.*`, `errors.volume.ambiguousName`)

- A server stores them in different spellings, no Unicode talk. the one that's there → `mục hiện có` (the dialog's
  `Hiện có`). Cite `Nút Ghi đè`, not a bare label opener.

## Công tắc "Cho phép AI đám mây" (`ai.cloudConsent.*`, `askCmdr.gate.*`, `settings.ai.cloudConsent.lockedHint`)

- The label reads as an imperative, so off-state bodies repeat it; `lockedHint` quotes it. AI service → `dịch vụ AI`,
  apart from `nhà cung cấp`.

## Thoát toàn màn hình (`main.escapeFullScreenHint.*`, `settings.advanced.exitFullScreenOnEscape*`)

- `toàn màn hình` (AppKit), sentence-cased; the toast's switch label and the setting match.

## Dòng chờ trong menu (`menu.context.openWithLoading`, `.shareLoading`, `.shareNone`)

- Loading rows follow macOS's `Đang …`; the empty row is sentence-cased.

## Di chuyển xong nhưng bản gốc vẫn còn (`errors.write.sourceNotRemoved.*`, `errors.write.permissionDenied.*.source*`, `errors.write.deletePending.message`)

- Both failed steps are `xóa bản gốc` (it really leaves the disk).

## Ký hiệu đổi tên hàng loạt (`multiRename.placeholderHelp.*`, `multiRename.searchOptionHelp.*`)

- Start → `Bắt đầu từ` (Finder); step → `bước nhảy`. caret → `con trỏ văn bản` (`settings.viewer.showTextCursor`).

## Sắp xếp hàng đợi thao tác (`commands.queueMove*`, `queue.reorder.*`)

- `Đưa … lên trên / xuống dưới` over `di chuyển` (Move); in line → `hàng đợi`, never `dòng`.

## Máy chủ NFS (`servers.sheet.nfs*`, `servers.refusal.export*`, `servers.refusal.reservedPortRequired`, `servers.refusal.noNfsV3`, `servers.sheet.identityLockedNfs`)

- export → `thư mục chia sẻ` over a bare `export` (only `/etc/exports` admins know it) and `mục chia sẻ` (the field
  takes a folder path). `tentative`, in the review queue.
- The NAS switch name stays English (no vi NAS UI to quote); `insecure` is the literal option name.

## Trường đa phương tiện (`multiRename.mediaField.*`, `multiRename.mediaPicker.*`, `multiRename.mediaEditor.*`)

- Field names copy macOS Photos/Music vi; field → `trường` (MS); media → `đa phương tiện` over AppKit's bare
  `phương tiện`.

## Cho tôi biết về mục này (`aboutThis.*`, `commands.fileTellMeAbout.*`, `menu.file.tellMeAbout`, `settings.aboutThis.*`, `ai.cloudConsent.aboutThis.*`)

- The command is the user speaking (`tôi`). card → `bảng thông tin` over `thẻ` (the Finder tag, also the image labels);
  AI take → `nhận xét của AI`.
- record → `bản ghi`, recorded → `ghi nhận`, so no line claims Cmdr checked it. Folder names from
  `SystemFolderLocalizations` vi.lproj (macOS 27, 2026-11-14).
- build → `dựng` (MS) over the loanword; notarization ticket → `phiếu công chứng` (no Apple source); a git tag stays
  `tag`, as the git portal ships it.

## So sánh theo nội dung (`compare.*`, `commands.compare*`, `commands.fileCompareByContent.*`, `menu.file.compareByContent`, `settings.compare.*`, `shortcuts.scope.compareWindow`)

- Compare by content → `So sánh theo nội dung` (Total Commander vi 1558); compare → `so sánh` (MS, KDE, catalog). A
  change block → `thay đổi`, difference → `khác biệt` (TC 6203), kept apart as EN keeps them.
- whitespace → `khoảng trắng` (git vi); line ending → `kiểu ngắt dòng`, line break → `dấu ngắt dòng` (MS `ngắt dòng`,
  `viewer.row.continuesTooltip`); align → `căn thẳng` (MS `căn`). Removed diff lines are `Đã xóa` (deleted text, a
  `remove` exception).

## Đồng bộ hóa thư mục (`sync.*`, `commands.synchronizeFolders*`, `commands.fileSynchronizeFolders.*`, `menu.file.synchronizeFolders`, `settings.sync.*`)

- Feature → `Đồng bộ hóa thư mục` (TC vi); a run → `lần đồng bộ hóa`. mirror → `Phản chiếu` (MS) over GNOME's `Sao chép`
  (= Copy).
- side → `bên`, direction → `chiều`, set aside → `để riêng`. A row's action → `tác vụ`, apart from `operationAria`'s
  `Thao tác` (operation kind).

## Chỉnh sửa tệp từ xa (`remoteEdit.*`)

- a save → `lần lưu` (counted) or `bản lưu` (content), over `thay đổi` (an edit).
