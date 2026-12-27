<script lang="ts">
    import SortableHeader from '../selection/SortableHeader.svelte'
    import type { SortColumn, SortOrder } from '../types'
    import { dateHeaderSortColumn, headerLabelKey, type DateColumn } from '../displayed-date'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { tooltip } from '#lib/tooltip/tooltip.js'
    import type { MenuAnchor } from '#lib/tauri-commands/index.js'
    import { tick } from 'svelte'
    import DateSortMenuButton from './DateSortMenuButton.svelte'
    import LiveAnnouncer from '#lib/ui/LiveAnnouncer.svelte'
    import ReorderDragOverlay from '../reorder-drag/ReorderDragOverlay.svelte'
    import { eventMatchesCommand } from '#lib/shortcuts/shortcut-dispatch.js'
    import { claimKey } from '#lib/shortcuts/claim-key.js'
    import { shortcutAsText } from '#lib/shortcuts/reactive-shortcuts.svelte.js'
    import { formatInteger } from '#lib/intl/number-format.js'
    import { createDebounce } from '#lib/utils/timing.js'
    import { MAX_COLUMN_WIDTH, type ColumnLayout } from './full-list-column-widths'
    import type { ColumnId, OptionalColumn } from './full-list-column-model'
    import { createColumnReorder } from './full-list-column-reorder.svelte'

    /** One resize handle on a column border: the column to its LEFT, and where it sits. */
    export interface ColumnResizeHandle {
        column: ColumnId
        /** The border's centre, in px from the header's left edge (`columnBorders`). */
        x: number
        /** The column's rendered width, `aria-valuenow`. */
        width: number
        /** The narrowest the column may be dragged, `aria-valuemin`. */
        min: number
    }

    interface Props {
        /** The row's grid tracks, mirrored from the data rows so columns line up. */
        gridTemplate: string
        isFocused: boolean
        /** The column the rows are in, or `null` for a pane in no column's order. */
        sortBy: SortColumn | null
        sortOrder: SortOrder
        /** The date the date column shows (`displayedDateColumn` of its rows' sort), which names its header. */
        dateColumn: DateColumn
        /** Why the rows follow Modified though a date sort was requested, or `undefined` when they don't. */
        dateFallbackNote: string | undefined
        /**
         * When on, the Name column carries the full filename and there's no Ext
         * column: the two sort triggers share the Name track instead.
         */
        showExtensionInName: boolean
        /**
         * The tracks after Name the rows draw, left to right (`full-list-columns.svelte.ts`: the
         * tab's toggles, what the rows carry, the narrow-pane fit, in the tab's order). The header
         * draws one cell per entry, in this order.
         */
        shownColumns: readonly OptionalColumn[]
        /** The rows' layout: where each track sits, for the column drag's slots. */
        layout: ColumnLayout
        iconWidth: number
        /**
         * Moves `column` to `toIndex` among `shownColumns` (counted with it taken out); true when
         * the order changed. Absent where the columns aren't the user's to move (search results).
         */
        onColumnMove?: (column: OptionalColumn, toIndex: number) => boolean
        /** Suppresses the column-width transition: for one paint after a nav, and while the keys resize a column. */
        skipTransition: boolean
        /**
         * Width the rows' scroll container loses to its vertical scrollbar (0 with
         * macOS overlay scrollbars). The header lives outside that container, so it
         * adds this to its own right padding to stay column-aligned with the rows.
         */
        scrollbarWidth: number
        /** Passed to the ACTIVE column's header. See `SortableHeader`'s prop. */
        clearsSortLabel?: string
        /** The Ext column's header, when the pane's kind names it otherwise (a share list's "Description"). */
        extHeader?: string
        /** The date column's header, when the pane's kind names it otherwise (the Servers list's "Last used"). */
        dateHeader?: string
        onSortChange?: (column: SortColumn) => void
        /**
         * Opens the Sort by popup (the three dates): at `anchor` from the date menu button, at the
         * pointer (`null`) on a right-click anywhere on this row. Resolves when it closes.
         */
        onSortMenu?: (anchor: MenuAnchor | null) => Promise<void>
        /**
         * The column borders a drag resizes (`full-list-column-resize.svelte.ts`). Absent
         * where the list's widths aren't the user's to set (search results, query lists).
         */
        resizeHandles?: ColumnResizeHandle[]
        /** The column a drag is resizing right now, or `null`: holds its highlight, drops the transition. */
        resizingColumn?: ColumnId | null
        onResizeStart?: (column: ColumnId, event: PointerEvent) => void
        /** A border double-click: fit the column to its left to the visible rows. */
        onResizeFit?: (column: ColumnId) => void
        /**
         * The divider keys on a focused header: resize its column by `delta` px. Returns the new
         * width, or `null` when nothing moved. Absent where `resizeHandles` is.
         */
        onResizeNudge?: (column: ColumnId, delta: number) => number | null
        /**
         * Manual widths only: the rows' minimum width (`ColumnLayout.contentWidth`). When it's
         * wider than the pane the rows scroll sideways and the header follows by `scrollLeft`.
         */
        contentWidth?: number
        /** The rows' horizontal scroll offset, mirrored so the labels stay over their columns. */
        scrollLeft?: number
    }

    const {
        gridTemplate,
        isFocused,
        sortBy,
        sortOrder,
        dateColumn,
        dateFallbackNote,
        dateHeader,
        showExtensionInName,
        shownColumns,
        layout,
        iconWidth,
        onColumnMove,
        skipTransition,
        scrollbarWidth,
        clearsSortLabel,
        extHeader,
        onSortChange,
        onSortMenu,
        resizeHandles,
        resizingColumn = null,
        onResizeStart,
        onResizeFit,
        onResizeNudge,
        contentWidth,
        scrollLeft = 0,
    }: Props = $props()

    /** What a handle's screen reader name calls its column: the words its header shows. */
    function columnLabel(column: ColumnId): string {
        switch (column) {
            case 'name':
                return tString('fileExplorer.columns.name')
            case 'git':
                return tString('fileExplorer.columns.git')
            case 'ext':
                return extHeader ?? tString('fileExplorer.columns.ext')
            case 'tags':
                return tString('fileExplorer.columns.tags')
            case 'size':
                return tString('fileExplorer.columns.size')
            case 'date':
                return dateHeader ?? tString(headerLabelKey(dateColumn))
            case 'attributes':
                return tString('fileExplorer.columns.attributes')
        }
    }

    const sort = $derived(onSortChange ?? (() => {}))
    const openSortMenu = (anchor: MenuAnchor | null): Promise<void> => onSortMenu?.(anchor) ?? Promise.resolve()

    function handleContextMenu(e: MouseEvent): void {
        e.preventDefault()
        void openSortMenu(null)
    }

    /** The cells after Name, left to right. Ext has none of its own while it rides in the Name track. */
    const cellColumns = $derived(showExtensionInName ? shownColumns.filter((c) => c !== 'ext') : shownColumns)

    // ==== Moving columns: a header drag (`full-list-column-reorder.svelte.ts`) or the move keys ====
    let headerRow = $state<HTMLElement | null>(null)
    let announcer: { announce: (message: string) => void } | undefined = $state()

    /** Moves the column and says where it went, a screen reader's only cue that anything moved. */
    function moveColumn(column: OptionalColumn, toIndex: number): boolean {
        const moved = onColumnMove?.(column, toIndex) ?? false
        if (moved) {
            const count = cellColumns.length + 1
            const position = Math.min(count, Math.max(2, toIndex + 2))
            announcer?.announce(
                tString('fileExplorer.columns.movedAnnouncement', { column: columnLabel(column), position, count }),
            )
        }
        return moved
    }

    const reorder = createColumnReorder({
        header: () => headerRow,
        layout: () => layout,
        iconWidth: () => iconWidth,
        shown: () => cellColumns,
        label: columnLabel,
        enabled: () => onColumnMove !== undefined,
        onMove: moveColumn,
    })
    $effect(() => () => {
        reorder.destroy()
    })

    /** The column whose header the event came from. */
    function columnOfEvent(e: KeyboardEvent): string | undefined {
        const cell = e.target instanceof Element ? e.target.closest<HTMLElement>('[data-column]') : null
        return cell?.dataset.column
    }

    /**
     * The keys that move a tab along its bar (`tab.moveLeft` / `tab.moveRight`, ⌘⌃⇧← / → by
     * default) move the FOCUSED column header instead: the keyboard's way to do what a header
     * drag does. Claimed on any header, so the tab never moves from here; past either end it's
     * a quiet no-op, as for tabs. Focus stays on the moved header.
     */
    function handleMoveKey(e: KeyboardEvent): void {
        const step = eventMatchesCommand(e, 'tab.moveLeft') ? -1 : eventMatchesCommand(e, 'tab.moveRight') ? 1 : 0
        if (step === 0 || onColumnMove === undefined) return
        const column = columnOfEvent(e)
        if (column === undefined) return
        e.preventDefault()
        e.stopPropagation()
        if (column === 'name') {
            announcer?.announce(tString('fileExplorer.columns.nameStaysFirst'))
            return
        }
        const shown = cellColumns.find((c) => c === column)
        if (shown === undefined) return
        const focused = document.activeElement instanceof HTMLElement ? document.activeElement : null
        if (moveColumn(shown, cellColumns.indexOf(shown) + step)) {
            // The keyed re-render moves the header's node, which can drop its focus.
            void tick().then(() => {
                if (focused?.isConnected === true && document.activeElement !== focused) focused.focus()
            })
        }
    }

    // ==== Resizing a column with the pane divider's keys ====

    /** How far one press moves the column's border, in px. A held key repeats it. */
    const RESIZE_KEY_STEP_PX = 10
    /** How long the presses must pause before the width is spoken: longer than a held key's first repeat. */
    const RESIZE_ANNOUNCE_DELAY_MS = 700

    /** The last resize the keys made, waiting to be spoken. */
    let resized: { column: ColumnId; width: number } | null = null
    const announceResized = createDebounce(() => {
        if (resized === null) return
        announcer?.announce(
            tString('fileExplorer.columns.resizedAnnouncement', {
                column: columnLabel(resized.column),
                width: resized.width,
                widthText: formatInteger(resized.width),
            }),
        )
        resized = null
    }, RESIZE_ANNOUNCE_DELAY_MS)
    $effect(() => () => {
        announceResized.cancel()
    })

    /** The header tooltip's line about the resize keys; none where they do nothing or aren't both bound. */
    const resizeHint = $derived.by(() => {
        if (onResizeNudge === undefined) return undefined
        const narrower = shortcutAsText('pane.moveDividerLeft', 'tooltip')
        const wider = shortcutAsText('pane.moveDividerRight', 'tooltip')
        if (narrower === undefined || wider === undefined) return undefined
        return tString('fileExplorer.columns.resizeKeysHint', { narrower, wider })
    })

    /**
     * The keys that move the pane divider (`pane.moveDividerLeft` / `pane.moveDividerRight`) resize
     * the FOCUSED header's column instead, the keyboard's way to do what a border drag does. Claimed
     * at the column's limits too, so the divider never moves from a header whose column can resize.
     */
    function handleResizeKey(e: KeyboardEvent): void {
        const direction = eventMatchesCommand(e, 'pane.moveDividerLeft')
            ? -1
            : eventMatchesCommand(e, 'pane.moveDividerRight')
              ? 1
              : 0
        if (direction === 0 || onResizeNudge === undefined) return
        const name = columnOfEvent(e)
        const column = name === 'name' ? name : cellColumns.find((c) => c === name)
        if (column === undefined) return
        claimKey(e)
        const width = onResizeNudge(column, direction * RESIZE_KEY_STEP_PX)
        if (width !== null) resized = { column, width }
        // A press at the limit still counts as pressing, so the width isn't spoken over a held key.
        if (resized !== null) announceResized.call()
    }

    function handleKeyDown(e: KeyboardEvent): void {
        handleMoveKey(e)
        handleResizeKey(e)
    }
