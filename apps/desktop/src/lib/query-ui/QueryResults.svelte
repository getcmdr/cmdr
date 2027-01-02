<script lang="ts">
    /**
     * SearchResults: Column headers + results list + all states + status bar.
     *
     * The rows are the house `ColumnList` (measured tracks shared by header and rows, the
     * single cursor, virtual scrolling); this component owns the states around it and the
     * cells. Name mid-truncates (`useShortenMiddle`); Path is plain text
     * (`resultPathText`) and mid-truncates too; Size and Modified shrink-wrap to their widest cell. There is
     * no actions column: the row's own right-click (`onRowMenu`) opens the native context
     * menu, which is the whole of what a per-row `…` button offered.
     *
     * Cursor model (single cursor): hover writes `cursorIndex` via `onHover`, so mouse and
     * keyboard share one accent-colored cursor; the parent dialog owns the keys and asks
     * `cursorTarget` where one lands (↑/↓ loop top<->bottom). Column widths:
     * `result-column-widths.ts` and DETAILS.md § Column widths.
     */
    import { tick, untrack } from 'svelte'
    import { getCachedIcon, iconCacheVersion } from '#lib/icon-cache.js'
    import { dependOn } from '#lib/utils/reactivity.js'
    import Icon from '#lib/ui/Icon.svelte'
    import { formatCompactCount, formatInteger } from '#lib/intl/number-format.js'
    import { tString } from '#lib/intl/messages.svelte.js'
    import Trans from '#lib/intl/Trans.svelte'
    import Button from '#lib/ui/Button.svelte'
    import type { SearchResultEntry } from '#lib/tauri-commands/index.js'
    import Size from '#lib/ui/Size.svelte'
    import Spinner from '#lib/ui/Spinner.svelte'
    import DateLabel from '#lib/ui/DateLabel.svelte'
    import { useShortenMiddle } from '#lib/utils/shorten-middle-action.js'
    import ColumnList from '#lib/ui/ColumnList.svelte'
    import {
        columnListProps,
        type ColumnListApi,
        type ColumnListCellContext,
        type ColumnListColumn,
        type ColumnListCursorKeyOptions,
    } from '#lib/ui/column-list-types.js'
    import { resultColumnWidths } from './result-column-widths'
    import { resultPathText } from './result-path-text'
    import { shownSeparator } from '#lib/path/grammar.js'
    import EmptyState from './EmptyState.svelte'
    import TagDots from '#lib/file-explorer/selection/TagDots.svelte'
    import QueryStatusBar from './QueryStatusBar.svelte'
    import { livePhaseLabel, liveStatusLine, type LiveRunView, type QueryStreamPhase } from './query-stream'
    import type { SearchMode } from './query-filter-state.svelte'

    interface Props {
        results: SearchResultEntry[]
        cursorIndex: number
        isIndexAvailable: boolean
        isIndexReady: boolean
        isSearching: boolean
        hasSearched: boolean
        /** An auto-applied answer is on its way, so the rows before it keep their place. */
        answerDue?: boolean
        /** ❗ Whether `results` answer what's asked. Rows that don't are drawn, and nothing else. */
        rowsAreCurrent?: boolean
        /** The search has gone on long enough to say so. */
        searchingIsSlow?: boolean
        /** Current query text. Used to differentiate "no query yet" from "0 results found". */
        query: string
        sizeFilter: string
        dateFilter: string
        /**
         * How to NAME the ground the run covered, for the no-results criteria list ("Downloads",
         * or a typed scope verbatim). Search wires it; Selection passes `null` (one folder, so
         * there's no scope to voice) and the bullet doesn't render. See `scope-summary.ts` for
         * why the bullet exists at all.
         */
        scopeSummary?: string | null
        /**
         * Re-runs the search across the whole volume, wired to the "Search this volume instead"
         * button under the criteria list. Absent when there's nowhere wider to go (the run
         * already covered the volume) or no scope at all (Selection), and the button then
         * doesn't render. Like `onShowResults`, the handler MUST re-run: widening the scope
         * without one leaves the same empty list on screen.
         */
        onWidenToVolume?: () => void
        scanning: boolean
        entriesScanned: number
        totalCount: number
        indexEntryCount: number
        /**
         * Count-only mode (Search-only): the backend returned just a total, no rows. Replaces
         * the results list with a prominent count. Defaults to `false` (Selection never sets it).
         */
        countOnly?: boolean
        /**
         * Turns count-only off and re-runs, wired to the "Show results" button under the
         * count. Optional: Selection has no count-only mode, so it omits this and the
         * button never renders. Flipping the flag alone would leave a stale count on
         * screen (the count-only run returned no rows), so the handler MUST re-run too.
         */
        onShowResults?: () => void
        /**
         * The live run's phase, counters, and end state, or `null` when the last run
         * wasn't a streaming one. Rows arrive over time under a live run, so it also
         * decides whether `isSearching` replaces the list with a spinner (it must not,
         * once there are rows to look at). Search wires it; Selection never streams.
         */
        live?: LiveRunView | null
        /** Stops the running live search. Absent when there's nothing to stop. */
        onStopLive?: () => void
        iconCacheVersion: number
        /** True when AI mode is available (provider on + index ready). Drives the empty-state chip set. */
        aiEnabled: boolean
        /** Cloud without "Allow cloud AI": the empty state trades its AI prompts for the reason. */
        aiBlocked?: boolean
        /**
         * Whether to render the Path column (header + cell). Search renders it `true` so the
         * cross-folder results table can show each row's parent folder; Selection renders it
         * `false` (one folder, so the column would always be empty). Defaults to `true`.
         */
        showPathColumn?: boolean
        onResultClick: (index: number) => void
        /**
         * Called when the user moves the mouse over a row. The dialog uses this to
         * move the accent-colored cursor so mouse + keyboard share one cursor.
         */
        onHover: (index: number) => void
        /** Called when the user clicks an example chip in the empty state. */
        onPickExample: (chip: { mode: SearchMode; query: string }) => void
        /**
         * Consumer-provided example chips for the empty state. Forwarded to
         * `EmptyState`. When omitted, EmptyState renders Search-flavoured defaults.
         * Selection passes its own set ("all image files", etc.) here.
         */
        emptyExamples?: Array<{ label: string; mode: SearchMode; query: string }>
        /** Example chips that go after those, defaults included. */
        moreEmptyExamples?: Array<{ label: string; mode: SearchMode; query: string }>
        /** Right-click on a row. Parent routes to the native context-menu factory. */
        onRowMenu: (entry: SearchResultEntry) => void
        /**
         * The list's end came into view (`ColumnList.onReachEnd`): the dialog asks for the
         * next page. Fires repeatedly while it holds; the runner keeps one page in flight.
         */
        onReachEnd?: () => void
    }

    const {
        results,
        cursorIndex,
        isIndexAvailable,
        isIndexReady,
        isSearching,
        hasSearched,
        answerDue = false,
        rowsAreCurrent = true,
        searchingIsSlow = true,
        query,
        sizeFilter,
        dateFilter,
        scopeSummary = null,
        onWidenToVolume,
        scanning,
        entriesScanned,
        totalCount,
        indexEntryCount,
        countOnly = false,
        onShowResults,
        live = null,
        onStopLive,
        iconCacheVersion: iconVersionProp,
        aiEnabled,
        aiBlocked = false,
        showPathColumn = true,
        onResultClick,
        onHover,
        onPickExample,
        emptyExamples,
        moreEmptyExamples,
        onRowMenu,
        onReachEnd,
    }: Props = $props()

    let columnList: ColumnListApi | undefined = $state()

    // Subscribe to icon cache version for reactivity
    const iconVersion = $derived($iconCacheVersion)

    function getIconUrl(iconId: string): string | undefined {
        dependOn(iconVersion, iconVersionProp)
        return getCachedIcon(iconId)
    }

    /** An approximate scan or index count ("12.3K"), in the UI language's own compact form. */
    function formatEntryCount(count: number): string {
        return formatCompactCount(count)
    }

    /** The status-bar sentence for a drive without an index: its first scan, or none at all. */
    function getNoIndexText(): string {
        if (!scanning) return tString('queryUi.results.indexUnavailable')
        if (entriesScanned === 0) return tString('queryUi.results.scanning')
        return tString('queryUi.results.scanningWithCount', {
            countText: formatEntryCount(entriesScanned),
            count: entriesScanned,
        })
    }

    /** What the bar says under rows that only hold the next answer's place. */
    function getHeldText(): string {
        return showingRows && isSearching && searchingIsSlow ? tString('queryUi.results.searching') : ''
    }

    /**
     * The status-bar sentence, or `''` when the content area is already saying it. The bar
     * collapses on `''` (see the `.status-bar.is-empty` rule) rather than rendering an empty
     * bordered strip: content is the source of truth, and a bar with nothing in it reads as
     * broken. Every new content-area state has to return `''` here.
     */
    function getStatusText(): string {
        if (!isIndexAvailable) return getNoIndexText()
        if (isIndexReady) {
            // Rows kept from the question before: their count isn't this one's.
            if (answerDue) return getHeldText()
            // A live run counts in the status bar rather than the content area: its rows
            // are already there and the content area is theirs. `''` means the run
            // covered its ground with nothing left to qualify, so the ordinary result
            // line below is the honest one.
            if (live) {
                const liveLine = liveStatusLine(live, results.length)
                if (liveLine) return liveLine
            }
            // D3: status bar stays empty while the content area shows the spinner.
            // D4: status bar stays empty while the content area shows the criteria list.
            // Both states surface their info in the content; no duplication here.
            if (isSearching) return ''
            // Count-only shows the total prominently in the content area, so the status
            // bar stays empty (same content-is-source-of-truth rule as the spinner states).
            if (showingCount) return ''
            if (!hasSearched || (!query.trim() && sizeFilter === 'any' && dateFilter === 'any')) {
                // Zero means "no count on hand" (an arena nothing has loaded), ❌ never an empty index.
                if (indexEntryCount === 0) return ''
                return tString('queryUi.results.indexReadyStatus', {
                    countText: formatEntryCount(indexEntryCount),
                    count: indexEntryCount,
                })
            }
            if (totalCount === 0) return ''
            return tString('queryUi.results.resultCount', {
                shownText: formatInteger(results.length),
                totalText: formatInteger(totalCount),
                total: totalCount,
            })
        }
        // Index loading: the content area shows the "Loading drive index…" spinner,
        // so the status bar stays empty to avoid duplication. (R4: same rule as D3 / D4
        // for the searching / no-results states — content is the source of truth.)
        return ''
    }

    /**
     * Per D4: the no-results content area lists the active criteria as a bulleted list under
     * "No files match these criteria:". Pure derivation from the already-passed-in props.
     */
    function buildCriteria(): string[] {
        const out: string[] = []
        const q = query.trim()
        if (q) out.push(tString('queryUi.results.criteria.query', { query: q }))
        if (sizeFilter !== 'any') out.push(tString('queryUi.results.criteria.size'))
        if (dateFilter !== 'any') out.push(tString('queryUi.results.criteria.modified'))
        // Last, and unconditional for a scoped consumer: it's the criterion the user didn't
        // choose, so it's the one they're least likely to suspect, and the most likely answer
        // to "why did this find nothing".
        if (scopeSummary) out.push(tString('queryUi.results.criteria.scope', { scope: scopeSummary }))
        return out
    }

    /** A live run is still going, so rows and counts are still arriving. */
    const streaming = $derived(live !== null && live.running)

    /**
     * A live run with nothing to render yet, which is when the content area belongs to
     * the phase spinner: no rows for a list search, and the phases before any counting
     * has happened for a count-only one (its "0 so far" is meaningless until the run
     * has ground of its own to count over).
     */
    const countOnlyHasNothingToShow = (phase: QueryStreamPhase): boolean =>
        phase === 'resolvingCoverage' || phase === 'waitingForAnotherWalk'
    const liveWaiting = $derived(
        live !== null && streaming && (countOnly ? countOnlyHasNothingToShow(live.phase) : results.length === 0),
    )

    // True only when the list renders rows. `ColumnList` is a `role="listbox"`, which requires
    // `option` children, so it must NOT render during the searching / loading / empty states
    // (which replace the rows with a spinner or message) even when `results` still holds a
    // stale set, unless they're holding the next answer's place (`answerDue`). `isSearching` is TRUE for a live run's whole life, and its rows are the
    // point, so the spinner only owns the area while nothing has arrived (`liveWaiting`).
    const showingRows = $derived(
        isIndexAvailable && isIndexReady && (!isSearching || streaming || answerDue) && !countOnly && results.length > 0,
    )

    /** The rows are only holding their place: inert, so no click, key, or screen reader reaches them. */
    const rowsAreHeld = $derived(showingRows && !rowsAreCurrent)

    let wellEl: HTMLDivElement | undefined = $state()
    /**
     * The well's height from before a wait that has no rows to show, held until the answer, so
     * the dialog doesn't shrink and grow back. A basis rather than a minimum: it still gives
     * way in a short window. Read before the DOM changes.
     */
    let heldHeight = $state<number>()
    $effect.pre(() => {
        const waits = (isSearching || answerDue) && !showingRows
        heldHeight = waits ? untrack(() => heldHeight ?? wellEl?.offsetHeight) : undefined
    })

    const columns = $derived.by<ColumnListColumn<SearchResultEntry>[]>(() => {
        const widths = resultColumnWidths(showPathColumn)
        const name: ColumnListColumn<SearchResultEntry> = {
            id: 'name',
            label: tString('queryUi.results.col.name'),
            ...widths.name,
            emphasis: true,
            class: 'result-name',
            cell: nameCell,
        }
        const path: ColumnListColumn<SearchResultEntry> = {
            id: 'path',
            label: tString('queryUi.results.col.path'),
            ...widths.path,
            tone: 'tertiary',
            class: 'result-path',
            cell: pathCell,
        }
        return [
            { id: 'icon', label: '', ...widths.icon, clip: false, class: 'result-icon', cell: iconCell },
            name,
            ...(showPathColumn ? [path] : []),
            {
                id: 'size',
                label: tString('queryUi.results.col.size'),
                ...widths.size,
                align: 'end',
                tone: 'secondary',
                class: 'result-size',
                cell: sizeCell,
            },
            {
                id: 'modified',
                label: tString('queryUi.results.col.modified'),
                ...widths.modified,
                align: 'end',
                tone: 'tertiary',
                class: 'result-modified',
                cell: modifiedCell,
            },
        ]
    })

    // Count-only shows a bare total instead of rows. Renders once a search has run (including a
    // 0-match run), so an active count-only query that matches nothing reads "0 results", not the
    // no-match criteria list. Before the first run it falls through to the empty state.
    const showingCount = $derived(
        isIndexAvailable &&
            isIndexReady &&
            (!isSearching || streaming) &&
            !answerDue &&
            !liveWaiting &&
            countOnly &&
            hasSearched &&
            (query.trim() !== '' || sizeFilter !== 'any' || dateFilter !== 'any'),
    )

    /**
     * The "No files match these criteria" list owns the content area. Spelled out in full
     * (the template's earlier branches included) because the announcement reads it too.
     */
    const showingNoResults = $derived(
        isIndexAvailable &&
            isIndexReady &&
            !liveWaiting &&
            !showingCount &&
            results.length === 0 &&
            hasSearched &&
            !isSearching &&
            !answerDue &&
            (query.trim() !== '' || sizeFilter !== 'any' || dateFilter !== 'any'),
    )

    /**
     * Count-only over a live walk is a LOWER BOUND: the walk is still counting, and a
     * run that ended short stopped counting where it stopped. Either way the exact
     * sentence would be a confident lie, so the "so far" one takes over.
     */
    const countIsProvisional = $derived(live !== null && (live.running || live.incomplete))

    const statusText = $derived(getStatusText())
    /**
     * The status bar stays empty over the no-results list (the content says it), but the
     * list is no live region, so a search that found nothing would say nothing at all.
     */
    const spokenStatus = $derived(
        statusText ||
            (showingNoResults
                ? `${tString('queryUi.results.noMatchHeading')} ${buildCriteria().join(', ')}`.trim()
                : ''),
    )

    const uid = $props.id()
    /** The result listbox's id, for the query combobox's `aria-controls`. */
    export const listboxId = `${uid}-results`

    /** Whether the result listbox is on screen: the query combobox's `aria-expanded`. Reactive. */
    export function isListShown(): boolean {
        return showingRows && rowsAreCurrent
    }

    /** The cursor row's option id while it's drawn, for the query combobox's `aria-activedescendant`. Reactive. */
    export function cursorOptionId(): string | undefined {
        return isListShown() ? columnList?.activeDescendantId(cursorIndex) : undefined
    }

    /**
     * Where a cursor key lands from row `from` (`ColumnList.cursorTarget`), or `null` when it
     * isn't one or no rows show.
     */
    export function cursorTarget(
        event: KeyboardEvent,
        from: number,
        options?: ColumnListCursorKeyOptions,
    ): number | null {
        return showingRows ? (columnList?.cursorTarget(event, from, options) ?? null) : null
    }

    /** Scrolls the cursor row into view. Called by the parent after cursor changes. */
    export function scrollCursorIntoView(): void {
        void tick().then(() => {
            columnList?.scrollIndexIntoView(cursorIndex)
        })
    }
