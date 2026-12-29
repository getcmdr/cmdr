<script lang="ts">
    import { onMount, onDestroy, tick, untrack } from 'svelte'
    import { slide } from 'svelte/transition'
    import { getHomeFolder, getVolumeSpace, DEFAULT_VOLUME_ID, type SpaceInfo } from '#lib/tauri-commands/index.js'
    import type { ConflictResolution } from '#lib/file-explorer/types.js'
    import type { ConfirmOptions, TransferConfirmPayload, TransferConfirmer } from '#lib/file-explorer/pane/dialogs/dialog-props.js'
    import { isStillConnecting } from '#lib/adb/device-readiness.js'
    import StartInBackgroundButton from '../StartInBackgroundButton.svelte'
    import { isStartInBackgroundKey, swallowHeldKeyRepeat } from '../start-in-background-key'
    import { pressOfQueuedKey, startsInBackground, type StartPress } from '../background-by-default'
    import {
        validateDirectoryPath,
        validateName,
        validateNotEmpty,
        validateShareNamed,
    } from '#lib/utils/filename-validation.js'
    import { createTransferDestExistsCheck } from './transfer-dest-exists.svelte'
    import { createTransferDestNameRules } from './transfer-dest-name-rules.svelte'
    import { formatInteger } from '#lib/intl/number-format.js'
    import { namePortabilitySummary } from './transfer-name-portability'
    import { createNoticedLine, createTransferLeftBehindStreams } from './transfer-left-behind-streams.svelte'
    import { conflictPolicyFromMcpName } from './conflict-policy'
    import {
        dispatchedConflictPolicy,
        overwriteNoteReach,
        readRememberedConflictPolicy,
        rememberConflictPolicy,
        rememberStartsTicked,
        type ConflictPolicySource,
    } from './remembered-conflict-policy'
    import CompressSection from './CompressSection.svelte'
    import CompressMoveToggle from './CompressMoveToggle.svelte'
    import ExtractSection from './ExtractSection.svelte'
    import ExtractLandingToggle from './ExtractLandingToggle.svelte'
    import { createExtractMode } from './extract-mode.svelte'
    import { operationTypeFor, type ExtractableRows } from './extract-types'
    import { CompressOptions } from './compress-options.svelte'
    import CopyFilterSection from './CopyFilterSection.svelte'
    import { createCopyFilter } from './copy-filter.svelte'
    import { sameNameFilter } from '#lib/utils/name-filter.js'
    import { COMPRESS_FORMATS, compressFormatFromPath, withArchiveExtension } from './compress-format'
    import { isInsideSignedPackage, pathCrossesArchiveBoundary } from '#lib/file-explorer/pane/volume/archive-paths.js'
    import TransferConflictsSection from './TransferConflictsSection.svelte'
    import TransferScanTallies from './TransferScanTallies.svelte'
    import TransferSourceNames from './TransferSourceNames.svelte'
    import TransferScanNotice from './TransferScanNotice.svelte'
    import S3CostLine from '../S3CostLine.svelte'
    import ScanRateLine from '../ScanRateLine.svelte'
    import { scanFileTotal } from '../scan-progress'
    import { costRequestFor } from '../s3-cost-line'
    import ModalDialog from '#lib/ui/ModalDialog.svelte'
    import type { ToolInitiator } from '#lib/ui/started-elsewhere-guard.js'
    import TextInput from '#lib/ui/TextInput.svelte'
    import Button from '#lib/ui/Button.svelte'
    import Select, { type SelectItem } from '#lib/ui/Select.svelte'
    import ToggleGroup, { type ToggleGroupOption } from '#lib/ui/ToggleGroup.svelte'
    import SectionCard from '#lib/ui/SectionCard.svelte'
    import Checkbox from '#lib/ui/Checkbox.svelte'
    import LinkButton from '#lib/ui/LinkButton.svelte'
    import { getSetting, onSpecificSettingChange } from '#lib/settings/index.js'
    import {
        OS_JUNK_FILES_SETTING,
        osJunkFilesFor,
        osJunkLinkKey,
        osJunkToggleStartsOn,
        openOsJunkFilesSetting,
    } from './os-junk-files'
    import {
        confirmLabelKey,
        getFolderName,
        initialEditedPath,
        editedPathAfterOperationChange,
        joinPathLeaf,
        readBoxAlike,
        setupTitle,
        shouldShowHardlinkNote,
        splitPathLeaf,
        toVolumeRelativePath,
        volumePickerItems,
    } from './transfer-dialog-utils'
    import { getPathValidationError, formatSpaceInfo } from './transfer-dialog-logic'
    import { createTransferScanState } from './transfer-scan-state.svelte'
    import { createTransferRenameProbe } from './transfer-rename-probe.svelte'
    import { syncOfferFor } from './transfer-sync-offer'
    import { openSyncDialog } from '#lib/sync/sync-trigger.svelte.js'
    import { getShowHiddenFiles } from '#lib/settings/reactive-settings.svelte.js'
    import { createTransferConflictCheck } from './transfer-conflict-check.svelte'
    import { getVolumes } from '#lib/stores/volume-store.svelte.js'
    import { capabilitiesFor } from '#lib/file-explorer/pane/volume/volume-capabilities.js'
    import Size from '#lib/ui/Size.svelte'
    import { formatByteSize } from '#lib/units/index.js'
    import { getAppLogger } from '#lib/logging/logger.js'
    import Spinner from '#lib/ui/Spinner.svelte'
    import { useShortenMiddle } from '#lib/utils/shorten-middle-action.js'
    import Trans from '#lib/intl/Trans.svelte'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { isRenameInPlace, resolveTransferFolder, resolveTransferTarget, spaceFolderOf } from './transfer-target'
    import { joinPath, typedSeparators } from '#lib/path/grammar.js'
    import { paneOffersTrash } from '#lib/file-explorer/pane/file-operations/trash-availability.js'
    import { paneLetsItemsGo } from '#lib/file-explorer/pane/file-operations/items-can-leave.js'
    import { DestinationBox } from './destination-box.svelte'
    import { SuggestedArchiveName } from './suggested-archive-name.svelte'
    import { createOperationKeys, OPERATION_COMMANDS } from './operation-keys'
    import type { DialogOperation, QueuedConfirmKey } from '../write-operation-types'
    import { shortcutAsText } from '#lib/shortcuts/reactive-shortcuts.svelte.js'
    import { toAriaKeyShortcut } from '#lib/shortcuts/key-capture.js'

    const log = getAppLogger('transferDialog')

    interface Props {
        /** The mode it opens in. */
        operationType: DialogOperation
        sourcePaths: string[]
        /** The archives among `sourcePaths`. Without any, there's no Extract cell. */
        extractable?: ExtractableRows
        destinationPath: string
        currentVolumeId: string
        fileCount: number
        folderCount: number
        sourceFolderPath: string
        /** The pick is everything in `sourceFolderPath` (`TransferDialogPropsData`). */
        isWholeFolder?: boolean
        /** Shown in place of `sourceFolderPath` when that path means nothing to the user (a drop from another app). */
        sourceDisplay?: string
        /**
         * Nobody picked these items in a pane just now, and the press that led here usually opens no dialog
         * (`TransferDialogPropsData.alwaysAsk`). So it lists them by name, and arms before a key can confirm
         * it (`ModalDialog`'s `opensOnItsOwn`).
         */
        namesItems?: boolean
        /** Source volume ID (like "root", "mtp-336592896:65537") */
        sourceVolumeId: string
        /** Destination volume ID */
        destVolumeId: string
        /** An MCP caller's `onConflict`: the policy this dialog opens on, as a preset. */
        presetOnConflict?: string
        /** Who to name when this opened by itself under the arming guard (`ModalDialog`). */
        startedBy?: ToolInitiator
        /**
         * Rename mode: the ONE source moves to this name in place (F2 on a big S3
         * folder, `pane/file-operations/rename-as-move.ts`). The path box holds folder + name, the
         * Copy/Move/Compress toggle is gone, and confirm splits the box back.
         */
        newName?: string
        /**
         * The Enter or F2 typed while the F5/F6 that opened this waited for its rows
         * (`pending-press-keys.ts`). Acted on once, as soon as the dialog can take it.
         */
        queuedKey?: QueuedConfirmKey
        /** The copy, move, compress, and extract keys pressed during that same wait, before any Enter or F2, in order. */
        queuedOperations?: readonly DialogOperation[]
        onConfirm: (payload: TransferConfirmPayload) => void
        /** Takes this dialog's own confirm for as long as it's mounted, so an MCP
         *  `dialog_confirm` presses the same button a person does. Returns the
         *  unregister. */
        registerConfirmer?: (confirm: TransferConfirmer) => () => void
        onCancel: () => void
    }

    const volumes = $derived(getVolumes())

    const {
        operationType: initialOperationType,
        sourcePaths,
        extractable,
        destinationPath,
        currentVolumeId,
        fileCount,
        folderCount,
        sourceFolderPath,
        isWholeFolder = false,
        sourceDisplay,
        namesItems = false,
        sourceVolumeId,
        // eslint-disable-next-line @typescript-eslint/no-unused-vars -- Part of Props interface, used by parent
        destVolumeId,
        presetOnConflict,
        startedBy,
        newName,
        queuedKey,
        queuedOperations = [],
        onConfirm,
        registerConfirmer,
        onCancel,
    }: Props = $props()

    const isRenameMode = newName !== undefined

    let activeMode = $state<DialogOperation>(initialOperationType)
    const isExtract = $derived(activeMode === 'extract')
    /** What a confirm starts: an extract is a COPY, so what asks this treats it like one, and
     *  `isExtract` marks the places where it differs. */
    const activeOperationType = $derived(operationTypeFor(activeMode))

    /**
     * How long the compress-only block takes to slide open or shut. Zero when the
     * OS asks for reduced motion, which is the JS twin of the
     * `@media (prefers-reduced-motion: reduce)` rules elsewhere in the app; the
     * `window` guard keeps the module safe under the static adapter's SSR pass.
     */
    const revealMs =
        typeof window !== 'undefined' && window.matchMedia('(prefers-reduced-motion: reduce)').matches ? 0 : 180
    /** False until the first paint, so the block doesn't slide in when the dialog opens in Compress mode. */
    let isOpen = $state(false)

    // The segmented action toggle. Labels resolve reactively so a locale switch
    // re-renders them. `toggles` semantics, not `tabs`: there are no tab panels here,
    // so "toggle button, Compress, pressed" is the honest announcement — `tabs` would
    // promise a "tab 1 of 3" structure that doesn't exist.
    const operationOptions = $derived<ToggleGroupOption[]>([
        operationOption('copy', tString('fileOperations.transferDialog.toggleCopy')),
        operationOption('move', tString('fileOperations.transferDialog.toggleMove')),
        operationOption('compress', tString('fileOperations.transferDialog.toggleCompress')),
        operationOption('extract', tString('fileOperations.extract.toggle')),
    ].filter(({ value }) => value !== 'extract' || extractable !== undefined))

    /** One toggle cell, with the key that picks it (`operation-keys.ts`) in its tooltip and for screen readers. */
    function operationOption(value: DialogOperation, label: string): ToggleGroupOption {
        const shortcut = shortcutAsText(OPERATION_COMMANDS[value], 'tooltip')
        if (shortcut === undefined) return { value, label }
        return { value, label, tooltip: { text: label, shortcut }, keyShortcuts: toAriaKeyShortcut(shortcut) }
    }

    // The format and password choices, held ONLY here (`compress-options.svelte.ts`). Made before
    // the initial path, which names the archive with the remembered format's suffix.
    const compress = new CompressOptions()

    // Compute initial volume-relative path. Can't use $derived selectedVolume here (not yet available),
    // so look up the volume path directly from the props.
    const initialVolumePath = volumes.find((v) => v.id === currentVolumeId)?.path ?? '/'
    const initialFolderOrTarget = initialEditedPath(
        initialOperationType,
        destinationPath,
        initialVolumePath,
        sourcePaths,
        sourceFolderPath,
        compress.format,
    )
    // A destination with no place on its volume stays an empty box (`toVolumeRelativePath`).
    const initialFolder = toVolumeRelativePath(destinationPath, initialVolumePath)
    const box = new DestinationBox(
        newName === undefined ? initialFolderOrTarget : initialFolder === '' ? '' : joinPathLeaf(initialFolder, newName),
        sourcePaths,
    )
    const editedPath = $derived(box.path)
    // Compress suggests a name nothing has yet; a typed one stays (`suggested-archive-name.svelte.ts`).
    const suggestedName = new SuggestedArchiveName(box, () => pathInputRef)
    if (initialOperationType === 'compress') suggestedName.suggest(initialFolderOrTarget, currentVolumeId)
    /** Rename mode's path box, split back into the folder it lands in and the new name. */
    const renameTarget = $derived(splitPathLeaf(typedSeparators(editedPath)))
    log.debug(
        'Initial path resolution: destinationPath={destinationPath}, current {volumeId}, initialVolumePath={initialVolumePath}, editedPath={editedPath}',
        {
            destinationPath,
            volumeId: currentVolumeId,
            initialVolumePath,
            editedPath,
        },
    )
    let selectedVolumeId = $state(currentVolumeId)
    let pathInputRef: HTMLInputElement | undefined = $state()

    // The user's home dir as an absolute path (no trailing slash), resolved on
    // mount. Used to show home as its long form instead of a bare `~`.
    let userHomePath = $state('')

    // Volume space info
    let volumeSpace = $state<SpaceInfo | null>(null)

    // Whether a confirm has started (so a second can't, and the scan effects don't restart a walk).
    let confirmed = false
    // Whether `onConfirm` ran: from then on the operation owns the preview, so teardown and
    // Cancel leave it alone. Separate from `confirmed` because a confirm awaits the scan's start
    // first, and Cancel stays live through that wait.
    let dispatched = false
    // Whether the person backed out (Cancel, ×, Escape), possibly while a confirm was pending.
    // A pending confirm that wakes to this dispatches NOTHING: the data-safety line of #1950.
    let cancelled = false
    let destroyed = false
    /** Read through a call: an await may have flipped either flag, which TS's narrowing can't see. */
    const backedOut = (): boolean => cancelled || destroyed
    // Confirms on their way, a queued key's from the start: an operation picked now would change
    // what the person confirmed.
    let confirmsUnderWay = queuedKey ? 1 : 0
    // Whether a confirm is mid-flight, still awaiting something before it can
    // dispatch. Reactive (unlike `confirmed`) because the confirm button reads it
    // to disable itself and show a spinner: a button that looks live while the
    // handler silently awaits is how a click reads as "nothing happened".
    let confirmPending = $state(false)

    /** Read once, so the buttons can't trade places under a press. */
    const backgroundByDefault = startsInBackground('main')

    // An MCP caller's preset takes the place of the person's saved policy for this one
    // dialog (`remembered-conflict-policy.ts`). The MCP map is shared with the
    // `dialog_confirm` path (`conflict-policy.ts`); the two used to keep private copies
    // that had drifted on the conditional names.
    const presetConflictPolicy = conflictPolicyFromMcpName(presetOnConflict)
    const savedConflictPolicy = readRememberedConflictPolicy()
    let conflictPolicy = $state<ConflictResolution>(presetConflictPolicy ?? savedConflictPolicy)
    let conflictPolicySource = $state<ConflictPolicySource>(presetConflictPolicy ? 'preset' : 'remembered')
    // "Remember this choice": ticked when a choice is saved; a confirm saves by it.
    let rememberConflictChoice = $state(rememberStartsTicked(savedConflictPolicy))

    // "skip system clutter files" (#314): starts from the setting, and is always a one-off
    // override for this operation (flipping it never writes the setting; the link opens it).
    // Until the person touches it, it follows a default they change through that link.
    let osJunkPolicy = $state(getSetting(OS_JUNK_FILES_SETTING))
    let skipOsJunkFiles = $state(osJunkToggleStartsOn(getSetting(OS_JUNK_FILES_SETTING)))
    let osJunkToggleTouched = false
    onMount(() =>
        onSpecificSettingChange(OS_JUNK_FILES_SETTING, (policy) => {
            osJunkPolicy = policy
            if (!osJunkToggleTouched) skipOsJunkFiles = osJunkToggleStartsOn(policy)
        }),
    )

    // Filter to only actual volumes (not favorites)
    const actualVolumes = $derived(
        volumes.filter((v) => v.category !== 'favorite' && v.category !== 'network' && !isStillConnecting(v)),
    )


    const singleTransfer = $derived(
        !isRenameMode && !isExtract && activeOperationType !== 'compress' && sourcePaths.length === 1,
    )
    const namedTarget = $derived(singleTransfer ? resolveTransferTarget({
        enteredPath: editedPath, sourceFolderPath, sourcePath: sourcePaths[0], sourceVolumeId, selectedVolumeId, volumes, homePath: userHomePath,
    }) : null)
    // Several items' folder, or a compress's archive.
    const folderTarget = $derived(
        singleTransfer || isRenameMode ? null : resolveTransferFolder({ enteredPath: editedPath, selectedVolumeId, volumes }),
    )
    const targetVolumeId = $derived((namedTarget ?? folderTarget)?.volumeId ?? selectedVolumeId)
    const selectedVolume = $derived(actualVolumes.find((v) => v.id === targetVolumeId))
    const volumeItems = $derived<SelectItem[]>(
        volumePickerItems(actualVolumes, volumes, { volumeId: targetVolumeId, path: namedTarget?.fullPath ?? editedPath }),
    )
    const targetPath = $derived(isRenameMode ? renameTarget.folder : ((namedTarget ?? folderTarget)?.path ?? editedPath))
    // "Only some files" (#707), which only a plain copy has. Into a zip it's off too, by `targetPath`:
    // a single zip's own new name is no way into it.
    const copyFilter = createCopyFilter({
        getApplies: () => activeMode === 'copy' && !isRenameMode && !pathCrossesArchiveBoundary(targetPath),
    })
    // Which names the destination takes and warns about, for the leaf checks and the
    // upfront "won't work on Windows" line. A compress's target is the zip, so its folder
    // answers (a folder still to be created answers for the disk it'll be created on).
    const destNameRules = createTransferDestNameRules({
        getVolumeId: () => targetVolumeId,
        getPath: () => (activeOperationType === 'compress' ? renameTarget.folder : targetPath),
        getDestroyed: () => destroyed,
    })

    // Within the local disk, whether the move renames in place is a filesystem question
    // (a mount under a folder is another disk), so the backend answers it per destination.
    const renameProbe = createTransferRenameProbe({
        getApplies: () => !isRenameMode && sourceVolumeId === DEFAULT_VOLUME_ID && targetVolumeId === DEFAULT_VOLUME_ID,
        getSourcePaths: () => sourcePaths,
        getTargetPath: () => targetPath,
        getDestroyed: () => destroyed,
    })

    /** A move that renames in place, so the deep scan preview (which exists only to feed
     *  the Size bar and tallies) is pure waste: the backend's rename reads none. It cost
     *  30–40 s of "Verifying before move…" on a NAS, and 19 s for 200,000 files on the local
     *  disk (#1949). For this case we dispatch immediately with no preview; the cheap
     *  top-level conflict check still runs. Two shapes:
     *   - One NON-DEFAULT volume (one smb2 share, one MTP device): a server-side rename.
     *   - The local disk (`root` → `root`) where the backend says every source's folder
     *     shares the destination's filesystem (`transfer-rename-probe.svelte.ts`). A mount
     *     under a folder is another filesystem: that move copies, so it keeps the scan.
     *  Rename mode is never this fast path: its move copies every object (that's why the
     *  editor sent it here), and the backend consumes the preview the dialog's counts come
     *  from. Nor is a volume whose renames copy (S3, `renamesCanCopy`): its move is billed
     *  server-side copying, so it scans for the counts and the cost line, and hands that
     *  preview to the backend the same way rename mode does. ❌ Not the progress dialog's
     *  `isSameVolumeMove`, which is about rollback: a local rename keeps real rollback. */
    const isSameVolumeMove = $derived(
        !isRenameMode &&
            activeOperationType === 'move' &&
            sourceVolumeId === targetVolumeId &&
            (sourceVolumeId === DEFAULT_VOLUME_ID
                ? renameProbe.renames
                : !capabilitiesFor(sourceVolumeId).renamesCanCopy),
    )

    /** Fills the box with a path of Cmdr's own for the current operation: a compress's names a free archive. */
    function fillBox(path: string, volumeId: string) {
        if (activeOperationType === 'compress') {
            suggestedName.suggest(path, volumeId)
            return
        }
        suggestedName.forget()
        box.set(path)
    }

    const keepsBoxText = (change: { from: DialogOperation; to: DialogOperation }) =>
        readBoxAlike(change.from, change.to, sourcePaths.length)

    function changeOperation(next: string) {
        const nextMode = next as DialogOperation
        // Its field goes with Copy, and the keyboard mustn't go with it.
        if (document.activeElement?.closest('.copy-filter')) pathInputRef?.focus()
        // Copy and Move read the box alike, so what's typed in it (and selected) stays.
        if (keepsBoxText({ from: activeMode, to: nextMode })) {
            activeMode = nextMode
            return
        }
        const volumeId = targetVolumeId
        const nextPath = editedPathAfterOperationChange({
            operationType: activeMode, nextOperationType: nextMode, editedPath: folderTarget?.path ?? editedPath, targetParent: namedTarget?.parent,
            volumePath: volumes.find((v) => v.id === volumeId)?.path ?? '/', sourcePaths, sourceFolderPath,
            compressFormat: compress.format,
        })
        selectedVolumeId = volumeId
        activeMode = nextMode
        fillBox(nextPath, volumeId)
        // Leaving Compress drops the move choice and the password section with its secret:
        // neither lingers behind a Copy or Move it doesn't apply to.
        if (nextMode !== 'compress') compress.leaveCompress()
    }

    const operationIsLocked = (): boolean => confirmed || confirmsUnderWay > 0
    const operationKeys = createOperationKeys({
        queued: queuedOperations,
        moveOnly: isRenameMode,
        offersExtract: extractable !== undefined,
        getActive: () => activeMode,
        keepsText: keepsBoxText,
        changeOperation,
        getInput: () => pathInputRef,
        getLastNameIs: () => {
            if (activeOperationType === 'compress') return 'file'
            if (isExtract || sourcePaths.length > 1) return 'targetFolder'
            return folderCount > 0 ? 'directory' : 'file'
        },
        isLocked: operationIsLocked,
    })
    onMount(() => operationKeys.claimMenus())

    const compressPasswordBlocksConfirm = $derived(activeOperationType === 'compress' && compress.blocksConfirm)
    function changeCompressFormat(next: string) {
        const format = COMPRESS_FORMATS.find((candidate) => candidate === next)
        // A confirm on its way already owns the destination: its suffix can't change under it.
        if (!format || format === compress.format || confirmPending) return
        compress.rememberFormat(format)
        // Cmdr's own name starts over without its number: `w.7z` may be free where `w.zip` isn't.
        if (suggestedName.plain !== null) fillBox(withArchiveExtension(suggestedName.plain, format), targetVolumeId)
        else box.set(withArchiveExtension(editedPath, format))
    }
    // A typed `.7z` / `.zip` ending flips the toggle, so the box and the control never disagree.
    $effect(() => {
        const typed = activeOperationType === 'compress' ? compressFormatFromPath(editedPath) : null
        if (typed !== null && typed !== untrack(() => compress.format)) compress.rememberFormat(typed)
    })

    // Deep scan-preview orchestration (Size bar + file/dir tallies). The factory
    // owns the scan listeners, the start/cancel lifecycle, and the Copy/Move
    // toggle effect that (re)starts or cancels the preview around a same-volume
    // move. Created synchronously here (component init) so its internal `$effect`
    // lands in the effect-tracking context (L3).
    const scan = createTransferScanState({
        getSourcePaths: () => sourcePaths,
        getSourceVolumeId: () => sourceVolumeId,
        // Nothing is counted for an extract: its files are inside the archives.
        getIsSameVolumeMove: () => isSameVolumeMove || isExtract,
        getConfirmed: () => confirmed,
        getDestroyed: () => destroyed,
        getScanPurpose: () => (activeOperationType === 'compress' ? 'compress' : 'transfer'),
        getOsJunkFiles: () => (isRenameMode ? 'include' : osJunkFilesFor(skipOsJunkFiles)),
        getOnlyFiles: () => copyFilter.applied,
    })

    // Cheap top-level conflict check (one dest listing). Runs in parallel with the
    // deep scan and stays decoupled from it, so a same-volume move can cancel the
    // deep preview while still surfacing merges + the file-policy radios.
    const conflicts = createTransferConflictCheck({
        getDestinationName: () => namedTarget?.name,
        getSourceIsDirectory: () => folderCount === 1 && fileCount === 0,
        getSelectedVolumeId: () => targetVolumeId,
        getSourcePaths: () => sourcePaths,
        getEditedPath: () => targetPath,
        getSourceVolumeId: () => sourceVolumeId,
        getOnlyFiles: () => copyFilter.latest,
        getDestroyed: () => destroyed,
        log,
    })

    // Which archives there are, where they land, and what a look inside each one found.
    const extract = createExtractMode({
        rows: extractable,
        getActive: () => isExtract,
        getSourceVolumeId: () => sourceVolumeId,
        getTargetPath: () => targetPath,
        getTargetVolumeId: () => targetVolumeId,
        getDestroyed: () => destroyed,
        log,
    })
    const nothingToExtract = $derived(isExtract && extract.blocksConfirm)
    /** The filter leaves out every file. Only a finished walk with what the field says NOW can tell. */
    const nothingMatches = $derived(
        copyFilter.latest !== null &&
            sameNameFilter(copyFilter.latest, scan.walkedOnlyFiles ?? undefined) &&
            scan.scanComplete &&
            scan.filesFound === 0 &&
            scan.leftOutByFilter > 0,
    )
    /** Several archives always run in the background (`extract-starts.ts`): no "Show progress" to offer there. */
    const mainStartsInBackground = $derived(backgroundByDefault && !(isExtract && (extractable?.archives.length ?? 0) > 1))
    /** The modes with no list of names to check: compress makes ONE new file (the dest-exists affordance
     *  answers), a rename's new name was checked, and only the archives know what an extract lands. */
    const skipsConflictCheck = $derived(isRenameMode || isExtract || activeOperationType === 'compress')

    // Local aliases over the factory getters so the markup reads the same names
    // it always has. Each tracks the factory's reactive `$state`, so the template
    // updates exactly as before.
    const bytesFound = $derived(scan.bytesFound)
    const dedupBytesFound = $derived(scan.dedupBytesFound)
    /** Files the scan can't size (a single `.gz`): `bytesFound` is then only a floor. */
    const unknownLengthFiles = $derived(scan.unknownLengthFiles)
    const filesFound = $derived(scan.filesFound)
    const dirsFound = $derived(scan.dirsFound)
    const isScanning = $derived(scan.isScanning)
    const scanComplete = $derived(scan.scanComplete)
    const totalConflictCount = $derived(conflicts.totalConflictCount)
    const mergeFolderCount = $derived(conflicts.mergeFolderCount)
    // A single item about to take an existing folder's name almost always means
    // a pasted folder path meant "into it". Its own name there is a plain merge.
    const sourceName = $derived(getFolderName(sourcePaths[0] ?? ''))
    const namedFolderHint = $derived(
        conflicts.namedTargetIsFolder && namedTarget !== null && namedTarget.name !== sourceName
            ? { target: namedTarget.name, name: sourceName }
            : null,
    )
    const hasTypeMismatchConflict = $derived(conflicts.hasTypeMismatchConflict)
    const isCheckingConflicts = $derived(conflicts.isCheckingConflicts)
    /** The policy radios are on screen: the check answered and found a clash or a merge. An extract
     *  offers them when it lands loose; in folders of their own, nothing can clash. */
    const conflictChoiceVisible = $derived(
        isExtract ? !extract.ownFolder : !isCheckingConflicts && !conflicts.conflictCheckUnknown && (totalConflictCount > 0 || mergeFolderCount > 0),
    )
    /** What a confirm sends right now: a remembered policy nobody can see yet asks instead. */
    const dispatchPolicy = $derived(
        isExtract && !conflictChoiceVisible ? 'stop' : dispatchedConflictPolicy({
            policy: conflictPolicy,
            source: conflictPolicySource,
            choiceVisible: conflictChoiceVisible,
        }),
    )
    /** Set while the radios sit on a remembered or preset policy that overwrites: the note under them says so. */
    const rememberedOverwriteReach = $derived(
        overwriteNoteReach({ policy: conflictPolicy, source: conflictPolicySource }),
    )

    /** A filter takes only some of the picked files, so the title counts nothing then: the tallies do. */
    const titleCounts = $derived(copyFilter.applied !== null && fileCount > 0 ? [0, 0] : [fileCount, folderCount])
    const dialogTitle = $derived(setupTitle(activeMode, titleCounts[0], titleCounts[1], extract.archiveCount))
    const showHardlinkNote = $derived(
        shouldShowHardlinkNote({
            operationType: activeOperationType,
            scanComplete,
            writeBytes: bytesFound,
            dedupBytes: dedupBytesFound,
        }),
    )

    const confirmLabel = $derived(tString(confirmLabelKey(activeMode)))
    // A same-volume move that renames in one call never scans, so it never asks.
    // The overwrites the policy makes are priced from the conflict check's
    // clashes, once it has answered (rename mode's new name is never taken).
    const costClashes = $derived(
        conflicts.conflictCheckComplete && !isRenameMode
            ? { resolution: dispatchPolicy, clashes: conflicts.fileClashes }
            : null,
    )
    const costRequest = $derived(
        costRequestFor({
            operation: activeOperationType,
            scanComplete,
            previewId: scan.previewId,
            sourceVolumeId,
            destinationVolumeId: targetVolumeId,
            clashes: costClashes,
        }),
    )

    /** Counting state for the tallies element, exposed as `data-scan-state` so
     *  E2E tests can wait race-free for the scan to settle before asserting the
     *  counter line (no new wire event — this is the existing `scanComplete` /
     *  `isSameVolumeMove` state surfaced to the DOM):
     *   - `done`     → the deep scan finished; the tallies are final.
     *   - `skipped`  → no deep scan runs (the move renames in place, zero bytes), so
     *                  the tallies are the selection's own top-level counts, and no size shows.
     *   - `counting` → a scan is in flight (or about to start on mount).
     *   - `unavailable` → the scan stopped without an answer; the tallies are a
     *                  floor, and the notice under them says so. Also a preview
     *                  that refused to start (the source isn't connected).
     *  `done` wins over `skipped`: a same-volume COPY still scans and completes. */
    const scanState = $derived<'counting' | 'done' | 'skipped' | 'unavailable'>(
        scanComplete ? 'done' : scan.scanFailure || scan.sourceRefusal ? 'unavailable' : isSameVolumeMove ? 'skipped' : 'counting',
    )
    // A rename walks nothing, so the file and folder tallies are what the person selected (the
    // pane's top-level counts); the size cell hides, since nothing measured one.
    const shownFiles = $derived(scanState === 'skipped' ? fileCount : filesFound)
    const shownDirs = $derived(scanState === 'skipped' ? folderCount : dirsFound)
    /** Nothing counts items nobody told apart (`alwaysAsk`) where the move walks nothing: "0 files" would be untrue. */
    const hasTallies = $derived(scanState !== 'skipped' || fileCount + folderCount > 0)

    /** Settle state of the top-level conflict check, exposed as `data-conflict-state`
     *  on the dialog body. The conflicts section renders NOTHING when the check comes
     *  back clean, so "did the check finish?" has no element to poll for; a test that
     *  waits for `.conflict-policy` can only ever observe the conflict outcome and
     *  would have to guess at the clean one. This marker makes both observable:
     *   - `checking` → the dest listing is in flight (or about to start on mount).
     *   - `done`     → the check settled; the conflicts section below is final.
     *   - `skipped`  → this mode has no list of names to check (`skipsConflictCheck`).
     *   - `unknown`  → the check couldn't run, so nothing is known about the
     *                  destination. ⚠️ Never folded into `done`: an empty conflict
     *                  list from a check that never ran reads as "all clear".
     *  The body carries it because it's the only element present in every state. */
    const conflictState = $derived<'checking' | 'done' | 'skipped' | 'unknown'>(
        conflicts.conflictCheckComplete
            ? 'done'
            : conflicts.conflictCheckUnknown
              ? 'unknown'
              : skipsConflictCheck
                ? 'skipped'
                : 'checking',
    )

    const pathError = $derived.by(() => {
        if (isRenameMode) return renamePathError()
        // No target: a server with no share (`\\nas` on Windows) says so; anything else lacks a name.
        if (singleTransfer && !namedTarget) return validateShareNamed(editedPath).message || validateNotEmpty('').message
        const structural = validateDirectoryPath(
            namedTarget ? joinPath(namedTarget.parent, namedTarget.name) : editedPath,
            destNameRules.limits,
        )
        if (structural.severity === 'error') return structural.message
        // `fullPath` is already rooted; `anchorOnVolume` passes a path on the volume through.
        return getPathValidationError(
            isExtract ? extract.archivePaths : sourcePaths,
            namedTarget?.fullPath ?? targetPath,
            activeMode,
            {
                sourceVolumePath: volumes.find((v) => v.id === sourceVolumeId)?.path ?? '/',
                destinationVolumePath: selectedVolume?.path ?? '/',
            },
            !!namedTarget,
        )
    })

    /** Rename mode validates the folder's shape and the NEW NAME as a name.
     *  `getPathValidationError` would call the source's own folder "already there". */
    function renamePathError(): string | null {
        const structural = validateDirectoryPath(renameTarget.folder, destNameRules.limits)
        if (structural.severity === 'error') return structural.message
        const isDir = folderCount > 0
        // The destination's rules (`getNameRules`); until they answer, POSIX's. A name the
        // destination refuses anyway asks per item at landing (`refused_name.rs`).
        const result = validateName(renameTarget.leaf.trim(), isDir, destNameRules.current)
        return result.severity === 'error' ? result.message : null
    }

    /** The one name this dialog names (rename mode's new name, a single item's leaf), when
     *  the destination takes it but won't keep it portable. Never blocks Confirm. */
    const leafPortabilityWarning = $derived.by<string | null>(() => {
        // Rename mode's new name, a compress's zip, or a single item's leaf.
        const leaf =
            isRenameMode || activeOperationType === 'compress' ? renameTarget.leaf.trim() : namedTarget?.name
        if (!leaf) return null
        const result = validateName(leaf, activeOperationType !== 'compress' && folderCount > 0, destNameRules.current)
        return result.severity === 'warning' ? result.message : null
    })

    /** The transfer changes a signed app or code package (`.jar`, `.apk`, …): it copies or moves
     *  into one, or a move takes items out of one. Either edit leaves it unsigned. Never blocks Confirm. */
    const changesSignedPackage = $derived(
        (activeOperationType === 'copy' || activeOperationType === 'move') &&
            (isInsideSignedPackage(targetPath) ||
                (activeOperationType === 'move' && isInsideSignedPackage(sourceFolderPath))),
    )

    // What the destination's drive can't store of the scanned items, said before anything is
    // copied or moved. Never blocks Confirm.
    const leftBehindStreams = createTransferLeftBehindStreams({
        getFinishedPreviewId: () =>
            scan.scanComplete && !isRenameMode && !isExtract && activeOperationType !== 'compress' ? scan.previewId : null,
        getVolumeId: () => targetVolumeId,
        getPath: () => targetPath,
        getDestroyed: () => destroyed,
    })

    /** The scan's names Windows won't read as typed at this destination, said before anything
     *  is copied (`transfer-name-portability.ts`). Never blocks Confirm. */
    const namePortability = $derived(
        isRenameMode || isExtract ? null : namePortabilitySummary(scan.namePortability, destNameRules.current),
    )

    // Destination-existence check (debounced, async) behind the yellow "will be
    // created" warning. Created synchronously here (component init) so its internal
    // `$effect` lands in the effect-tracking context, matching the scan/conflict
    // factories above.
    // Rename mode asks about the FOLDER the source lands in, not the new name.
    const destExists = createTransferDestExistsCheck({
        getEditedPath: () => targetPath,
        getSelectedVolumeId: () => targetVolumeId,
        getDestroyed: () => destroyed,
        log,
    })

    // The destination folder takes no writes, said before confirm (red, beneath the
    // path box, after a structural error). Confirm is disabled while it shows, the
    // same way a path error disables it, with the notice as the reason: the transfer
    // asks the same question before it writes and refuses anyway, so an enabled button
    // only led to that refusal in an extra dialog. A notice gone stale (the folder
    // became writable while the dialog was open) clears on the next edit of the path.
    // MCP `dialog_confirm` skips the button and meets the backend's typed refusal instead.
    const REFUSAL_KEY = {
        readOnlyFilesystem: 'fileOperations.transferDialog.destinationReadOnly',
        noPermission: 'fileOperations.transferDialog.destinationNoPermission',
        unexplained: 'fileOperations.transferDialog.destinationNotWritable',
    } as const
    const targetRefusal = $derived(pathError || !destExists.refusal ? null : tString(REFUSAL_KEY[destExists.refusal]))

    /** Synchronize folders on the same two folders, for a copy that merges (`transfer-sync-offer.ts`).
     *  Never for files another app handed over, whose folder goes away with the drop. */
    const syncOffer = $derived(
        pathError || targetRefusal || isRenameMode || sourceDisplay !== undefined
            ? null
            : syncOfferFor({
                  mode: activeMode,
                  mergeFolderCount,
                  isWholeFolder,
                  sourcePaths,
                  sourceFolderPath,
                  sourceVolumeId,
                  target: namedTarget
                      ? { volumeId: namedTarget.volumeId, path: namedTarget.fullPath }
                      : folderTarget,
                  volumes,
                  homePath: userHomePath,
                  includeHidden: getShowHiddenFiles(),
                  onlyFiles: copyFilter.latest,
              }),
    )

    /** The line about extra data the destination can't store, as it's on screen. */
    const streamsLine = $derived(pathError || targetRefusal ? null : leftBehindStreams.warning)
    /** What the person was told a move loses. A copy's line says nothing about losing anything. */
    const toldOfLoss = createNoticedLine(() => (activeOperationType === 'move' ? streamsLine : null))

    // Inline path warning beneath the box (red path error always wins). Copy/move:
    // "folder will be created" (backend auto-creates via `create_directory_all`),
    // unless the folder takes no writes, where that would be a promise the transfer
    // can't keep. Compress targets a new zip FILE, so the inverse — replacing an
    // existing file.
    const targetWarning = $derived.by<string | null>(() => {
        if (pathError || targetRefusal) return null
        if (activeOperationType === 'compress')
            return destExists.targetExists ? tString('fileOperations.transferDialog.targetWillBeOverwritten') : null
        if (!destExists.targetMissing) return null
        if (isExtract) return tString('fileOperations.extract.targetWillBeCreated')
        return tString(
            activeOperationType === 'copy'
                ? 'fileOperations.transferDialog.targetWillBeCreatedCopy'
                : 'fileOperations.transferDialog.targetWillBeCreatedMove',
        )
    })

    // The path starts with the place's own root folder (`/srv/data/photos` on a
    // place rooted at `/srv/data`), so it can be read two ways (#164). The transfer
    // goes where the box says; this names that and offers the other reading, and
    // nothing rewrites the box unless the button is pressed. Outranks "will be
    // created", which is usually true of the doubled folder too.
    const rootEcho = $derived(pathError || targetRefusal ? null : destExists.rootEcho)

    function useStrippedPath() {
        if (rootEcho && suggestedName.plain !== null)
            fillBox(joinPathLeaf(splitPathLeaf(rootEcho.stripped).folder, splitPathLeaf(suggestedName.plain).leaf), targetVolumeId)
        else if (rootEcho) box.set(namedTarget ? joinPathLeaf(rootEcho.stripped, namedTarget.name) : rootEcho.stripped)
        pathInputRef?.focus()
    }

    // Free-space text is intentionally uncolored: red GB would falsely signal "low space".
    const spaceInfoText = $derived(
        formatSpaceInfo(volumeSpace, formatByteSize),
    )

    // The figure is the destination folder's disk, which below a mount inside the volume isn't
    // the root's (#1392, `spaceFolderOf`). Re-read as the box changes, debounced, latest wins.
    const targetVolumeRoot = $derived(actualVolumes.find((v) => v.id === targetVolumeId)?.path)
    const spaceFolder = $derived(
        targetVolumeRoot === undefined
            ? undefined
            : spaceFolderOf({ volumeRoot: targetVolumeRoot, target: namedTarget, targetPath }),
    )
    let spaceAsk = 0
    async function loadVolumeSpace(folder: string, root: string, ask: number) {
        let answer = await askForSpace(folder)
        if (answer === null && folder !== root) answer = await askForSpace(root)
        if (ask === spaceAsk) volumeSpace = answer
    }

    /** The space at `folder`, or `null` when nothing says: the line then shows nothing. */
    async function askForSpace(folder: string): Promise<SpaceInfo | null> {
        try {
            return (await getVolumeSpace(folder)).data
        } catch (error) {
            log.warn('Asking for the destination’s free space broke down: {error}', { error })
            return null
        }
    }

    $effect(() => {
        const folder = spaceFolder
        const root = targetVolumeRoot
        if (folder === undefined || root === undefined) return
        const ask = ++spaceAsk
        const timer = setTimeout(() => void loadVolumeSpace(folder, root, ask), untrack(() => volumeSpace) === null ? 0 : 250)
        return () => {
            clearTimeout(timer)
        }
    })

    /**
     * Pending conflict check, captured so the mount and the path effect share one.
     *
     * The check runs on mount, in parallel with the (potentially slow) scan
     * preview — it's just one cheap dest listing and doesn't need the recursive
     * byte scan. It's assigned synchronously in `onMount`.
     */
    let conflictCheckPromise: Promise<void> | null = $state(null)

    let checkedTarget = ''
    $effect(() => {
        const key = JSON.stringify([targetVolumeId, targetPath, namedTarget?.name, activeMode, copyFilter.latest])
        if (!isOpen || key === checkedTarget) return
        checkedTarget = key
        conflicts.reset()
        conflictCheckPromise = null
        if (skipsConflictCheck || pathError) return
        const timer = setTimeout(() => {
            conflictCheckPromise ??= conflicts.check()
        }, 300)
        return () => { clearTimeout(timer); }
    })

    onMount(async () => {
        // Opening straight into Compress shouldn't animate: the slide is feedback
        // for a mode SWITCH, not a reveal the user is waiting through on open.
        isOpen = true

        // Resolve the user's home dir, then show a destination that's exactly home
        // as its long absolute form (`/Users/me`) rather than a bare `~`, which
        // reads as a glitch. A `~/sub` path keeps its short form; the backend
        // expands `~` on execution. Done before the scan/conflict check so they
        // run against the absolute path.
        try {
            userHomePath = await getHomeFolder()
        } catch (err) {
            log.warn('Could not resolve home dir for the destination box: {error}', { error: err })
        }
        if (editedPath === '~' && userHomePath) {
            box.set(userHomePath)
        }

        // Focus and select the path input
        await tick()
        // Closed while resolving the home dir (an MCP `dialog_confirm`, or a quick
        // Escape): the props are already gone, so start nothing. The scan start's
        // own reads would throw. `../DETAILS.md` § "A dialog's async start can
        // outlive it".
        if (destroyed) return
        // The keys pressed meanwhile run here too, so the scan and the checks below are the final operation's.
        operationKeys.settle()

        // Volume space is loaded by the $effect watching targetVolumeId

        // Within the local disk, ask whether the move renames in place BEFORE deciding on
        // the scan, so a rename never starts a preview it would cancel. One `stat` per
        // holding folder; a no or a doubt keeps the scan.
        await renameProbe.checkNow()
        // eslint-disable-next-line @typescript-eslint/no-unnecessary-condition -- `onDestroy` sets it during the await
        if (destroyed) return

        // Start the deep scan preview immediately — UNLESS this is a move that renames
        // in place (`isSameVolumeMove`), where the recursive byte scan is pure waste.
        // The scan factory tracks the promise so handleConfirm can await it: this
        // ensures previewId is set before onConfirm fires.
        scan.start()

        // Run the cheap top-level conflict check in parallel with the scan preview
        // (one dest listing, not the recursive byte scan).
        if (!skipsConflictCheck && !pathError) {
            conflictCheckPromise ??= conflicts.check()
        }

        // An Enter or F2 typed while the press waited is the person's confirm: the same road as the
        // key in the dialog, once the destination check has answered, so a folder that takes no writes
        // stops it at the red notice like it would stop that key.
        if (queuedKey) {
            await destExists.whenAnswered()
            // eslint-disable-next-line @typescript-eslint/no-unnecessary-condition -- `onDestroy` sets it during the await; TS keeps the narrowing from the check above
            if (!destroyed) confirmFromUser(pressOfQueuedKey(queuedKey))
            confirmsUnderWay--
        }
    })

    onDestroy(() => {
        destroyed = true
        unregisterConfirmer?.()
        destExists.cancel()
        renameProbe.cancel()
        conflicts.cancel()
        extract.cancel()
        copyFilter.cancel()
        // Free the scan preview unless the confirm dispatched (then the
        // TransferProgressDialog / the started op takes over the same scan and
        // consumes the cached result). We call this regardless of `isScanning`:
        // `cancelScanPreview` also evicts the cached `CachedScanResult`, so a
        // dialog dismissed AFTER the scan completed doesn't leak the cache until
        // quit. A confirm still pending when the dialog goes sees `destroyed` and
        // dispatches nothing, so its preview is ours to free too.
        if (!dispatched) {
            scan.freeAndCleanup()
        } else {
            // Dispatched: the progress dialog consumes the scan, so only drop our
            // listeners without cancelling the (still-needed) preview.
            scan.cleanup()
        }
    })

    /** The policy this confirm sends, saving the default "Remember this choice" asks for on the way. */
    function commitConflictPolicy(): ConflictResolution {
        rememberConflictPolicy({
            policy: conflictPolicy,
            source: conflictPolicySource,
            remember: rememberConflictChoice,
            choiceVisible: conflictChoiceVisible,
            operationType: activeOperationType,
        })
        return dispatchPolicy
    }

    /** Resolves `true` once the press reached `onConfirm`, `false` when a guard
     *  stopped it (an MCP `dialog_confirm` answers the agent from that).
     *  `warnedBy`: the `streamsLine` of a move the PERSON confirmed under it. Without one, the
     *  move keeps every original that would lose something. */
    async function handleConfirm(options: ConfirmOptions = {}, warnedBy: typeof streamsLine = null): Promise<boolean> {
        operationKeys.settle()
        confirmsUnderWay++
        try {
            return await confirmNow(options, warnedBy)
        } finally {
            confirmsUnderWay--
        }
    }

    async function confirmNow(
        { startInBackground = false, mcpRequestId: confirmRequestId }: ConfirmOptions,
        warnedBy: typeof streamsLine,
    ): Promise<boolean> {
        // A refused source can't be read, so there's nothing to confirm. A confirm that
        // beats the refusal (MCP `dialog_confirm`) reaches the backend, which refuses it typed.
        // The password gate is here, not only on the buttons, so an MCP `dialog_confirm` can't
        // start a compress the person asked to protect with nothing (or a typo) as the password.
        // The box's text read back to its address by the backend first (`destination-box.svelte.ts`):
        // an Enter right after a keystroke must send what the person meant, ❌ never the shown text.
        // Cmdr's own archive name comes first: a free one may still be on its way.
        // On a slow server that takes seconds, so the button says it's on it.
        if (suggestedName.asking) {
            confirmPending = true
            await suggestedName.whenSettled()
            if (!confirmed) confirmPending = false
        }
        if (!(await box.whenSettled())) return false
        // Asked afresh for the destination being confirmed: a debounced answer may still
        // be for the path before the last edit. A no-op (no round trip) off the local disk.
        await renameProbe.checkNow()
        if (backedOut() || pathError || scan.sourceRefusal || confirmed || compressPasswordBlocksConfirm) return false
        // Known by now to hold nothing: an MCP `dialog_confirm` starts it no more than the button does.
        if (nothingToExtract) return false
        // What the filter field says now, however fresh, is what goes: the preview handed over must have
        // walked with it, so one that didn't starts over before `scanStarted` is awaited below.
        copyFilter.settle()
        scan.followOnlyFiles()
        if (nothingMatches) return false
        const onlyFiles = copyFilter.latest
        // Taken NOW: a field edited while the confirm awaits the scan must never unprotect an archive.
        const compressFields = compress.forConfirm(activeOperationType === 'compress')
        confirmed = true
        confirmPending = true
        // A move that renames in place: dispatch IMMEDIATELY. No deep scan ran (the
        // backend renames, zero bytes), so there's nothing to wait for and no cached
        // preview to consume. Pass `previewId = null`, which the backend reads as "no
        // preview" rather than a miss. Should the move cross filesystems after all (a
        // source that is itself a mount point), its engine walks for itself. An extract never scans
        // either: what it lands is inside the archives, and it waits for no look at them.
        if (isSameVolumeMove || isExtract) {
            scan.cancelPreview()
            dispatched = true
            confirmTransfer({ previewId: null, startInBackground, confirmRequestId, compressFields, onlyFiles: null, warnedBy: null })
            return true
        }
        // Wait for `startScanPreview` so `previewId` is non-null on a fast
        // confirm (MCP, Playwright, rapid Enter). Dropping this is a three-part
        // failure, not a missing id: the operation would dispatch with no
        // preview to claim, fall into the backend's miss case, and re-walk the
        // tree CONCURRENTLY with the preview this dialog already started — the
        // exact contention the wait exists to prevent, and worst on MTP and SMB.
        // The IPC carries every source path, so at 200k files it takes seconds;
        // Cancel, ×, and Escape stay live meanwhile (`handleCancel`), and a
        // confirm that wakes to `cancelled` (or a closed dialog) dispatches
        // nothing. The preview id is the dialog's own, so that Cancel frees it
        // even before the backend has it (`transfer-scan-state.svelte.ts`).
        // The conflict check does NOT gate a confirm: it's a dest listing that can
        // take minutes on a big remote dir. Nobody reaches `skip` while it's running
        // (the radios only render once it's done, and a remembered or preset one
        // waits for them), and `pre_known_conflicts` is only a bulk-skip optimization
        // the backend reads under that one policy, so an MCP `dialog_confirm` naming
        // `skip_all` early costs a little time, never safety.
        await scan.scanStarted
        // ❌ Never dispatch past this line after a cancel: the preview is freed and the person said no.
        if (backedOut()) return false
        dispatched = true
        confirmTransfer({ previewId: scan.previewId, startInBackground, confirmRequestId, compressFields, onlyFiles, warnedBy })
        return true
    }

    function confirmTransfer({
        previewId,
        startInBackground,
        confirmRequestId,
        compressFields,
        onlyFiles,
        warnedBy,
    }: {
        previewId: string | null
        startInBackground: boolean
        confirmRequestId: string | undefined
        /** The password (and 7z filename choice) as the gate saw them; empty for an unprotected compress or any other op. */
        compressFields: ReturnType<CompressOptions['forConfirm']>
        /** The filter as the gate saw it, `null` for every file. */
        onlyFiles: typeof copyFilter.latest
        /** `handleConfirm`'s. */
        warnedBy: typeof streamsLine
    }) {
        onConfirm({
            destination: targetPath,
            destinationName: namedTarget?.name,
            volumeId: targetVolumeId,
            previewId,
            conflictResolution: commitConflictPolicy(),
            operationType: activeOperationType,
            preKnownConflicts: isExtract ? [] : conflicts.conflictNames,
            ...(isExtract ? { extract: extract.forConfirm() } : {}),
            // Rename mode shows no toggle: a rename leaves nothing out, whatever the default.
            osJunkFiles: isRenameMode ? 'include' : osJunkFilesFor(skipOsJunkFiles),
            // Even into a zip the box was pointed at meanwhile: the backend refuses that start, where
            // dropping the filter here would pack every file.
            ...(onlyFiles ? { onlyFiles } : {}),
            ...compressFields,
            // Only while it's still the same warning: the box may have settled on another drive.
            ...(activeOperationType === 'move' && warnedBy !== null && warnedBy === streamsLine
                ? { warnedOfLostStreams: true }
                : {}),
            ...(isRenameMode ? { newName: renameTarget.leaf } : {}),
            ...(activeOperationType === 'move' &&
            isRenameInPlace({ target: namedTarget, sourcePath: sourcePaths[0], sourceVolumeId })
                ? { renameInPlace: true }
                : {}),
            // F2 / Background: the one difference from Enter.
            ...(startInBackground ? { startInBackground: true } : {}),
            ...(confirmRequestId !== undefined ? { mcpRequestId: confirmRequestId } : {}),
        })
    }

    // An MCP `dialog_confirm` is the Confirm button, under a policy the caller named
    // or else the one on show: same path, same box contents, same preview. Registered during init, so a
    // confirm that lands while the mount is still resolving the home dir finds it.
    // Asking for the background presses the Background button instead. The
    // agent's round-trip id rides the payload, so the start answers it with the
    // operation's id; a press a guard stopped says so here.
    const unregisterConfirmer = registerConfirmer?.(async (policy, options) => {
        if (policy !== undefined) {
            conflictPolicy = policy
            conflictPolicySource = 'explicit'
        }
        return (await handleConfirm(options)) ? 'pressed' : 'notStarted'
    })

    /**
     * Cancel, ×, and Escape. Live even while a confirm waits for the scan's start (#1950): it
     * marks the dialog `cancelled`, so the pending confirm dispatches nothing, then frees the
     * preview and closes. Only once `onConfirm` ran does it do nothing: the operation owns the
     * preview then, and freeing it would pull the scan from under it.
     */
    function handleCancel() {
        if (dispatched || cancelled) return
        cancelled = true
        confirmPending = false
        // Free the scan preview (cancels an in-flight scan and evicts any cached
        // result). Regardless of `isScanning`, so a dismiss after the scan
        // completed doesn't leak the cache.
        scan.freeAndCleanup()
        onCancel()
    }

    /** Closes this dialog the way Cancel does, then opens Synchronize folders, which starts nothing by itself. */
    async function synchronizeInstead() {
        const request = syncOffer
        if (!request || dispatched || cancelled) return
        handleCancel()
        // Once this dialog is gone, so its focus restore can't land after the next one took focus.
        await tick()
        openSyncDialog(request)
    }

    /**
     * A person's confirm: the button or Enter. Refused while the destination
     * refuses writes, where the button reads disabled. ❌ Not in `handleConfirm`:
     * an MCP confirm goes through that, and it meets the backend's typed refusal.
     */
    function confirmFromUser(press: StartPress = 'main') {
        if (targetRefusal || nothingToExtract || nothingMatches) return
        const startInBackground = (press === 'main') === mainStartsInBackground
        // Taken at the press: a line that shows up while the confirm waits warned nobody.
        void handleConfirm({ startInBackground }, toldOfLoss.current)
    }

    const confirmDisabled = $derived(
        !!pathError || !!targetRefusal || !!scan.sourceRefusal || compressPasswordBlocksConfirm || nothingToExtract || nothingMatches || confirmPending,
    )

    /** With nothing mounting after it, a held Enter's repeats would open the cursor's file. */
    function confirmWithEnter() {
        if (mainStartsInBackground) swallowHeldKeyRepeat('Enter')
        confirmFromUser()
    }

    function handleKeydown(event: KeyboardEvent) {
        if (event.key === 'Enter') {
            // Claimed, so `ModalDialog` doesn't press the default button too.
            event.preventDefault()
            confirmWithEnter()
            return
        }
        // Dialog-scoped F2 = confirm and background, Total Commander's "F2 Queue".
        // `ModalDialog`'s overlay stops every keydown, so F2 never reaches the
        // global `file.rename` while this is open, and is that again once it
        // closes. No binding to leak.
        if (isStartInBackgroundKey(event)) {
            event.preventDefault()
            swallowHeldKeyRepeat(event.key)
            confirmFromUser('other')
            return
        }
        operationKeys.handleKey(event)
    }

    function handleInputKeydown(event: KeyboardEvent) {
        if (event.key === 'Enter') {
            event.preventDefault()
            event.stopPropagation()
            confirmWithEnter()
        }
    }
