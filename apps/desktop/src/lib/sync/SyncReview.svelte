<script lang="ts">
    /**
     * The review step of Synchronize folders: what Start will do, grouped by kind, before
     * anything runs. "Older files replace newer ones" leads; deletes say where they go (the
     * Trash, a dated set-aside folder, or for good on a side with no Trash). What the guards
     * refuse stands on top and keeps Start disabled; their cautions follow the groups. Where the
     * removal limit is all they refuse, its box carries the switch that takes the person's word for
     * this one plan (`shown-review.svelte.ts`).
     * Renders only: the groups, the routes, and the guards are the backend's `sync_summary`.
     */
    import Icon from '#lib/ui/Icon.svelte'
    import Size from '#lib/ui/Size.svelte'
    import Switch from '#lib/ui/Switch.svelte'
    import type { IconName } from '#lib/ui/icons/icon-map.js'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { formatInteger } from '#lib/intl/number-format.js'
    import type { SummaryGroup, SyncDeleteVia, SyncReview, SyncSide } from '#lib/tauri-commands/sync.js'
    import { guardText, warningText } from './sync-labels'

    interface Props {
        review: SyncReview
        /** The deletes past the limit to ask about (`null`: no switch), and whether the person said yes. */
        acceptance: { removals: number | null; accepted: boolean }
        /** A start or a re-compare is on its way: the switch waits. */
        busy: boolean
        onAccept: (on: boolean) => void
    }

    const { review, acceptance, busy, onAccept }: Props = $props()

    interface GroupRow {
        id: string
        icon: IconName
        tone: 'caution' | 'copy' | 'toRight' | 'toLeft' | 'delete'
        title: string
        note: string | null
        group: SummaryGroup
    }

    function deleteRows(side: SyncSide, via: SyncDeleteVia, soft: SummaryGroup, hard: SummaryGroup): GroupRow[] {
        const rows: GroupRow[] = []
        // A set-aside delete counts in the soft group: it can be taken back, like the Trash.
        rows.push({
            id: `soft-${side}`,
            icon: 'trash-2',
            tone: 'delete',
            title: via === 'keepInDatedFolder' ? tString('sync.review.setAside', { side }) : tString('sync.review.trash', { side }),
            note: via === 'keepInDatedFolder' ? tString('sync.review.setAsideNote') : null,
            group: soft,
        })
        const count = hard.files + hard.folders
        rows.push({
            id: `hard-${side}`,
            icon: 'x',
            tone: 'delete',
            title: tString('sync.review.permanent', { side }),
            note: tString('sync.review.permanentNote', { count, countText: formatInteger(count) }),
            group: hard,
        })
        return rows
    }

    const groups = $derived.by((): GroupRow[] => {
        const { summary, deletes } = review
        const all: GroupRow[] = [
            { id: 'older', icon: 'triangle-alert', tone: 'caution', title: tString('sync.review.olderOverwritesNewer'), note: null, group: summary.olderOverwritesNewer },
            { id: 'overwrites', icon: 'copy', tone: 'copy', title: tString('sync.review.overwrites'), note: null, group: summary.overwrites },
            { id: 'toRight', icon: 'arrow-right', tone: 'toRight', title: tString('sync.review.copiesToRight'), note: null, group: summary.copiesToRight },
            { id: 'toLeft', icon: 'arrow-left', tone: 'toLeft', title: tString('sync.review.copiesToLeft'), note: null, group: summary.copiesToLeft },
            ...deleteRows('left', deletes.left, summary.trashLeft, summary.permanentLeft),
            ...deleteRows('right', deletes.right, summary.trashRight, summary.permanentRight),
        ]
        return all.filter((row) => row.group.files + row.group.folders > 0)
    })

    const refusals = $derived(review.guards.refusals.map(guardText))
    const warnings = $derived(
        review.guards.warnings.map(warningText).filter((text): text is string => text !== null),
    )
    const undecided = $derived(review.summary.undecided)
</script>

