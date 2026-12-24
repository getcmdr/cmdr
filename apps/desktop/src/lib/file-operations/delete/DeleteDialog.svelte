<script lang="ts">
    import { onMount, onDestroy } from 'svelte'
    import ModalDialog from '#lib/ui/ModalDialog.svelte'
    import type { ToolInitiator } from '#lib/ui/started-elsewhere-guard.js'
    import Button from '#lib/ui/Button.svelte'
    import Switch from '#lib/ui/Switch.svelte'
    import {
        generateDeleteTitle,
        deletesAsFolder,
        abbreviatePath,
        getSymlinkNotice,
        MAX_VISIBLE_ITEMS,
        deleteItemCount,
        describedByIds,
        type CloudOnlineOnlyExtent,
        type DeleteItems,
        type DeleteSourceItem,
    } from './delete-dialog-utils'
    import { formatNumber } from '#lib/file-explorer/selection/selection-info-utils.js'
    import { getDirSizeDisplayState, LOWER_BOUND_GLYPH } from '#lib/file-explorer/views/full-list-utils.js'
    import Size from '#lib/ui/Size.svelte'
    import Icon from '#lib/ui/Icon.svelte'
    import Spinner from '#lib/ui/Spinner.svelte'
    import { tooltip } from '#lib/tooltip/tooltip.js'
    import { getAppLogger } from '#lib/logging/logger.js'
    import S3CostLine from '../S3CostLine.svelte'
    import ScanRateLine from '../ScanRateLine.svelte'
    import { scanFileTotal } from '../scan-progress'
    import InArchiveLine from './InArchiveLine.svelte'
    import S3VersionsNote from './S3VersionsNote.svelte'
    import { costRequestFor } from '../s3-cost-line'
    import { useShortenMiddle } from '#lib/utils/shorten-middle-action.js'
    import { displayPath } from '#lib/utils/display-path.js'
    import { shownName } from '#lib/path/escape.js'
    import Trans from '#lib/intl/Trans.svelte'
    import { pathParam, t, tString } from '#lib/intl/messages.svelte.js'
    import type { ConfirmOptions, ConfirmOrigin, DeleteConfirmer } from '#lib/file-explorer/pane/dialogs/dialog-props.js'
    import StartInBackgroundButton from '../StartInBackgroundButton.svelte'
    import { createDeleteScanState, type HiddenLinksDoubt } from './delete-scan-state.svelte'
    import { isStartInBackgroundKey, swallowHeldKeyRepeat } from '../start-in-background-key'
    import { connectingMayHelp, hiddenLinksMessage, homeFolderMessage, isSwitchedOff } from '../transfer/transfer-error-messages'
    import { isInsideSignedPackage } from '#lib/file-explorer/pane/volume/archive-paths.js'

    const log = getAppLogger('deleteDialog')

    interface Props {
        /** The first items whole, plus counts over all of them: never every item (#1965). */
        items: DeleteItems
        /** Every path the delete acts on; `items.preview` lines up with its start. */
        sourcePaths: string[]
        sourceFolderPath: string
        isPermanent: boolean
        supportsTrash: boolean
        /** Source is inside a zip: deletes are permanent (no Trash inside an archive). */
        isArchive?: boolean
        /** "Use the trash" is off in Settings: permanent, no way back to the trash, and a banner
         *  says why. Only on a volume that has a trash; `trash-preference.ts` sets it. */
        trashTurnedOff?: boolean
        /** A selected item in a cloud-storage folder is online-only, so the trash was
         *  routed here as a permanent delete rather than downloading it. Swaps the
         *  no-trash banner for one that says so, worded for how much of the selection
         *  is online-only. `null` when none of it is. */
        cloudOnlineOnly?: CloudOnlineOnlyExtent | null
        /** A selected FOLDER sits in a cloud drive, so the scan walk below may still
         *  turn up an online-only file and flip this dialog. Confirm waits for that
         *  answer; see `onlineOnlyAnswer`. */
        cloudFolderMayHoldOnlineOnly?: boolean
        isFromCursor: boolean
        /** Source volume ID. Routes the scan preview through the Volume trait
         *  (`run_volume_scan_preview`) for non-local volumes like MTP, so the
         *  confirmation dialog gets a live climbing tally instead of a silently
         *  failed local-FS walk. */
        sourceVolumeId: string
        /** `origin` names the MCP `dialog_confirm` that pressed it, whose round-trip
         *  the start answers with the operation's id. */
        onConfirm: (previewId: string | null, isPermanent: boolean, origin?: ConfirmOrigin) => void
        /** F2 or the Background button: TRASH with no progress dialog. No mode
         *  rides along, so this can't start a permanent delete; the dialog offers
         *  it only while it would trash. Absent, the dialog offers no background
         *  start at all. */
        onConfirmInBackground?: (previewId: string | null, origin?: ConfirmOrigin) => void
        /** Takes this dialog's own confirm for as long as it's mounted, so an MCP
         *  `dialog_confirm` presses the same button a person does. Returns the
         *  unregister. */
        registerConfirmer?: (confirm: DeleteConfirmer) => () => void
        /** Who to name when this opened by itself under the arming guard (`ModalDialog`). A held Shift
         *  never upgrades such a delete: it can go down before the guard exists, and the trash is the
         *  undo a person gave nobody leave to skip. */
        startedBy?: ToolInitiator
        /** It opened by itself after the person's own work ended: the same guard, naming nobody. A
         *  held Shift never upgrades it either. */
        opensOnItsOwn?: boolean
        /** The archive these items were just packed into, for a dialog Cmdr opened by itself. */
        archiveName?: string
        onCancel: () => void
        /** Turns the share's direct connection on, connects, and opens this dialog again: offered
         *  where Cmdr can't tell the share's links from its folders without it. */
        onConnectDirectly?: (doubt: HiddenLinksDoubt) => void
    }

    const {
        items,
        sourcePaths,
        sourceFolderPath,
        isPermanent: initialIsPermanent,
        supportsTrash,
        isArchive = false,
        trashTurnedOff = false,
        cloudOnlineOnly = null,
        cloudFolderMayHoldOnlineOnly = false,
        isFromCursor,
        sourceVolumeId,
        onConfirm,
        onConfirmInBackground,
        registerConfirmer,
        startedBy,
        opensOnItsOwn = false,
        archiveName,
        onCancel,
        onConnectDirectly,
    }: Props = $props()

    /** Set first thing in `onDestroy`. A plain `let`, read by the scan start, which can outlive the dialog. */
    let destroyed = false

    // The walk behind the tallies, and the online-only answer a cloud folder's
    // walk gives. Freeing the preview stays here: only the dialog knows `confirmed`.
    const scan = createDeleteScanState({
        getSourcePaths: () => sourcePaths,
        getSourceVolumeId: () => sourceVolumeId,
        getDestroyed: () => destroyed,
        getMayHoldHiddenLinks: () => !supportsTrash && !isArchive && items.folderCount > 0,
    })

    /** Settings turned off a trash this volume has: the reason the banner gives. */
    const trashOffInSettings = $derived(trashTurnedOff && (supportsTrash || cloudOnlineOnly !== null))
    /** How much of the selection is online-only, however we learned it. Moot with the trash turned
     *  off: that content only matters because trashing it downloads it. */
    const onlineOnlyExtent = $derived(trashOffInSettings ? null : (cloudOnlineOnly ?? scan.onlineOnlyFoundByWalk))
    /** Online-only content is in play, however we learned it. */
    const routedForOnlineOnly = $derived(onlineOnlyExtent !== null)
    /** The trash is only on the table while nothing evicted is in the selection, and
     *  never once the person turned it off in Settings. */
    const trashAvailable = $derived(supportsTrash && !routedForOnlineOnly && !trashTurnedOff)

    // The switch's own position. Forced to permanent on volumes that don't support trash.
    let switchIsPermanent = $state(initialIsPermanent || !supportsTrash || trashTurnedOff)
    /** True while Shift is down. Held on the window in the CAPTURE phase, so it also catches a
     *  release outside the dialog. See `SHIFT_LISTENER_PHASE`. */
    let shiftHeld = $state(false)
    /** Shift-hold only upgrades a dialog that opened as a trash: on a Shift+F8 dialog the user is
     *  still holding the key that opened it, so honouring the release would demote a delete they
     *  deliberately asked for. Snapshot at open; neither input changes for the dialog's lifetime. */
    const shiftUpgradesToPermanent = !initialIsPermanent && supportsTrash && !startedBy && !opensOnItsOwn
    // Shift only ever upgrades: a hold can't demote a permanent delete back to a trash.
    const isPermanent = $derived(switchIsPermanent || routedForOnlineOnly || (shiftUpgradesToPermanent && shiftHeld))
    /** A permanent delete never starts out of sight: it's the one operation nothing
     *  undoes. So the background start follows the FINAL mode, whatever flipped it
     *  (the switch, a held Shift, online-only content, an archive, a volume with no
     *  trash), and goes the moment it reads "Delete permanently". */
    const canTrashInBackground = $derived(!isPermanent && onConfirmInBackground !== undefined)

    /** The backend won't delete this: it's the person's own home folder, or holds
     *  it. The dialog then says why and offers only Close (`home_folder.rs`). */
    const homeFolderRefusal = $derived(scan.homeFolderRefusal)
    /** Nobody can tell this share's links from its folders (`share_links.rs`). */
    const hiddenLinks = $derived(scan.hiddenLinks)
    const hiddenLinksText = $derived(hiddenLinks ? hiddenLinksMessage(hiddenLinks) : null)
    /** The person's own switch is why: no going on, only connecting. */
    const refusedForHiddenLinks = $derived(hiddenLinks !== null && isSwitchedOff(hiddenLinks.why))
    /** The refusal's words, the same the error dialog shows for a start that skipped this dialog. */
    const refusalText = $derived(
        homeFolderRefusal
            ? homeFolderMessage(homeFolderRefusal.path, homeFolderRefusal.relation, 'delete')
            : refusedForHiddenLinks
              ? hiddenLinksText
              : null,
    )
    /** The way out a refusal or the warning offers. A server too old to say stays too old. */
    const offersConnecting = $derived(
        onConnectDirectly !== undefined && hiddenLinks !== null && connectingMayHelp(hiddenLinks.why),
    )

    const dialogTitle = $derived(generateDeleteTitle(items, isFromCursor, archiveName !== undefined))
    /** The selection's top-level files and real folders, the walk's denominator when no folder is in it. A link to a folder
     *  counts as a file: the walk counts the link, never descends. */
    const selectionCounts = $derived({ fileCount: items.fileCount, folderCount: items.folderCount })
    const abbreviatedPath = $derived(abbreviatePath(sourceFolderPath))
    const symlinkNotice = $derived(getSymlinkNotice(items))

    const visibleItems = $derived(items.preview.slice(0, MAX_VISIBLE_ITEMS))
    const overflowCount = $derived(Math.max(0, deleteItemCount(items) - visibleItems.length))

    const confirmLabel = $derived(
        isPermanent
            ? tString('fileOperations.delete.confirmDelete')
            : tString('fileOperations.delete.confirmMoveToTrash'),
    )
    const confirmVariant = $derived<'primary' | 'danger'>(isPermanent ? 'danger' : 'primary')
    const dialogRole = $derived<'dialog' | 'alertdialog'>(isPermanent && !refusalText ? 'alertdialog' : 'dialog')
    const hiddenLinksWarning = $derived(refusedForHiddenLinks ? null : hiddenLinksText)
    const hasWarningBanner = $derived(isArchive || trashOffInSettings || routedForOnlineOnly || !supportsTrash)
    /** The items sit inside a signed app or code package, which any edit leaves unsigned. */
    const pathCrossesSignedPackage = $derived(isArchive && isInsideSignedPackage(sourceFolderPath))
    const describedBy = $derived(
        describedByIds({
            refusal: refusalText !== null,
            inArchive: archiveName !== undefined,
            warning: hasWarningBanner,
            hiddenLinks: hiddenLinksWarning !== null,
        }),
    )

    // True once a confirm dispatched: the op then consumes the scan, so teardown must NOT free it.
    let confirmed = false
    /** Backed out (Cancel, ×, Escape), maybe mid-confirm: that confirm then deletes NOTHING. */
    let cancelled = false
    /** True while a confirm is waiting on the online-only answer below. Shows the
     *  spinner in the confirm button and swallows a second press. */
    let confirming = $state(false)
    /** The walk answered while a press was in flight and turned this dialog from a
     *  trash into a permanent delete, so the press was handed back. Without the
     *  line this renders, the dialog just sits there and nothing says the press
     *  didn't take. Cleared by the next press. */
    let handedBackForOnlineOnly = $state(false)
    // Priced as a permanent delete only: a trash is unpriced, so it gets no line.
    const costRequest = $derived(
        costRequestFor({
            operation: isPermanent ? 'delete' : 'trash',
            scanComplete: scan.scanComplete,
            previewId: scan.previewId,
            sourceVolumeId,
            destinationVolumeId: null,
        }),
    )

    /** Any key event re-reads the modifier state, so a keyup we never saw (window switch,
     *  a native menu eating it) self-heals on the next keystroke instead of leaving the
     *  dialog stuck on "Delete permanently". */
    function syncShiftState(event: KeyboardEvent) {
        shiftHeld = event.shiftKey
    }

    /** Focus left the window: whatever Shift does now, we won't see it come back up. */
    function releaseShift() {
        shiftHeld = false
    }

    /** Capture, NOT bubble: `ModalDialog`'s overlay calls `stopPropagation()` on every keydown to
     *  shield the file explorer, and focus lives inside that overlay while we're open. A
     *  bubble-phase window listener sits downstream of it, so it would never see the Shift keydown
     *  at all. The capture phase runs on `window` first, before anything can stop the event. */
    const SHIFT_LISTENER_PHASE = true

    function watchShift() {
        window.addEventListener('keydown', syncShiftState, SHIFT_LISTENER_PHASE)
        window.addEventListener('keyup', syncShiftState, SHIFT_LISTENER_PHASE)
        window.addEventListener('blur', releaseShift)
    }

    function unwatchShift() {
        window.removeEventListener('keydown', syncShiftState, SHIFT_LISTENER_PHASE)
        window.removeEventListener('keyup', syncShiftState, SHIFT_LISTENER_PHASE)
        window.removeEventListener('blur', releaseShift)
    }

    function cleanup() {
        scan.cleanup()
        unwatchShift()
    }

    onMount(() => {
        if (shiftUpgradesToPermanent) watchShift()
        scan.start()
    })

    onDestroy(() => {
        destroyed = true
        unregisterConfirmer?.()
        // Nothing may await an answer that can no longer arrive.
        scan.settleOnlineOnlyAnswer()
        // Free the scan preview unless a confirm dispatched (the op consumes it). Regardless of
        // `isScanning`: freeing also evicts the cached result, so a late dismiss doesn't leak it.
        if (!confirmed) scan.freePreview()
        cleanup()
    })

    /** A selected folder in a cloud drive: the walk decides trash or delete, and a press before it
     *  answers must not settle it by luck. `false` stops the confirm: the dialog closed, or the answer
     *  turned "Move to trash" into the delete nothing undoes, so the dialog is handed back, saying so
     *  (it stays open, and silence reads as a dead button). Everywhere else it allows at once. */
    async function onlineOnlyVerdictAllows(mcpRequestId: string | undefined): Promise<boolean> {
        if (!cloudFolderMayHoldOnlineOnly || routedForOnlineOnly) return true
        await scan.awaitOnlineOnlyAnswer(mcpRequestId)
        if (backedOut()) return false
        if (scan.onlineOnlyFoundByWalk === null) return true
        confirming = false
        handedBackForOnlineOnly = true
        return false
    }

    /** Who pressed, and whether they had read that folders here may be links: only a person can
     *  choose to go on, and only over the warning they saw. ❗ Asked at the press, ❌ never after an
     *  await: the warning can come up while a confirm waits, and nobody agreed to that one. */
    function originOf(mcpRequestId: string | undefined): ConfirmOrigin | undefined {
        if (mcpRequestId !== undefined) return { mcpRequestId }
        return hiddenLinks !== null && !refusedForHiddenLinks ? { acceptHiddenLinks: true } : undefined
    }

    /** Resolves `true` once the press reached `onConfirm` / `onConfirmInBackground`,
     *  `false` when a guard stopped it (an MCP `dialog_confirm` answers the agent
     *  from that). */
    async function handleConfirm({ startInBackground = false, mcpRequestId }: ConfirmOptions = {}): Promise<boolean> {
        if (confirming) return false
        if (startInBackground && !canTrashInBackground) return false
        confirming = true
        const origin = originOf(mcpRequestId)
        handedBackForOnlineOnly = false
        log.info('Delete confirmed: isPermanent={isPermanent}, items={count}, inBackground={inBackground}', {
            isPermanent,
            count: deleteItemCount(items),
            inBackground: startInBackground,
        })
        // Seconds on a huge selection (the IPC carries every path); Cancel stays live meanwhile.
        await scan.scanStarted
        // ❌ Never delete past here after a cancel or a close; a refusal has no Delete. An agent's
        // press on hidden links goes through to the start, whose refusal tells it why.
        if (backedOut() || scan.homeFolderRefusal || (refusedForHiddenLinks && mcpRequestId === undefined)) {
            confirming = false
            return false
        }

        if (!(await onlineOnlyVerdictAllows(mcpRequestId))) return false

        if (startInBackground) {
            // Asked again after the awaits: Shift could have gone down meanwhile.
            // A press that meant "trash, out of sight" never becomes a delete.
            if (!onConfirmInBackground || isPermanent) {
                confirming = false
                return false
            }
            confirmed = true
            onConfirmInBackground(scan.previewId, origin)
            return true
        }

        confirmed = true
        onConfirm(scan.previewId, isPermanent, origin)
        return true
    }

    // An MCP `dialog_confirm` is the Confirm button: same preview, same mode.
    // Registered during init, so a confirm that lands while the scan is still
    // starting finds it and waits for the id like a fast Enter does. Asking for
    // the background presses the Background button, under the same trash-only rule.
    // The agent's round-trip id rides along, so the start answers it with the
    // operation's id; a press a guard stopped says so here.
    const unregisterConfirmer = registerConfirmer?.(async (options) => {
        if (options?.startInBackground && !canTrashInBackground) return 'refusedPermanentDelete'
        return (await handleConfirm(options)) ? 'pressed' : 'notStarted'
    })

    const backedOut = (): boolean => cancelled || destroyed // a call: TS can't see an await flip them

    /** Live even while a confirm waits (#1950). Once it dispatched, the op owns the preview. */
    function handleCancel() {
        if (confirmed || cancelled) return
        cancelled = true
        // Frees (cancels the walk, evicts any cached result), regardless of `isScanning`.
        scan.freePreview()
        cleanup()
        onCancel()
    }

    function handleKeydown(event: KeyboardEvent) {
        if (event.key === 'Enter') {
            // A refusal has no Delete to confirm: `ModalDialog` presses its default button.
            if (refusalText) return
            // Claimed, so `ModalDialog` doesn't press the default button too.
            event.preventDefault()
            void handleConfirm()
            return
        }
        // Dialog-scoped F2, like the progress dialog's: `ModalDialog`'s overlay
        // stops every keydown, so F2 never reaches the global `file.rename` while
        // this is open, and is that again once it closes. No binding to leak.
        if (isStartInBackgroundKey(event)) {
            event.preventDefault()
            swallowHeldKeyRepeat(event.key)
            void handleConfirm({ startInBackground: true })
        }
    }

    /** Formats item size for display. Folders show recursive info when available.
     *  Always uses logical (content) sizes (not worth plumbing the display mode setting
     *  through the delete dialog infrastructure for a transient confirmation dialog). */
    function itemSizeBytes(item: DeleteSourceItem): number | null {
        // Group A wire-format: IPC sends `null` for absent fields, not `undefined`.
        if (!deletesAsFolder(item)) return item.size ?? null
        // A folder's size is the drive index's, read the way the listing reads it: nothing counted yet is no size,
        // and a partial count is a `≥` floor (`itemSizeIsLowerBound`), ❌ never a bare number to decide a delete on.
        const state = getDirSizeDisplayState(item.recursiveSize, item.recursiveSizeComplete)
        return state === 'dir' ? null : (item.recursiveSize ?? null)
    }

    function itemSizeIsLowerBound(item: DeleteSourceItem): boolean {
        return deletesAsFolder(item) && getDirSizeDisplayState(item.recursiveSize, item.recursiveSizeComplete) === 'lower-bound'
    }

    function itemFileCountLabel(item: DeleteSourceItem): string {
        if (!deletesAsFolder(item)) return ''
        const fileCount = item.recursiveFileCount
        if (fileCount == null) return ''
        return `${formatNumber(fileCount)} ${tString('fileOperations.delete.scanFile', { count: fileCount })}`
    }
