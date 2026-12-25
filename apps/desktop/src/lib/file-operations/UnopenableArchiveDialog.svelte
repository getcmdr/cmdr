<script lang="ts">
    /**
     * The question a compress asks when Cmdr couldn't open its archive afterwards, before it packs
     * anything (or partway, when files gained tags meanwhile): "Make this archive anyway?", with Make it anyway and Cancel, and for a 7z whose
     * items fit a zip, Make a zip.
     *
     * Presentational: `unopenable-archive.svelte.ts` owns the question and the answers, and
     * `UnopenableArchivePrompt.svelte` binds the two. Return and Escape both take the safe way
     * out: every original stays, and at most the packing so far is lost.
     */
    import ModalDialog from '#lib/ui/ModalDialog.svelte'
    import Button from '#lib/ui/Button.svelte'
    import { enterPressesFocusedButton } from '#lib/ui/dialog-keys.js'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { joinSentences } from '#lib/intl/sentence-join.js'
    import { formatInteger } from '#lib/intl/number-format.js'
    import { formatWholeByteSize } from '#lib/units/index.js'
    import { tooltip } from '#lib/tooltip/tooltip.js'
    import { displayPath } from '#lib/utils/display-path.js'
    import type { WriteUnopenableArchiveEvent } from '#lib/tauri-commands/index.js'
    import { shownFolderName } from './transfer/transfer-dialog-utils'

    interface Props {
        /** The backend's question. */
        event: WriteUnopenableArchiveEvent
        /** An answer is in flight: every button disables. */
        answering: boolean
        onMakeAnyway: () => void
        /** Offered only when `event.canMakeZip`. */
        onMakeZip: () => void
        /** End the compress. */
        onCancel: () => void
    }

    const { event, answering, onMakeAnyway, onMakeZip, onCancel }: Props = $props()

    /** Which limit, so the person can tell how far over they are. Only the item count isn't a size. */
    const reason = $derived(
        event.limit === 'items'
            ? tString('fileOperations.unopenableArchive.items', { maxText: formatInteger(event.max) })
            : event.limit === 'pathBytes'
              ? tString('fileOperations.unopenableArchive.pathBytes', { maxText: formatWholeByteSize(event.max) })
              : tString('fileOperations.unopenableArchive.listMemory', { maxText: formatWholeByteSize(event.max) }),
    )
</script>

<ModalDialog
    dialogId="unopenable-archive"
    titleId="unopenable-archive-title"
    ariaDescribedby="unopenable-archive-message"
    containerStyle="width: 480px; min-width: 380px"
    resizable="horizontal"
    opensOnItsOwn
    onclose={onCancel}
>
    {#snippet title()}{tString('fileOperations.unopenableArchive.title')}{/snippet}

    <!-- Which archive: several compresses can run at once, and the buttons act on exactly one. -->
    <p class="archive type-caption" use:tooltip={{ text: displayPath(event.archivePath), overflowOnly: true }}>
        {shownFolderName(event.archivePath)}
    </p>

    <div id="unopenable-archive-message">
        <p class="message">{joinSentences([tString('fileOperations.unopenableArchive.message'), reason])}</p>
        {#if event.canMakeZip}
            <p class="message">{tString('fileOperations.unopenableArchive.zipOpens')}</p>
        {/if}
        {#if event.originalsStay}
            <p class="message">{tString('fileOperations.unopenableArchive.originalsStay')}</p>
        {/if}
    </div>

    {#snippet footer()}
        <!-- The safe answer is the default button: a zip Cmdr can open, beside anything that's
             there, or else not making the archive at all. -->
        <Button
            variant={event.canMakeZip ? 'secondary' : 'primary'}
            isDefault={!event.canMakeZip}
            autoFocus={!event.canMakeZip && enterPressesFocusedButton()}
            disabled={answering}
            onclick={onCancel}>{tString('fileOperations.button.cancel')}</Button
        >
        <Button variant="secondary" disabled={answering} onclick={onMakeAnyway}
            >{tString('fileOperations.unopenableArchive.makeAnyway')}</Button
        >
        {#if event.canMakeZip}
            <Button
                variant="primary"
                isDefault
                autoFocus={enterPressesFocusedButton()}
                disabled={answering}
                onclick={onMakeZip}>{tString('fileOperations.unopenableArchive.makeZip')}</Button
            >
        {/if}
    {/snippet}
</ModalDialog>

<style>
    .archive {
        margin: 0 0 var(--spacing-xs);
        overflow: hidden;
        white-space: nowrap;
        text-overflow: ellipsis;
    }

    .message {
        margin: 0 0 var(--spacing-sm);
    }
</style>
