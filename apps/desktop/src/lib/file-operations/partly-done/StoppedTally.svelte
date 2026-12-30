<script lang="ts">
    /**
     * What became of every file of a copy or move that had to stop, one line per outcome. The numbers add
     * up to the whole job. The files behind a line are asked for when somebody opens them.
     */
    import type { NotSureItem, NotTransferred } from '#lib/ipc/bindings.js'
    import LinkButton from '#lib/ui/LinkButton.svelte'
    import Trans from '#lib/intl/Trans.svelte'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { formatInteger } from '#lib/intl/number-format.js'
    import { getAppLogger } from '#lib/logging/logger.js'
    import { withoutEscapes } from '#lib/path/escape.js'
    import { shownPath } from '#lib/path/grammar.js'
    import { getKeptOperation } from '#lib/tauri-commands/index.js'
    import LeftFilesTree from './LeftFilesTree.svelte'
    import { leftFilesOf } from './left-files'
    import type { TallyLine } from './partly-done-wording'

    const log = getAppLogger('transferProgress')

    interface Props {
        lines: TallyLine[]
        /** The stopped operation, whose row the queue keeps with its list. */
        operationId: string | null
    }

    const { lines, operationId }: Props = $props()

    const domId = $props.id()
    let open = $state<'notTransferred' | 'notSure' | null>(null)
    let list = $state.raw<NotTransferred | null>(null)

    function opens(id: TallyLine['id']): id is 'notTransferred' | 'notSure' {
        return operationId !== null && (id === 'notTransferred' || id === 'notSure')
    }

    async function toggle(id: 'notTransferred' | 'notSure'): Promise<void> {
        if (open === id) {
            open = null
            return
        }
        if (operationId === null) return
        try {
            list ??= (await getKeptOperation(operationId))?.notTransferred ?? null
            open = list === null ? null : id
        } catch (error) {
            log.warn('Reading what op={operationId} left behind went wrong: {error}', { operationId, error })
        }
    }

    const notSure = $derived<NotSureItem[]>(list?.notSure ?? [])
</script>

{#snippet strong(children: import('svelte').Snippet)}<strong>{@render children()}</strong>{/snippet}

<ul class="tally type-small" aria-label={tString('fileOperations.partlyDone.tallyLabel')}>
    {#each lines as line (line.id)}
        <li>
            <span class="count">{formatInteger(line.count)}</span>
            <span class="what">
                <Trans key={line.key} params={{ folder: line.folder, button: line.button ?? '' }} snippets={{ strong }} />
                {#if opens(line.id)}
                    {@const id = line.id}
                    <LinkButton
                        onclick={() => void toggle(id)}
                        aria-expanded={open === id}
                        aria-controls="{domId}-{id}"
                        >{tString(open === id ? 'fileOperations.partlyDone.hideFiles' : 'fileOperations.partlyDone.showFiles')}</LinkButton
                    >
                    {#if open === id && list !== null}
                        <div class="files" id="{domId}-{id}">
                            {#if id === 'notTransferred'}
                                <LeftFilesTree left={leftFilesOf(list)} />
                            {:else}
                                <ul class="not-sure">
                                    {#each notSure as item (item.path)}<li>{withoutEscapes(shownPath(item.place))}</li>{/each}
                                </ul>
                            {/if}
                        </div>
                    {/if}
                {/if}
            </span>
        </li>
    {/each}
</ul>

<style>
    .tally {
        margin: 0 0 var(--spacing-lg);
        padding: 0;
        list-style: none;
        border: 1px solid var(--color-border-subtle);
        border-radius: var(--radius-md);
        background: var(--color-bg-primary);
        color: var(--color-text-secondary);
    }

    .tally > li {
        display: grid;
        grid-template-columns: minmax(5ch, auto) minmax(0, 1fr);
        align-items: baseline;
        gap: var(--spacing-sm);
        padding: var(--spacing-sm) var(--spacing-md);
    }

    .tally > li + li {
        border-top: 1px solid var(--color-border-subtle);
    }

    .count {
        color: var(--color-text-primary);
        font-weight: var(--font-weight-semibold);
        font-variant-numeric: tabular-nums;
        text-align: end;
    }

    .what :global(strong) {
        color: var(--color-text-primary);
        font-weight: var(--font-weight-medium);
    }

    .files {
        margin-top: var(--spacing-sm);
    }

    .not-sure {
        max-height: 160px;
        margin: 0;
        padding: 0;
        overflow-y: auto;
        list-style: none;
        overflow-wrap: anywhere;
    }
</style>
