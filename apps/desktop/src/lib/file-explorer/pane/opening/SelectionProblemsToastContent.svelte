<script lang="ts">
    /**
     * The one message after Enter opened a selection and some of its files stayed closed: how
     * many of how many, then each reason with the first few names under it (`closed-files.ts`).
     * It stays until closed, since nothing else says which files those were.
     */
    import type { ClosedFile } from '#lib/tauri-commands/index.js'
    import { formatInteger } from '#lib/intl/number-format.js'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { groupClosedFiles } from './closed-files'

    interface Props {
        closed: ClosedFile[]
        /** How many files were selected. */
        total: number
    }

    const { closed, total }: Props = $props()

    const groups = $derived(groupClosedFiles(closed))
</script>

<div class="content">
    <strong class="title type-small-heading"
        >{tString('fileExplorer.openSelection.stayedClosed', {
            count: closed.length,
            countText: formatInteger(closed.length),
            totalText: formatInteger(total),
        })}</strong
    >
    {#each groups as group (group.reason)}
        <div class="group">
            <span>{group.reason}</span>
            <ul>
                {#each group.names as name, index (index)}
                    <li>{name}</li>
                {/each}
                {#if group.more > 0}
                    <li class="more">
                        {tString('fileOperations.lockedSources.moreItems', {
                            count: group.more,
                            countText: formatInteger(group.more),
                        })}
                    </li>
                {/if}
            </ul>
        </div>
    {/each}
</div>

<style>
    .group {
        color: var(--color-text-primary);
    }

    ul {
        margin: 0;
        padding-left: var(--spacing-lg);
    }

    li {
        color: var(--color-text-secondary);
        overflow-wrap: anywhere;
    }

    .more {
        list-style: none;
    }
</style>
