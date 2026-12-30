<script lang="ts">
    /**
     * A queue row's first line after its icon: what it's doing, to what, and where.
     * "Copying 2 folders and 1 file Dropbox → cmdr-s3-test/target/folder" on every
     * row whose starter named its items (`snapshot.items`, `./row-items.ts`); a
     * rename, a new folder, or a reversal keeps the two short names it had.
     * DETAILS § "Row layout".
     */
    import type { OperationSnapshot } from '#lib/ipc/bindings.js'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { tooltip } from '#lib/tooltip/tooltip.js'
    import { useShortenMiddle } from '#lib/utils/shorten-middle-action.js'
    import type { RollbackConfirmVariant } from '../reversal-wording'
    import { itemsPhrase, itemsTooltip, locationName, shownLocation, sideName } from './row-items'

    interface Props {
        /** The row's `aria-labelledby` points here, with its status. */
        id: string
        /** The action word ("Copying"), already picked by the row. */
        label: string
        /** `label` is a whole title ("Copied 13 of 15 files"), so what it acted on stands apart from it. */
        labelCounts?: boolean
        snapshot: OperationSnapshot
        /** Set when this operation IS a reversal, which words its lone folder. */
        reversalVariant: RollbackConfirmVariant | null
    }

    const { id, label, labelCounts = false, snapshot, reversalVariant }: Props = $props()

    const items = $derived(snapshot.items)
    const itemsText = $derived(items === null ? '' : itemsPhrase(items))
    const itemsHover = $derived(items === null ? '' : itemsTooltip(items))
    // Each location arrives in the app's wire spelling and shows through `shownLocation`.
    const fromName = $derived(items?.from == null ? '' : shownLocation(locationName(items.from)))
    const fromShown = $derived(items?.from == null ? '' : shownLocation(items.from))
    const toShown = $derived(items?.to == null ? '' : shownLocation(items.to))

    // Without items: the two sides' short names, the full paths in the tooltip.
    // Delete / trash have no destination.
    const sourceName = $derived(sideName(snapshot.operationType, snapshot.source))
    const destName = $derived(sideName(snapshot.operationType, snapshot.destination))

    /** A removal reversal has no destination, so the arrow that gives every other
     *  row its direction never renders and the lone folder name sits against
     *  "Deleting what it created" reading as the thing about to go. The preposition
     *  is what puts it back where it belongs: the reversal clears files INSIDE that
     *  folder. Only this shape needs it; every other row already has its arrow. */
    const sourcePhrase = $derived(
        reversalVariant === 'undoByDeleting' && snapshot.destination === null
            ? tString('queue.row.reversalInFolder', { folder: sourceName })
            : sourceName,
    )
</script>

<div class="summary-row queue-summary" role="gridcell" {id}>
    <!-- One box for the action and what it acts on, so the pair can end in one "…"
         when even the paths gone can't make room (a narrow window, a long language). -->
    <!-- What it acts on is always on display, so two copies to different places can
         be told apart at a glance. The names behind the count are on hover. -->
    <span class="lead"
        ><span class="op-label">{label}</span
        >{#if labelCounts && (items !== null || snapshot.source)}<!-- A dot on screen, a comma for a screen
             reader: "Copied 13 of 15 files src" reads as one name. --><span class="separator" aria-hidden="true"
                >&nbsp;·</span
            ><span class="sr-only">{tString('askCmdr.tool.outcomeSeparator')}</span>{/if}
        {#if items}<span use:tooltip={itemsHover}>{itemsText}</span>{/if}</span
    >
    {#if items}
        {#if items.from !== null}
            <!-- A delete has no arrow to say which way, so its folder takes "in". -->
            <span class="path from" use:tooltip={fromShown}
                >{items.to === null ? tString('queue.row.itemsInFolder', { folder: fromName }) : fromName}</span
            >
        {/if}
        {#if items.to !== null}
            <span class="arrow" aria-hidden="true">&#x2192;</span>
            <!-- Elided in the MIDDLE, so both the drive and the last folder stay
                 readable; the full path is on hover, and for a screen reader. -->
            <span
                class="path dest"
                aria-hidden="true"
                use:useShortenMiddle={{ text: toShown, preferBreakAt: toShown.includes('\\') ? '\\' : '/', tooltip: toShown }}
            ></span>
            <span class="sr-only">{toShown}</span>
        {/if}
    {:else}
        {#if snapshot.source}
            <span class="path" use:tooltip={{ text: snapshot.source, overflowOnly: true }}>{sourcePhrase}</span>
        {/if}
        {#if snapshot.destination}
            <span class="arrow" aria-hidden="true">&#x2192;</span>
            <span class="path dest" use:tooltip={{ text: snapshot.destination, overflowOnly: true }}>{destName}</span>
        {/if}
    {/if}
</div>

<style>
    .summary-row {
        display: flex;
        align-items: baseline;
        gap: var(--spacing-xs);
        min-width: 0;
        /* The backstop: whatever still doesn't fit is clipped here, ❌ never painted
           over the status cell beside it (#701). */
        overflow: hidden;
    }

    /* The action and what it acts on never give way while a path can: they're
       what tells two rows apart. `max-width` caps this non-shrinking item at the
       cell, so past that it ends in "…" rather than running under "Running". */
    .lead {
        flex-shrink: 0;
        max-width: 100%;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
    }

    .op-label {
        font-weight: var(--font-weight-medium);
    }

    .path {
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
        color: var(--color-text-secondary);
        min-width: 0;
    }

    /* The source folder gives way before the destination does, and never takes
       more than its share: the destination is elided in the middle instead. */
    .path.from {
        flex: 0 1 auto;
        max-width: 40%;
    }

    /* ❌ Never a content basis (`auto`) here: `useShortenMiddle` rewrites this
       span's text from its ResizeObserver, and with `.from` also shrinking, a
       content basis made each truncation resize the span again in the same
       round. WebKit reported that as "ResizeObserver loop completed with
       undelivered notifications", an auto-sent error report as the queue
       window opened (cmdr-reports#86). A zero basis sizes it off the row alone. */
    .path.dest {
        flex: 1 1 0;
        color: var(--color-accent-text);
    }

    .separator {
        color: var(--color-text-tertiary);
    }

    .arrow {
        flex-shrink: 0;
        color: var(--color-text-tertiary);
    }
</style>
