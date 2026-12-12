<script lang="ts">
    import { startedByWhenGuarded } from '#lib/ui/started-elsewhere-guard.js'
    import TransferDialog from '../../../file-operations/transfer/TransferDialog.svelte'
    import TransferProgressDialog from '../../../file-operations/transfer/TransferProgressDialog.svelte'
    import TransferErrorDialog from '../../../file-operations/transfer/TransferErrorDialog.svelte'
    import UnlockDialog from '../../../file-operations/transfer/UnlockDialog.svelte'
    import DeleteDialog from '#lib/file-operations/delete/DeleteDialog.svelte'
    import NewFolderDialog from '#lib/file-operations/mkdir/NewFolderDialog.svelte'
    import NewFileDialog from '#lib/file-operations/mkfile/NewFileDialog.svelte'
    import AlertDialog from '#lib/ui/AlertDialog.svelte'
    import DialogBoundary from '#lib/ui/boundary/DialogBoundary.svelte'
    import type { TransferDialogPropsData } from '../file-operations/transfer-operations'
    import type {
        AdoptedOperationData,
        TransferProgressPropsData,
        NewFolderDialogPropsData,
        NewFileDialogPropsData,
        AlertDialogPropsData,
        TransferErrorPropsData,
        UnlockPromptPropsData,
        DeleteDialogPropsData,
        TransferConfirmPayload,
        TransferConfirmer,
        DeleteConfirmer,
        CreateConfirmer,
        ConfirmOrigin,
        TransferCompletePayload,
        CompletionView,
    } from './dialog-props'
    import type { FriendlyError, WriteOperationError } from '../../types'
    import type { ProgressAtStop } from '#lib/tauri-commands/index.js'

    const {
        onDismissAll,
        showTransferDialog,
        transferDialogProps,
        showTransferProgressDialog,
        transferProgressProps,
        adoptedProgressProps,
        showNewFolderDialog,
        newFolderDialogProps,
        showNewFileDialog,
        newFileDialogProps,
        showAlertDialog,
        alertDialogProps,
        showTransferErrorDialog,
        transferErrorProps,
        showUnlockDialog,
        unlockProps,
        showDeleteDialog,
        deleteDialogProps,
        onTransferConfirm,
        registerTransferConfirmer,
        registerDeleteConfirmer,
        registerNewFolderConfirmer,
        registerNewFileConfirmer,
        onTransferCancel,
        onTransferComplete,
        onTransferDoneClosed,
        onTransferCancelled,
        onTransferError,
        onTransferQueue,
        onAdoptedComplete,
        onAdoptedDoneClosed,
        onAdoptedCancelled,
        onAdoptedError,
        onAdoptedQueue,
        onTransferErrorClose,
        onTransferErrorRetry,
        onTransferErrorCopyAnyway,
        onUnlockSubmit,
        onUnlockCancel,
        onNewFolderCreated,
        onNewFolderCancel,
        onNewFileCreated,
        onNewFileCancel,
        onAlertClose,
        onDeleteConfirm,
        onTrashInBackground,
        onDeleteCancel,
    }: {
        /** Dismisses every dialog and returns focus to the pane, after one of them threw. */
        onDismissAll: () => void
        showTransferDialog: boolean
        transferDialogProps: TransferDialogPropsData | null
        showTransferProgressDialog: boolean
        transferProgressProps: TransferProgressPropsData | null
        adoptedProgressProps: AdoptedOperationData | null
        showNewFolderDialog: boolean
        newFolderDialogProps: NewFolderDialogPropsData | null
        showNewFileDialog: boolean
        newFileDialogProps: NewFileDialogPropsData | null
        showAlertDialog: boolean
        alertDialogProps: AlertDialogPropsData | null
        showTransferErrorDialog: boolean
        transferErrorProps: TransferErrorPropsData | null
        showUnlockDialog: boolean
        unlockProps: UnlockPromptPropsData | null
        showDeleteDialog: boolean
        deleteDialogProps: DeleteDialogPropsData | null
        onTransferConfirm: (payload: TransferConfirmPayload) => void
        /** Hands the mounted transfer dialog's own confirm to the dialog state, for the MCP `dialog_confirm`. */
        registerTransferConfirmer: (confirm: TransferConfirmer) => () => void
        /** The delete dialog's twin of `registerTransferConfirmer`. */
        registerDeleteConfirmer: (confirm: DeleteConfirmer) => () => void
        /** The naming dialogs' twins of `registerTransferConfirmer`. */
        registerNewFolderConfirmer: (confirm: CreateConfirmer) => () => void
        registerNewFileConfirmer: (confirm: CreateConfirmer) => () => void
        onTransferCancel: () => void
        onTransferComplete: (payload: TransferCompletePayload, view: CompletionView) => void
        /** The person closed a finished operation's done state (the progress
         *  dialog kept open by "Keep the progress window open when a file
         *  operation finishes"). */
        onTransferDoneClosed: () => void
        onTransferCancelled: (filesProcessed: number) => void
        onTransferError: (
            error: WriteOperationError,
            progressAtStop: ProgressAtStop | null,
            friendly?: FriendlyError,
        ) => void
        onTransferQueue: (operationId: string) => void
        /** The four outcomes of a dialog that ADOPTED its operation. Separate
         *  callbacks, not a flag on the started ones: an adopted view has no
         *  birth context, so its tail must not be able to reach the pane work. */
        onAdoptedComplete: (payload: TransferCompletePayload, view: CompletionView) => void
        onAdoptedDoneClosed: () => void
        onAdoptedCancelled: (filesProcessed: number) => void
        onAdoptedError: (error: WriteOperationError, progressAtStop: ProgressAtStop | null) => void
        onAdoptedQueue: () => void
        onTransferErrorClose: () => void
        /** The error dialog's Retry. Offered only when `transferErrorProps.retry` holds something to start. */
        onTransferErrorRetry?: () => void
        /** The error dialog's "Copy anyway" after a space shortfall. Offered only when `transferErrorProps.retry` holds the copy to start. */
        onTransferErrorCopyAnyway?: () => void
        onUnlockSubmit: (answer: { password: string; remember: boolean }) => void
        onUnlockCancel: () => void
        onNewFolderCreated: (folderName: string) => void
        onNewFolderCancel: () => void
        onNewFileCreated: (fileName: string) => void
        onNewFileCancel: () => void
        onAlertClose: () => void
        onDeleteConfirm: (previewId: string | null, isPermanent: boolean, origin?: ConfirmOrigin) => void
        /** The delete dialog's F2 / Background button: always a trash, never a delete. */
        onTrashInBackground: (previewId: string | null, origin?: ConfirmOrigin) => void
        onDeleteCancel: () => void
    } = $props()

    // The transfer dialog's props as last shown, so they never read null. When a confirm
    // clears the slot, Svelte (5.60+) can still re-check the closing dialog's deriveds in
    // the same flush, before the `{#if}` tears it down, and a getter over the cleared slot
    // throws into the boundary, which closes every pane dialog, the new progress dialog
    // included. `../../../file-operations/DETAILS.md` § "A dialog's async start can outlive it".
    let lastTransferDialogProps: TransferDialogPropsData | null = null
    const shownTransferProps = $derived.by(() => {
        if (transferDialogProps) lastTransferDialogProps = transferDialogProps
        return lastTransferDialogProps
    })
    // Let go of it a tick after the slot clears, once the teardown has flushed: it can
    // hold a 50k-path selection.
    $effect(() => {
        if (transferDialogProps) return
        const release = setTimeout(() => {
            lastTransferDialogProps = null
        }, 0)
        return () => {
            clearTimeout(release)
        }
    })
