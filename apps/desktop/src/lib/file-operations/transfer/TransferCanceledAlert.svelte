<script lang="ts">
    /**
     * What the progress dialog says once a Cancel pressed there has landed, and the way on: "Move the rest" for a
     * move that left files in both places, "Copy the rest" for a copy. OK leaves everything as it is.
     *
     * The canceled job is in no list, so whether its rest can start is asked here (`getKeptOperation`), and the press
     * is the queue's own Retry. `DETAILS.md` § "The rest of a canceled job".
     */
    import { onMount } from 'svelte'
    import AlertDialog from '#lib/ui/AlertDialog.svelte'
    import Button from '#lib/ui/Button.svelte'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { getKeptOperation } from '#lib/tauri-commands/index.js'
    import { getAppLogger } from '#lib/logging/logger.js'
    import type { TransferOperationType } from '#lib/file-explorer/types.js'
    import type { FolderNames } from '../queue/row-items'
    import { answerDecisionKey, DECISION_KEYS_ARM_MS, ERROR_KEYS } from '../decision-keys'
    import { showStartedRetry } from '../partly-done/started-retries'
    import { createStayedRetry } from '../partly-done/stayed-retry.svelte'
    import { leftRestOfCut } from './cut-rest.svelte'
    import { canceledMessage, canceledTitle, type CancelAcknowledgement } from './transfer-done-summary'

    interface Props {
        canceled: CancelAcknowledgement
        operationId: string | null
        extracted: boolean
        /** Where it ran, for the dialog of its rest. */
        sourcePath: string
        destinationPath: string | null
        names: FolderNames
        /** Closes this and the dialog behind it. */
        onClose: () => void
    }

    const { canceled, operationId, extracted, sourcePath, destinationPath, names, onClose }: Props = $props()

    const log = getAppLogger('transferProgress')

    const operationType = $derived<TransferOperationType>(canceled.operationType === 'move' ? 'move' : 'copy')

    /** ❗ On the button, since the alert's own description is the message alone: a press removes originals. */
    const REST_ID = 'canceled-alert-rest'

    let canGoOn = $state(false)
    /** The backend answered, or there was nothing to ask. */
    let isKnown = $state(false)
    let armed = $state(false)
    onMount(() => {
        const timer = setTimeout(() => {
            armed = true
        }, DECISION_KEYS_ARM_MS)
        const mayHaveRest = canceled.operationType === 'move' || canceled.operationType === 'copy'
        if (mayHaveRest && operationId !== null) {
            getKeptOperation(operationId)
                .then((kept) => {
                    canGoOn = kept?.status === 'cancelled' && kept.canRetry
                })
                .catch((error: unknown) => {
                    log.warn('Could not ask for the rest of the canceled op={operationId}: {error}', { operationId, error })
                })
                .finally(() => {
                    isKnown = true
                })
        } else {
            isKnown = true
        }
        return () => {
            clearTimeout(timer)
        }
    })

    const rest = createStayedRetry({
        operationId: () => operationId,
        operationType: () => operationType,
        onStarted: (started) => {
            const type = operationType
            const [source, destination] = [sourcePath, destinationPath]
            const folders = names
            // ❗ Close first: Show refuses while a dialog is up. And every prop is read before it.
            onClose()
            showStartedRetry({
                operationId: started,
                operationType: type,
                sourcePath: source,
                destinationPath: destination,
                names: folders,
                reverses: null,
                zipEdit: null,
            })
        },
    })

    /** ❗ One way on, ❌ never two: pasting again is for where the button isn't. Said once that's known, or it
     *  would flash by before the button. */
    const saysPasteAgain = $derived(isKnown && !canGoOn && leftRestOfCut(operationId))

    const restLabel = $derived(
        tString(operationType === 'move' ? 'fileOperations.partlyDone.moveRest' : 'fileOperations.partlyDone.copyRest'),
    )

    /** The alert can come up mid-keystroke, so R waits a moment, as in the stop dialog. */
    function handleKeydown(event: KeyboardEvent): void {
        if (!armed) return
        const goOn = { key: ERROR_KEYS.retry, enabled: canGoOn && !rest.starting, run: () => void rest.press() }
        answerDecisionKey(event, [goOn], 'Enter')
    }
</script>

<AlertDialog
    title={canceledTitle(canceled, { extracted })}
    message={canceledMessage(canceled, { extracted, restIsCut: saysPasteAgain })}
    {onClose}
    onkeydown={handleKeydown}
    action={canGoOn ? action : undefined}
>
    {#if canGoOn && operationType === 'move'}
        <p id={REST_ID} class="rest">{tString('fileOperations.transferProgress.canceledMoveRest', { button: restLabel })}</p>
    {/if}
    {#if rest.refusal !== null}<p class="refusal type-small" role="alert">{rest.refusal}</p>{/if}
</AlertDialog>

{#snippet action()}
    <Button
        variant="secondary"
        onclick={() => void rest.press()}
        ariaDisabled={rest.starting}
        keyHint={ERROR_KEYS.retry}
        aria-keyshortcuts={ERROR_KEYS.retry}
        aria-describedby={operationType === 'move' ? REST_ID : undefined}
        >{rest.starting ? tString('fileOperations.transferProgress.titleStarting') : restLabel}</Button
    >
{/snippet}

<style>
    .rest,
    .refusal {
        margin: var(--spacing-sm) 0 0;
    }

    .rest {
        color: var(--color-text-secondary);
    }

    .refusal {
        color: var(--color-warning-text);
    }
</style>
