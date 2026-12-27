<script lang="ts">
    /**
     * "Delete the originals?": a move could only copy, because the device gives no dates for its files
     * (#2552). Keep them, Delete them, and "Always do this".
     *
     * Presentational: `undated-originals.svelte.ts` owns the question and the answers, and
     * `UndatedOriginalsPrompt.svelte` binds the two. ❗ The delete is for good, so Return and Escape both
     * keep them, and Escape and × store no setting whatever the box says.
     */
    import ModalDialog from '#lib/ui/ModalDialog.svelte'
    import Button from '#lib/ui/Button.svelte'
    import Checkbox from '#lib/ui/Checkbox.svelte'
    import { enterPressesFocusedButton } from '#lib/ui/dialog-keys.js'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { formatInteger } from '#lib/intl/number-format.js'
    import type { UndatedOriginalsQuestion } from './undated-originals.svelte'

    interface Props {
        question: UndatedOriginalsQuestion
        /** An answer is in flight: every control disables. */
        answering: boolean
        onKeep: (always: boolean) => void
        onDelete: (always: boolean) => void
        /** Escape or ×: they stay, and nothing is remembered. */
        onDismiss: () => void
    }

    const { question, answering, onKeep, onDelete, onDismiss }: Props = $props()

    let always = $state(false)

    const message = $derived(
        tString('fileOperations.undatedOriginals.message', {
            count: question.count,
            countText: formatInteger(question.count),
            scope: question.severalFolders ? 'manyFolders' : 'oneFolder',
            folderName: question.folderName,
        }),
    )
</script>

<ModalDialog
    dialogId="undated-originals"
    titleId="undated-originals-title"
    ariaDescribedby="undated-originals-message"
    containerStyle="width: 480px; min-width: 380px"
    resizable="horizontal"
    opensOnItsOwn
    onclose={onDismiss}
>
    {#snippet title()}{tString('fileOperations.undatedOriginals.title')}{/snippet}

    <div id="undated-originals-message">
        <p class="message">{message}</p>
        <p class="message">{tString('fileOperations.undatedOriginals.permanent')}</p>
    </div>

    <div class="always">
        <Checkbox bind:checked={always} disabled={answering}
            >{tString('fileOperations.undatedOriginals.always')}</Checkbox
        >
        <p class="note type-caption">{tString('fileOperations.undatedOriginals.settingsNote')}</p>
    </div>

    {#snippet footer()}
        <!-- Return keeps them, on every desktop: ❌ never make the delete the default or focus it. -->
        <Button
            variant="danger"
            disabled={answering}
            onclick={() => {
                onDelete(always)
            }}>{tString('fileOperations.undatedOriginals.delete')}</Button
        >
        <Button
            variant="primary"
            isDefault
            autoFocus={enterPressesFocusedButton()}
            disabled={answering}
            onclick={() => {
                onKeep(always)
            }}>{tString('fileOperations.undatedOriginals.keep')}</Button
        >
    {/snippet}
</ModalDialog>

<style>
    .message {
        margin: 0 0 var(--spacing-sm);
    }

    .always {
        margin-top: var(--spacing-md);
    }

    .note {
        margin: var(--spacing-xs) 0 0;
        color: var(--color-text-secondary);
    }
</style>
