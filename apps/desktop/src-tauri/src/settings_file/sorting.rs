//! What a settings file may hold: every setting and every file Cmdr keeps, sorted. The ONE list both
//! directions read: an export takes only what [`Sort::Travels`] or [`Sort::SetYourself`] names, and
//! an import asks again for each key it finds, since the file could come from anyone.
//!
//! ❗ An id that isn't here is left out both ways ([`setting`] answers `None`). `sorting_tests.rs`
//! reads the real ids and file names out of the source, so a new setting or store fails there until
//! it's sorted.

/// Where a setting or a store stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sort {
    /// In the file, and an import applies it.
    Travels,
    /// In the file, but an import only names it: it lets something in, sends something out, picks an
    /// app to run, or protects files, so the person sets it themselves.
    SetYourself,
    /// Never in the file, and an import that finds it skips it.
    StaysHere,
}

/// One reason, and the ids it holds for.
type Group = (Sort, &'static str, &'static [&'static str]);

/// Every id in the settings registry (`SettingsValues` in `lib/settings/types.ts`).
pub const SETTINGS: &[Group] = &[
    (
        Sort::Travels,
        "how Cmdr looks",
        &[
            "appearance.language",
            "appearance.appColor",
            "appearance.textSize",
            "appearance.uiDensity",
            "appearance.useAppIconsForDocuments",
            "appearance.menuBar",
            "appearance.showFunctionKeyBar",
            "appearance.fileSizeFormat",
            "appearance.sizeColors",
            "appearance.dateColors",
            "appearance.dateTimeFormat",
            "appearance.customDateTimeFormat",
            "appearance.tintLocal",
            "appearance.tintSmb",
            "appearance.tintMtp",
            "theme.mode",
            "theme.active",
        ],
    ),
    (
        Sort::Travels,
        "how lists and panes behave",
        &[
            "listing.showHiddenFiles",
            "listing.foldersFirst",
            "listing.spaceCalculatesFolderSize",
            "listing.directorySortMode",
            "listing.sizeDisplay",
            "listing.sizeUnit",
            "listing.sizeMismatchWarning",
            "listing.stripedRows",
            "listing.showExtensionInName",
            "listing.showTags",
            "listing.briefColumnWidthMode",
            "listing.briefColumnWidthMaxPx",
            "fileExplorer.git.showRepoChip",
            "fileExplorer.git.showStatusColumn",
            "fileExplorer.git.showVirtualGitPortal",
            "fileExplorer.typeToJump.mode",
            "fileExplorer.typeToJump.resetDelay",
            "fileExplorer.quickFilter.typingWindow",
            "fileExplorer.suppressQuickLookHint",
            "fileExplorer.tabs.closedTabHistorySize",
            "behavior.doubleClickPaneNavigatesToParent",
            "behavior.keepRunningInBackground",
            "keyboard.standardFunctionKeys",
        ],
    ),
    (
        Sort::Travels,
        "how files open, pack, copy, and sync",
        &[
            "behavior.enterOpensSelection",
            "behavior.archiveEnter.zip",
            "behavior.archiveEnter.ooxml",
            "behavior.archiveEnter.bundle",
            "behavior.archiveExtensions.zip",
            "behavior.archiveExtensions.ooxml",
            "behavior.archiveExtensions.bundle",
            "behavior.archiveCompressionLevel",
            "behavior.archiveCompressFormat",
            "fileOperations.mtpEnabled",
            "fileOperations.mtpConnectionWarning",
            "fileOperations.allowFileExtensionChanges",
            "fileOperations.pasteClipboardAsFile",
            "fileOperations.osJunkFiles",
            "fileOperations.keepProgressOpenWhenDone",
            "fileOperations.runInBackground",
            "fileOperations.progressUpdateInterval",
            "fileOperations.showAlreadyGoneToast",
        ],
    ),
    (
        Sort::Travels,
        "notifications, and how much Cmdr keeps",
        &[
            "whatsNew.showOnUpdate",
            "indexing.enabled",
            "indexing.askForEachDrive",
            "indexing.staleNotify",
            "behavior.notifications.keepUntilClosed",
            "behavior.notifications.operationDone",
            "behavior.fileSystemWatching.downloadsNotifications",
            "behavior.fileSystemWatching.globalGoToLatestShortcut.enabled",
            "behavior.fileSystemWatching.globalGoToLatestShortcut.binding",
            "behavior.fileSystemWatching.lowDiskSpaceNotifications",
            "behavior.fileSystemWatching.lowDiskSpaceThresholdPercent",
            "search.autoApply",
            "search.recentSearches.maxCount",
            "selection.recentSelections.maxCount",
        ],
    ),
    (
        Sort::Travels,
        "how Cmdr talks to servers the person already uses",
        &[
            "network.directSmbConnection",
            "network.showShareParentRow",
            "network.showServerParentRow",
            "network.shareCacheDuration",
            "network.timeout",
            "network.smbConcurrency",
            "network.deleteConcurrency",
        ],
    ),
    (
        Sort::Travels,
        "the viewer, and how photo search shows",
        &[
            "viewer.wordWrap",
            "viewer.showTextCursor",
            "fileViewer.suppressBinaryWarning",
            "mediaIndex.showFileStatusIcons",
            "mediaIndex.showInSearch",
            "mediaIndex.importanceThreshold",
            "askCmdr.toolGroupsOnAnswer",
        ],
    ),
    (
        Sort::Travels,
        "Advanced",
        &[
            "advanced.dragThreshold",
            "advanced.exitFullScreenOnEscape",
            "advanced.prefetchBufferSize",
            "advanced.virtualizationBufferRows",
            "advanced.virtualizationBufferColumns",
            "advanced.fileWatcherDebounce",
            "advanced.serviceResolveTimeout",
            "advanced.mountTimeout",
            "advanced.updateCheckInterval",
            "advanced.showSafeSaveFiles",
            "advanced.showStagingTempFiles",
            "advanced.diskSpaceChangeThreshold",
            "advanced.indexPauseFreeSpacePercent",
            "advanced.quickLookSizeLimitMb",
            "advanced.maxLogStorageMb",
        ],
    ),
    (
        Sort::SetYourself,
        "asks before files go, or gets them back: each is harmless alone, but no trash, no question, and \
         a wrong key together lose files",
        &[
            "fileOperations.skipConfirmation",
            "fileOperations.useTrash",
            "fileOperations.trashThroughFinder",
            "fileOperations.undatedOriginals",
            "fileOperations.defaultConflictPolicy",
            "sync.noTrashTarget",
            "sync.maxRemovalPercent",
            "operationLog.enabled",
            "operationLog.maxAge",
            "operationLog.maxSize",
            "remoteEdits.keepOriginalsUpToMb",
            "remoteEdits.keepOriginalsForHours",
        ],
    ),
    (
        Sort::SetYourself,
        "AI, and what it reads, spends, or does",
        &[
            "suggestedOps.suppressApprovalNotice",
            "aboutThis.aiVerdict",
            "ai.provider",
            "ai.localContextSize",
            "ai.localUnloadWhenIdle",
            "ai.cloudProvider",
            "ai.cloudProviderConfigs",
            "ai.reasoningEfforts",
            "askCmdr.enabled",
            "askCmdr.interactiveModel",
            "askCmdr.chatMemorySize",
            "askCmdr.spendPause",
            "askCmdr.proactive",
            "askCmdr.wakeDelay",
            "askCmdr.wakeToast",
            "mediaIndex.enabled",
            "mediaIndex.semanticSearch.enabled",
        ],
    ),
    (
        Sort::SetYourself,
        "which folders and drives Cmdr reads photos in, and which it never may",
        &[
            "mediaIndex.scope",
            "mediaIndex.networkVolumes",
            "mediaIndex.alwaysIndexVolumes",
            "mediaIndex.alwaysIndexFolders",
            "mediaIndex.excludedFolders",
        ],
    ),
    (
        Sort::SetYourself,
        "lets other programs or the network in",
        &[
            "agents.enabled",
            "developer.mcpEnabled",
            "developer.mcpPort",
            "network.enabled",
            "network.smbInAppOnly",
            "network.requireSmbEncryption",
        ],
    ),
    (
        Sort::SetYourself,
        "sends something, or records more or less of what a report or an audit reads",
        &[
            "updates.autoCheck",
            "updates.crashReports",
            "updates.errorReports",
            "updates.attachEmailToReports",
            "analytics.enabled",
            "securityLog.enabled",
            "folderVisits.enabled",
            "remoteEdits.uploadOnSave",
            "developer.verboseLogging",
            "advanced.logLlmCalls",
        ],
    ),
    (
        Sort::SetYourself,
        "an app or a program Cmdr runs",
        &[
            "behavior.textEditorApp",
            "behavior.openTerminalHereApp",
            "fileOperations.adbEnabled",
            "fileOperations.adbBinaryPath",
        ],
    ),
    (
        Sort::StaysHere,
        "consent and first-launch answers, which only a person gives",
        &[
            "ai.cloudConsentRevokePending",
            "askCmdr.consentRevokePending",
            "onboarding.upgradeNudgeShown",
            "onboarding.completed",
            "onboarding.fullDiskAccessChoice",
            "onboarding.termsAcceptedVersion",
            "onboarding.termsAcceptedAt",
        ],
    ),
    (
        Sort::StaysHere,
        "the person's email address, which goes to getcmdr.com",
        &["analytics.email"],
    ),
    (
        Sort::StaysHere,
        "one-time notices, and how something was last left",
        &[
            "fileExplorer.git.portalIntroSeen",
            "fileExplorer.quickFilterIntroSeen",
            "fileExplorer.quickFilterTypingHintSeen",
            "behavior.doubleClickOnPaneNotificationSeen",
            "behavior.serversPinHintSeen",
            "behavior.shareParentRowHintSeen",
            "behavior.switcherFavoritesExpanded",
            "behavior.dockPinNudgeOfferedAt",
            "behavior.revealNudgeOfferedAt",
            "behavior.finderExtensionNudgeOfferedAt",
            "behavior.functionKeysNudgeOfferedAt",
            "behavior.revealActivationNoticeSeen",
            "behavior.adbHintDismissed",
            "behavior.textEditorHintSeen",
            "behavior.enterOpensSelectionHintSeen",
            "behavior.openTerminalHereToastSeen",
            "behavior.fileSystemWatching.downloadsToastCollapsed",
            "behavior.fileSystemWatching.globalGoToLatestShortcut.acknowledged",
            "behavior.backgroundCloseSheetShown",
            "aboutThis.aiHintDismissed",
            "whatsNew.lastSeenVersion",
            "updates.unwritableNoticeVersion",
            "network.firstTriggerDone",
            "indexing.firstStaleDialogShown",
            "advanced.exitFullScreenOnEscapeHintShown",
            "advanced.oldMacosNoticeShown",
            "viewer.searchCaseSensitive",
            "compare.ignoreWhitespace",
            "compare.ignoreLineEndings",
            "compare.showAllLines",
            "compare.alignChanges",
        ],
    ),
    (
        Sort::StaysHere,
        "true of this computer alone",
        &[
            "indexing.silencedDrives",
            "mediaIndex.parallelism",
            "appearance.volumeColors",
        ],
    ),
];

/// Every file and folder Cmdr keeps in its data folder. A name with `{…}` is one per volume or item.
pub const STORES: &[Group] = &[
    (Sort::Travels, "sorted key by key in `SETTINGS`", &["settings.json"]),
    (Sort::Travels, "the keys a person changed", &["shortcuts.json"]),
    (
        Sort::Travels,
        "favorites, and the picker letters a person gave",
        &["favorites.json"],
    ),
    (
        Sort::Travels,
        "saved servers, without passwords, connect times, or proof of identity",
        &[
            "known-sftp-servers.json",
            "webdav_known_servers.json",
            "s3_known_places.json",
            "nfs_known_places.json",
            "manual-servers.json",
            "known-shares.json",
        ],
    ),
    (
        Sort::Travels,
        "presets a person saved",
        &["multi-rename-presets.json", "sync-presets.json"],
    ),
    (Sort::Travels, "theme files a person made", &["themes"]),
    (
        Sort::SetYourself,
        "names the apps Cmdr runs",
        &["open-with-rules.json", "send-to-apps.json"],
    ),
    (
        Sort::StaysHere,
        "passwords, tokens, and keys",
        &["credentials.enc", "secrets.json", "mcp.token"],
    ),
    (
        Sort::StaysHere,
        "who Cmdr trusts, which only a person decides at the server",
        &[
            "known-sftp-hosts.json",
            "known-webdav-certificates.json",
            "smb-link-consents.json",
        ],
    ),
    (Sort::StaysHere, "what agents may do", &["agent-grants.json"]),
    (Sort::StaysHere, "the license", &["license.json"]),
    (
        Sort::StaysHere,
        "chats, AI memory, standing instructions to the AI, and local AI's files",
        &[
            "main.db",
            "ai",
            "ai-state.json",
            "CMDR.md",
            "clip-model",
            "clip-model.staging",
            "llama-server",
            "llama-server.log",
            "libllama.0.dylib",
            "llama-runtime.json",
            ".llama-runtime-ready",
            ".llama-runtime-staging",
            "llm-logs",
        ],
    ),
    (
        Sort::StaysHere,
        "history, and what a dialog last held",
        &[
            "operation-log.db",
            "go-to-path-history.json",
            "search-history.json",
            "selection-history.json",
            "multi-rename-history.json",
            "multi-rename-last.json",
            "sync-last.json",
            "usage.json",
            "visits-{volume_id}.db",
        ],
    ),
    (
        Sort::StaysHere,
        "open tabs, window places, and layout",
        &["app-status.json", ".window-state.json", "viewer-window-state.json"],
    ),
    (
        Sort::StaysHere,
        "indexes and caches Cmdr rebuilds",
        &[
            "index-{volume_id}.db",
            "importance-{volume_id}.db",
            "{}{volume_id}.db",
            "known-tags.json",
            "volume-roots.json",
            "themes-last-good.json",
            "s3-prices.json",
            "{digest}.json",
            "icon-cache",
            "font-metrics",
            "cache",
            "drive-index",
        ],
    ),
    (
        Sort::StaysHere,
        "this install's ids, reports, logs, and update times",
        &[
            "install-ids.json",
            "analytics-events.jsonl",
            "analytics-heartbeat.json",
            "crash-report.json",
            "crash-report.raw",
            "crash-report.objc-exception.txt",
            "crash-symbols",
            "security-events.jsonl",
            "last-launched-version.json",
            "update-check.json",
            "logs",
            "os-logs",
        ],
    ),
    (
        Sort::StaysHere,
        "work in progress and files in use",
        &[
            "fkey-mode-flip.json",
            "record.json",
            "record.unreadable-{n}.json",
            ".cmdr-open-with-pull.json",
            "viewer-extract",
            "open-with-extract",
            "report-preview",
            "drops",
            "nested-archives",
            "in-flight-temps.log",
            "unfinished-uploads",
            "backend-state",
            "remote-edits",
            "copy",
            "incoming",
            "outgoing",
            "older",
            "mcp.port",
            "agent-socket",
            "cmdr.sock",
            ".instance.sock",
            ".instance.lock",
            ".instance.pid",
        ],
    ),
    (
        Sort::StaysHere,
        "an import's own backup and record",
        &["settings-backups", "settings-import.json", "manifest.json"],
    ),
];

/// Settings that are gone. A file from an older Cmdr may hold one, and an import passes over it without
/// a word: there's nothing to set, and nothing for the person to do.
const RETIRED_SETTINGS: &[&str] = &["fileOperations.maxConflictsToShow"];

/// Whether `id` is a setting an older Cmdr had and this one doesn't.
pub fn is_retired(id: &str) -> bool {
    RETIRED_SETTINGS.contains(&id)
}

/// Where the setting `id` stands, or `None` for one nobody sorted: a newer Cmdr's, or made up.
pub fn setting(id: &str) -> Option<Sort> {
    SETTINGS
        .iter()
        .find(|(_, _, ids)| ids.contains(&id))
        .map(|(sort, _, _)| *sort)
}

/// Every file an import may write, themes aside: all of them go into its backup.
pub fn travelling_files() -> Vec<String> {
    STORES
        .iter()
        .filter(|(sort, _, _)| *sort == Sort::Travels)
        .flat_map(|(_, _, names)| names.iter())
        .filter(|name| name.ends_with(".json"))
        .map(ToString::to_string)
        .collect()
}

#[cfg(test)]
#[path = "sorting_tests.rs"]
mod tests;
