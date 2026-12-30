<script lang="ts">
    /**
     * What a crash, a force quit, or a power cut cut off. One job: what happened, how its files are now,
     * and what to do. Several: how many, the first ones by name, and what to do. The words and why
     * they're true: `interrupted-job-words.ts`.
     */
    import type { InterruptedJob } from '#lib/ipc/bindings.js'
    import Button from '#lib/ui/Button.svelte'
    import ToastActions from '#lib/ui/toast/ToastActions.svelte'
    import { dismissToast } from '#lib/ui/toast/index.js'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { formatInteger } from '#lib/intl/number-format.js'
    import { openOperationLog } from '#lib/operation-log/operation-log-trigger.svelte.js'
    import { JOBS_NAMED, cutOffTitle, listedJob, logOffer, loneJobLines, severalNow } from './interrupted-job-words'

    interface Props {
        /** Dedup id of this toast; lets the actions get out of their own way. */
        toastId: string
        /** Never empty. */
        jobs: InterruptedJob[]
    }

    const { toastId, jobs }: Props = $props()

    const lone = $derived(jobs.length === 1 ? jobs[0] : null)
    const loneLines = $derived(lone ? loneJobLines(lone) : [])
    const more = $derived(jobs.length - JOBS_NAMED)
    const log = $derived(logOffer(jobs))

    function dismiss(): void {
        dismissToast(toastId)
    }

    function openLog(): void {
        void openOperationLog()
        dismiss()
    }
</script>

<div>
    {#if lone}
        <span class="type-small-heading">{cutOffTitle(lone)}</span>
        <span class="line">{loneLines[0]}</span>
        {#if loneLines[1]}
            <span class="line">{loneLines[1]}</span>
        {/if}
    {:else}
        <span class="type-small-heading"
            >{tString('operationLog.interrupted.title', {
                count: jobs.length,
                countText: formatInteger(jobs.length),
            })}</span
        >
        <span class="line">{tString('operationLog.interrupted.severalHappened')}</span>
        <ul>
            {#each jobs.slice(0, JOBS_NAMED) as job, index (index)}
                <li>{listedJob(job)}</li>
            {/each}
            {#if more > 0}
                <li>{tString('operationLog.interrupted.more', { count: more, countText: formatInteger(more) })}</li>
            {/if}
        </ul>
        <span class="line">{severalNow(jobs)}</span>
    {/if}
    <ToastActions>
        {#if log === 'first'}
            <Button variant="secondary" size="mini" onclick={dismiss}
                >{tString('operationLog.interrupted.dismiss')}</Button
            >
            <Button variant="primary" size="mini" onclick={openLog}>{tString('operationLog.interrupted.open')}</Button>
        {:else}
            {#if log === 'quiet'}
                <Button variant="secondary" size="mini" onclick={openLog}
                    >{tString('operationLog.interrupted.open')}</Button
                >
            {/if}
            <Button variant="primary" size="mini" onclick={dismiss}>{tString('operationLog.interrupted.dismiss')}</Button
            >
        {/if}
    </ToastActions>
</div>

<style>
    /* A long path breaks anywhere instead of widening the toast. */
    .line,
    ul {
        display: block;
        margin: var(--spacing-xs) 0 0;
        overflow-wrap: anywhere;
        user-select: text;
    }

    ul {
        padding-left: var(--spacing-lg);
        list-style: disc;
    }
</style>
