<script lang="ts">
    /**
     * The setup dialogs' Background / Queue button (copy, move, compress, and
     * trash): confirm, and start the operation with no progress dialog (#381).
     * F2 in the dialog presses it (`start-in-background-key.ts`). One button, two words, by the same rule as the
     * progress dialog's: "Queue" while other work is live, "Background" when the
     * queue is empty. The F2 chip inside it is how a mouse user learns the key.
     * No `aria-label`: the name is the visible word (WCAG 2.5.3, label in name),
     * the tooltip describes it, and `aria-keyshortcuts` carries F2.
     *
     * With "Run file operations in the background" on, the main button does that, and this one is
     * the way back: "Show progress", still on F2 (`background-by-default.ts`).
     * `transfer/DETAILS.md` § "Starting in the background".
     */
    import Button from '#lib/ui/Button.svelte'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { getMainWindowOperationRows } from '#lib/file-operations/queue/main-window-operations.svelte.js'
    import { hasOtherQueuedWork } from '#lib/file-operations/queue/queue-backlog.js'

    interface Props {
        onclick: () => void
        disabled?: boolean
        /** The main button starts in the background, so this one shows the progress dialog. */
        showsProgress?: boolean
    }

    const { onclick, disabled = false, showsProgress = false }: Props = $props()

    /** No operation of its own yet, so nothing to exclude. */
    const queueHasOtherWork = $derived(hasOtherQueuedWork(getMainWindowOperationRows(), null))
</script>

<Button
    variant="secondary"
    {onclick}
    {disabled}
    keyHint="F2"
    aria-keyshortcuts="F2"
    tooltipContent={showsProgress
        ? tString('fileOperations.backgroundStart.showProgressTooltip')
        : tString('fileOperations.backgroundStart.tooltip')}
>
    {#if showsProgress}
        {tString('fileOperations.backgroundStart.showProgress')}
    {:else if queueHasOtherWork}
        {tString('fileOperations.backgroundStart.queue')}
    {:else}
        {tString('fileOperations.backgroundStart.background')}
    {/if}
</Button>