<div class="review">
    <p class="intro type-description">{tString('sync.review.intro')}</p>

    {#if refusals.length > 0}
        <div class="refused">
            <div role="alert"><ul class="refusals">
                {#each refusals as text (text)}
                    <li class="refusal">
                        <span class="glyph" aria-hidden="true"><Icon name="circle-x" size={16} /></span>
                        <span>{text}</span>
                    </li>
                {/each}
            </ul></div>
            {#if acceptance.removals !== null}
                <div class="accept">
                    <!-- A function binding, so the switch shows the word that was taken, ❌ never its own memory of a press. -->
                    <Switch bind:checked={() => acceptance.accepted, (on: boolean) => { onAccept(on) }} disabled={busy}>
                        {tString('sync.guard.deleteAnyway', { count: acceptance.removals, countText: formatInteger(acceptance.removals) })}
                    </Switch>
                </div>
            {/if}
        </div>
    {/if}

    {#if groups.length === 0}
        <p class="nothing" role="status">{tString('sync.review.nothing')}</p>
    {:else}
        <ul class="groups">
            {#each groups as row (row.id)}
                <li class="group" data-tone={row.tone}>
                    <span class="glyph" aria-hidden="true"><Icon name={row.icon} size={16} /></span>
                    <span class="group-text">
                        <span class="group-title">{row.title}</span>
                        {#if row.note}<span class="group-note type-caption">{row.note}</span>{/if}
                    </span>
                    <span class="group-counts type-caption">
                        {#if row.group.files > 0}<span>{tString('sync.review.files', { count: row.group.files, countText: formatInteger(row.group.files) })}</span>{/if}
                        {#if row.group.folders > 0}<span>{tString('sync.review.folders', { count: row.group.folders, countText: formatInteger(row.group.folders) })}</span>{/if}
                        {#if row.group.bytes > 0}<Size bytes={row.group.bytes} />{/if}
                    </span>
                </li>
            {/each}
        </ul>
    {/if}

    {#if undecided > 0}
        <p class="undecided type-caption">{tString('sync.review.undecided', { count: undecided, countText: formatInteger(undecided) })}</p>
    {/if}

    {#if warnings.length > 0}
        <ul class="warnings">
            {#each warnings as text (text)}
                <li class="warning type-caption">
                    <span class="glyph" aria-hidden="true"><Icon name="triangle-alert" size={14} /></span>
                    <span>{text}</span>
                </li>
            {/each}
        </ul>
    {/if}
</div>

<style>
    .review {
        display: flex;
        flex-direction: column;
        gap: var(--spacing-md);
        min-height: 0;
        overflow-y: auto;
    }

    .intro,
    .nothing,
    .undecided {
        margin: 0;
    }

    ul {
        display: flex;
        flex-direction: column;
        margin: 0;
        padding: 0;
        list-style: none;
    }

    .groups {
        border: 1px solid var(--color-border-subtle);
        border-radius: var(--radius-md);
        background: var(--color-bg-secondary);
    }

    .group {
        display: flex;
        align-items: center;
        gap: var(--spacing-md);
        padding: var(--spacing-sm) var(--spacing-md);
    }

    .group + .group {
        border-top: 1px solid var(--color-border-subtle);
    }

    .glyph {
        display: inline-flex;
        flex-shrink: 0;
    }

    .group[data-tone='copy'] .glyph {
        color: var(--color-accent-text);
    }

    /* The list's and the show filters' arrow colors. */
    .group[data-tone='toRight'] .glyph {
        color: var(--color-sync-to-right);
    }

    .group[data-tone='toLeft'] .glyph {
        color: var(--color-sync-to-left);
    }

    .group[data-tone='delete'] .glyph {
        color: var(--color-error-text);
    }

    .group[data-tone='caution'] .glyph {
        color: var(--color-warning-text);
    }

    .group-text {
        display: flex;
        flex-direction: column;
        flex: 1 1 auto;
        min-width: 0;
    }

    .group-note {
        color: var(--color-text-secondary);
    }

    .group-counts {
        display: flex;
        gap: var(--spacing-sm);
        flex-shrink: 0;
        color: var(--color-text-secondary);
        white-space: nowrap;
    }

    /* One box for everything that stops the run, with the switch that answers it inside. */
    .refused {
        display: flex;
        flex-direction: column;
        gap: var(--spacing-sm);
        padding: var(--spacing-sm) var(--spacing-md);
        border: 1px solid var(--color-error-border);
        border-radius: var(--radius-md);
        background: var(--color-error-bg);
        color: var(--color-text-primary);
    }

    .refusals {
        gap: var(--spacing-sm);
    }

    .refusal {
        display: flex;
        align-items: flex-start;
        gap: var(--spacing-sm);
    }

    /* Under the text, past the glyph. */
    .accept {
        display: flex;
        padding-left: calc(16px + var(--spacing-sm));
    }

    .refusal .glyph {
        color: var(--color-error-text);
    }

    .warnings {
        gap: var(--spacing-xs);
    }

    .warning {
        display: flex;
        align-items: flex-start;
        gap: var(--spacing-sm);
    }

    .warning .glyph {
        color: var(--color-warning-text);
    }
</style>
