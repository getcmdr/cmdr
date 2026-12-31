<script lang="ts">
    import { onDestroy } from 'svelte'
    import { createFile, type Initiator } from '#lib/tauri-commands/index.js'
    import { CreateSubmission } from '#lib/file-operations/create-submission.svelte.js'
    import { NewEntryNameCheck } from '#lib/file-operations/new-entry-name-check.svelte.js'
    import NewEntryNameField from '#lib/file-operations/NewEntryNameField.svelte'
    import StillCreatingNotice from '#lib/file-operations/StillCreatingNotice.svelte'
    import { bindCreateWait } from '#lib/file-operations/create-wait.svelte.js'
    import type { CreateConfirmer } from '#lib/file-explorer/pane/dialogs/dialog-props.js'
    import ModalDialog from '#lib/ui/ModalDialog.svelte'
    import type { ToolInitiator } from '#lib/ui/started-elsewhere-guard.js'
    import Button from '#lib/ui/Button.svelte'
    import { tString } from '#lib/intl/messages.svelte.js'

    interface Props {
        /** The directory in which to create the new file */
        currentPath: string
        /** Listing ID of the current directory (for conflict checking) */
        listingId: string
        /** Whether hidden files are shown (affects index lookups) */
        showHiddenFiles: boolean
        /** Pre-fill name (full filename with extension, or empty) */
        initialName: string
        /** Typed before the dialog was up (`pending-press-keys.ts`): it stands in for `initialName`, as if typed over it. */
        typedName?: string
        /** Volume ID for the filesystem (like "root" for local, "mtp-336592896:65537" for MTP) */
        volumeId: string
        /** Who triggered this create (`aiClient` for the MCP `create_file_in_pane` tool). */
        initiator: Initiator
        /** Who to name when this opened by itself under the arming guard (`ModalDialog`). */
        startedBy?: ToolInitiator
        /** Hands this dialog's OK to the dialog state, for the MCP `dialog_confirm`. */
        registerConfirmer?: (confirm: CreateConfirmer) => () => void
        onCreated: (fileName: string) => void
        onCancel: () => void
    }

    const {
        currentPath,
        listingId,
        showHiddenFiles,
        initialName,
        typedName,
        volumeId,
        initiator,
        startedBy,
        registerConfirmer,
        onCreated,
        onCancel,
    }: Props = $props()

    let fileName = $state(typedName ?? initialName)

    // Name validation + clash lookup; `NewEntryNameField` runs its lifecycle.
    const check = new NewEntryNameCheck({
        currentPath,
        volumeId,
        listingId,
        showHiddenFiles,
        getName: () => fileName,
    })

    // OK to how the create really ended, slow volumes included.
    const submission = new CreateSubmission({
        kind: 'file',
        create: (name, wait) => createFile(currentPath, name, volumeId, initiator, wait),
        onCreated,
        onRefused: (refusal) => {
            check.showRefusal(refusal)
        },
    })

    // A create waiting for a share that dropped: the notice says so, and Cancel stops the wait.
    const outageWait = bindCreateWait(submission, () => {
        onCancel()
    })

    // An MCP `dialog_confirm` is the OK button, under the name it brings.
    const unregisterConfirmer = registerConfirmer?.((name) => {
        if (name !== undefined) fileName = name
        return submission.pressFromTool(fileName.trim(), check)
    })

    // A create still running carries on; its end no longer steers this dialog.
    onDestroy(() => {
        unregisterConfirmer?.()
        submission.close()
    })

    const isValid = $derived(fileName.trim().length > 0 && !check.errorMessage)

    async function handleConfirm() {
        const trimmed = fileName.trim()
        // Waits for the answer about this text, so a press right after a fix isn't dropped.
        if (!(await check.confirm(trimmed)).acceptable) return
        // Typed on while it was checked: that answer is about a name no longer in the field.
        if (fileName.trim() !== trimmed) return
        await submission.submit(trimmed)
    }

    function handleKeydown(event: KeyboardEvent) {
        if (event.key === 'Enter') {
            // Claimed, so `ModalDialog` doesn't press the default button too.
            event.preventDefault()
            void handleConfirm()
        }
    }
</script>

<ModalDialog
    titleId="new-file-title"
    onkeydown={handleKeydown}
    dialogId="new-file-confirmation"
    {startedBy}
    onclose={onCancel}
    containerStyle="width: 400px"
    resizable="horizontal"
>
    {#snippet title()}{tString('fileOperations.mkfile.title')}{/snippet}

    <div class="dialog-body">
        <NewEntryNameField
            kind="file"
            {currentPath}
            {volumeId}
            {check}
            keepTyping={typedName !== undefined}
            bind:value={fileName}
            onSubmit={() => void handleConfirm()}
        />

        {#if submission.phase === 'stillCreating'}
            <StillCreatingNotice
                name={submission.submittedName}
                kind="file"
                since={submission.submittedAt}
                waitingFor={outageWait.waitingFor}
                openByHand={outageWait.openByHand}
            />
        {/if}
    </div>

    {#snippet footer()}
        <Button variant="secondary" onclick={outageWait.pressCancel}>{tString(outageWait.cancelButtonKey)}</Button>
        <Button
            variant="primary"
            isDefault
            onclick={() => void handleConfirm()}
            disabled={!isValid || check.isChecking || submission.busy}>{tString('fileOperations.button.ok')}</Button
        >
    {/snippet}
</ModalDialog>
