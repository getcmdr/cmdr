<script lang="ts">
    /** What more than three notices of files left behind collapse into. The count is read live, as in
     *  `OperationFailuresToastContent`. */
    import OperationFailureToastBody from './OperationFailureToastBody.svelte'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { formatInteger } from '#lib/intl/number-format.js'
    import { getMainWindowOperationRows } from '#lib/file-operations/queue/main-window-operations.svelte.js'

    interface Props {
        toastId: string
    }

    const { toastId }: Props = $props()

    const count = $derived(getMainWindowOperationRows().filter((row) => row.snapshot.status === 'partly_done').length)
</script>

<OperationFailureToastBody
    {toastId}
    title={tString('fileOperations.partlyDone.toastMany', { count, countText: formatInteger(count) })}
/>