</script>

<ModalDialog
    titleId="dialog-title"
    onkeydown={handleKeydown}
    dialogId="transfer-confirmation"
    {startedBy}
    opensOnItsOwn={namesItems}
    onclose={handleCancel}
    containerStyle="width: 500px"
    growDownward
    resizable="horizontal"
>
    {#snippet title()}{dialogTitle}{/snippet}

    <div class="dialog-body" data-conflict-state={conflictState}>
        <!-- Copy / Move / Compress, and Extract with an archive picked. `fullWidth` so the segmented control spans the
             same column as the fields below it. Rename mode is a move and nothing
             else, so it shows why instead. -->
        {#if isRenameMode}
            <p class="rename-hint type-caption">{tString('fileOperations.transferDialog.renameByMoveHint')}</p>
        {:else}
            <ToggleGroup
                semantics="toggles"
                value={activeMode}
                options={operationOptions}
                onChange={(next: string) => {
                    if (!operationIsLocked()) changeOperation(next)
                }}
                ariaLabel={tString('fileOperations.transferDialog.operationAria')}
                fullWidth
            />
        {/if}

        <!-- Where the items come from: the full source path, middle-shortened when
             it's too long for the row (the tail carries the meaning). One line and no card:
             the clash choices below have to fit in a small window. -->
        <div class="source-row">
            <h3 class="source-label type-section-label">{tString('fileOperations.transferDialog.sourceGroupTitle')}</h3>
            <!-- The action writes the text and carries the full path in its tooltip. -->
            <div
                class="source-path"
                use:useShortenMiddle={{ text: sourceDisplay ?? sourceFolderPath, preferBreakAt: sourceDisplay ? ' ' : '/' }}
            ></div>
        </div>
        {#if namesItems}
            <TransferSourceNames {sourcePaths} {sourceFolderPath} />
        {/if}

        <!-- Where the items go: volume, then the editable path on that volume. -->
        <SectionCard label={tString('fileOperations.transferDialog.targetGroupTitle')}>
            <div class="target-card-body">
                <div class="volume-selector">
                    <div class="volume-select">
                        <Select
                            items={volumeItems}
                            value={targetVolumeId}
                            ariaLabel={tString('fileOperations.transferDialog.destVolumeAria')}
                            disabled={isRenameMode}
                            onChange={(id: string) => {
                                selectedVolumeId = id
                                const root = volumes.find((v) => v.id === id)?.path ?? '/'
                                fillBox(initialEditedPath(activeMode, root, root, sourcePaths, sourceFolderPath, compress.format), id)
                            }}
                        />
                    </div>
                    {#if volumeSpace}
                        <span class="space-info type-hint">{spaceInfoText}</span>
                    {/if}
                </div>

                {#if selectedVolume?.connectionState === 'os_mount'}
                    <p class="smb-native-note">
                        {tString('fileOperations.transferDialog.smbNativeNote')}
                    </p>
                {/if}

                <div class="path-input-group">
                    <TextInput
                        bind:inputElement={pathInputRef}
                        bind:value={box.text}
                        invalid={!!pathError || !!targetRefusal}
                        warning={!!rootEcho || !!targetWarning}
                        ariaLabel={tString('fileOperations.transferDialog.destPathAria')}
                        aria-describedby={pathError
                            ? 'transfer-path-error'
                            : targetRefusal
                              ? 'transfer-path-refusal'
                              : rootEcho
                                ? 'transfer-path-root-echo'
                                : targetWarning
                                  ? 'transfer-path-warning'
                                  : undefined}
                        spellcheck={false}
                        autocomplete="off"
                        onkeydown={handleInputKeydown}
                    />
                    {#if pathError}
                        <p id="transfer-path-error" class="path-error type-small" role="alert">{pathError}</p>
                    {:else if targetRefusal}
                        <p id="transfer-path-refusal" class="path-error type-small" role="alert">{targetRefusal}</p>
                    {:else if rootEcho}
                        <div class="path-warning root-echo type-small">
                            <p id="transfer-path-root-echo">
                                {tString('fileOperations.transferDialog.rootEchoWarning', {
                                    rootFolder: rootEcho.rootFolder,
                                    resolvedPath: rootEcho.resolved,
                                    strippedPath: rootEcho.stripped,
                                })}
                            </p>
                            <Button variant="secondary" size="mini" onclick={useStrippedPath}>
                                {tString('fileOperations.transferDialog.rootEchoUseStripped')}
                            </Button>
                        </div>
                    {:else if targetWarning}
                        <p id="transfer-path-warning" class="path-warning type-small">{targetWarning}</p>
                    {/if}
                    <!-- Names the destination takes but Windows won't read as typed: said before
                         any byte moves, and never blocking Confirm. -->
                    {#if !pathError && !targetRefusal && leafPortabilityWarning}
                        <p class="path-warning type-small" role="status" data-name-portability="leaf">{leafPortabilityWarning}</p>
                    {/if}
                    {#if !pathError && !targetRefusal && changesSignedPackage}
                        <p class="path-warning type-small" role="status" data-signed-package>
                            {tString('fileOperations.archive.signedPackageWarning')}
                        </p>
                    {/if}
                    {#if !pathError && !targetRefusal && namePortability}
                        <p class="path-warning type-small" role="status" data-name-portability="scan">
                            {tString('fileOperations.transferDialog.namePortability', {
                                count: namePortability.count,
                                countText: formatInteger(namePortability.count),
                                alsoLinux: namePortability.alsoLinux ? 'yes' : 'no',
                                example: namePortability.example,
                            })}
                        </p>
                    {/if}
                    {#if streamsLine}
                        <p class="path-warning type-small" role="status" data-left-behind-streams>
                            {tString('fileOperations.transferDialog.streamsLeftBehind', {
                                verb: activeOperationType,
                                example: streamsLine.example,
                            })}
                        </p>
                    {/if}
                </div>

                <!-- What this one transfer leaves out (#314). The link opens the setting
                     the toggle started from; flipping the toggle never changes it. A
                     rename leaves nothing out, so rename mode has no toggle. Compress adds
                     "Move into the archive" under it, in the same tight rhythm; Extract puts
                     its own-folder choice first, since that one decides where things land. Copy
                     ends with "Only some files…" (#707). -->
                {#if !isRenameMode}
                    <div class="what-happens">
                        {#if isExtract}
                            <div transition:slide={{ duration: isOpen ? revealMs : 0 }}>
                                <ExtractLandingToggle {extract} locked={confirmPending} />
                            </div>
                        {/if}
                        <div class="os-junk-row type-small">
                            <Checkbox
                                checked={skipOsJunkFiles}
                                onCheckedChange={(checked: boolean) => {
                                    skipOsJunkFiles = checked
                                    osJunkToggleTouched = true
                                }}
                            >
                                {tString('fileOperations.transferDialog.osJunkFiles.toggle')}
                            </Checkbox>
                            <LinkButton onclick={() => void openOsJunkFilesSetting()}>
                                {tString(osJunkLinkKey(osJunkPolicy))}
                            </LinkButton>
                        </div>
                        {#if activeOperationType === 'compress' && paneLetsItemsGo(sourceVolumeId, sourceFolderPath, volumes)}
                            <div transition:slide={{ duration: isOpen ? revealMs : 0 }}>
                                <CompressMoveToggle
                                    {compress}
                                    locked={confirmPending}
                                    originalsGoToTrash={getSetting('fileOperations.useTrash') && paneOffersTrash(sourceVolumeId, sourceFolderPath, volumes)}
                                />
                            </div>
                        {/if}
                        {#if copyFilter.applies}
                            <CopyFilterSection
                                filter={copyFilter}
                                locked={confirmPending}
                                {nothingMatches}
                                onkeydown={handleInputKeydown}
                            />
                        {/if}
                    </div>
                {/if}
            </div>
        </SectionCard>

        {#if isExtract}
            <ExtractSection {extract} />
        {:else}
        {#if hasTallies}
            <TransferScanTallies
                {scanState}
                bytes={bytesFound}
                {unknownLengthFiles}
                files={shownFiles}
                folders={shownDirs}
                {isScanning}
                {isCheckingConflicts}
            />
        {/if}
        {#if scan.leftOutByFilter > 0}
            <p class="left-out type-caption" role="status">
                {tString('fileOperations.transferDialog.onlySomeFiles.leftOut', {
                    count: scan.leftOutByFilter,
                    countText: formatInteger(scan.leftOutByFilter),
                })}
            </p>
        {/if}
        {#if isScanning}
            <ScanRateLine
                {filesFound}
                filesPerSecond={scan.filesPerSecond}
                bytesPerSecond={scan.bytesPerSecond}
                fileTotal={scanFileTotal({ indexed: scan.expectedFilesTotal, fileCount, folderCount, onlySome: scan.walkedOnlyFiles !== null })}
            />
        {/if}
        <S3CostLine request={costRequest} />
        {/if}

        <TransferScanNotice
            sourceGone={scan.sourceRefusal !== null}
            failure={isExtract ? null : scan.scanFailure}
            onRetry={() => { scan.retry(); }}
        />

        <!-- Compress mode only (`CompressSection.svelte`). The wrapper owns the side
             inset and gives the mode switch one element to slide, so the dialog's
             height change reads as a reveal. -->
        {#if activeOperationType === 'compress'}
            <div class="compress-extras" transition:slide={{ duration: isOpen ? revealMs : 0 }}>
                <CompressSection
                    {compress}
                    locked={confirmPending}
                    estimate={scan.estimatedBytes}
                    {isScanning}
                    sourceIsLocal={sourceVolumeId === DEFAULT_VOLUME_ID}
                    onFormatChange={changeCompressFormat}
                    onSubmit={confirmWithEnter}
                />
            </div>
        {/if}

        <!-- Hardlink note: copy writes every hardlink as a full file, so the bytes
         written exceed the source's on-disk size. Clarify the gap so the
         headline size doesn't look wrong against Finder's number. Copy-only:
         a same-filesystem move renames in place and writes nothing. -->
        {#if showHardlinkNote && !isExtract}
            <p class="hardlink-note type-caption">
                <Trans key="fileOperations.transferDialog.hardlinkNote" snippets={{ written, ondisk }} />
            </p>
        {/if}

        <TransferConflictsSection
            conflictCheckUnknown={conflicts.conflictCheckUnknown}
            choiceVisible={conflictChoiceVisible}
            {totalConflictCount}
            {mergeFolderCount}
            question={isExtract ? tString('fileOperations.extract.conflictQuestion') : undefined}
            {namedFolderHint}
            {hasTypeMismatchConflict}
            policy={conflictPolicy}
            onPick={(policy: ConflictResolution) => {
                conflictPolicy = policy
                conflictPolicySource = 'picked'
            }}
            remember={rememberConflictChoice}
            onRememberChange={(remember: boolean) => {
                rememberConflictChoice = remember
            }}
            {rememberedOverwriteReach}
            overwriteNoteIsPreset={conflictPolicySource === 'preset'}
            onSynchronize={syncOffer ? () => void synchronizeInstead() : undefined}
        />
    </div>

    {#snippet footer()}
        <!-- Cancel stays live while a confirm is pending: backing out then stops the
             confirm before it dispatches (`handleCancel`). -->
        <Button variant="secondary" onclick={handleCancel}
            >{tString('fileOperations.button.cancel')}</Button
        >
        <!-- A pending confirm disables and grows a spinner beside the SAME label: the
             button has to look busy rather than inviting a second click. The spinner
             is decorative (no `label`, so `aria-hidden`), which keeps the button's
             accessible name exactly `confirmLabel` and needs no new catalog string. -->
        <StartInBackgroundButton
            showsProgress={mainStartsInBackground}
            onclick={() => { confirmFromUser('other'); }}
            disabled={confirmDisabled}
        />
        <Button variant="primary" isDefault onclick={() => { confirmFromUser(); }} disabled={confirmDisabled}>
            <span class="confirm-content">
                {#if confirmPending}
                    <Spinner size="sm" />
                {/if}
                {confirmLabel}
            </span>
        </Button>
    {/snippet}
</ModalDialog>

{#snippet written(children: import('svelte').Snippet)}<Size bytes={bytesFound} />{@render children()}{/snippet}
{#snippet ondisk(children: import('svelte').Snippet)}<Size bytes={dedupBytesFound} />{@render children()}{/snippet}

<style>
    /* Uniform vertical rhythm: every top-level section is a flex-column child, so a
       single `gap` sets equal spacing between all of them. The side inset is
       `ModalDialog`'s. Tight enough that the clash choices fit at the default window size in
       every language (DETAILS § "The clash choices stay in view"). */
    .dialog-body {
        display: flex;
        flex-direction: column;
        gap: var(--spacing-md);
    }

    /* `SectionCard` carries its own bottom margin for stacked use (Settings); here the
       column's `gap` owns every gap, so the cards drop it and can't double up. */
    .dialog-body > :global(.section-card-wrap) {
        margin-bottom: 0;
    }

    /* The label lines up with the "To" card's label below it (`SectionCard`). */
    .source-row {
        display: flex;
        align-items: baseline;
        gap: var(--spacing-sm);
        margin: 0 var(--spacing-md);
    }

    .source-label {
        flex: 0 0 auto;
        margin: 0;
    }

    /* A `0` basis: `useShortenMiddle` measures `clientWidth`, so the element has to be sized
       by the layout rather than by its text. Same `--font-size-md` as the destination path
       box, so the two paths read as a matched pair. */
    .source-path {
        flex: 1 1 0;
        min-width: 0;
        overflow: hidden;
        white-space: nowrap;
    }

    .target-card-body {
        display: flex;
        flex-direction: column;
        gap: var(--spacing-md);
    }

    .volume-selector {
        display: flex;
        align-items: center;
        gap: var(--spacing-md);
    }

    /* Wrapper that bounds the `ui/Select` trigger (its trigger is width: 100%)
       so the dropdown stays content-sized next to the free-space text rather
       than stretching across the whole dialog. */
    .volume-select {
        flex: 0 0 auto;
        min-width: 200px;
    }

    /* Pushed to the far edge of the volume row, so the free-space readout lines up
       with the right edge of the path box below it. */
    .space-info {
        margin-left: auto;
    }

    .path-input-group {
        /* Side inset comes from `.target-group`. */
        min-width: 0;
    }

    .path-error {
        margin: var(--spacing-sm) 0 0;
        color: var(--color-error);
    }

    /* Yellow "folder will be created" warning: the field's own `warning` state
       (see `TextInput`) plus this message line. The error state takes precedence,
       so the two never show at once. `--color-warning-text` is the AA-safe text
       token (the brand `--color-warning` is reserved for borders and fills). */
    .path-warning {
        margin: var(--spacing-sm) 0 0;
        color: var(--color-warning-text);
    }

    /* The two-readings warning: the sentence, then its one button under it. */
    .root-echo {
        display: flex;
        flex-direction: column;
        align-items: flex-start;
        gap: var(--spacing-xs);
    }

    .root-echo p {
        margin: 0;
    }

    /* The junk-files row, then (Compress) "Move into the archive": one tight group. */
    .what-happens {
        display: flex;
        flex-direction: column;
        row-gap: var(--spacing-sm);
    }

    /* The toggle, then its link on the same line, wrapping under it when the dialog is narrow. */
    .os-junk-row {
        display: flex;
        flex-wrap: wrap;
        align-items: center;
        column-gap: var(--spacing-sm);
        row-gap: var(--spacing-xs);
    }

    .smb-native-note {
        margin: 0;
        padding: var(--spacing-xs) var(--spacing-sm);
        font-size: var(--font-size-xs); /* allowed-typography: warning-toned chip: no named style */
        color: var(--color-warning-text);
        background: var(--color-warning-bg);
        border-radius: var(--radius-sm);
    }

    .rename-hint {
        margin: 0;
    }

    /* Under the tallies, at their edge: the rest of the same count. */
    .left-out {
        margin: 0;
        text-align: right;
    }

    .hardlink-note {
        margin: var(--spacing-xs) 0 0;
    }

    /* Keeps the pending spinner on the label's baseline row inside the confirm
       button. `inline-flex` so the button still sizes to its content. */
    .confirm-content {
        display: inline-flex;
        align-items: center;
        gap: var(--spacing-sm);
    }

    /* Compress-only block: stacks its two children with the dialog body's rhythm,
       and gives the mode switch one element to slide. */
    .compress-extras {
        display: flex;
        flex-direction: column;
        gap: var(--spacing-md);
    }
</style>
