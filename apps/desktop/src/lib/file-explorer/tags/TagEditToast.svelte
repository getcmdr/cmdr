<script lang="ts">
    /**
     * The toast after a tag editor apply: what changed, and Undo, which rolls back the ONE
     * operation the apply journaled (`rollbackOperation`, the history's own reversal), so every
     * item gets its exact previous tags back.
     */
    import Button from '#lib/ui/Button.svelte'
    import ToastActions from '#lib/ui/toast/ToastActions.svelte'
    import { addToast, dismissToast } from '#lib/ui/toast/index.js'
    import { nextStepToast } from '#lib/ui/toast/next-step-toast.js'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { formatInteger } from '#lib/intl/number-format.js'
    import { rollbackOperation } from '#lib/tauri-commands/index.js'
    import { asRollbackRefusal } from '#lib/operation-log/rollback-refusal.js'
    import { rollbackRefusalNotice } from '#lib/operation-log/operation-log-labels.js'

    interface Props {
        toastId: string
        /** How many items changed. */
        changed: number
        /** The operation the apply journaled. */
        operationId: string
    }

    const { toastId, changed, operationId }: Props = $props()
    let undoing = $state(false)

    async function undo(): Promise<void> {
        if (undoing) return
        undoing = true
        try {
            await rollbackOperation(operationId, 'user')
            dismissToast(toastId)
            addToast(tString('fileExplorer.tagEditor.undone'), { level: 'info' })
        } catch (e) {
            dismissToast(toastId)
            const refusal = asRollbackRefusal(e)
            addToast(tString(rollbackRefusalNotice(refusal)), {
                level: 'warn',
                // "Connect the drive…": the only refusal here that asks for something.
                ...(refusal?.kind === 'volumeUnavailable' ? nextStepToast('tag-undo-refused') : {}),
            })
        }
    }
</script>

<div class="content">
    <span class="message">{tString('fileExplorer.tagEditor.applied', { count: changed, countText: formatInteger(changed) })}</span>
    <ToastActions>
        <Button size="mini" variant="secondary" ariaDisabled={undoing} onclick={() => void undo()}
            >{tString('fileExplorer.tagEditor.undo')}</Button
        >
    </ToastActions>
</div>

<style>
    .message {
        color: var(--color-text-primary);
    }
</style>
