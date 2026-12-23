<script lang="ts">
    /**
     * "Open 120 files?", in front of Enter on a big selection. Presentational:
     * `open-many-prompt.svelte.ts` holds the question.
     *
     * No default button: a held or repeated Enter is exactly the slip this asks about, so Return
     * must not answer yes. Where Return presses the focused button (Windows, Linux), Cancel takes
     * the focus (`#lib/ui/DETAILS.md` § Platform conventions).
     */
    import ModalDialog from '#lib/ui/ModalDialog.svelte'
    import Button from '#lib/ui/Button.svelte'
    import { enterPressesFocusedButton } from '#lib/ui/dialog-keys.js'
    import { formatInteger } from '#lib/intl/number-format.js'
    import { tString } from '#lib/intl/messages.svelte.js'

    interface Props {
        count: number
        onOpen: () => void
        /** Also what Escape and × do. */
        onCancel: () => void
    }

    const { count, onOpen, onCancel }: Props = $props()
</script>

<ModalDialog
    dialogId="open-many-files"
    titleId="open-many-files-title"
    ariaDescribedby="open-many-files-body"
    onclose={onCancel}
    containerStyle="max-width: 420px"
>
    {#snippet title()}{tString('fileExplorer.openSelection.ask.title', {
            count,
            countText: formatInteger(count),
        })}{/snippet}

    <p id="open-many-files-body" class="body">{tString('fileExplorer.openSelection.ask.body')}</p>

    {#snippet footer()}
        <Button variant="secondary" autoFocus={enterPressesFocusedButton()} onclick={onCancel}
            >{tString('ui.confirmDialog.cancel')}</Button
        >
        <Button variant="primary" onclick={onOpen}>{tString('fileExplorer.openSelection.ask.open')}</Button>
    {/snippet}
</ModalDialog>

<style>
    .body {
        margin: 0;
        color: var(--color-text-secondary);
    }
</style>
