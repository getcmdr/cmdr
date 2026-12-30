<script lang="ts">
    /**
     * What a crash or a force quit cut off: one job by what its queue row said, several by their
     * count and the newest one. It says only what's known: that they didn't finish, and for a
     * transfer that what had arrived stays. ❌ Nothing about half copies: the cleanup may not have
     * reached their drive yet.
     */
    import type { InterruptedJobs } from '#lib/ipc/bindings.js'
    import Button from '#lib/ui/Button.svelte'
    import ToastActions from '#lib/ui/toast/ToastActions.svelte'
    import { dismissToast } from '#lib/ui/toast/index.js'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { formatInteger } from '#lib/intl/number-format.js'
    import { openOperationLog } from '#lib/operation-log/operation-log-trigger.svelte.js'
    import { itemsPhrase, operationVerb, shownLocation } from './queue/row-items'
    import { reversalLabelKey, rollbackConfirmVariant } from './reversal-wording'

    interface Props {
        /** Dedup id of this toast; lets the actions get out of their own way. */
        toastId: string
        jobs: InterruptedJobs
    }

    const { toastId, jobs }: Props = $props()

    const items = $derived(jobs.summary.items)
    const action = $derived(
        jobs.reverses === null
            ? operationVerb({ operationType: jobs.operationType, items })
            : tString(reversalLabelKey(rollbackConfirmVariant(jobs.reverses), null)),
    )
    const what = $derived(items === null ? (jobs.summary.source ?? '') : itemsPhrase(items))
    const where = $derived(items === null ? jobs.summary.destination : items.to)
    const job = $derived.by(() => {
        if (what === '') return action
        return where
            ? tString('operationLog.interrupted.jobTo', { action, what, place: shownLocation(where) })
            : tString('operationLog.interrupted.job', { action, what })
    })
    /** Whether files arrive somewhere one by one. A zip changes whole or not at all. */
    const keepsWhatArrived = $derived(
        jobs.reverses === null &&
            (items?.zipEdit ?? null) === null &&
            ['copy', 'move', 'sync'].includes(jobs.operationType),
    )

    function openLog(): void {
        void openOperationLog()
        dismissToast(toastId)
    }
</script>

<div>
    <span class="type-small-heading"
        >{tString('operationLog.interrupted.title', { count: jobs.count, countText: formatInteger(jobs.count) })}</span
    >
    <span class="job"
        >{#if jobs.count > 1}{tString('operationLog.interrupted.newest')}{' '}{/if}{job}</span
    >
    {#if keepsWhatArrived}
        <span class="notice-detail">{tString('operationLog.interrupted.arrivedStays')}</span>
    {/if}
    <ToastActions>
        <Button
            variant="secondary"
            size="mini"
            onclick={() => {
                dismissToast(toastId)
            }}>{tString('operationLog.interrupted.dismiss')}</Button
        >
        <Button variant="primary" size="mini" onclick={openLog}>{tString('operationLog.interrupted.open')}</Button>
    </ToastActions>
</div>

<style>
    /* A long path breaks anywhere instead of widening the toast. */
    .job {
        display: block;
        overflow-wrap: anywhere;
        user-select: text;
    }
</style>
