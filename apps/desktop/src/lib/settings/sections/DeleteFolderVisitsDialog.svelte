<script lang="ts">
    /**
     * "Delete the list of folders you opened?", opened from `UpdatesSection`. Deletes nothing
     * itself: `folder-visits-delete.svelte.ts` does.
     *
     * Both buttons go dead while the delete runs, so a second Enter can't start another.
     */
    import ModalDialog from '#lib/ui/ModalDialog.svelte'
    import Button from '#lib/ui/Button.svelte'
    import { tString } from '#lib/intl/messages.svelte.js'

    interface Props {
        /** True while the delete is running. */
        isDeleting: boolean
        onConfirm: () => void
        onCancel: () => void
    }

    const { isDeleting, onConfirm, onCancel }: Props = $props()
    /** The message is the alertdialog's description, read with its title. */
    const uid = $props.id()
    const messageId = `${uid}-message`
</script>

<ModalDialog
    titleId="delete-folder-visits-title"
    dialogId="delete-folder-visits"
    role="alertdialog"
    ariaDescribedby={messageId}
    onclose={() => {
        if (!isDeleting) onCancel()
    }}
    containerStyle="width: 420px"
>
    {#snippet title()}{tString('settings.folderVisits.deleteDialog.title')}{/snippet}
    <p class="confirm-message" id={messageId}>{tString('settings.folderVisits.deleteDialog.message')}</p>
    {#snippet footer()}
        <Button variant="secondary" disabled={isDeleting} onclick={onCancel}>
            {tString('settings.folderVisits.deleteDialog.cancel')}
        </Button>
        <!-- The default button (Return presses it): the person chose to delete. A danger default
             means Return on Cancel never deletes instead (`ModalDialog`). -->
        <Button variant="danger" isDefault disabled={isDeleting} onclick={onConfirm}>
            {tString('settings.folderVisits.deleteDialog.confirm')}
        </Button>
    {/snippet}
</ModalDialog>

<style>
    .confirm-message {
        margin: 0;
        line-height: var(--font-line-height-prose);
        color: var(--color-text-secondary);
    }
</style>
