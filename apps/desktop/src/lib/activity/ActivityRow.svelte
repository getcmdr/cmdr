<script lang="ts">
    // One entry of the AI activity window: a glyph, the title, who did it, status tags, and the
    // time on the first line; the paths it touched and the notes (the model's reason, where the
    // text went) under it. Wide rows on purpose: paths and reasons wrap whole, never ellipsized,
    // so nothing hides behind a hover.
    //
    // Read-only: a plain `<li>`, no Tab stop of its own. The only control is "and N more", which
    // opens the rest of a long path list in place.
    import type { ActivityEntry } from '#lib/ipc/bindings.js'
    import Icon from '#lib/ui/Icon.svelte'
    import LinkButton from '#lib/ui/LinkButton.svelte'
    import { formatDateTime } from '#lib/settings/reactive-settings.svelte.js'
    import { activityRowView, morePathsLabel, visiblePaths } from './activity-labels'

    interface Props {
        entry: ActivityEntry
    }

    const { entry }: Props = $props()

    const view = $derived(activityRowView(entry))
    let expanded = $state(false)
    const paths = $derived(visiblePaths(view, expanded))
    const pathsId = $derived(`activity-paths-${entry.key.store}-${entry.key.id}`)
    const when = $derived(formatDateTime(Math.floor(entry.atMs / 1000)))
</script>

<li class="activity-row" data-activity-kind={entry.detail.kind}>
    <span class="glyph" aria-hidden="true"><Icon name={view.icon} size={15} /></span>
    <div class="body">
        <div class="headline">
            <span class="title type-small-heading">{view.title}</span>
            {#if view.source}
                <span class="source type-caption">{view.source}</span>
            {/if}
            {#each view.tags as tag (tag.text)}
                <span class="tag type-fine-print" data-tone={tag.tone}>{tag.text}</span>
            {/each}
            <span class="spacer"></span>
            <time class="when type-fine-print" datetime={new Date(entry.atMs).toISOString()}>{when}</time>
        </div>
        {#if paths.shown.length > 0}
            <ul class="paths type-small-note" id={pathsId}>
                {#each paths.shown as path, index (index)}
                    <li class="path">{path}</li>
                {/each}
                {#if paths.more > 0}
                    <li class="more">
                        {#if paths.expandable}
                            <LinkButton
                                aria-expanded={false}
                                aria-controls={pathsId}
                                onclick={() => {
                                    expanded = true
                                }}>{morePathsLabel(paths.more)}</LinkButton
                            >
                        {:else}
                            {morePathsLabel(paths.more)}
                        {/if}
                    </li>
                {/if}
            </ul>
        {/if}
        {#each view.notes as note, index (index)}
            <p class="note type-caption">{note}</p>
        {/each}
    </div>
</li>

<style>
    .activity-row {
        display: flex;
        gap: var(--spacing-sm);
        padding: var(--spacing-sm) var(--spacing-md);
        border-bottom: 1px solid var(--color-border-glass);
        list-style: none;
    }

    .glyph {
        display: inline-flex;
        padding-top: var(--spacing-xxs);
        color: var(--color-text-secondary);
        flex-shrink: 0;
    }

    /* One hue per kind, so the list scans by color too; the glyph's shape and the title still
       say what it is (`app.css` § AI activity kinds). */
    .activity-row[data-activity-kind='fileRead'] .glyph {
        color: var(--color-activity-read);
    }

    .activity-row[data-activity-kind='memoryWrite'] .glyph {
        color: var(--color-activity-memory);
    }

    .activity-row[data-activity-kind='quietWake'] .glyph {
        color: var(--color-activity-quiet);
    }

    .activity-row[data-activity-kind='proposal'] .glyph {
        color: var(--color-activity-proposal);
    }

    .activity-row[data-activity-kind='fileChange'] .glyph {
        color: var(--color-activity-file-change);
    }

    .activity-row[data-activity-kind='security'] .glyph {
        color: var(--color-activity-security);
    }

    .body {
        display: flex;
        flex-direction: column;
        gap: var(--spacing-xxs);
        min-width: 0;
        flex: 1;
    }

    .headline {
        display: flex;
        flex-wrap: wrap;
        align-items: baseline;
        column-gap: var(--spacing-sm);
        row-gap: var(--spacing-xxs);
    }

    .title {
        overflow-wrap: anywhere;
    }

    .tag {
        padding: 0 var(--spacing-xs);
        border-radius: var(--radius-xs);
        border: 1px solid var(--color-border-glass);
        color: var(--color-text-secondary);
        white-space: nowrap;
    }

    /* Waiting on the user: the one tag worth a glance. Warning text, never error. */
    .tag[data-tone='waiting'] {
        color: var(--color-warning-text);
    }

    .tag[data-tone='stopped'] {
        color: var(--color-text-primary);
    }

    .spacer {
        flex: 1;
    }

    .when {
        white-space: nowrap;
        font-variant-numeric: tabular-nums;
    }

    .paths {
        margin: 0;
        padding: 0;
        list-style: none;
        font-family: var(--font-mono);
    }

    .path {
        overflow-wrap: anywhere;
    }

    .more {
        font-family: var(--font-system);
    }

    .note {
        margin: 0;
        overflow-wrap: anywhere;
    }
</style>
