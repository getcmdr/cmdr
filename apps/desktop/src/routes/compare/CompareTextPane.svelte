<script lang="ts">
    /**
     * The text-compare half of the compare window: the toolbar, and the diff in one of two layouts
     * over the same data: connected (`CompareConnectedView`, each side its own scroller, ribbons
     * between) or aligned (`CompareAlignedView`, one scroller, padded blocks), picked by "Align
     * changes". The window shell (`+page.svelte`) opens the session and mounts this with the result.
     *
     * Owns the `CompareView`. A toggle or a fold expansion calls `compare_set_view`, which re-lays
     * out in Rust, and the answer (a new `CompareLayout`) bumps `layoutVersion`, which drops every
     * cached line and segment. Rust installs only the NEWEST change that started (an overtaken one
     * answers `Cancelled`), so every success is what the session now holds: it's applied unless a
     * later answer already was. A failed newest change puts the switches back on the view of the
     * layout on screen (`appliedView`), never on a view that was never laid out. A re-layout keeps
     * the reading position by line number (`compare-reading-line.ts`), not by row index.
     *
     * Change navigation asks Rust for the next block on the layout's own axis, and the answer
     * names the block's number, so "Change 3 of 12" is always true where it's shown. That block is
     * the current change (`cursor`), marked in both layouts; a jump or a scrollbar tick sets it. It
     * stays while the block is at least partly on screen; once a hand scroll takes it fully away (or
     * a re-layout lands), it clears and the next jump starts from the top row.
     */
    import { onDestroy, onMount, tick, untrack } from 'svelte'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { getAppLogger } from '#lib/logging/logger.js'
    import LinkButton from '#lib/ui/LinkButton.svelte'
    import LiveAnnouncer from '#lib/ui/LiveAnnouncer.svelte'
    import {
        compareFindChange,
        compareGetLines,
        compareSetView,
        DEFAULT_COMPARE_VIEW,
        type CompareAxis,
        type CompareChangeTarget,
        type CompareLayout,
        type CompareOpenResult,
        type CompareView,
    } from '#lib/tauri-commands/index.js'
    import CompareAlignedView from './CompareAlignedView.svelte'
    import CompareConnectedView from './CompareConnectedView.svelte'
    import CompareToolbar, { type CompareViewOption } from './CompareToolbar.svelte'
    import { createCompareData } from './compare-data.svelte'
    import { compareKeyAction } from './compare-keyboard'
    import { readAlignChanges, writeAlignChanges } from './compare-layout-pref'
    import { changeLines, rowOnAxis, totalOnAxis } from './compare-navigation'
    import { findRowOfLine, linesOfRow, readingAnchorAt, type RowLines } from './compare-reading-line'
    import type { CompareViewApi } from './compare-view-api'

    interface Props {
        result: CompareOpenResult
    }

    const { result }: Props = $props()

    const log = getAppLogger('compare')

    /** Rows one reading-position probe asks for: enough to step past a long line's continuation rows. */
    const READING_PROBE_ROWS = 8

    const initialView: CompareView = { ...DEFAULT_COMPARE_VIEW }
    let view = $state<CompareView>(initialView)
    // svelte-ignore state_referenced_locally
    let layout = $state<CompareLayout | null>(result.layout)
    let layoutVersion = $state(0)
    let aligned = $state(readAlignChanges())
    /** The left row the layout being mounted opens at: where the other one was reading. */
    let startRow = $state(0)
    /** Where the last jump landed, while the person hasn't scrolled away from it. */
    let cursor = $state<CompareChangeTarget | null>(null)
    /** Numbers `compare_set_view` calls in the order they're sent. */
    let viewRequest = 0
    /** The call whose layout is on screen, and the view it laid out. */
    let appliedRequest = 0
    let appliedView: CompareView = initialView
    /** A change jump is running; a press meanwhile waits in `queuedJump` (the latest one wins). */
    let jumping = false
    let queuedJump: boolean | null = null
    /** Numbers the jumps, so a slow announcement never speaks over a newer one. */
    let jumpCount = 0
    /** Counts the person's scrolls, so a reading position restored after a re-layout never overrides one. */
    let userScrolls = 0
    let viewApi = $state<CompareViewApi>()
    let announcer = $state<{ announce: (message: string) => void }>()

    const data = createCompareData({
        getSessionId: () => result.sessionId,
        getLayout: () => layout ?? emptyLayout(),
    })

    // The re-layout effect is created first so it runs before the window effect that refetches.
    let appliedVersion = untrack(() => layoutVersion)
    $effect(() => {
        const version = layoutVersion
        if (version === appliedVersion) return
        appliedVersion = version
        data.reset()
    })

    $effect(() => {
        data.runWindowEffect()
    })

    onDestroy(() => {
        jumpCount++
    })

    function emptyLayout(): CompareLayout {
        return {
            leftRows: 0,
            rightRows: 0,
            alignedRows: 0,
            identical: true,
            changes: 0,
            insertedLines: 0,
            deletedLines: 0,
            modifiedLines: 0,
            rulerLeft: [],
            rulerRight: [],
            rulerAligned: [],
        }
    }

    /** Lays out `next` in Rust; `true` once its layout is the one on screen. */
    async function applyView(next: CompareView): Promise<boolean> {
        const request = ++viewRequest
        view = next
        try {
            const nextLayout = await compareSetView(result.sessionId, next)
            if (request <= appliedRequest) return false
            // The old layout's rows are still cached: read the line at the top before they go.
            const anchor = readingAnchor()
            appliedRequest = request
            appliedView = next
            layout = nextLayout
            layoutVersion++
            cursor = null
            if (anchor) void restoreReading(anchor, nextLayout.leftRows)
            return true
        } catch (error) {
            if (request !== viewRequest) return false
            log.warn('compare_set_view failed: {error}', { error })
            view = appliedView
            return false
        }
    }

    /** Where the person reads: the left row at the top (fractional) and the line it shows. */
    function readingAnchor(): { line: number; row: number; reading: number } | null {
        const reading = viewApi?.readingRow()
        if (reading === undefined) return null
        const at = readingAnchorAt(Math.floor(reading), (row) => data.left.getRow(row))
        return at && { ...at, reading }
    }

    /**
     * After a re-layout renumbered the rows, scrolls back to the line that was at the top. Until it
     * lands (or when the line can't be found) the view keeps the old row index, clamped. A hand
     * scroll or a newer layout meanwhile wins.
     */
    async function restoreReading(
        anchor: { line: number; row: number; reading: number },
        totalRows: number,
    ): Promise<void> {
        const version = layoutVersion
        const scrolls = userScrolls
        const sessionId = result.sessionId
        const probe = async (row: number): Promise<RowLines | null> => {
            const chunk = await compareGetLines(sessionId, 'left', row, READING_PROBE_ROWS)
            for (const [i, line] of chunk.rows.entries()) {
                const lines = linesOfRow(chunk.firstRow + i, line)
                if (lines) return lines
            }
            return null
        }
        try {
            const found = await findRowOfLine({ line: anchor.line, near: anchor.row, totalRows, probe })
            if (!found || version !== layoutVersion || scrolls !== userScrolls) return
            // A line keeps its offset into its rows (a long line's continuation); a fold has one row.
            const offset = found.first === found.last ? anchor.reading - anchor.row : 0
            viewApi?.showReadingRow(found.row + offset)
        } catch (error) {
            log.debug('Keeping the reading position failed: {error}', { error })
        }
    }

    function handleUserScroll(): void {
        userScrolls++
        if (cursor && !viewApi?.changeInView(cursor.change)) cursor = null
    }

    /** A scrollbar tick was pressed: its change (the first starting in `rows`, else the one running into them) becomes current. */
    async function selectChangeIn(axis: CompareAxis, rows: { from: number; to: number }): Promise<void> {
        const version = layoutVersion
        try {
            const starting = await firstChangeFrom(axis, rows.from)
            const target =
                starting && rowOnAxis(starting, axis) < rows.to
                    ? starting
                    : await compareFindChange(result.sessionId, axis, rows.from + 1, false)
            if (!target || version !== layoutVersion || !layout) return
            const jump = ++jumpCount
            cursor = target
            viewApi?.scrollToChange(target)
            void announceChange(target, layout.changes, jump)
        } catch (error) {
            log.warn('compare_find_change failed: {error}', { error })
        }
    }

    /** The first change starting at or after `row` on `axis`, or `null`. */
    async function firstChangeFrom(axis: CompareAxis, row: number): Promise<CompareChangeTarget | null> {
        if (row > 0) return await compareFindChange(result.sessionId, axis, row - 1, true)
        // The strictly-after lookup can't ask from row -1: a block starting at row 0 comes from the cached segments.
        if (!layout) return null
        await data.segments.ensure(axis, 0, 1, totalOnAxis(layout, axis))
        const first = data.segments.segments.find((segment) => segment[axis].start === 0 && segment.change !== null)
        if (first?.change != null) {
            const { change, left, right, aligned: alignedRange } = first
            return { change, leftRow: left.start, rightRow: right.start, alignedRow: alignedRange.start }
        }
        return await compareFindChange(result.sessionId, axis, 0, true)
    }

    function handleToggle(option: CompareViewOption, on: boolean): void {
        // A fold's id is the first left line it hides, so an ignore switch, which re-diffs, can make an
        // old id name a different fold. "Show all lines" keeps the diff, and with it the expansions.
        const expandedFolds = option === 'showAll' ? view.expandedFolds : []
        void applyView({ ...view, [option]: on, expandedFolds })
    }

    async function handleExpandFold(foldId: number): Promise<void> {
        if (view.expandedFolds.includes(foldId)) return
        // The fold on screen belongs to the applied layout's diff. While an ignore change re-diffs,
        // its id may name a different fold (or none) in the diff that will land: drop the click.
        if (
            view.ignoreWhitespace !== appliedView.ignoreWhitespace ||
            view.ignoreLineEndings !== appliedView.ignoreLineEndings
        ) {
            return
        }
        const applied = await applyView({ ...view, expandedFolds: [...view.expandedFolds, foldId] })
        // The re-layout unmounted the fold's button, which leaves focus on the body: give it to the view.
        if (!applied) return
        await tick()
        viewApi?.focus()
    }

    // The window opens with nothing focused, so ⌥↑ / ⌥↓ and the paging keys would reach no one
    // until a click. The text view takes focus quietly (no ring) once it has mounted.
    onMount(() => {
        void tick().then(() => viewApi?.focus())
    })

    async function handleAlignChange(on: boolean): Promise<void> {
        startRow = viewApi?.readingRow() ?? 0
        aligned = on
        writeAlignChanges(on)
        await tick()
        viewApi?.focus()
    }

    /** The change `forward` of the cursor (or of the top row, without one), or `null` at the edge. */
    async function findChange(forward: boolean): Promise<CompareChangeTarget | null> {
        const api = viewApi
        if (!api || !layout) return null
        const axis = api.navAxis()
        try {
            if (cursor) return await compareFindChange(result.sessionId, axis, rowOnAxis(cursor, axis), forward)
            const top = api.topRow()
            if (!forward) return await compareFindChange(result.sessionId, axis, top, false)
            // With no cursor, a change starting AT the top row is the next one, which the strictly-after
            // lookup would step past.
            return await firstChangeFrom(axis, top)
        } catch (error) {
            log.warn('compare_find_change failed: {error}', { error })
            return null
        }
    }

    /**
     * Steps to the next or previous change. One step at a time: each starts from where the last
     * landed, so overlapping presses (key repeat) can't land on one change twice. A press while
     * one runs is queued, and only the latest queued press is kept.
     */
    async function goToChange(forward: boolean): Promise<void> {
        if (jumping) {
            queuedJump = forward
            return
        }
        jumping = true
        try {
            await stepToChange(forward)
        } finally {
            jumping = false
        }
        const queued = queuedJump
        queuedJump = null
        if (queued !== null) await goToChange(queued)
    }

    /** One change step: find, move the cursor, scroll. Its announcement runs on, outside the step. */
    async function stepToChange(forward: boolean): Promise<void> {
        if (!layout || layout.changes === 0) return
        const total = layout.changes
        const version = layoutVersion
        const target = await findChange(forward)
        // A re-layout meanwhile renumbered the rows, so the answer names a row of the old layout.
        if (version !== layoutVersion) return
        const jump = ++jumpCount
        if (target === null) {
            announcer?.announce(tString('compare.text.announce.noMoreChanges'))
            return
        }
        cursor = target
        viewApi?.scrollToChange(target)
        void announceChange(target, total, jump)
    }

    /** Says where jump `jump` landed, once its lines are fetched, unless a newer jump has since run. */
    async function announceChange(target: CompareChangeTarget, total: number, jump: number): Promise<void> {
        const current = layout
        if (!current) return
        const span = await changeLines(data, current, target)
        if (jump !== jumpCount) return
        announcer?.announce(
            span
                ? tString('compare.text.announce.changeAt', {
                      index: target.change,
                      total,
                      lineCount: span.to - span.from + 1,
                      from: span.from,
                      to: span.to,
                  })
                : tString('compare.text.toolbar.position', { index: target.change, total }),
        )
    }

    function handleKeyDown(e: KeyboardEvent): void {
        const action = compareKeyAction(e)
        if (action === null) return
        e.preventDefault()
        void goToChange(action === 'nextChange')
    }

    /** With nothing focused (a control that had focus went away), the keys land on the body: still the pane's. */
    function handleWindowKeyDown(e: KeyboardEvent): void {
        if (e.target !== document.body || e.defaultPrevented) return
        handleKeyDown(e)
    }
