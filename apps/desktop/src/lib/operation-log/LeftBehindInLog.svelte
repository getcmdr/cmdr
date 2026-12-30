<script lang="ts">
    /**
     * The files a copy or move left behind, above its item tree: rolling back reaches only what was
     * transferred, so these aren't in the tree and have no checkbox. ❌ No Retry here.
     */
    import type { ExecutionStatus, LoggedNotTransferred, OpKind } from '#lib/ipc/bindings.js'
    import { getOperationLogDetail } from '#lib/tauri-commands/index.js'
    import { getAppLogger } from '#lib/logging/logger.js'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { formatInteger } from '#lib/intl/number-format.js'
    import LeftFilesTree from '#lib/file-operations/partly-done/LeftFilesTree.svelte'
    import { leftFilesInLog } from '#lib/file-operations/partly-done/left-files.js'

    interface Props {
        opId: string
        status: ExecutionStatus
        kind: OpKind
    }

    const { opId, status, kind }: Props = $props()

    const log = getAppLogger('operationLog')
    /** The list and whose it is, so the cursor moving on never shows it under another operation. */
    let read = $state.raw<{ opId: string; list: LoggedNotTransferred | null } | null>(null)

    /** Waits out a cursor on its way down the list, like the tree does. */
    const SETTLE_MS = 120

    $effect(() => {
        const asked = opId
        if ((kind !== 'copy' && kind !== 'move') || status === 'queued' || status === 'running') return
        const timer = setTimeout(() => {
            getOperationLogDetail(asked, 0, 0)
                .then((detail) => {
                    if (asked === opId) read = { opId: asked, list: detail?.notTransferred ?? null }
                })
                .catch((error: unknown) => {
                    log.warn('Reading what op={opId} left behind went wrong: {error}', { opId: asked, error })
                })
        }, SETTLE_MS)
        return () => {
            clearTimeout(timer)
        }
    })

    const list = $derived(read?.opId === opId ? read.list : null)
    const heading = $derived(
        list === null
            ? ''
            : tString('operationLog.detail.leftBehind', { count: list.files, countText: formatInteger(list.files) }),
    )
</script>

{#if list !== null && list.files > 0}
    <div class="left-behind">
        <p class="heading type-caption">{heading}</p>
        {#key opId}<LeftFilesTree left={leftFilesInLog(list)} inLog />{/key}
    </div>
{/if}

<style>
    .left-behind {
        display: flex;
        flex-direction: column;
        flex: 0 1 auto;
        gap: var(--spacing-xs);
        max-height: 45%;
        min-height: 0;
        padding: var(--spacing-sm) var(--spacing-md);
        border-bottom: 1px solid var(--color-border-subtle);
    }

    .heading {
        margin: 0;
        color: var(--color-text-primary);
    }
</style>
