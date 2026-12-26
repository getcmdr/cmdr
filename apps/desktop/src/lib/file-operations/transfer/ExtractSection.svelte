<script lang="ts">
    /**
     * What Extract mode will do, where Copy and Move show their size count: one row per archive
     * with what happens to it, under what's true of the whole pick (still checking, nothing to
     * extract, items left out). Presentational: `extract-mode.svelte.ts` holds the choices and the looks
     * inside. ❗ No row ever holds a confirm up, and the checking line says so.
     */
    import Icon from '#lib/ui/Icon.svelte'
    import SectionCard from '#lib/ui/SectionCard.svelte'
    import Spinner from '#lib/ui/Spinner.svelte'
    import { formatInteger } from '#lib/intl/number-format.js'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { shownName } from '#lib/path/escape.js'
    import { tooltip } from '#lib/tooltip/tooltip.js'
    import type { ExtractMode, ExtractOutlook } from './extract-mode.svelte'

    const { extract }: { extract: ExtractMode } = $props()

    function outlookText(outlook: ExtractOutlook): string {
        switch (outlook.kind) {
            case 'checking':
                return tString('fileOperations.extract.outlook.notChecked')
            case 'folder':
                return tString(
                    outlook.taken
                        ? 'fileOperations.extract.outlook.folderTaken'
                        : 'fileOperations.extract.outlook.folder',
                    { folder: shownName(outlook.folder) },
                )
            case 'loose':
                return tString('fileOperations.extract.outlook.loose')
            case 'empty':
                return tString('fileOperations.extract.outlook.empty')
            case 'locked':
                return tString('fileOperations.extract.outlook.locked')
            case 'notAnArchive':
                return tString('fileOperations.extract.outlook.notAnArchive')
            case 'unreadable':
                return tString('fileOperations.extract.outlook.unreadable')
            case 'unknown':
                return tString('fileOperations.extract.outlook.unknown')
        }
    }

    const leftOutOf = (outlook: ExtractOutlook): number => ('leftOut' in outlook ? outlook.leftOut : 0)
</script>

<!-- In the header, so it's never below the fold and the rows don't move when it leaves. Always
     mounted: a live region announces what it says next, not what it mounts with. -->
{#snippet status()}
    <span class="status type-small" role="status">
        {#if extract.blocksConfirm}
            <span class="status-line nothing">
                <span class="icon" aria-hidden="true"><Icon name="triangle-alert" size={16} /></span>
                <span>{tString('fileOperations.extract.nothingToExtract', { count: extract.archiveCount })}</span>
            </span>
        {:else if extract.isChecking}
            <span class="status-line">
                <Spinner size="sm" />
                <span>{tString('fileOperations.extract.checking')}</span>
            </span>
        {/if}
    </span>
{/snippet}

<SectionCard label={tString('fileOperations.extract.listLabel', { count: extract.archiveCount })} badge={status}>
    {#if extract.skipped > 0}
        <p class="skipped type-small" data-extract-skipped>
            {tString('fileOperations.extract.skipped', {
                countText: formatInteger(extract.skipped),
                count: extract.skipped,
            })}
        </p>
    {/if}
    <!-- Focusable, so a keyboard reaches the rows below the fold. -->
    <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
    <ul
        class="archives focus-ring"
        tabindex={extract.archiveCount > 3 ? 0 : undefined}
        aria-label={tString('fileOperations.extract.listLabel', { count: extract.archiveCount })}
    >
        {#each extract.rows as { archive, outlook } (archive.path)}
            {@const leftOut = leftOutOf(outlook)}
            <li class="archive" data-outlook={outlook.kind}>
                <span class="archive-icon" aria-hidden="true">
                    <Icon name={outlook.kind === 'locked' ? 'lock' : 'file-archive'} size={16} />
                </span>
                <div class="archive-text">
                    <span class="archive-name" use:tooltip={{ text: shownName(archive.name), overflowOnly: true }}
                        >{shownName(archive.name)}</span
                    >
                    <span class="archive-outlook type-caption">{outlookText(outlook)}</span>
                    {#if leftOut > 0}
                        <span class="archive-outlook type-caption"
                            >{tString('fileOperations.extract.outlook.leftOut', {
                                countText: formatInteger(leftOut),
                                count: leftOut,
                            })}</span
                        >
                    {/if}
                </div>
            </li>
        {/each}
    </ul>
</SectionCard>

<style>
    /* About four rows before it scrolls, so many archives don't push the buttons off the screen. */
    .archives {
        max-height: 190px;
        margin: 0;
        padding: 0;
        overflow: hidden auto;
        list-style: none;
    }

    .archive {
        display: flex;
        align-items: flex-start;
        gap: var(--spacing-sm);
    }

    .archive + .archive {
        margin-top: var(--spacing-sm);
    }

    .archive-icon {
        display: inline-flex;
        flex-shrink: 0;
        margin-top: 1px;
        color: var(--color-text-tertiary);
    }

    .archive-text {
        display: flex;
        flex-direction: column;
        flex: 1;
        min-width: 0;
    }

    .archive-name {
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
    }

    /* A folder name with no space in it breaks anywhere, ❌ never a sideways scrollbar. */
    .archive-outlook {
        overflow-wrap: anywhere;
    }

    .skipped {
        margin: 0 0 var(--spacing-sm);
        color: var(--color-text-secondary);
    }

    /* Flex, so its line centers on the heading instead of hanging from a text baseline. */
    .status {
        display: inline-flex;
        min-width: 0;
        color: var(--color-text-secondary);
    }

    /* The spinner is taller than the header's text: the rows below hold still when it leaves. */
    .status-line {
        display: inline-flex;
        align-items: center;
        gap: var(--spacing-xs);
        margin-block: calc(-1 * var(--spacing-xs));
    }

    .nothing {
        color: var(--color-warning-text);
    }

    .icon {
        display: inline-flex;
        flex-shrink: 0;
    }
</style>