</script>

<svelte:window onkeydown={handleWindowKeyDown} />

<!-- The window's keys arrive from whichever control has focus, so the wrapper listens for them. -->
<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="compare-text-pane" onkeydown={handleKeyDown}>
    <CompareToolbar
        {view}
        {aligned}
        changes={layout?.changes ?? 0}
        currentChange={cursor?.change ?? null}
        onToggle={handleToggle}
        onAlignChange={(on: boolean) => void handleAlignChange(on)}
        onPrevChange={() => void goToChange(false)}
        onNextChange={() => void goToChange(true)}
    />
    {#if layout}
        <div class="body">
            {#if aligned}
                <CompareAlignedView
                    bind:this={viewApi}
                    {result}
                    {layout}
                    {data}
                    {startRow}
                    onExpandFold={(foldId: number) => void handleExpandFold(foldId)}
                    onUserScroll={handleUserScroll}
                    currentChange={cursor?.change ?? null}
                    onTick={(axis: CompareAxis, rows: { from: number; to: number }) => void selectChangeIn(axis, rows)}
                />
            {:else}
                <CompareConnectedView
                    bind:this={viewApi}
                    {result}
                    {layout}
                    {data}
                    {startRow}
                    onExpandFold={(foldId: number) => void handleExpandFold(foldId)}
                    onUserScroll={handleUserScroll}
                    currentChange={cursor?.change ?? null}
                    onTick={(axis: CompareAxis, rows: { from: number; to: number }) => void selectChangeIn(axis, rows)}
                />
            {/if}
            {#if data.failed}
                <div class="read-error" role="alert">
                    {tString('viewer.error.readFailed')}
                    <LinkButton
                        onclick={() => {
                            data.retry()
                        }}>{tString('viewer.error.retry')}</LinkButton
                    >
                </div>
            {/if}
        </div>
    {/if}
    <LiveAnnouncer bind:this={announcer} />
</div>

<style>
    .compare-text-pane {
        display: flex;
        flex: 1;
        flex-direction: column;
        min-height: 0;
        background: var(--color-bg-primary);
        color: var(--color-text-primary);
    }

    .body {
        position: relative;
        display: flex;
        flex: 1;
        flex-direction: column;
        min-height: 0;
    }

    .read-error {
        position: absolute;
        top: 0;
        right: 0;
        left: 0;
        padding: var(--spacing-sm);
        color: var(--color-text-primary);
        background: var(--color-bg-secondary);
    }
</style>