</script>

<ModalDialog
    titleId="delete-dialog-title"
    onkeydown={handleKeydown}
    dialogId="delete-confirmation"
    {startedBy}
    {opensOnItsOwn}
    role={dialogRole}
    onclose={handleCancel}
    ariaDescribedby={describedBy}
    containerStyle="width: 500px"
    resizable="horizontal"
>
    {#snippet title()}{dialogTitle}{/snippet}

    <div class="dialog-body">
        {#if refusalText}
            <!-- The home folder, or a folder holding it: why not, in place of the
                 whole confirm UI. The backend refuses the delete itself too. -->
            <div
                class="refusal"
                role="alert"
                data-test={homeFolderRefusal ? 'delete-home-folder-refusal' : 'delete-hidden-links-refusal'}
            >
                <span class="refusal-icon" aria-hidden="true">
                    <Icon name={homeFolderRefusal ? 'house' : 'link'} size={18} />
                </span>
                <div id="delete-refusal-text" class="refusal-text">
                    {#if refusedForHiddenLinks}<p><strong>{refusalText.title}</strong></p>{/if}
                    <!-- eslint-disable-next-line svelte/no-at-html-tags -- Built by homeFolderMessage or hiddenLinksMessage from the catalog, the path and the share's name escaped; no other input. -->
                    <p>{@html refusalText.message}</p>
                    <!-- eslint-disable-next-line svelte/no-at-html-tags -- Catalog text only. -->
                    <p>{@html refusalText.suggestion}</p>
                </div>
            </div>
        {:else}
        {#if archiveName !== undefined}
            <InArchiveLine {archiveName} count={deleteItemCount(items)} />
        {/if}
        <!-- Warning banner: archive deletes are permanent (no Trash inside a zip);
             a selection holding online-only cloud content says so in its own words,
             since the person pressed Trash and got a delete; so does a trash turned off
             in Settings; other no-trash volumes get the generic banner. -->
        {#if hasWarningBanner}
            <div class="warning-banner" role="alert">
                <span class="warning-icon" aria-hidden="true">
                    <Icon name="triangle-alert" size={18} />
                </span>
                <p id="delete-warning-text" class="type-caption">
                    {#if isArchive}
                        <strong>{tString('fileOperations.delete.archiveWarningStrong')}</strong>
                        {tString('fileOperations.delete.archiveWarningRest')}
                        {#if pathCrossesSignedPackage}
                            {tString('fileOperations.archive.signedPackageWarning')}
                        {/if}
                    {:else if trashOffInSettings}
                        <strong>{tString('fileOperations.delete.trashTurnedOffWarningStrong')}</strong>
                        {tString('fileOperations.delete.trashTurnedOffWarningRest')}
                    {:else if onlineOnlyExtent !== null}
                        <!-- Two whole sentences, not a shared stem plus a fork: they differ
                             mid-paragraph and in which remedies they can offer, and only one
                             of them can say "deselect the online-only files". -->
                        {#if onlineOnlyExtent === 'all'}
                            <Trans key="fileOperations.delete.cloudOnlineOnlyAllWarning" snippets={{ strong }} />
                        {:else}
                            <Trans key="fileOperations.delete.cloudOnlineOnlyMixedWarning" snippets={{ strong }} />
                        {/if}
                    {:else if !supportsTrash}
                        <strong>{tString('fileOperations.delete.noTrashWarningStrong')}</strong>
                        {tString('fileOperations.delete.noTrashWarningRest')}
                    {/if}
                </p>
            </div>
        {/if}
        {#if hiddenLinksWarning}
            <div class="warning-banner" role="alert" data-test="delete-hidden-links-warning">
                <span class="warning-icon" aria-hidden="true">
                    <Icon name="link" size={18} />
                </span>
                <div id="delete-hidden-links-text" class="hidden-links type-caption">
                    <p><strong>{hiddenLinksWarning.title}</strong></p>
                    <p>
                        <!-- eslint-disable-next-line svelte/no-at-html-tags -- Built by hiddenLinksMessage from the catalog, the share's name escaped; no other input. -->
                        {@html hiddenLinksWarning.message}
                    </p>
                    <p>{hiddenLinksWarning.suggestion}</p>
                    {#if offersConnecting && hiddenLinks}
                        <Button variant="secondary" size="mini" onclick={() => onConnectDirectly?.(hiddenLinks)}
                            >{tString('fileOperations.errorDialog.connectDirectly')}</Button
                        >
                    {/if}
                </div>
            </div>
        {/if}
        <S3VersionsNote {sourceVolumeId} samplePath={sourcePaths[0]} />

        <!-- Source path. The tooltip is unconditional whenever `abbreviatePath` swapped a
             home directory for `~`, since then the line is short AND incomplete; otherwise
             it only steps in once the line runs out of room. -->
        <div
            class="source-path type-hint"
            use:tooltip={{ text: displayPath(sourceFolderPath), overflowOnly: abbreviatedPath === sourceFolderPath }}
        >
            {tString('fileOperations.delete.fromPath', { path: pathParam(abbreviatedPath) })}
        </div>

        <!-- Scrollable file list -->
        <div class="file-list-container">
            <div class="file-list" role="list">
                <!-- Keyed by full path: a search-results delete spans folders, so two rows can
                     share a name (every folder's `.DS_Store`), and a name key throws. -->
                {#each visibleItems as item, index (sourcePaths[index] ?? index)}
                    <div class="file-list-item type-small" role="listitem">
                        <span class="item-icon" aria-hidden="true">
                            <Icon name={deletesAsFolder(item) ? 'folder' : 'file'} size={14} />
                        </span>
                        <!-- `sourcePaths` aligns with `items.preview`: hovering reveals the row's own path. -->
                        <span
                            class="item-name"
                            use:tooltip={{ text: displayPath(sourcePaths[index] ?? item.name), overflowOnly: true }}
                            >{shownName(item.name)}</span
                        >
                        <span class="item-size">
                            {#if itemSizeBytes(item) != null}{#if itemSizeIsLowerBound(item)}<span
                                        class="size-lower-bound-prefix">{LOWER_BOUND_GLYPH}</span
                                    >{/if}<Size bytes={itemSizeBytes(item)} />{/if}
                            {#if itemFileCountLabel(item)}{#if itemSizeBytes(item) != null}&nbsp;&nbsp;&nbsp;{/if}{itemFileCountLabel(
                                    item,
                                )}{/if}
                        </span>
                    </div>
                {/each}
                {#if overflowCount > 0}
                    <div class="file-list-overflow type-hint" role="listitem">
                        {t('fileOperations.delete.overflowMore', {
                            countText: formatNumber(overflowCount),
                            count: overflowCount,
                        })}
                    </div>
                {/if}
            </div>
        </div>

        <!-- Symlink notice -->
        {#if symlinkNotice}
            <div class="symlink-notice type-small">
                <span class="symlink-icon" aria-hidden="true">
                    <Icon name="triangle-alert" size={14} />
                </span>
                <span>{symlinkNotice}</span>
            </div>
        {/if}

        <!-- Scan stats (live counting). `data-scan-state` is the race-free
             "counting done" marker for E2E; there's no visual completion badge. -->
        {#if scan.countStopped === 'nothingCounted'}
            <p class="scan-stopped type-small" role="status" data-test="delete-count-stopped">
                {tString('fileOperations.delete.countStoppedNothing')}
            </p>
        {:else}
            <div class="scan-stats type-small" data-scan-state={scan.scanComplete ? 'done' : 'counting'}>
                <div class="scan-stat">
                    <span class="scan-value"><Size bytes={scan.bytesFound} /></span>
                </div>
                <span class="scan-divider">/</span>
                <div class="scan-stat">
                    <span class="scan-value">{formatNumber(scan.filesFound)}</span>
                    <span class="scan-label">{t('fileOperations.delete.scanFile', { count: scan.filesFound })}</span>
                </div>
                <span class="scan-divider">/</span>
                <div class="scan-stat">
                    <span class="scan-value">{formatNumber(scan.dirsFound)}</span>
                    <span class="scan-label">{t('fileOperations.delete.scanDir', { count: scan.dirsFound })}</span>
                </div>
                {#if scan.isScanning}
                    <span
                        class="scan-status"
                        role="img"
                        aria-label={tString('fileOperations.shared.scanningTooltip')}
                        use:tooltip={{ text: tString('fileOperations.shared.scanningTooltip') }}
                    >
                        <Spinner size="sm" />
                    </span>
                {/if}
            </div>
        {/if}
        {#if scan.countStopped === 'partlyCounted'}
            <p class="scan-stopped type-fine-print" role="status" data-test="delete-count-stopped">
                {tString('fileOperations.delete.countStoppedPartway')}
            </p>
        {/if}
        <S3CostLine request={costRequest} />

        <!-- Rate, plus a bar and the time left when the file total is known -->
        {#if scan.isScanning}
            <ScanRateLine
                filesFound={scan.filesFound}
                filesPerSecond={scan.filesPerSec}
                bytesPerSecond={scan.bytesPerSec}
                fileTotal={scanFileTotal({ indexed: scan.expectedFilesTotal, ...selectionCounts })}
                align="end"
            />
        {/if}

        <!-- Current directory being scanned -->
        {#if scan.isScanning && scan.currentDir}
            <div class="scan-current-dir type-fine-print" use:useShortenMiddle={{ text: scan.currentDir, preferBreakAt: '/' }}></div>
        {/if}

        <!-- The press that didn't take. Sits last in the body so it's the line
             directly above the button whose meaning just changed under the
             person's finger; `role="status"` announces it without stealing focus. -->
        {#if handedBackForOnlineOnly}
            <p class="handed-back type-small" role="status" data-test="delete-handed-back">
                {tString('fileOperations.delete.cloudOnlineOnlyHandedBack')}
            </p>
        {/if}
        {/if}
    </div>

    <!-- Trash (on, the safe default) vs. permanent delete (off). Rides the footer
         row so it reads as a modifier on the confirm button beside it. Holding Shift
         flips it too, for as long as the key is down. -->
    {#snippet footerLeading()}
        {#if trashAvailable && !refusalText}
            <Switch checked={!isPermanent} onCheckedChange={(toTrash) => (switchIsPermanent = !toTrash)}
                >{tString('fileOperations.delete.trashSwitch')}</Switch
            >
        {/if}
    {/snippet}

    {#snippet footer()}
        {#if refusalText}
            <Button variant={offersConnecting ? 'secondary' : 'primary'} isDefault={!offersConnecting} onclick={handleCancel}
                >{tString(offersConnecting ? 'fileOperations.button.cancel' : 'fileOperations.button.close')}</Button
            >
            {#if offersConnecting && hiddenLinks}
                <Button variant="primary" isDefault onclick={() => onConnectDirectly?.(hiddenLinks)}
                    >{tString('fileOperations.errorDialog.turnOnDirectConnection')}</Button
                >
            {/if}
        {:else}
        <Button variant="secondary" onclick={handleCancel}>{tString('fileOperations.button.cancel')}</Button>
        {#if canTrashInBackground}
            <StartInBackgroundButton
                onclick={() => void handleConfirm({ startInBackground: true })}
                disabled={confirming}
            />
        {/if}
        <!-- The default button: Return confirms, as before. Permanent, it's a danger default, so
             Return on Cancel (or any other button) never deletes instead (`ModalDialog`). -->
        <Button variant={confirmVariant} isDefault onclick={() => void handleConfirm()}>
            {#if confirming}<span class="confirm-spinner"><Spinner size="sm" /></span>{/if}{confirmLabel}
        </Button>
        {/if}
    {/snippet}
</ModalDialog>

{#snippet strong(children: import('svelte').Snippet)}<strong>{@render children()}</strong>{/snippet}

<style>
    /* Uniform vertical rhythm: every section is a flex-column child, so a single
       `gap` sets equal spacing between all of them. The side inset is `ModalDialog`'s. */
    .dialog-body {
        display: flex;
        flex-direction: column;
        gap: var(--spacing-md);
    }

    .warning-banner {
        display: flex;
        align-items: flex-start;
        gap: var(--spacing-sm);
        padding: var(--spacing-sm) var(--spacing-md);
        background: var(--color-warning-bg);
        border: 1px solid var(--color-warning);
        border-radius: var(--radius-md);
    }

    .warning-icon {
        flex-shrink: 0;
        color: var(--color-warning);
        margin-top: 1px;
    }

    .warning-banner p {
        margin: 0;
        /* The caption grey stays under 4.5:1 on this background in light mode. */
        color: var(--color-text-primary);
    }

    /* The home-folder refusal, in place of the confirm UI. */
    .refusal {
        display: flex;
        align-items: flex-start;
        gap: var(--spacing-sm);
    }

    .refusal-icon {
        flex-shrink: 0;
        color: var(--color-text-secondary);
        margin-top: 1px;
    }

    .refusal-text {
        display: flex;
        flex-direction: column;
        gap: var(--spacing-sm);
    }

    .refusal-text p {
        margin: 0;
        color: var(--color-text-primary);
    }

    /* Scrollable file list */
    .file-list-container {
        border: 1px solid var(--color-border-strong);
        border-radius: var(--radius-md);
        overflow: hidden;
    }

    .file-list {
        max-height: 250px;
        overflow-y: auto;
    }

    .file-list-item {
        display: flex;
        align-items: center;
        gap: var(--spacing-sm);
        padding: var(--spacing-xs) var(--spacing-md);
        border-bottom: 1px solid var(--color-border);
    }

    .file-list-item:last-child {
        border-bottom: none;
    }

    .item-icon {
        flex-shrink: 0;
        display: inline-flex;
        align-items: center;
        justify-content: center;
        width: 16px;
        color: var(--color-text-tertiary);
    }

    .item-name {
        flex: 1;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
    }

    .item-size {
        flex-shrink: 0;
        color: var(--color-text-tertiary);
        font-variant-numeric: tabular-nums;
        white-space: nowrap;
    }

    /* The listing's `≥` lower-bound prefix (`FullList.svelte`): a qualifier on the
       number, not a digit. */
    .size-lower-bound-prefix {
        color: var(--color-text-secondary);
        margin-right: 1px;
    }

    .file-list-overflow {
        padding: var(--spacing-xs) var(--spacing-md);
        font-style: italic;
    }

    /* Symlink notice */
    .symlink-notice {
        display: flex;
        align-items: flex-start;
        gap: var(--spacing-sm);
        color: var(--color-warning);
    }

    .symlink-icon {
        flex-shrink: 0;
        margin-top: 1px;
    }

    /* Scan stats. Right-aligned so the tallies sit under the dialog's right edge
       and don't compete with the left-aligned labels above them. */
    .scan-stats {
        display: flex;
        align-items: center;
        justify-content: flex-end;
        gap: var(--spacing-sm);
    }

    .hidden-links {
        display: flex;
        flex-direction: column;
        align-items: flex-start;
        gap: var(--spacing-xs);
        /* The button's own outline vanishes on the banner's tint. */
        --color-button-secondary-border: currentcolor;
        --color-button-secondary-border-top: currentcolor;
        --color-button-secondary-border-bottom: currentcolor;
    }

    .hidden-links p {
        margin: 0;
    }

    .scan-stat {
        display: flex;
        align-items: baseline;
        gap: var(--spacing-xs);
    }

    .scan-value {
        font-variant-numeric: tabular-nums;
        font-weight: var(--font-weight-medium);
    }

    .scan-label {
        color: var(--color-text-tertiary);
    }

    .scan-divider {
        color: var(--color-text-tertiary);
    }

    .scan-status {
        display: inline-flex;
        align-items: center;
    }

    /* Says a press was handed back, right above the button that changed meaning.
       Warning-colored, since it's the same news the banner above carries. */
    .handed-back {
        margin: 0;
        color: var(--color-warning);
    }

    /* A walk that stopped short (#1358): said in words, so zeros never read as "nothing here". */
    .scan-stopped {
        margin: 0;
        text-align: end;
        color: var(--color-text-secondary);
    }

    /* Rides inside the confirm button while a cloud folder's walk is still
       deciding between a trash and a delete. */
    .confirm-spinner {
        display: inline-flex;
        align-items: center;
        margin-right: var(--spacing-xs);
        vertical-align: text-bottom;
    }

    .scan-current-dir {
        padding: var(--spacing-xs) var(--spacing-md);
        overflow: hidden;
        white-space: nowrap;
        background: var(--color-bg-tertiary);
        border-radius: var(--radius-sm);
    }

</style>
