/**
 * Behavior section settings (data only). Logic lives in `../settings-registry.ts`,
 * which concatenates this array into the full registry in section order.
 */

import type { SettingDefinitionSource } from '../types'
import { binarySizeOption } from '../binary-size-option'
import { platformDefault } from '../platform-default'
import { enterFormatExtensions } from '#lib/file-explorer/pane/opening/archive-enter-policy.js'

export const behaviorSettings: SettingDefinitionSource[] = [
  // ========================================================================
  // Behavior › Navigation & file ops
  // ========================================================================
  {
    id: 'behavior.doubleClickPaneNavigatesToParent',
    section: ['Behavior', 'Navigation & file ops'],
    cardKey: 'settings.navigationAndFileOps.card.navigation',
    labelKey: 'settings.behavior.doubleClickPaneNavigatesToParent.label',
    descriptionKey: 'settings.behavior.doubleClickPaneNavigatesToParent.description',
    descriptionInTip: true,
    keywordsKey: 'settings.behavior.doubleClickPaneNavigatesToParent.keywords',
    type: 'boolean',
    default: true,
    component: 'switch',
  },
  {
    // What typing a letter in a pane does. `filter` is Total Commander's quick
    // filter (`file-explorer/pane/type-to-jump/quick-filter-controller.svelte.ts`).
    id: 'fileExplorer.typeToJump.mode',
    section: ['Behavior', 'Navigation & file ops'],
    cardKey: 'settings.navigationAndFileOps.card.navigation',
    labelKey: 'settings.fileExplorer.typeToJump.mode.label',
    descriptionKey: 'settings.fileExplorer.typeToJump.mode.description',
    descriptionInTip: true,
    keywordsKey: 'settings.fileExplorer.typeToJump.mode.keywords',
    terms: ['total commander'],
    type: 'enum',
    // Filter, Total Commander's habit; the first filtered pane explains it once
    // and offers Jump (`file-explorer/pane/type-to-jump/quick-filter-intro.ts`).
    default: 'filter',
    component: 'toggle-group',
    constraints: {
      options: [
        { value: 'jump', labelKey: 'settings.fileExplorer.typeToJump.mode.opt.jump' },
        { value: 'filter', labelKey: 'settings.fileExplorer.typeToJump.mode.opt.filter' },
      ],
    },
  },
  {
    // Total Commander's "Calculate space occupied by subdirectories when selecting
    // with the space bar". `file-explorer/pane/listing/folder-size-count.ts` owns it.
    id: 'listing.spaceCalculatesFolderSize',
    section: ['Behavior', 'Navigation & file ops'],
    cardKey: 'settings.navigationAndFileOps.card.navigation',
    labelKey: 'settings.listing.spaceCalculatesFolderSize.label',
    descriptionKey: 'settings.listing.spaceCalculatesFolderSize.description',
    descriptionInTip: true,
    keywordsKey: 'settings.listing.spaceCalculatesFolderSize.keywords',
    terms: ['total commander'],
    type: 'boolean',
    default: true,
    component: 'switch',
  },
  {
    // Internal (FE-owned): whether the volume switcher's favorites section was
    // last left open. Driven entirely by the section's own row; ONE value for
    // both panes, so the two switchers never disagree about it.
    id: 'behavior.switcherFavoritesExpanded',
    kind: 'state',
    section: ['Behavior', 'Navigation & file ops'],
    labelKey: 'settings.behavior.switcherFavoritesExpanded.label',
    descriptionKey: 'settings.behavior.switcherFavoritesExpanded.description',
    type: 'boolean',
    default: false,
    component: 'switch',
    hidden: true,
  },
  {
    // Internal (FE-owned): when the one-time "keep Cmdr in your Dock?" offer was
    // made, as an ISO 8601 instant. Stamped when the toast is RAISED, so a crash
    // mid-toast can't make it reappear forever. A date rather than a flag because
    // it also feeds the shared nudge cooldown (`#lib/nudges/CLAUDE.md`). No UI
    // row: a cooldown stamp, unlike the once-ever hint flags in Advanced.
    id: 'behavior.dockPinNudgeOfferedAt',
    kind: 'state',
    section: ['Behavior', 'Navigation & file ops'],
    labelKey: 'settings.behavior.dockPinNudgeOfferedAt.label',
    descriptionKey: 'settings.behavior.dockPinNudgeOfferedAt.description',
    type: 'string',
    default: '',
    component: 'text-input',
    hidden: true,
    // Hidden, so nothing renders it, but `cmdr://settings` lists hidden settings too: without
    // the capability, an OS with no Dock would still read this label there.
    needsCapability: 'dockPin',
  },
  {
    // Internal (FE-owned): when the one-time "open Show in Finder in Cmdr?" offer
    // was made, as an ISO 8601 instant. Same shape and the same cooldown as the
    // Dock stamp above.
    id: 'behavior.revealNudgeOfferedAt',
    kind: 'state',
    section: ['Behavior', 'Navigation & file ops'],
    labelKey: 'settings.behavior.revealNudgeOfferedAt.label',
    descriptionKey: 'settings.behavior.revealNudgeOfferedAt.description',
    type: 'string',
    default: '',
    component: 'text-input',
    hidden: true,
    needsCapability: 'revealHandler',
  },
  {
    // Internal (FE-owned): when the once-ever offer of the Finder extension was made.
    // Same shape and the same cooldown as the two stamps above.
    id: 'behavior.finderExtensionNudgeOfferedAt',
    kind: 'state',
    section: ['Behavior', 'Navigation & file ops'],
    labelKey: 'settings.behavior.finderExtensionNudgeOfferedAt.label',
    descriptionKey: 'settings.behavior.finderExtensionNudgeOfferedAt.description',
    type: 'string',
    default: '',
    component: 'text-input',
    hidden: true,
    needsCapability: 'finderExtension',
  },
  {
    // Internal (FE-owned): when the once-ever "use F1, F2, etc. as standard keys in Cmdr?"
    // offer was made. Same shape and the same cooldown as the three stamps above.
    id: 'behavior.functionKeysNudgeOfferedAt',
    kind: 'state',
    section: ['Behavior', 'Navigation & file ops'],
    labelKey: 'settings.behavior.functionKeysNudgeOfferedAt.label',
    descriptionKey: 'settings.behavior.functionKeysNudgeOfferedAt.description',
    type: 'string',
    default: '',
    component: 'text-input',
    hidden: true,
    needsCapability: 'standardFunctionKeys',
  },
  {
    id: 'fileOperations.allowFileExtensionChanges',
    section: ['Behavior', 'Navigation & file ops'],
    cardKey: 'settings.navigationAndFileOps.card.fileOperations',
    labelKey: 'settings.fileOperations.allowFileExtensionChanges.label',
    descriptionKey: 'settings.fileOperations.allowFileExtensionChanges.description',
    descriptionInTip: true,
    keywordsKey: 'settings.fileOperations.allowFileExtensionChanges.keywords',
    type: 'enum',
    default: 'ask',
    component: 'toggle-group',
    constraints: {
      options: [
        { value: 'yes', labelKey: 'settings.fileOperations.allowFileExtensionChanges.opt.yes' },
        { value: 'no', labelKey: 'settings.fileOperations.allowFileExtensionChanges.opt.no' },
        { value: 'ask', labelKey: 'settings.fileOperations.allowFileExtensionChanges.opt.ask' },
      ],
    },
  },
  {
    id: 'fileOperations.pasteClipboardAsFile',
    section: ['Behavior', 'Navigation & file ops'],
    cardKey: 'settings.navigationAndFileOps.card.fileOperations',
    labelKey: 'settings.fileOperations.pasteClipboardAsFile.label',
    descriptionKey: 'settings.fileOperations.pasteClipboardAsFile.descriptionWithoutKey',
    descriptionInTip: true,
    descriptionWithKey: {
      key: 'settings.fileOperations.pasteClipboardAsFile.descriptionWithKey',
      commandId: 'edit.paste',
    },
    keywordsKey: 'settings.fileOperations.pasteClipboardAsFile.keywords',
    terms: ['pdf'],
    type: 'enum',
    default: 'createFileAndRename',
    component: 'toggle-group',
    constraints: {
      options: [
        { value: 'doNothing', labelKey: 'settings.fileOperations.pasteClipboardAsFile.opt.doNothing' },
        { value: 'createFile', labelKey: 'settings.fileOperations.pasteClipboardAsFile.opt.createFile' },
        {
          value: 'createFileAndRename',
          labelKey: 'settings.fileOperations.pasteClipboardAsFile.opt.createFileAndRename',
        },
      ],
    },
  },
  {
    // FE-owned: the copy, move, and compress dialog's "skip system clutter files"
    // toggle starts from it, and a confirm the dialog never showed dispatches it
    // (`file-operations/transfer/os-junk-files.ts`). The backend matches the names.
    id: 'fileOperations.osJunkFiles',
    section: ['Behavior', 'Navigation & file ops'],
    cardKey: 'settings.navigationAndFileOps.card.fileOperations',
    labelKey: 'settings.fileOperations.osJunkFiles.label',
    descriptionKey: 'settings.fileOperations.osJunkFiles.description',
    descriptionInTip: true,
    keywordsKey: 'settings.fileOperations.osJunkFiles.keywords',
    terms: ['DS_Store', 'AppleDouble', 'Finder', 'macOS', 'Thumbs.db', 'ehthumbs', 'NFS', 'FUSE', 'NAS', 'zip'],
    type: 'enum',
    default: 'ask',
    component: 'toggle-group',
    constraints: {
      options: [
        { value: 'include', labelKey: 'settings.fileOperations.osJunkFiles.opt.include' },
        { value: 'skip', labelKey: 'settings.fileOperations.osJunkFiles.opt.skip' },
        { value: 'ask', labelKey: 'settings.fileOperations.osJunkFiles.opt.ask' },
      ],
    },
  },
  {
    // FE-owned: what happens to the originals a move left because their device gives no dates
    // (`file-operations/undated-originals.svelte.ts`). The question's "Always do this" sets it. The
    // backend still asks after a move an agent started, whatever this says.
    id: 'fileOperations.undatedOriginals',
    section: ['Behavior', 'Navigation & file ops'],
    cardKey: 'settings.navigationAndFileOps.card.fileOperations',
    labelKey: 'settings.fileOperations.undatedOriginals.label',
    descriptionKey: 'settings.fileOperations.undatedOriginals.description',
    descriptionInTip: true,
    keywordsKey: 'settings.fileOperations.undatedOriginals.keywords',
    terms: ['MTP', 'F6'],
    type: 'enum',
    default: 'ask',
    component: 'toggle-group',
    constraints: {
      options: [
        { value: 'keep', labelKey: 'settings.fileOperations.undatedOriginals.opt.keep' },
        { value: 'delete', labelKey: 'settings.fileOperations.undatedOriginals.opt.delete' },
        { value: 'ask', labelKey: 'settings.fileOperations.undatedOriginals.opt.ask' },
      ],
    },
    // An MCP client that could set this to Delete would have a person's next move delete for good.
    mcpSettable: false,
  },
  {
    // FE-owned: read by `DualPaneExplorer` into the dialog state, where
    // `pane/dialogs/confirmation-skip.ts` decides which confirmations it may leave out.
    // A permanent delete always asks, whatever this says.
    id: 'fileOperations.skipConfirmation',
    section: ['Behavior', 'Navigation & file ops'],
    cardKey: 'settings.navigationAndFileOps.card.fileOperations',
    labelKey: 'settings.fileOperations.skipConfirmation.label',
    descriptionKey: 'settings.fileOperations.skipConfirmation.explanation',
    descriptionInTip: { summaryKey: 'settings.fileOperations.skipConfirmation.summary' },
    keywordsKey: 'settings.fileOperations.skipConfirmation.keywords',
    terms: ['F5', 'F6', 'F8'],
    type: 'boolean',
    default: false,
    component: 'switch',
  },
  {
    // FE-owned: `file-operations/background-by-default.ts` reads it for every start a person makes.
    id: 'fileOperations.runInBackground',
    section: ['Behavior', 'Navigation & file ops'],
    cardKey: 'settings.navigationAndFileOps.card.fileOperations',
    labelKey: 'settings.fileOperations.runInBackground.label',
    descriptionKey: 'settings.fileOperations.runInBackground.description',
    keywordsKey: 'settings.fileOperations.runInBackground.keywords',
    terms: ['F2'],
    type: 'boolean',
    default: false,
    component: 'switch',
  },
  {
    // FE-owned: off, every delete confirmation opens as a permanent delete with a
    // line saying the trash is off (`file-explorer/pane/dialogs/trash-preference.ts`),
    // so a permanent delete still always asks, "Skip confirmation" or not.
    id: 'fileOperations.useTrash',
    section: ['Behavior', 'Navigation & file ops'],
    cardKey: 'settings.navigationAndFileOps.card.fileOperations',
    labelKey: 'settings.fileOperations.useTrash.label',
    descriptionKey: 'settings.fileOperations.useTrash.description',
    keywordsKey: 'settings.fileOperations.useTrash.keywords',
    terms: ['F8'],
    type: 'boolean',
    default: true,
    component: 'switch',
    // An MCP client that could turn this off would make its next delete one nothing undoes.
    mcpSettable: false,
  },
  {
    // FE-owned: `TransferDialog` opens its "files already exist" radios on this
    // and saves a confirmed choice here when "Remember this choice" is ticked
    // (`file-operations/transfer/remembered-conflict-policy.ts`). The options
    // mirror the dialog's radios.
    id: 'fileOperations.defaultConflictPolicy',
    section: ['Behavior', 'Navigation & file ops'],
    cardKey: 'settings.navigationAndFileOps.card.fileOperations',
    labelKey: 'settings.fileOperations.defaultConflictPolicy.label',
    descriptionKey: 'settings.fileOperations.defaultConflictPolicy.description',
    keywordsKey: 'settings.fileOperations.defaultConflictPolicy.keywords',
    type: 'enum',
    default: 'stop',
    component: 'select',
    constraints: {
      options: [
        { value: 'skip', labelKey: 'settings.fileOperations.defaultConflictPolicy.opt.skip' },
        { value: 'overwrite', labelKey: 'settings.fileOperations.defaultConflictPolicy.opt.overwrite' },
        {
          value: 'overwrite_smaller',
          labelKey: 'settings.fileOperations.defaultConflictPolicy.opt.overwriteSmaller',
        },
        { value: 'overwrite_older', labelKey: 'settings.fileOperations.defaultConflictPolicy.opt.overwriteOlder' },
        { value: 'stop', labelKey: 'settings.fileOperations.defaultConflictPolicy.opt.stop' },
      ],
    },
  },
  {
    // FE-owned: `TransferProgressDialog` reads it when its operation completes,
    // and stays up on a summary of what it did instead of closing
    // (`file-operations/transfer/DETAILS.md` § "The done state").
    id: 'fileOperations.keepProgressOpenWhenDone',
    section: ['Behavior', 'Navigation & file ops'],
    cardKey: 'settings.navigationAndFileOps.card.fileOperations',
    labelKey: 'settings.fileOperations.keepProgressOpenWhenDone.label',
    descriptionKey: 'settings.fileOperations.keepProgressOpenWhenDone.description',
    descriptionInTip: true,
    keywordsKey: 'settings.fileOperations.keepProgressOpenWhenDone.keywords',
    type: 'boolean',
    default: false,
    component: 'switch',
  },

  // ------------------------------------------------------------------------
  // Text editor, rendered as its own card inside Navigation & file ops, above
  // Terminal.
  //
  // FE-owned like the terminal below: `#lib/text-editor` reads the choice and
  // passes it to `openInEditor` / `listTextEditors`, so there's no applier case
  // and no backend push. The stored value is one string, told apart structurally
  // by Rust's `parse_choice`: `system` for the macOS plain-text default (`open
  // -t`), a bundle id for a listed editor, or an absolute `.app` path for a
  // "Choose an app…" pick. ❌ Never on `CATEGORICAL_STRING_KEYS`: the value can be
  // a path inside someone's home folder.
  // ------------------------------------------------------------------------
  {
    id: 'behavior.textEditorApp',
    section: ['Behavior', 'Navigation & file ops'],
    cardKey: 'settings.navigationAndFileOps.card.textEditor',
    labelKey: 'settings.behavior.textEditorApp.label',
    descriptionKey: 'settings.behavior.textEditorApp.description',
    descriptionInTip: true,
    keywordsKey: 'settings.behavior.textEditorApp.keywords',
    terms: ['F4', 'Sublime Text', 'VS Code', 'BBEdit', 'TextEdit'],
    type: 'string',
    // Mirrors `SYSTEM_DEFAULT_EDITOR_CHOICE` in `#lib/text-editor/text-editor-choice.ts`
    // and `SYSTEM_DEFAULT_CHOICE` in `crates/cmdr-file-tools/src/text_editor/`.
    default: 'system',
    // The options are whatever macOS lists right now, so they can't be registry
    // constants.
    component: 'select',
    valueNamesApp: true,
    // Elsewhere F4 keeps the OS default (`xdg-open` on Linux) and there's no Text editor card.
    needsCapability: 'textEditorChoice',
  },

  // ------------------------------------------------------------------------
  // Terminal, rendered as its own card inside Navigation & file ops.
  //
  // FE-owned: the frontend reads the choice and passes it to `listTerminalApps`
  // / `openTerminalHere`, so there's no applier case and no backend push. The
  // stored value is one string holding either kind of choice, told apart
  // structurally by Rust's `parse_choice`: a bundle id for a known terminal, an
  // absolute `.app` path for a "Choose an app…" pick. Which apps exist and what
  // each is called comes from `list_terminal_apps`, never from a table here.
  // ------------------------------------------------------------------------
  {
    id: 'behavior.openTerminalHereApp',
    section: ['Behavior', 'Navigation & file ops'],
    cardKey: 'settings.navigationAndFileOps.card.terminal',
    labelKey: 'settings.behavior.openTerminalHereApp.label',
    descriptionKey: 'settings.behavior.openTerminalHereApp.description',
    descriptionInTip: true,
    keywordsKey: 'settings.behavior.openTerminalHereApp.keywords',
    terms: ['iTerm', 'Warp', 'Ghostty', 'kitty', 'Alacritty', 'WezTerm', 'Hyper', 'PowerShell', 'Windows Terminal'],
    type: 'string',
    // Terminal.app, always present on macOS, so a user with no other terminal
    // never has to touch this row. On Windows the backend reads it as "the
    // default" (the first installed of Windows Terminal, PowerShell, Command
    // Prompt), so one registry default serves both. Mirrors `TERMINAL_APP_BUNDLE_ID` in
    // `crates/cmdr-file-tools/src/terminal/platform/macos.rs`.
    default: 'com.apple.Terminal',
    // Rendered by `TerminalAppSelect.svelte`, not `SettingSelect`: the options
    // are whatever is installed right now, so they can't be registry constants.
    component: 'select',
    valueNamesApp: true,
    // The whole feature needs the capability, and so does the Terminal card.
    needsCapability: 'openTerminalHere',
  },

  // ------------------------------------------------------------------------
  // Operation log, rendered as a card inside Navigation & file ops.
  //
  // `operationLog.enabled` is the recording switch: off stops journaling NEW
  // operations, so they can't be undone. The backend decides per operation at
  // its start, so a running one is never half-recorded, and history stays
  // readable and keeps being pruned (`crates/cmdr-operation-log/src/recording.rs`). Seeded from
  // `settings.json` at startup, live via `set_operation_log_enabled`.
  //
  // The two retention settings are read by the Rust retention loop each prune tick
  // (`settings::load_operation_log_retention_limits`), so a change live-applies
  // with no restart and no `settings-applier` case. Modeled on
  // `network.shareCacheDuration` (preset select + custom). Age is a duration in
  // ms where `0` is the "Forever" sentinel (never prune by age); size is a byte
  // budget. Keys and units are the retention contract — see `crates/cmdr-operation-log/DETAILS.md`.
  // ------------------------------------------------------------------------
  {
    id: 'operationLog.enabled',
    section: ['Behavior', 'Navigation & file ops'],
    cardKey: 'settings.navigationAndFileOps.card.operationLog',
    labelKey: 'settings.operationLog.enabled.label',
    descriptionKey: 'settings.operationLog.enabled.description',
    descriptionInTip: { summaryKey: 'settings.operationLog.enabled.summary' },
    keywordsKey: 'settings.operationLog.enabled.keywords',
    type: 'boolean',
    default: true,
    component: 'switch',
    // An MCP client that could turn this off would hide what it does next, and take undo with it.
    mcpSettable: false,
  },
  {
    id: 'operationLog.maxAge',
    section: ['Behavior', 'Navigation & file ops'],
    cardKey: 'settings.navigationAndFileOps.card.operationLog',
    labelKey: 'settings.operationLog.maxAge.label',
    keywordsKey: 'settings.operationLog.maxAge.keywords',
    type: 'duration',
    default: 0, // 0 ms = the "Forever" sentinel (never prune by age)
    component: 'select',
    constraints: {
      unit: 'd',
      options: [
        { value: 0, labelKey: 'settings.operationLog.maxAge.opt.forever' },
        { value: 2592000000, labelKey: 'settings.operationLog.maxAge.opt.days30' },
        { value: 7776000000, labelKey: 'settings.operationLog.maxAge.opt.days90' },
        { value: 31536000000, labelKey: 'settings.operationLog.maxAge.opt.year1' },
      ],
      allowCustom: true,
      customMin: 3600000, // 1 hour
      customMax: 315360000000, // 10 years
    },
  },
  {
    id: 'operationLog.maxSize',
    section: ['Behavior', 'Navigation & file ops'],
    cardKey: 'settings.navigationAndFileOps.card.operationLog',
    labelKey: 'settings.operationLog.maxSize.label',
    descriptionKey: 'settings.operationLog.maxSize.description',
    descriptionInTip: true,
    keywordsKey: 'settings.operationLog.maxSize.keywords',
    type: 'number',
    default: 3221225472, // 3 GiB, the default retention budget
    component: 'select',
    constraints: {
      // Binary values, so the labels name binary units whatever the display setting is.
      options: [
        binarySizeOption(104857600), // 100 MiB
        binarySizeOption(262144000), // 250 MiB
        binarySizeOption(1073741824), // 1 GiB
        binarySizeOption(2147483648), // 2 GiB
        binarySizeOption(3221225472), // 3 GiB
        binarySizeOption(5368709120), // 5 GiB
      ],
      allowCustom: true,
      customMin: 10485760, // 10 MiB
      customMax: 107374182400, // 100 GiB
    },
  },

  // ========================================================================
  // Behavior › Opening files
  // What pressing Enter does (Browse | Open | Ask), one setting per format. The page
  // also holds the open-with rules card, which isn't a registry setting. Listed
  // before Archives, so the sidebar puts Opening files first (registry order).
  // ❗ The format list, the matcher for each, and these defaults live in
  // `file-explorer/pane/opening/archive-enter-policy.ts`; a two-way parity test there
  // fails if a format loses its setting or a setting loses its format, so adding
  // `tar` means adding BOTH. FE-owned: read at Enter time, applies with no
  // restart or backend round-trip.
  // ========================================================================
  {
    id: 'behavior.enterOpensSelection',
    section: ['Behavior', 'Opening files'],
    cardKey: 'settings.openingFiles.card.enter',
    labelKey: 'settings.behavior.enterOpensSelection.label',
    descriptionKey: 'settings.behavior.enterOpensSelection.description',
    keywordsKey: 'settings.behavior.enterOpensSelection.keywords',
    type: 'boolean',
    default: false,
    component: 'switch',
  },
  {
    id: 'behavior.archiveEnter.zip',
    section: ['Behavior', 'Opening files'],
    cardKey: 'settings.openingFiles.card.enter',
    labelKey: 'settings.archives.zip.label',
    descriptionKey: 'settings.archives.zip.enterDescription',
    keywordsKey: 'settings.behavior.archiveEnter.zip.keywords',
    liveTerms: () => enterFormatExtensions('zip'),
    type: 'enum',
    default: 'ask',
    component: 'toggle-group',
    constraints: {
      options: [
        { value: 'browse', labelKey: 'settings.archives.opt.browse' },
        { value: 'open', labelKey: 'settings.archives.opt.open' },
        { value: 'ask', labelKey: 'settings.archives.opt.ask' },
      ],
    },
  },
  {
    id: 'behavior.archiveEnter.ooxml',
    section: ['Behavior', 'Opening files'],
    cardKey: 'settings.openingFiles.card.enter',
    labelKey: 'settings.archives.ooxml.label',
    descriptionKey: 'settings.archives.ooxml.enterDescription',
    keywordsKey: 'settings.behavior.archiveEnter.ooxml.keywords',
    terms: ['office', 'word', 'excel', 'powerpoint'],
    liveTerms: () => enterFormatExtensions('ooxml'),
    type: 'enum',
    default: 'open',
    component: 'toggle-group',
    constraints: {
      options: [
        { value: 'browse', labelKey: 'settings.archives.opt.browse' },
        { value: 'open', labelKey: 'settings.archives.opt.open' },
        { value: 'ask', labelKey: 'settings.archives.opt.ask' },
      ],
    },
  },
  {
    id: 'behavior.archiveEnter.bundle',
    section: ['Behavior', 'Opening files'],
    cardKey: 'settings.openingFiles.card.enter',
    labelKey: 'settings.archives.bundle.label',
    descriptionKey: 'settings.archives.bundle.enterDescription',
    keywordsKey: 'settings.behavior.archiveEnter.bundle.keywords',
    liveTerms: () => enterFormatExtensions('bundle'),
    needsCapability: 'appBundles',
    type: 'enum',
    default: 'ask',
    component: 'toggle-group',
    constraints: {
      options: [
        { value: 'browse', labelKey: 'settings.archives.opt.browse' },
        { value: 'open', labelKey: 'settings.archives.opt.open' },
        { value: 'ask', labelKey: 'settings.archives.opt.ask' },
      ],
    },
  },

  // Each Enter row's extension list, as edits to its built-ins (`+ktmod`, `-cbr`): the list itself
  // and the parse, fix, and check rules live in
  // `file-explorer/pane/opening/archive-extension-lists.ts`. Rendered by `OpeningFilesSection`
  // under its Enter row through `ArchiveExtensionsField`, which saves only a valid list. Applied
  // in every window (`settings/archive-extensions-sync.ts`) and pushed to the backend by
  // `settings-applier.ts`; the bundle row is frontend-only.
  {
    id: 'behavior.archiveExtensions.zip',
    section: ['Behavior', 'Opening files'],
    cardKey: 'settings.openingFiles.card.enter',
    labelKey: 'settings.archiveExtensions.zip.label',
    descriptionKey: 'settings.archiveExtensions.zip.description',
    keywordsKey: 'settings.behavior.archiveExtensions.zip.keywords',
    liveTerms: () => enterFormatExtensions('zip'),
    type: 'string-array',
    default: [],
  },
  {
    id: 'behavior.archiveExtensions.ooxml',
    section: ['Behavior', 'Opening files'],
    cardKey: 'settings.openingFiles.card.enter',
    labelKey: 'settings.archiveExtensions.ooxml.label',
    descriptionKey: 'settings.archiveExtensions.ooxml.description',
    keywordsKey: 'settings.behavior.archiveExtensions.ooxml.keywords',
    liveTerms: () => enterFormatExtensions('ooxml'),
    type: 'string-array',
    default: [],
  },
  {
    id: 'behavior.archiveExtensions.bundle',
    section: ['Behavior', 'Opening files'],
    cardKey: 'settings.openingFiles.card.enter',
    labelKey: 'settings.archiveExtensions.bundle.label',
    descriptionKey: 'settings.archiveExtensions.bundle.description',
    keywordsKey: 'settings.behavior.archiveExtensions.bundle.keywords',
    liveTerms: () => enterFormatExtensions('bundle'),
    needsCapability: 'appBundles',
    type: 'string-array',
    default: [],
  },

  // ========================================================================
  // Behavior › Archives
  // How Cmdr makes archives: the Compress format and level.
  // ========================================================================
  {
    id: 'behavior.archiveCompressionLevel',
    section: ['Behavior', 'Archives'],
    cardKey: 'settings.archives.card.archives',
    labelKey: 'settings.archives.compressionLevel.label',
    descriptionKey: 'settings.archives.compressionLevel.description',
    descriptionInTip: true,
    keywordsKey: 'settings.behavior.archiveCompressionLevel.keywords',
    terms: ['zip', 'deflate'],
    type: 'number',
    default: 6,
    component: 'slider',
    constraints: { min: 1, max: 9, step: 1, sliderStops: [1, 2, 3, 4, 5, 6, 7, 8, 9] },
  },
  {
    // The format the Compress dialog starts on. Its zip / 7z toggle writes it, the way
    // its level slider writes the level above, so the last pick sticks.
    id: 'behavior.archiveCompressFormat',
    section: ['Behavior', 'Archives'],
    cardKey: 'settings.archives.card.archives',
    labelKey: 'settings.archives.compressFormat.label',
    descriptionKey: 'settings.archives.compressFormat.description',
    keywordsKey: 'settings.behavior.archiveCompressFormat.keywords',
    terms: ['zip', '7z', '7-zip'],
    type: 'enum',
    default: 'zip',
    component: 'toggle-group',
    constraints: {
      // File-format names, the same in every language: literal labels, not catalog keys.
      options: [
        { value: 'zip', label: 'zip' },
        { value: '7z', label: '7z' },
      ],
    },
  },

  // ========================================================================
  // Behavior › Notifications
  // How long on-screen notifications (toasts) stay, then the downloads watcher
  // and the low-disk-space warning: both surface notifications, and the
  // downloads watcher shares the FDA gate. Rendered by
  // `NotificationsSection.svelte`. (The `*.fileSystemWatching.*` id prefix is a
  // stable persistence key; renaming the section doesn't touch it.)
  // ========================================================================
  {
    // Read by `ToastContainer` (`#lib/ui/toast/`): on, no toast goes on a timer.
    id: 'behavior.notifications.keepUntilClosed',
    section: ['Behavior', 'Notifications'],
    labelKey: 'settings.behavior.notifications.keepUntilClosed.label',
    descriptionKey: 'settings.behavior.notifications.keepUntilClosed.description',
    cardKey: 'settings.notifications.cardOnScreen',
    keywordsKey: 'settings.behavior.notifications.keepUntilClosed.keywords',
    type: 'boolean',
    default: false,
    component: 'switch',
  },
  {
    // Read by `planCompletionToasts` (`#lib/file-operations/transfer/transfer-complete-toast.ts`) and the
    // drag-out bridge: off, a clean copy, move, compress, or delete finishes without a toast. Warnings,
    // all-skipped outcomes, and anything that needs the person still show.
    id: 'behavior.notifications.operationDone',
    section: ['Behavior', 'Notifications'],
    labelKey: 'settings.behavior.notifications.operationDone.label',
    descriptionKey: 'settings.behavior.notifications.operationDone.description',
    cardKey: 'settings.notifications.cardOnScreen',
    keywordsKey: 'settings.behavior.notifications.operationDone.keywords',
    type: 'boolean',
    default: true,
    component: 'switch',
  },
  {
    id: 'behavior.fileSystemWatching.downloadsNotifications',
    section: ['Behavior', 'Notifications'],
    labelKey: 'settings.behavior.fileSystemWatching.downloadsNotifications.label',
    descriptionKey: 'settings.behavior.fileSystemWatching.downloadsNotifications.description',
    descriptionInTip: true,
    cardKey: 'settings.fileSystemWatching.cardDownloads',
    keywordsKey: 'settings.behavior.fileSystemWatching.downloadsNotifications.keywords',
    terms: ['macos'],
    type: 'enum',
    default: 'in-app',
    component: 'toggle-group',
    constraints: {
      options: [
        { value: 'in-app', labelKey: 'settings.behavior.fileSystemWatching.downloadsNotifications.opt.inApp' },
        { value: 'macos', labelKey: 'settings.behavior.fileSystemWatching.downloadsNotifications.opt.macos' },
        { value: 'both', labelKey: 'settings.behavior.fileSystemWatching.downloadsNotifications.opt.both' },
        { value: 'neither', labelKey: 'settings.behavior.fileSystemWatching.downloadsNotifications.opt.neither' },
      ],
    },
  },
  {
    id: 'behavior.fileSystemWatching.globalGoToLatestShortcut.enabled',
    section: ['Behavior', 'Notifications'],
    labelKey: 'settings.behavior.fileSystemWatching.globalGoToLatestShortcut.enabled.label',
    // The row shows the live global binding (`downloads/global-shortcut-description.ts`); this text,
    // naming no key, is what search and agents read.
    descriptionKey: 'settings.behavior.fileSystemWatching.globalGoToLatestShortcut.enabled.summary',
    cardKey: 'settings.fileSystemWatching.cardDownloads',
    keywordsKey: 'settings.behavior.fileSystemWatching.globalGoToLatestShortcut.enabled.keywords',
    needsCapability: 'globalShortcuts',
    type: 'boolean',
    default: true,
    component: 'switch',
  },
  {
    // The combo is edited in `Keyboard shortcuts` (see
    // `lib/downloads/GlobalShortcutRow.svelte`), not as a row here. Kept in the
    // registry because it's persisted in settings.json and the Rust
    // startup/focus refresh reads it from there before any window loads.
    // Hidden so it doesn't surface as an orphan row in search / Advanced.
    id: 'behavior.fileSystemWatching.globalGoToLatestShortcut.binding',
    section: ['Behavior', 'Notifications'],
    labelKey: 'settings.behavior.fileSystemWatching.globalGoToLatestShortcut.binding.label',
    descriptionKey: 'settings.behavior.fileSystemWatching.globalGoToLatestShortcut.binding.description',
    keywordsKey: 'settings.behavior.fileSystemWatching.globalGoToLatestShortcut.binding.keywords',
    needsCapability: 'globalShortcuts',
    type: 'string',
    // Each OS's own spelling of the same physical chord (Control, Option or Alt, Command or the
    // Windows / Super key, J). Windows and Linux keep the macOS chord until they get their own
    // key; the Rust startup read mirrors these
    // (`settings::go_to_latest_shortcut::DEFAULT_BINDINGS`).
    default: platformDefault({ macos: '⌃⌥⌘J', windows: 'Ctrl+Alt+Super+J', linux: 'Ctrl+Alt+Super+J' }),
    component: 'text-input',
    hidden: true,
  },
  {
    // Internal: hidden from the Settings UI. Remembers whether the user last
    // collapsed the "new download" toast, so a new toast opens in the same
    // state. Driven entirely by the toast's collapse/expand button.
    id: 'behavior.fileSystemWatching.downloadsToastCollapsed',
    kind: 'state',
    section: ['Behavior', 'Notifications'],
    labelKey: 'settings.behavior.fileSystemWatching.downloadsToastCollapsed.label',
    descriptionKey: 'settings.behavior.fileSystemWatching.downloadsToastCollapsed.description',
    type: 'boolean',
    default: false,
    component: 'switch',
    hidden: true,
  },
  {
    id: 'behavior.fileSystemWatching.lowDiskSpaceNotifications',
    section: ['Behavior', 'Notifications'],
    labelKey: 'settings.behavior.fileSystemWatching.lowDiskSpaceNotifications.label',
    cardKey: 'settings.fileSystemWatching.cardLowDiskSpace',
    keywordsKey: 'settings.behavior.fileSystemWatching.lowDiskSpaceNotifications.keywords',
    type: 'enum',
    default: 'in-app',
    component: 'toggle-group',
    constraints: {
      options: [
        { value: 'in-app', labelKey: 'settings.behavior.fileSystemWatching.lowDiskSpaceNotifications.opt.inApp' },
        { value: 'macos', labelKey: 'settings.behavior.fileSystemWatching.lowDiskSpaceNotifications.opt.macos' },
        { value: 'off', labelKey: 'settings.behavior.fileSystemWatching.lowDiskSpaceNotifications.opt.off' },
      ],
    },
  },
  {
    id: 'behavior.fileSystemWatching.lowDiskSpaceThresholdPercent',
    section: ['Behavior', 'Notifications'],
    labelKey: 'settings.behavior.fileSystemWatching.lowDiskSpaceThresholdPercent.label',
    descriptionKey: 'settings.behavior.fileSystemWatching.lowDiskSpaceThresholdPercent.description',
    descriptionInTip: true,
    cardKey: 'settings.fileSystemWatching.cardLowDiskSpace',
    keywordsKey: 'settings.behavior.fileSystemWatching.lowDiskSpaceThresholdPercent.keywords',
    type: 'number',
    default: 5,
    component: 'number-input',
    constraints: {
      min: 1,
      max: 50,
      step: 1,
    },
  },

  // ========================================================================
  // Behavior › Search
  // ========================================================================
  {
    id: 'search.autoApply',
    section: ['Behavior', 'Search'],
    labelKey: 'settings.search.autoApply.label',
    descriptionKey: 'settings.search.autoApply.description',
    descriptionInTip: { summaryKey: 'settings.search.autoApply.summary' },
    keywordsKey: 'settings.search.autoApply.keywords',
    terms: ['regex'],
    type: 'boolean',
    default: true,
    component: 'switch',
  },

  // ========================================================================
  // Behavior › Background
  // ========================================================================
  {
    // Closing the main window keeps Cmdr running with a menu bar item. The backend reads it
    // fresh from `settings.json` (`src-tauri/src/background/`), so no applier push. "Open Cmdr
    // at login" beside it is an OS-backed row with no key (`sections/BackgroundSection.svelte`).
    id: 'behavior.keepRunningInBackground',
    section: ['Behavior', 'Background'],
    labelKey: 'settings.behavior.keepRunningInBackground.label',
    descriptionKey: 'settings.behavior.keepRunningInBackground.description',
    keywordsKey: 'settings.behavior.keepRunningInBackground.keywords',
    type: 'boolean',
    default: false,
    component: 'switch',
  },
]