</script>

<!--
    Every dialog renders inside ONE `DialogBoundary`. A dialog that throws while
    rendering or tearing down must never leave the app with a suppressed keyboard
    and nothing on screen: the `show*` flag that opened it is already true, so
    `isConfirmationDialogOpen()` keeps eating the pane's keys. (Lived case: a
    doubly-mounted NAS put two volumes with one id into the transfer dialog's
    destination `{#each}`, and Svelte threw `each_key_duplicate` during flush.)
    So the boundary's close dismisses them ALL, which also hands the pane its
    focus back; the boundary reports, toasts, and re-arms.
-->
<DialogBoundary name="paneDialogs" onClose={onDismissAll}>
    {#if showTransferDialog && transferDialogProps}
        {#key transferDialogProps}
            {#if shownTransferProps}
                <TransferDialog
                    operationType={shownTransferProps.operationType}
                    sourcePaths={shownTransferProps.sourcePaths}
                    destinationPath={shownTransferProps.destinationPath}
                    currentVolumeId={shownTransferProps.currentVolumeId}
                    fileCount={shownTransferProps.fileCount}
                    folderCount={shownTransferProps.folderCount}
                    sourceFolderPath={shownTransferProps.sourceFolderPath}
                    sourceDisplay={shownTransferProps.sourceDisplay}
                    sourceVolumeId={shownTransferProps.sourceVolumeId}
                    destVolumeId={shownTransferProps.destVolumeId}
                    presetOnConflict={shownTransferProps.presetOnConflict}
                    presetSkipIdentical={shownTransferProps.presetSkipIdentical}
                    startedBy={startedByWhenGuarded(shownTransferProps.initiator, shownTransferProps.guard)}
                    newName={shownTransferProps.newName}
                    queuedKey={shownTransferProps.queuedKey}
                    onConfirm={onTransferConfirm}
                    registerConfirmer={registerTransferConfirmer}
                    onCancel={onTransferCancel}
                />
            {/if}
        {/key}
    {/if}

    <!--
        Two arms, one dialog, because the two are genuinely different things: one
        STARTS an operation from birth context and may act on the panes
        afterwards, the other only WATCHES one that started elsewhere and must
        not. The callbacks differ by design — an adopted view's outcomes touch no
        pane. See `dialog-state.svelte.ts` § "Birth context".

        ❌ Keep them ONE chain rather than two sibling `{#if}`s. `foregroundOperation`
        refuses an occupied slot, so only one set of props is ever filled; the
        `{:else if}` is what makes stacking two progress dialogs over a user's
        transfer unreachable instead of a convention held in another file.
    -->
    {#if showTransferProgressDialog && adoptedProgressProps}
        <TransferProgressDialog
            adoptOperationId={adoptedProgressProps.operationId}
            operationType={adoptedProgressProps.operationType}
            reverses={adoptedProgressProps.reverses}
            sourceFolderPath={adoptedProgressProps.sourcePath ?? ''}
            destinationPath={adoptedProgressProps.destinationPath ?? undefined}
            onComplete={onAdoptedComplete}
            onDoneClosed={onAdoptedDoneClosed}
            onCancelled={onAdoptedCancelled}
            onError={onAdoptedError}
            onQueue={onAdoptedQueue}
        />
    {:else if showTransferProgressDialog && transferProgressProps}
        <TransferProgressDialog
            operationType={transferProgressProps.operationType}
            sourcePaths={transferProgressProps.sourcePaths}
            sourceFolderPath={transferProgressProps.sourceFolderPath}
            sourceDisplay={transferProgressProps.sourceDisplay}
            destinationPath={transferProgressProps.destinationPath}
            destinationName={transferProgressProps.destinationName}
            direction={transferProgressProps.direction}
            previewId={transferProgressProps.previewId}
            sourceVolumeId={transferProgressProps.sourceVolumeId}
            destVolumeId={transferProgressProps.destVolumeId}
            conflictResolution={transferProgressProps.conflictResolution}
            preKnownConflicts={transferProgressProps.preKnownConflicts}
            osJunkFiles={transferProgressProps.osJunkFiles}
            skipIdentical={transferProgressProps.skipIdentical}
            compressPassword={transferProgressProps.compressPassword}
            compressEncryptFilenames={transferProgressProps.compressEncryptFilenames}
            spaceShortfall={transferProgressProps.spaceShortfall}
            itemSizes={transferProgressProps.itemSizes}
            fileCount={transferProgressProps.fileCount}
            folderCount={transferProgressProps.folderCount}
            mcpRequestId={transferProgressProps.mcpRequestId}
            initiator={transferProgressProps.initiator}
            newName={transferProgressProps.newName}
            onComplete={onTransferComplete}
            onDoneClosed={onTransferDoneClosed}
            onCancelled={onTransferCancelled}
            onError={onTransferError}
            onQueue={onTransferQueue}
        />
    {/if}

    {#if showDeleteDialog && deleteDialogProps}
        {#key deleteDialogProps}
            <DeleteDialog
                sourceItems={deleteDialogProps.sourceItems}
                sourcePaths={deleteDialogProps.sourcePaths}
                sourceFolderPath={deleteDialogProps.sourceFolderPath}
                isPermanent={deleteDialogProps.isPermanent}
                supportsTrash={deleteDialogProps.supportsTrash}
                isArchive={deleteDialogProps.isArchive}
                cloudOnlineOnly={deleteDialogProps.cloudOnlineOnly}
                cloudFolderMayHoldOnlineOnly={deleteDialogProps.cloudFolderMayHoldOnlineOnly}
                isFromCursor={deleteDialogProps.isFromCursor}
                sourceVolumeId={deleteDialogProps.sourceVolumeId}
                startedBy={startedByWhenGuarded(deleteDialogProps.initiator, deleteDialogProps.guard)}
                onConfirm={onDeleteConfirm}
                onConfirmInBackground={onTrashInBackground}
                registerConfirmer={registerDeleteConfirmer}
                onCancel={onDeleteCancel}
            />
        {/key}
    {/if}

    {#if showNewFolderDialog && newFolderDialogProps}
        <NewFolderDialog
            currentPath={newFolderDialogProps.currentPath}
            listingId={newFolderDialogProps.listingId}
            showHiddenFiles={newFolderDialogProps.showHiddenFiles}
            initialName={newFolderDialogProps.initialName}
            volumeId={newFolderDialogProps.volumeId}
            initiator={newFolderDialogProps.initiator}
            startedBy={startedByWhenGuarded(newFolderDialogProps.initiator, newFolderDialogProps.guard)}
            registerConfirmer={registerNewFolderConfirmer}
            onCreated={onNewFolderCreated}
            onCancel={onNewFolderCancel}
        />
    {/if}

    {#if showNewFileDialog && newFileDialogProps}
        <NewFileDialog
            currentPath={newFileDialogProps.currentPath}
            listingId={newFileDialogProps.listingId}
            showHiddenFiles={newFileDialogProps.showHiddenFiles}
            initialName={newFileDialogProps.initialName}
            volumeId={newFileDialogProps.volumeId}
            initiator={newFileDialogProps.initiator}
            startedBy={startedByWhenGuarded(newFileDialogProps.initiator, newFileDialogProps.guard)}
            registerConfirmer={registerNewFileConfirmer}
            onCreated={onNewFileCreated}
            onCancel={onNewFileCancel}
        />
    {/if}

    {#if showAlertDialog && alertDialogProps}
        <AlertDialog
            title={alertDialogProps.title}
            message={alertDialogProps.message}
            path={alertDialogProps.path}
            onClose={onAlertClose}
        />
    {/if}

    {#if showTransferErrorDialog && transferErrorProps}
        <TransferErrorDialog
            operationType={transferErrorProps.operationType}
            error={transferErrorProps.error}
            progressAtStop={transferErrorProps.progressAtStop}
            onClose={onTransferErrorClose}
            onRetry={transferErrorProps.retry ? onTransferErrorRetry : undefined}
            onCopyAnyway={transferErrorProps.retry ? onTransferErrorCopyAnyway : undefined}
        />
    {/if}

    {#if showUnlockDialog && unlockProps}
        <UnlockDialog
            container={unlockProps.container}
            name={unlockProps.name}
            wrongAttempt={unlockProps.wrongAttempt}
            checking={unlockProps.checking}
            unreachable={unlockProps.unreachable}
            rejections={unlockProps.rejections}
            onSubmit={onUnlockSubmit}
            onCancel={onUnlockCancel}
        />
    {/if}
</DialogBoundary>
