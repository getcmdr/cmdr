<script lang="ts">
    /** A running operation's buttons: Pause or Resume, Queue, Cancel, Close once a cancel is under way, and Rollback. */
    import Button from '#lib/ui/Button.svelte'
    import Icon from '#lib/ui/Icon.svelte'
    import { tooltip } from '#lib/tooltip/tooltip.js'
    import { tString } from '#lib/intl/messages.svelte.js'
    import TransferRollbackControls from './TransferRollbackControls.svelte'
    import type { TransferRollback } from './transfer-rollback.svelte'
    import type { createTransferProgressState } from './transfer-progress-state.svelte'

    interface Props {
        progress: Pick<
            ReturnType<typeof createTransferProgressState>,
            | 'phase'
            | 'isPaused'
            | 'pauseInFlight'
            | 'canPauseOrQueue'
            | 'isCancelling'
            | 'cancelEventReceived'
            | 'operationSettled'
            | 'isRollingBack'
            | 'handlePauseResume'
            | 'handleQueue'
            | 'handleCancel'
            | 'dismiss'
        >
        rollback: TransferRollback
        /** Something else is queued or running, so this would queue behind it. */
        queueHasOtherWork: boolean
        offersRollback: boolean
    }

    const { progress, rollback, queueHasOtherWork, offersRollback }: Props = $props()

    const isPaused = $derived(progress.isPaused)
    const isCancelling = $derived(progress.isCancelling)
    const operationSettled = $derived(progress.operationSettled)
</script>

<!-- Manage controls: Pause/Resume keeps the op alive but parked;
     Queue sends it to the background and opens the queue window (also
     F2 while this dialog is focused). Both show only during the active
     copy/move/delete phases (`canPauseOrQueue`). -->
{#if progress.canPauseOrQueue}
    <!-- Offered during the scan as much as during the write: the
         walk parks on the same gate the drivers do
         (`crates/cmdr-operations/src/scan_bridge.rs`), and the scan is where
         somebody realizes they picked the wrong destination.
         Focused when it appears, so Space pauses and resumes with no
         shortcut of its own: the focus ring shows what the key will do.
         ❗ `ariaDisabled`, never `disabled`: WebKit takes the focus off a button that turns
         disabled, so the Space after a pause did nothing. The session drops a second press. -->
    <Button
        variant="secondary"
        onclick={progress.handlePauseResume}
        ariaDisabled={progress.pauseInFlight}
        autoFocus
        aria-label={isPaused
            ? tString('fileOperations.transferProgress.resumeAria')
            : tString('fileOperations.transferProgress.pauseAria')}
    >
        <span class="btn-inner">
            <Icon name={isPaused ? 'play' : 'pause'} size={14} />
            {isPaused
                ? tString('fileOperations.transferProgress.resume')
                : tString('fileOperations.transferProgress.pause')}
        </span>
    </Button>
    <!-- One button, two words: "Queue" when there's something to
         queue behind, "Background" when there isn't. The action, the
         tooltip, and F2 are the same either way. No aria-label: the
         name is the visible word (WCAG 2.5.3, label in name). -->
    <span use:tooltip={tString('fileOperations.transferProgress.queueTooltip')}>
        <Button variant="secondary" onclick={progress.handleQueue} keyHint="F2" aria-keyshortcuts="F2">
            <span class="btn-inner">
                <Icon name="list" size={14} />
                {queueHasOtherWork
                    ? tString('fileOperations.transferProgress.queue')
                    : tString('fileOperations.transferProgress.background')}
            </span>
        </Button>
    </span>
{/if}
<Button
    variant="secondary"
    onclick={() => progress.handleCancel(false)}
    disabled={isCancelling || operationSettled}>{tString('fileOperations.button.cancel')}</Button
>
<!-- The escape hatch. Once cancelling is under way the backend can
     take its bounded wind-down time, and the person must never be
     stuck watching it: force-quit was the only way out of the
     2026-07-31 wedge, and that's what cost two files. -->
{#if isCancelling || progress.cancelEventReceived}
    <Button variant="secondary" onclick={progress.dismiss}>{tString('fileOperations.transferProgress.close')}</Button>
{/if}
{#if offersRollback}
    <TransferRollbackControls
        {rollback}
        isRollingBack={progress.isRollingBack}
        disabled={isCancelling || operationSettled || progress.phase === 'scanning'}
    />
{/if}

<style>
    /* Icon + label inside the Pause/Resume and Queue buttons. */
    .btn-inner {
        display: inline-flex;
        align-items: center;
        gap: var(--spacing-xs);
    }
</style>
