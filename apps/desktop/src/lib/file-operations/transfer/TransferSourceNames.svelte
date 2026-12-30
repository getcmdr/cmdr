<script lang="ts">
    /**
     * The items a transfer takes, by name: for one nobody picked in a pane just now (`doubt`),
     * so the person sees WHAT goes, not only how many. The first few, then how many more.
     */
    import { tooltip } from '#lib/tooltip/tooltip.js'
    import { shownName } from '#lib/path/escape.js'
    import { formatInteger } from '#lib/intl/number-format.js'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { shortName } from './short-item-name'

    interface Props {
        sourcePaths: string[]
        /** The folder shown above: a name counts from there, so one deeper down says where it is. */
        sourceFolderPath: string
    }

    const { sourcePaths, sourceFolderPath }: Props = $props()

    const SHOWN = 5
    const prefix = $derived(sourceFolderPath.replace(/\/+$/, '') + '/')
    const names = $derived(
        sourcePaths.slice(0, SHOWN).map((path) => (path.startsWith(prefix) ? path.slice(prefix.length) : path)),
    )
    const more = $derived(sourcePaths.length - names.length)
</script>

<ul class="source-names type-caption">
    {#each names as name, i (i)}
        <li use:tooltip={shownName(name)}>{shortName(name)}</li>
    {/each}
    {#if more > 0}
        <li>{tString('activity.morePaths', { count: more, countText: formatInteger(more) })}</li>
    {/if}
</ul>

<style>
    .source-names {
        list-style: none;
        margin: 0 var(--spacing-md);
        padding: 0;
        overflow-wrap: anywhere;
    }
</style>
