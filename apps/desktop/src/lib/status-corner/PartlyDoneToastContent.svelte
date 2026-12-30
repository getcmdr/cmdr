<script lang="ts">
    /**
     * The main window's notice that a job in the background left files behind: the count, why, and a way to
     * the list. It never goes on its own. ❌ No Retry: what's in the way usually has to be fixed first.
     */
    import Button from '#lib/ui/Button.svelte'
    import ToastActions from '#lib/ui/toast/ToastActions.svelte'
    import { dismissToast } from '#lib/ui/toast/index.js'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { getAppLogger } from '#lib/logging/logger.js'
    import { requestForegroundOperation, type OperationSnapshot } from '#lib/tauri-commands/index.js'
    import { factsOfRow, leftSentence, partlyDoneTitle, reasonsInShort } from '#lib/file-operations/partly-done/partly-done-wording.js'
    import { broughtBeforeSentences } from '#lib/file-operations/transfer/brought-before.js'
    import { joinSentences } from '#lib/intl/sentence-join.js'
    import { locationName, operationVerb } from '#lib/file-operations/queue/row-items.js'

    interface Props {
        toastId: string
        /** The kept row as it was when the job ended. It can't change. */
        snapshot: OperationSnapshot
    }

    const { toastId, snapshot }: Props = $props()

    const log = getAppLogger('queue')
    const facts = $derived(factsOfRow(snapshot))
    const title = $derived(facts === null ? operationVerb(snapshot) : partlyDoneTitle(facts))
    const list = $derived(snapshot.notTransferred)
    const stayed = $derived(
        leftSentence(
            { isMove: snapshot.operationType === 'move', left: list?.files ?? 0 },
            locationName(snapshot.items?.from ?? snapshot.source ?? ''),
        ),
    )
    /** What the job before it had brought, after "Copy the rest": without it the title's count looks short. */
    const before = $derived(broughtBeforeSentences(list?.tally?.broughtBefore, snapshot.operationType === 'move'))
    const why = $derived(reasonsInShort(list?.reasons ?? []))

    function showFiles(): void {
        dismissToast(toastId)
        requestForegroundOperation(snapshot.operationId).catch((error: unknown) => {
            log.warn('Could not show what op={operationId} left behind: {error}', {
                operationId: snapshot.operationId,
                error,
            })
        })
    }
</script>

<div data-toast="operation-partly-done">
    <span class="title type-small-heading">{title}</span>
    <p>{joinSentences([...before, stayed, ...(why === null ? [] : [`${why}.`])])}</p>
    <ToastActions>
        <Button size="mini" variant="secondary" onclick={showFiles}>{tString('fileOperations.partlyDone.showFiles')}</Button>
    </ToastActions>
</div>

<style>
    p {
        margin: 0;
        overflow-wrap: anywhere;
        color: var(--color-text-secondary);
    }
</style>