</script>

<!-- The same sort toolbar as Brief view's: a row of sort buttons that ←/→ walk, with ↑ to
     the location bar (`pane/chrome/pane-chrome.ts`). The Git label between them is plain text. A
     right-click anywhere on it opens the date Sort by popup at the pointer. A press on a header
     past Name grabs its column (`full-list-column-reorder.svelte.ts`); the cells render in the
     tab's order, so ←/→ and a screen reader walk them as they're seen. -->
<!-- svelte-ignore a11y_interactive_supports_focus -->
<div
    bind:this={headerRow}
    class="header-row"
    oncontextmenu={handleContextMenu}
    onpointerdown={reorder.press}
    onkeydown={handleKeyDown}
    role="toolbar"
    aria-label={tString('fileExplorer.list.sortColumnsAriaLabel')}
    data-pane-chrome
    class:no-transition={skipTransition || resizingColumn !== null}
    class:is-resizing={resizingColumn !== null}
    style:grid-template-columns={gridTemplate}
    style:--spacing-scrollbar-width="{scrollbarWidth}px"
    style:min-width={contentWidth !== undefined ? `${String(contentWidth + scrollbarWidth)}px` : undefined}
    style:transform={scrollLeft !== 0 ? `translateX(${String(-scrollLeft)}px)` : undefined}
