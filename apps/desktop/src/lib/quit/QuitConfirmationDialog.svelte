<script lang="ts">
    /**
     * "Quit while operations are running?" — the prompt the backend raises when
     * an exit would interrupt a copy, move, delete, trash, or zip edit, or when files
     * being edited on servers (`#lib/remote-edit/`) have saves the server doesn't have.
     * One dialog for both, worded for whichever is there. Quitting loses no edit, so
     * those buttons say what becomes of it.
     *
     * Prop-driven and inert: it renders what it's handed and calls back. The
     * countdown it shows is Rust's, mirrored (`quit-prompt.svelte.ts`), and
     * `topmost` puts it over any dialog already open — including a modal
     * conflict prompt, which is exactly the state a user reaches for ⌘Q from.
     */
    import ModalDialog from '#lib/ui/ModalDialog.svelte'
    import Button from '#lib/ui/Button.svelte'
    import { enterPressesFocusedButton } from '#lib/ui/dialog-keys.js'
    import Icon from '#lib/ui/Icon.svelte'
    import { tooltip } from '#lib/tooltip/tooltip.js'
    import { operationTypeIcon } from '#lib/file-operations/queue/operation-icon.js'
    import { operationVerb } from '#lib/file-operations/queue/row-items.js'
    import { formatInteger } from '#lib/intl/number-format.js'
    import { tString } from '#lib/intl/messages.svelte.js'
    import type { OperationSnapshot, UnsentEdit } from '#lib/tauri-commands/index.js'

    interface Props {
        /** The operations holding the quit, in the backend's registration order. */
        operations: OperationSnapshot[]
        /** Edited server files whose newest saves aren't on their server. */
        unsentEdits: UnsentEdit[]
        /** Those of them that have arrived since, by session id. */
        uploadedEditIds?: readonly string[]
        /** The person chose "Upload and quit": the uploads run, and the clock is how long they may take. */
        uploading?: boolean
        /** Seconds left on the backend's clock. Display only. */
        secondsLeft: number
        /** Quit now, skipping the rest of the countdown. */
        onQuit: () => void
        /** Upload the unsent edits first. Offered only while there are any. */
        onUploadAndQuit: () => void
        /** Call the quit off entirely. Also what Escape and the × do. */
        onKeepWorking: () => void
    }

    const {
        operations,
        unsentEdits,
        uploadedEditIds = [],
        uploading = false,
        secondsLeft,
        onQuit,
        onUploadAndQuit,
        onKeepWorking,
    }: Props = $props()

    const hasEdits = $derived(unsentEdits.length > 0)
    /** A zip on this computer takes a save with no upload, so the button names neither. */
    const goesIntoAZip = $derived(unsentEdits.some((edit) => edit.place === 'zip'))
    const hasOperations = $derived(operations.length > 0)

    // Operations lead when both are there: only they lose anything.
    const titleText = $derived(
        hasOperations || !hasEdits
            ? tString('main.quit.title', {
                  count: operations.length,
                  countText: formatInteger(operations.length),
              })
            : tString('main.quit.titleEdits', {
                  count: unsentEdits.length,
                  countText: formatInteger(unsentEdits.length),
                  fileName: unsentEdits[0].fileName,
              }),
    )
    const countdownKey = $derived(
        uploading ? 'main.quit.uploading' : hasEdits ? 'main.quit.countdownEdits' : 'main.quit.countdown',
    )
    const countdown = $derived(
        tString(countdownKey, {
            seconds: secondsLeft,
            secondsText: formatInteger(secondsLeft),
        }),
    )

    /** Last path segment, the same compact summary the queue window's rows show. */
    function basename(path: string | null): string {
        if (!path) return ''
        const trimmed = path.replace(/\/+$/, '')
        const idx = trimmed.lastIndexOf('/')
        return idx >= 0 ? trimmed.slice(idx + 1) : trimmed
    }
</script>

<ModalDialog
    titleId="quit-confirmation-title"
    ariaDescribedby="quit-confirmation-body"
    role="alertdialog"
    dialogId="quit-confirmation"
    topmost
    blur
    onclose={onKeepWorking}
    containerStyle="min-width: 460px; max-width: 560px"