</script>

<!-- The bolded match total inside the count-only sentence. `children` carries the
     already-formatted number from the message, so the locale decides where it sits. -->
{#snippet countTotal(children: import('svelte').Snippet)}<strong class="count-only-number type-panel-title"
        >{@render children()}</strong
    >{/snippet}

{#snippet iconCell({ row }: ColumnListCellContext<SearchResultEntry>)}
    <span class="icon-box">
        {#if getIconUrl(row.iconId)}
            <img class="icon-img" src={getIconUrl(row.iconId)} alt="" width="16" height="16" />
        {:else if row.isDirectory}
            <span class="icon-fallback"><Icon name="folder" size={16} aria-hidden="true" /></span>
        {:else}
            <span class="icon-fallback"><Icon name="file" size={16} aria-hidden="true" /></span>
        {/if}
    </span>
{/snippet}

<!-- Mid-truncating name. `useShortenMiddle` measures with pretext and snaps to '.' so the
     extension stays visible. Tooltip shows the full name only when truncation happened. -->
{#snippet nameCell({ row }: ColumnListCellContext<SearchResultEntry>)}
    <span class="name-cell">
        <span
            class="name-text"
            use:useShortenMiddle={{ text: row.name, preferBreakAt: '.', startRatio: 0.7, tooltipWhenTruncated: true }}
        ></span><TagDots tags={row.tags} />
    </span>
{/snippet}

<!-- Plain text, ❌ never links or buttons: a click on it is a click on the row. A screen reader
     reads the whole path, the eye gets it mid-truncated toward its tail. -->
{#snippet pathCell({ row }: ColumnListCellContext<SearchResultEntry>)}
    {@const path = resultPathText(row.parentPath)}
    <span class="sr-only">{path}</span>
    <div
        aria-hidden="true"
        use:useShortenMiddle={{
            text: path,
            preferBreakAt: shownSeparator(row.parentPath),
            startRatio: 0.3,
            tooltipWhenTruncated: true,
        }}
    ></div>
{/snippet}

{#snippet sizeCell({ row }: ColumnListCellContext<SearchResultEntry>)}
    <Size bytes={row.size} />
{/snippet}

{#snippet modifiedCell({ row }: ColumnListCellContext<SearchResultEntry>)}
    <DateLabel modifiedAt={row.modifiedAt} />
{/snippet}

<!-- The well wraps header + list + status bar so ONE element owns the rounded corners
     and clips the three square children inside them. It also carries the `flex: 1`
     that used to sit on `.results-container`, so the well (not the list alone) is
     what absorbs the dialog's spare height. -->
<div class="results-well" bind:this={wellEl} style:flex-basis={heldHeight ? `${String(heldHeight)}px` : undefined}>
    <!-- The list owns its column header, so the labels render ONLY with the rows (the
         `showingRows` predicate). Column labels over a spinner, a "no files match" list, the
         empty state, or a count-only total describe a table that isn't there, and they're the
         loudest thing in an otherwise quiet area. Every other state is a bare text container
         with no role, so axe doesn't flag `aria-required-children`. -->
    <div
        class="results-container"
        class:has-list={showingRows}
        class:is-held={rowsAreHeld && searchingIsSlow}
        inert={rowsAreHeld}
    >
        {#if !isIndexAvailable}
            <div class="index-unavailable">
                <p class="unavailable-message type-description">
                    {tString('queryUi.results.indexNotReady')}
                </p>
                {#if scanning}
                    <p class="unavailable-progress">
                        {entriesScanned > 0
                            ? tString('queryUi.results.scanProgressWithCount', {
                                  countText: formatEntryCount(entriesScanned),
                                  count: entriesScanned,
                              })
                            : tString('queryUi.results.scanProgress')}
                    </p>
                {/if}
            </div>
        {:else if !isIndexReady && hasSearched}
            <div class="loading-state type-description">
                <Spinner size="md" />
                <div class="loading-label">{tString('queryUi.results.loadingIndex')}</div>
            </div>
        {:else if liveWaiting && live}
            <!-- Three honest waits, not one spinner: working out what's already covered can
                 mean a multi-second index load on a big drive, reading the index is quick,
                 and walking what isn't indexed is unbounded. Saying which one you're in is
                 the difference between "slow" and "stuck". The counters and the way out
                 live in the status bar, so they don't move between here and there once the
                 first rows land. -->
            <div class="loading-state type-description">
                <Spinner size="md" />
                <div class="loading-label">{livePhaseLabel(live.phase)}</div>
            </div>
        {:else if isSearching && !streaming && !showingRows}
            <!-- D1/D2: the spinner and its label own the area while there are no rows to keep:
                 a first search, or one somebody asked for. Only once the wait is long enough to
                 read them. -->
            {#if searchingIsSlow}
                <div class="loading-state type-description">
                    <Spinner size="md" />
                    <div class="loading-label">{tString('queryUi.results.searching')}</div>
                </div>
            {/if}
        {:else if showingCount}
            <!-- Count-only: the search ran but the backend returned no rows, just a total. One
                 normal-size sentence with only the number in bold, and a way back to the list.
                 The `<total>` tag lets each locale put the number where its grammar wants it. -->
            <div class="count-only-summary" aria-live="polite">
                <p class="count-only-sentence type-description">
                    <Trans
                        key={countIsProvisional
                            ? 'queryUi.results.countOnly.soFar'
                            : 'queryUi.results.countOnly.sentence'}
                        params={{ count: totalCount, countText: formatInteger(totalCount) }}
                        snippets={{ total: countTotal }}
                    />
                </p>
                {#if onShowResults}
                    <Button variant="secondary" onclick={onShowResults}>
                        {tString('queryUi.results.countOnly.showResults')}
                    </Button>
                {/if}
            </div>
        {:else if showingNoResults}
            <!-- D4: structured no-results state. Heading + bulleted criteria list. -->
            <div class="no-results type-description">
                <p class="no-results-heading">{tString('queryUi.results.noMatchHeading')}</p>
                <ul class="no-results-criteria">
                    {#each buildCriteria() as item (item)}
                        <li>{item}</li>
                    {/each}
                </ul>
                {#if onWidenToVolume}
                    <!-- The scope bullet above names the constraint; this undoes it in one click.
                         ⌥V in the scope popover does the same, but nobody opens a popover to
                         explain an empty list. -->
                    <Button variant="secondary" onclick={onWidenToVolume}>
                        {tString('queryUi.results.widenToVolume')}
                    </Button>
                {/if}
            </div>
        {:else if !hasSearched && !query.trim() && isIndexReady && sizeFilter === 'any' && dateFilter === 'any'}
            <EmptyState
                {aiEnabled}
                {aiBlocked}
                {indexEntryCount}
                examples={emptyExamples}
                moreExamples={moreEmptyExamples}
                onPick={onPickExample}
            />
        {:else if showingRows}
            <ColumnList
                bind:this={columnList}
                {...columnListProps({
                    columns,
                    rows: results,
                    rowKey: (entry) => entry.path,
                    ariaLabel: tString('queryUi.results.listboxAria'),
                    id: listboxId,
                    cursorIndex,
                    // The mouse and the arrows share one cursor here.
                    onCursorChange: onHover,
                    hoverMovesCursor: true,
                    onReachEnd,
                    onRowClick: onResultClick,
                    onRowContextMenu: ({ row }) => {
                        onRowMenu(row)
                    },
                    headerClass: 'column-header',
                    rowClass: 'result-row',
                })}
            />
        {/if}
    </div>

    <QueryStatusBar held={rowsAreHeld} {statusText} {spokenStatus} {live} {streaming} {onStopLive} />
</div>

<style>
    /* The results zone (header + list + status bar) is the ONLY part of the dialog with
       a surface of its own: `--color-bg-primary`, a recessed well against the panel's
       `--color-bg-dialog`. Everything above it sits on the panel. That flip IS the
       separation between "how do I narrow this" and "here's what I found"; the chip
       strip's bottom hairline and the footer's top hairline only sharpen it.

       The well is inset from the panel edge like every other block in the dialog, so it
       rounds its corners and clips the three square children to them. `overflow: hidden`
       does the clipping; the list inside keeps its own scrolling. */
    .results-well {
        display: flex;
        flex-direction: column;
        flex: 1 1 auto;
        min-height: 0;
        border-radius: var(--radius-md);
        overflow: hidden;
    }

    /* The content area: the list, or the state that replaces it. The `flex: 1 1 auto`
       child of the well, so it absorbs every bit of room the status bar leaves. */
    .results-container {
        flex: 1 1 auto;
        min-height: 0;
        overflow-y: auto;
        background: var(--color-bg-primary);
    }

    /* Rows: the list scrolls its own viewport under a pinned header, so the container
       hands it the height instead of scrolling itself. */
    .results-container.has-list {
        display: flex;
        flex-direction: column;
        overflow: hidden;
    }

    /* Rows still waiting for their successors, once the wait shows. */
    .results-container.is-held[inert] {
        opacity: 0.5;
    }

    /* Vertical stack so the spinner sits above the label, matching the rest of
       the app's loading affordance (LoadingIcon). */
    .loading-state {
        padding: var(--spacing-xl) var(--spacing-lg);
        text-align: center;
        display: flex;
        flex-direction: column;
        align-items: center;
        justify-content: center;
        gap: var(--spacing-md);
    }

    /* The label inherits the container's description style; the class is the test hook. */
    .loading-label {
        text-align: center;
    }

    /* No-results state: heading + bulleted criteria list. Compact left-aligned
       block centered horizontally so the bullets line up readably. */
    .no-results {
        padding: var(--spacing-lg);
        display: flex;
        flex-direction: column;
        align-items: center;
        gap: var(--spacing-sm);
    }

    .no-results-heading {
        margin: 0;
        color: var(--color-text-primary);
    }

    /* Count-only summary: one body-size sentence with the total in bold, and a button
       back to the list. Centered in the results area, which holds nothing else here.
       Deliberately NOT a display-scale number: a lone huge digit reads as a dashboard
       stat, not as an answer to the question the user asked. */
    .count-only-summary {
        flex: 1 1 auto;
        min-height: 0;
        display: flex;
        flex-direction: column;
        align-items: center;
        justify-content: center;
        gap: var(--spacing-md);
        padding: var(--spacing-xl) var(--spacing-lg);
        text-align: center;
    }

    .count-only-sentence {
        margin: 0;
    }

    .count-only-number {
        font-variant-numeric: tabular-nums;
    }

    .no-results-criteria {
        margin: 0;
        padding: 0 0 0 1.25em;
        color: var(--color-text-tertiary);
        text-align: left;
    }

    .no-results-criteria li {
        margin: 0;
    }

    /* Cell contents. The cells themselves (font, tone, alignment, the cursor recolor) are
       `ColumnList`'s. */
    .icon-box {
        display: flex;
        align-items: center;
        justify-content: center;
        width: 16px;
        line-height: var(--font-line-height-flat);
    }

    .icon-img {
        width: 16px;
        height: 16px;
        object-fit: contain;
    }

    .icon-fallback {
        display: inline-flex;
        align-items: center;
        justify-content: center;
        color: var(--color-text-secondary);
    }

    .name-cell {
        display: flex;
        align-items: center;
    }

    /* Takes all the dots leave, so `useShortenMiddle` reads the track's width rather than its own
       text's. */
    .name-text {
        flex: 1;
        min-width: 0;
        overflow: hidden;
        white-space: nowrap;
    }

    /* Index unavailable message */
    .index-unavailable {
        padding: var(--spacing-lg) var(--spacing-md);
        text-align: center;
    }

    .unavailable-message {
        margin: 0;
    }

    .unavailable-progress {
        color: var(--color-text-tertiary);
        margin: var(--spacing-xs) 0 0;
    }
</style>