>
    <span class="header-icon"></span>
    {#if showExtensionInName}
        <!-- Extension rides in the Name column, so there's no Ext column and no
             Ext header of its own. Sort-by-extension stays clickable by splitting
             the single Name-column header into two triggers: "Name" fills the
             space on the left, "Ext" shrinks to its label on the right. Both live
             INSIDE the `1fr` Name track, so the Ext trigger costs the pane no
             width — the measurer still reserves nothing for it. The data cells
             below stay as the full filename in the Name column. -->
        <span class="header-name-ext" data-column="name">
            <SortableHeader
                column="name"
                {isFocused}
                {clearsSortLabel}
                {resizeHint}
                label={tString('fileExplorer.columns.name')}
                currentSortColumn={sortBy}
                currentSortOrder={sortOrder}
                onClick={sort}
            />
            <SortableHeader
                column="extension"
                {isFocused}
                {clearsSortLabel}
                {resizeHint}
                label={extHeader ?? tString('fileExplorer.columns.ext')}
                align="right"
                currentSortColumn={sortBy}
                currentSortOrder={sortOrder}
                onClick={sort}
            />
        </span>
    {:else}
        <SortableHeader
            column="name"
            trackColumn="name"
            {isFocused}
            {clearsSortLabel}
            {resizeHint}
            label={tString('fileExplorer.columns.name')}
            currentSortColumn={sortBy}
            currentSortOrder={sortOrder}
            onClick={sort}
        />
    {/if}
    {#each cellColumns as column (column)}
        {#if column === 'git'}
            <span
                class="header-git type-small-note"
                class:is-dragging={reorder.dragging === 'git'}
                data-column="git"
                use:tooltip={tString('fileExplorer.columns.gitTitle')}>{tString('fileExplorer.columns.git')}</span
            >
        {:else if column === 'ext'}
            <SortableHeader
                column="extension"
                trackColumn="ext"
                isDragging={reorder.dragging === 'ext'}
                {isFocused}
                {clearsSortLabel}
                {resizeHint}
                label={extHeader ?? tString('fileExplorer.columns.ext')}
                currentSortColumn={sortBy}
                currentSortOrder={sortOrder}
                onClick={sort}
            />
        {:else if column === 'tags'}
            <SortableHeader
                column="tags"
                trackColumn="tags"
                isDragging={reorder.dragging === 'tags'}
                {isFocused}
                {clearsSortLabel}
                {resizeHint}
                label={tString('fileExplorer.columns.tags')}
                currentSortColumn={sortBy}
                currentSortOrder={sortOrder}
                onClick={sort}
            />
        {:else if column === 'size'}
            <SortableHeader
                column="size"
                trackColumn="size"
                isDragging={reorder.dragging === 'size'}
                {isFocused}
                {clearsSortLabel}
                {resizeHint}
                label={tString('fileExplorer.columns.size')}
                align="right"
                currentSortColumn={sortBy}
                currentSortOrder={sortOrder}
                onClick={sort}
            />
        {:else if column === 'date'}
            <!-- One date column: it sorts by (and lights up for) the requested date, and its label
                 names the date its cells show, which is Modified in a fallback. The Sort by menu button
                 shares its track, left of the caret, and comes first in DOM order so ←/→ walk the
                 row left to right. A narrow pane drops it with its column; the date sorts stay in
                 the row's right-click Sort by popup. -->
            <span class="header-date" class:is-dragging={reorder.dragging === 'date'} data-column="date">
                <DateSortMenuButton onOpen={openSortMenu} />
                <SortableHeader
                    column={dateHeaderSortColumn(sortBy)}
                    {isFocused}
                    {clearsSortLabel}
                    {resizeHint}
                    label={dateHeader ?? tString(headerLabelKey(dateColumn))}
                    fallbackNote={dateFallbackNote}
                    align="right"
                    currentSortColumn={sortBy}
                    currentSortOrder={sortOrder}
                    onClick={sort}
                />
            </span>
        {:else}
            <SortableHeader
                column="attributes"
                trackColumn="attributes"
                isDragging={reorder.dragging === 'attributes'}
                {isFocused}
                {clearsSortLabel}
                {resizeHint}
                label={tString('fileExplorer.columns.attributes')}
                currentSortColumn={sortBy}
                currentSortOrder={sortOrder}
                onClick={sort}
            />
        {/if}
    {/each}
    <!-- The column borders: drag one to resize the column on its LEFT, double-click it to fit
         that column to the rows on screen. Siblings of the sort buttons, never inside one, so
         neither a drag nor a double-click on a border can sort. Not focusable: the keyboard
         resizes from the column's header (`handleResizeKey`), so the grip takes pointer events
         only and carries no key handler. -->
    {#each resizeHandles ?? [] as handle (handle.column)}
        <div
            class="column-resize-handle"
            class:is-dragging={resizingColumn === handle.column}
            role="separator"
            aria-orientation="vertical"
            aria-valuenow={Math.round(handle.width)}
            aria-valuemin={Math.round(handle.min)}
            aria-valuemax={MAX_COLUMN_WIDTH}
            aria-label={tString('fileExplorer.columns.resizeHandleLabel', { column: columnLabel(handle.column) })}
            data-column={handle.column}
            style:left="{handle.x}px"
            onpointerdown={(e: PointerEvent) => {
                onResizeStart?.(handle.column, e)
            }}
            ondblclick={(e: MouseEvent) => {
                e.preventDefault()
                e.stopPropagation()
                onResizeFit?.(handle.column)
            }}
        ></div>
    {/each}
</div>
<!-- Siblings of the row, never inside it: the row takes a `transform` under manual widths,
     which would pin the overlay's `position: fixed` to the row instead of the window. -->
<ReorderDragOverlay view={reorder.view} />
<LiveAnnouncer bind:this={announcer} />

<style>
    /* A column in flight stays in its slot, dimmed, like a dragged tab (the sort buttons dim
       themselves through `SortableHeader`'s `isDragging`). */
    .header-git.is-dragging,
    .header-date.is-dragging {
        opacity: 0.4;
    }

    .header-row {
        /* The positioning context for the column resize handles. */
        position: relative;
        display: grid;
        /* grid-template-columns set via inline style for shrink-wrapped column widths */
        gap: var(--spacing-sm);
        /* Horizontal = the rows' own padding (`--spacing-sm`) PLUS `.listbox-region`'s
           gutter (`--spacing-xs`), so the grid columns land in the same place as the
           rows'. The bottom padding separates the labels from the first row; the height
           grows by the same amount so they keep their position instead of shifting up
           inside an unchanged band. */
        padding: var(--spacing-xxs) var(--spacing-md) var(--spacing-xs);
        /* This row renders OUTSIDE the rows' scroll container, so a classic scrollbar
           narrows the rows but not the header. `--spacing-scrollbar-width` carries the
           live measurement (see the `scrollbarWidth` prop) and is 0 for macOS overlay
           scrollbars; without it every column drifts right under "Always show scroll
           bars". The background still runs edge to edge, over the scrollbar's column,
           the way a native list header does. */
        padding-right: calc(var(--spacing-md) + var(--spacing-scrollbar-width));
        background: var(--color-pane-header-bg);
        height: calc(22px * var(--font-scale) + var(--spacing-xs));
        flex-shrink: 0;
        /* The rows get their clipping from the scroll container's `overflow-x: hidden`;
           this row is outside it, so it clips itself. Without this, dragging the splitter
           narrower than the fixed column tracks spills the labels past the pane edge. */
        overflow-x: hidden;
        transition: grid-template-columns 300ms ease;
    }

    .header-row.no-transition {
        transition: none;
    }

    /* A drag in progress keeps the resize cursor even where the pointer outruns the handle. */
    .header-row.is-resizing,
    .header-row.is-resizing :global(*) {
        cursor: col-resize;
    }

    /* A 6px grab strip straddling the border, centred on it (`left` is the border's centre).
       Never painted itself; the 1px line inside shows on hover and while dragging. Above the
       sort buttons, so a press here never starts a sort. */
    .column-resize-handle {
        position: absolute;
        top: 0;
        bottom: 0;
        width: 6px;
        margin-left: -3px;
        cursor: col-resize;
        z-index: 1;
        touch-action: none;
    }

    .column-resize-handle::after {
        content: '';
        position: absolute;
        top: var(--spacing-xxs);
        bottom: var(--spacing-xxs);
        left: 50%;
        width: 1px;
        background: transparent;
        transition: background-color var(--transition-fast);
    }

    .column-resize-handle:hover::after {
        background: var(--color-border-strong);
    }

    .column-resize-handle.is-dragging::after {
        background: var(--color-accent);
    }

    @media (prefers-reduced-motion: reduce) {
        .column-resize-handle::after {
            transition: none;
        }
    }

    @media (prefers-reduced-motion: reduce) {
        .header-row {
            transition: none;
        }
    }

    .header-icon {
        width: var(--spacing-icon-size);
    }

    /* Combined Name + Ext header for the `showExtensionInName` layout: occupies
       the single Name column (`1fr`) and lays its two sort triggers in a row,
       Name filling the space, Ext shrinking to its label on the right. The
       inner `SortableHeader` buttons keep their own hover/active styling, so the
       Ext trigger reads exactly like a real column header while costing the pane
       no column width. */
    .header-name-ext {
        display: flex;
        align-items: center;
        min-width: 0;
        gap: var(--spacing-sm);
    }

    /* The Name trigger takes all spare width; Ext stays just wide enough for
       its label + caret. `min-width: 0` lets the Name button's label ellipsize
       instead of pushing Ext off the edge in a very narrow pane. */
    .header-name-ext > :global(.sortable-header:first-child) {
        flex: 1 1 auto;
        min-width: 0;
    }

    .header-name-ext > :global(.sortable-header:last-child) {
        flex: 0 0 auto;
    }

    /* The date track: the Sort by menu button, then the right-aligned date header. The gap
       equals the two buttons' negative margins, so their hover backgrounds meet without
       overlapping. The measurer mirrors button + gap (`HEADER_DATE_SORT_MENU_BUTTON`). */
    .header-date {
        display: flex;
        align-items: center;
        justify-content: flex-end;
        min-width: 0;
        gap: var(--spacing-sm);
    }

    .header-date > :global(.sortable-header) {
        flex: 0 1 auto;
        min-width: 0;
    }

    .header-git {
        text-align: center;
        align-self: center;
        white-space: nowrap;
        cursor: default;
    }
</style>
