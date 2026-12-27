<script lang="ts">
    /**
     * The question "Start now" asks when the backend says the waiting operation works
     * with the same files as an unfinished one ahead of it (`shares_files`), or that it
     * can't tell (`may_share_files`, an undo): their order may matter. Waiting is the default button, so a reflex Return changes nothing.
     * Presentational: the queue row owns whether it's up. `queue/DETAILS.md` § "Start now".
     */
    import ModalDialog from '#lib/ui/ModalDialog.svelte'
    import Button from '#lib/ui/Button.svelte'
    import { enterPressesFocusedButton } from '#lib/ui/dialog-keys.js'
    import { tString } from '#lib/intl/messages.svelte.js'

    interface Props {
        /** Cmdr can't tell whether the two work with the same files, and says so. */
        cannotTell?: boolean
        onConfirm: () => void
        /** Leave it in line. Also what Escape and × do. */
        onCancel: () => void
    }

    const { cannotTell = false, onConfirm, onCancel }: Props = $props()
</script>

<ModalDialog
    dialogId="start-now-confirmation"
    titleId="start-now-confirmation-title"
    ariaDescribedby="start-now-confirmation-body"
    onclose={onCancel}
    containerStyle="max-width: 440px"
>
    {#snippet title()}{tString('queue.startNow.title')}{/snippet}

    <p id="start-now-confirmation-body" class="start-now-body">
        {cannotTell ? tString('queue.startNow.cannotTellBody') : tString('queue.startNow.body')}
    </p>

    {#snippet footer()}
        <Button variant="secondary" onclick={onConfirm}>{tString('queue.row.startNow')}</Button>
        <Button variant="primary" isDefault autoFocus={enterPressesFocusedButton()} onclick={onCancel}
            >{tString('queue.startNow.keepWaiting')}</Button
        >
    {/snippet}
</ModalDialog>

<style>
    .start-now-body {
        margin: 0;
        color: var(--color-text-secondary);
    }
</style>
