<script lang="ts">
    /**
     * One informing line of the drive status menu: what it's about at the left, its value at the
     * right, and under them a running scan's live checklist and the notes. The words are
     * `drive-status.ts`'s.
     *
     * A screen reader gets the whole line as one sentence after another (`DriveStatusFact.spoken`,
     * the checklist included), and the drawn one is hidden from it.
     */
    import { getVolumeActivity, getVolumeAggregation, placeholderActivity } from '#lib/indexing/index.js'
    import IndexingDriveRow from '#lib/indexing/IndexingDriveRow.svelte'
    import type { DriveStatusFact } from './drive-status'

    interface Props {
        fact: DriveStatusFact
        volumeId: string
        driveName: string
    }

    const { fact, volumeId, driveName }: Props = $props()

    // Between a scan's start and its first tick, and through the catch-up step, there's no live
    // entry; the checklist then reads its state from the phase alone.
    const activity = $derived(getVolumeActivity(volumeId) ?? placeholderActivity(volumeId))
</script>

<span class="sr-only">{fact.spoken}</span>
<div class="fact" aria-hidden="true">
    <div class="headline">
        <span class="title type-small-heading">{fact.title}</span>
        <span class="value" class:is-waits={fact.tone === 'waits'} class:is-stopped={fact.tone === 'stopped'}>{fact.value}</span>
    </div>
    {#if fact.showsProgress}
        <div class="progress">
            <IndexingDriveRow {activity} aggregation={getVolumeAggregation(volumeId)} {driveName} showHeading={false} />
        </div>
    {/if}
    {#each fact.notes as note (note)}
        <p class="note">{note}</p>
    {/each}
</div>

<style>
    .fact {
        flex: 1;
        min-width: 0;
        /* The menu cuts its labels to one line; a note wraps. */
        white-space: normal;
        line-height: var(--font-line-height-normal);
    }

    .headline {
        display: flex;
        align-items: baseline;
        justify-content: space-between;
        gap: var(--spacing-sm);
    }

    .title {
        flex-shrink: 0;
    }

    .value {
        text-align: end;
        color: var(--color-text-secondary);
    }

    .value.is-waits {
        color: var(--color-warning-text);
    }

    .value.is-stopped {
        color: var(--color-error-text);
    }

    .progress {
        margin-top: var(--spacing-xs);
    }

    .note {
        margin: var(--spacing-xxs) 0 0;
        color: var(--color-text-secondary);
    }
</style>