>
    {#snippet title()}{titleText}{/snippet}

    <div id="quit-confirmation-body">
        {#if hasOperations || !hasEdits}
            <p class="body type-description">{tString('main.quit.body')}</p>
        {/if}
        {#if hasEdits}
            <p class="body type-description">
                {tString(hasOperations ? 'main.quit.bodyEditsToo' : 'main.quit.bodyEdits')}
            </p>
        {/if}
    </div>

    {#if hasOperations}
    <h3 class="operations-heading type-group-heading">{tString('main.quit.operationsHeading')}</h3>
    <ul class="operations" aria-label={tString('queue.list.aria')}>
        {#each operations as operation (operation.operationId)}
            <li class="operation type-caption">
                <span class="type" aria-hidden="true">
                    <Icon name={operationTypeIcon(operation.operationType)} size={14} />
                </span>
                <span class="op-label">{operationVerb(operation)}</span>
                {#if operation.source}
                    <span class="path" use:tooltip={{ text: operation.source, overflowOnly: true }}
                        >{basename(operation.source)}</span
                    >
                {/if}
                {#if operation.destination}
                    <span class="arrow" aria-hidden="true">&#x2192;</span>
                    <span class="path" use:tooltip={{ text: operation.destination, overflowOnly: true }}
                        >{basename(operation.destination)}</span
                    >
                {/if}
            </li>
        {/each}
    </ul>
    {/if}

    {#if hasEdits}
        <h3 class="operations-heading type-group-heading">{tString('main.quit.editsHeading')}</h3>
        <ul class="operations" aria-label={tString('main.quit.editsHeading')}>
            {#each unsentEdits as edit (edit.sessionId)}
                <li class="operation type-caption">
                    <span class="type" aria-hidden="true"><Icon name="pencil" size={14} /></span>
                    <span class="op-label edit-name" use:tooltip={{ text: edit.fileName, overflowOnly: true }}
                        >{edit.fileName}</span
                    >
                    {#if uploadedEditIds.includes(edit.sessionId)}
                        <span class="path">{tString('main.quit.editUploaded')}</span>
                    {:else if edit.serverName !== null}
                        <span class="path" use:tooltip={{ text: edit.serverName, overflowOnly: true }}
                            >{tString(edit.place === 'zip' ? 'main.quit.editPlaceZip' : 'main.quit.editPlace', { server: edit.serverName })}</span
                        >
                    {/if}
                </li>
            {/each}
        </ul>
    {/if}

    <!-- `polite`, not `assertive`: a screen reader shouldn't interrupt the user
         once a second. The label names what the number measures. -->
    <p class="countdown type-hint" aria-live="polite" aria-label={tString('main.quit.countdownAria')}>{countdown}</p>

    {#snippet footer()}
        <!-- No default button: a reflex Return quits nothing. Where Return presses the focused
             button (Windows, Linux), Keep working takes focus so Return keeps working; on the Mac
             Return does nothing here, and Escape or ⌘. keeps working (Apple's HIG). With edits and
             nothing running, no answer loses anything, so uploading them is the default. -->
        <Button variant="secondary" autoFocus={enterPressesFocusedButton()} onclick={onKeepWorking}
            >{tString(hasEdits ? 'main.quit.cancel' : 'main.quit.keepWorking')}</Button
        >
        {#if hasEdits}
            <Button variant={hasOperations ? 'danger' : 'secondary'} onclick={onQuit}
                >{tString('main.quit.keepForLater')}</Button
            >
            {#if !uploading}
                <Button variant={hasOperations ? 'danger' : 'primary'} isDefault={!hasOperations} onclick={onUploadAndQuit}
                    >{tString(goesIntoAZip ? 'main.quit.saveBackAndQuit' : 'main.quit.uploadAndQuit')}</Button
                >
            {/if}
        {:else}
            <Button variant="danger" onclick={onQuit}>{tString('main.quit.quitNow')}</Button>
        {/if}
    {/snippet}
</ModalDialog>

<style>
    .body {
        margin: 0;
        line-height: var(--font-line-height-prose);
    }

    .body + .body {
        margin-top: var(--spacing-sm);
    }

    /* A file's own name can be any length, where a verb can't. */
    .op-label.edit-name {
        flex: 0 1 auto;
        min-width: 0;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
    }

    .operations-heading {
        margin: var(--spacing-lg) 0 var(--spacing-xs);
        text-transform: uppercase;
        letter-spacing: 0.04em;
    }

    /* Capped and scrollable: a batch session can have a dozen operations, and the
       countdown below must stay on screen no matter how many. */
    .operations {
        margin: 0;
        padding: 0;
        list-style: none;
        max-height: 132px;
        overflow-y: auto;
    }

    .operation {
        display: flex;
        align-items: center;
        gap: var(--spacing-xs);
        min-width: 0;
        padding: var(--spacing-xxs) 0;
    }

    .type {
        display: flex;
        flex: none;
        color: var(--color-text-tertiary);
    }

    .op-label {
        flex: none;
        color: var(--color-text-primary);
    }

    .path {
        min-width: 0;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
    }

    .arrow {
        flex: none;
        color: var(--color-text-tertiary);
    }

    .countdown {
        margin: var(--spacing-lg) 0 0;
        line-height: var(--font-line-height-prose);
    }
</style>
