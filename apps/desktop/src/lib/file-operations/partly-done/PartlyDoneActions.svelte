<script lang="ts">
    /**
     * The summary's buttons: Undo where the journal has one (❌ not after a Retry, when the job is two
     * entries there and one button can't say which), Retry where it can help any file, and Close. Close
     * is the default and has the focus, so a stray Return only closes.
     */
    import Button from '#lib/ui/Button.svelte'
    import Spinner from '#lib/ui/Spinner.svelte'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { ERROR_KEYS } from '../decision-keys'
    import TransferDoneActions from '../transfer/TransferDoneActions.svelte'
    import type { createDoneUndo } from '../transfer/transfer-done-undo.svelte'

    interface Props {
        doneUndo: Pick<ReturnType<typeof createDoneUndo>, 'state' | 'dispatching' | 'request'>
        /** `waiting`: it can help, and the queue hasn't kept the job's row yet. */
        retry: 'hidden' | 'waiting' | 'ready' | 'starting'
        onRetry: () => void
        onClose: () => void
    }

    const { doneUndo, retry, onRetry, onClose }: Props = $props()
</script>

<TransferDoneActions {doneUndo} {onClose} focusClose>
    {#if retry !== 'hidden'}
        <!-- `aria-disabled`, ❌ never `disabled`: that would drop the focus of a keyboard press. -->
        <Button
            variant="secondary"
            onclick={onRetry}
            ariaDisabled={retry !== 'ready'}
            keyHint={ERROR_KEYS.retry}
            aria-keyshortcuts={ERROR_KEYS.retry}
        >
            {#if retry === 'starting'}
                <span class="starting"><Spinner size="sm" />{tString('fileOperations.transferProgress.titleStarting')}</span>
            {:else}
                {tString('fileOperations.errorDialog.retry')}
            {/if}
        </Button>
    {/if}
</TransferDoneActions>

<style>
    .starting {
        display: inline-flex;
        align-items: center;
        gap: var(--spacing-xs);
    }
</style>
