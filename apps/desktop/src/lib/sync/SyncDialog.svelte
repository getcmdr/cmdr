<script lang="ts">
    /**
     * Synchronize folders (⌥⇧F5), Total Commander's "Synchronize dirs": the two panes' folders,
     * compared down through their subfolders. The two paths come first, read-only, drawn as the
     * location bar draws them (`BreadcrumbPath.svelte`). The options sit under them (mode, compare by,
     * subfolders, hidden files, a name filter, and the rare ones behind More options); under them
     * the show filters with their counts, then the list (`SyncGrid.svelte`), one row per pair
     * with an arrow for what the run does. Synchronize… opens the review step
     * (`SyncReview.svelte`) in the same dialog, and Start there hands the plan to the write
     * engine: the dialog closes and the progress dialog takes the run.
     *
     * Keyboard-first: the list has focus on open, and every key is a fixed registry command
     * (`sync-keys.ts`, `Main window/Synchronize folders`). The session is
     * `sync-state.svelte.ts`; this file wires it to the screen.
     */
    import { onDestroy, onMount, tick, untrack } from 'svelte'
    import ModalDialog from '#lib/ui/ModalDialog.svelte'
    import Button from '#lib/ui/Button.svelte'
    import Checkbox from '#lib/ui/Checkbox.svelte'
    import Chip from '#lib/ui/Chip.svelte'
    import Icon from '#lib/ui/Icon.svelte'
    import LiveAnnouncer from '#lib/ui/LiveAnnouncer.svelte'
    import NumberInput from '#lib/ui/NumberInput.svelte'
    import Select from '#lib/ui/Select.svelte'
    import TextInput from '#lib/ui/TextInput.svelte'
    import ToggleGroup from '#lib/ui/ToggleGroup.svelte'
    import type { IconName } from '#lib/ui/icons/icon-map.js'
    import { startedByWhenGuarded } from '#lib/ui/started-elsewhere-guard.js'
    import { addToast } from '#lib/ui/toast/index.js'
    import { hideTooltipFor, showTooltipNow, tooltip } from '#lib/tooltip/tooltip.js'
    import ShortcutChip from '#lib/ui/ShortcutChip.svelte'
    import BreadcrumbPath from '#lib/file-explorer/navigation/BreadcrumbPath.svelte'
    import { splitPathSegments } from '#lib/file-explorer/navigation/path-segments.js'
    import { wholeDisplayPath } from '#lib/file-explorer/pane/chrome/breadcrumb-bar.js'
    import { shownSeparator } from '#lib/path/grammar.js'
    import { getHomeFolder } from '#lib/tauri-commands/index.js'
    import { claimKey } from '#lib/shortcuts/claim-key.js'
    import { shortcutAsText } from '#lib/shortcuts/reactive-shortcuts.svelte.js'
    import { claimMenuCommand } from '#lib/commands/menu-claims.js'
    import type { CommandId } from '#lib/commands/index.js'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { formatInteger } from '#lib/intl/number-format.js'
    import { joinSentences } from '#lib/intl/sentence-join.js'
    import type { MessageKey } from '#lib/intl/keys.gen.js'
    import { getSetting } from '#lib/settings/index.js'
    import { getShowHiddenFiles } from '#lib/settings/reactive-settings.svelte.js'
    import { openFileViewer } from '#lib/file-viewer/open-viewer.js'
    import { openCompareWindow } from '#lib/file-compare/open-compare.js'
    import type { CompareBy, SyncCounts, SyncLocation, SyncMode, SyncShowFilters, SyncSide, SyncStartedAnswer } from '#lib/tauri-commands/sync.js'
    import type { RowActionKind } from './row-actions'
    import { createSyncState } from './sync-state.svelte'
    import { closeSyncDialog, type SyncDialogHost, type SyncDialogRequest } from './sync-trigger.svelte'
    import { syncKeyOf, FILTER_COMMANDS, type SyncKeyIntent } from './sync-keys'
    import { actionWords, deviationText, isSideProblem, problemText } from './sync-labels'
    import SyncGrid from './SyncGrid.svelte'
    import SyncReview from './SyncReview.svelte'
    import { connectingMayHelp, isSwitchedOff } from '#lib/file-operations/transfer/share-link-error-messages.js'
    import PresetsControl from '#lib/presets/PresetsControl.svelte'
    import { syncPresetsHost } from './presets-host'
    import SyncStatusSlot from './SyncStatusSlot.svelte'

    interface Props {
        request: SyncDialogRequest
        host: SyncDialogHost | undefined
    }

    const { request, host }: Props = $props()

    const tool = createSyncState({
        request: untrack(() => request),
        includeHiddenDefault: getShowHiddenFiles(),
        progressIntervalMs: () => getSetting('fileOperations.progressUpdateInterval'),
    })
    const startedBy = startedByWhenGuarded(untrack(() => request.initiator), untrack(() => request.guard))

    let bodyEl = $state<HTMLDivElement>()
    let presetsControl = $state<{ pressOpenKey: (road: 'keyboard' | 'menu') => void; openSave: () => void }>()
    let announcer: { announce: (message: string) => void } | undefined = $state()
    /** The home folder, for the paths' `~`; `''` until it resolves. */
    let userHomePath = $state('')

    const MODES: readonly { value: SyncMode; label: MessageKey; tip: MessageKey }[] = [
        { value: 'compareOnly', label: 'sync.mode.compareOnly', tip: 'sync.mode.compareOnly.tooltip' },
        { value: 'bothWays', label: 'sync.mode.bothWays', tip: 'sync.mode.bothWays.tooltip' },
        { value: 'updateRight', label: 'sync.mode.updateRight', tip: 'sync.mode.updateRight.tooltip' },
        { value: 'mirrorRight', label: 'sync.mode.mirrorRight', tip: 'sync.mode.mirrorRight.tooltip' },
    ]
    /** Which promise of the mode the person's changes break, worded, or `null` while they keep it. */
    const modeDeviationWords = $derived.by(() => {
        const deviation = tool.modeDeviation
        return deviation !== null && deviation.mode === tool.mode ? deviationText(deviation) : null
    })
    // The active mode's segment wears a warning sign while the person's changes break its promise,
    // and its tooltip leads with why.
    const modeOptions = $derived(
        MODES.map((m) => {
            const warning = m.value === tool.mode ? modeDeviationWords : null
            const tip = tString(m.tip)
            return {
                value: m.value,
                label: tString(m.label),
                warning: warning ?? undefined,
                tooltip: warning === null ? tip : `${warning}\n${tip}`,
            }
        }),
    )
    const compareByItems = $derived([
        { value: 'dateAndSize', label: tString('sync.compareBy.dateAndSize') },
        { value: 'sizeOnly', label: tString('sync.compareBy.sizeOnly') },
        { value: 'content', label: tString('sync.compareBy.content') },
    ])

    /**
     * The arrow filters: a glyph and a count, named for a screen reader. The glyphs wear Total
     * Commander's colors (→ green, ← blue, ≠ red, = plain), the grid's arrows the same two.
     */
    const GLYPH_FILTERS: readonly { key: keyof SyncShowFilters; icon: IconName; name: MessageKey; tip: MessageKey }[] = [
        { key: 'leftToRight', icon: 'arrow-right', name: 'sync.show.leftToRight', tip: 'sync.show.leftToRight.tooltip' },
        { key: 'equal', icon: 'equal', name: 'sync.show.equal', tip: 'sync.show.equal.tooltip' },
        { key: 'differs', icon: 'equal-not', name: 'sync.show.differs', tip: 'sync.show.differs.tooltip' },
        { key: 'rightToLeft', icon: 'arrow-left', name: 'sync.show.rightToLeft', tip: 'sync.show.rightToLeft.tooltip' },
    ]
    /** Present on both sides, or on one: Total Commander's "duplicates" and "singles". */
    const PRESENCE_FILTERS: readonly { key: 'duplicates' | 'singles'; label: MessageKey; tip: MessageKey }[] = [
        { key: 'duplicates', label: 'sync.show.duplicates', tip: 'sync.show.duplicates.tooltip' },
        { key: 'singles', label: 'sync.show.singles', tip: 'sync.show.singles.tooltip' },
    ]

    /** A side's path in the location bar's shape: whole, from its root, `~` for home. */
    function pathSegments(side: SyncLocation) {
        return splitPathSegments(wholeDisplayPath(side.path, side.volumeId, userHomePath)).map((seg) => ({ ...seg, target: null }))
    }

    /** A tooltip's text with the key that does the same, the house way. */
    function tipWithKey(text: MessageKey, commandId: CommandId) {
        return { text: tString(text), shortcut: shortcutAsText(commandId, 'tooltip') }
    }

    const counts = $derived(tool.counts)
    const onReview = $derived(tool.step === 'review')
    const differences = $derived(counts === null ? 0 : counts.leftToRight + counts.differs + counts.rightToLeft)
    const plan = $derived(tool.review?.summary ?? null)
    const copies = $derived(
        plan === null
            ? 0
            : [plan.olderOverwritesNewer, plan.overwrites, plan.copiesToRight, plan.copiesToLeft].reduce((n, g) => n + g.files + g.folders, 0),
    )
    const deletes = $derived(
        plan === null
            ? 0
            : [plan.trashLeft, plan.trashRight, plan.permanentLeft, plan.permanentRight].reduce((n, g) => n + g.files + g.folders, 0),
    )
    const canReview = $derived(tool.phase === 'ready' && tool.mode !== 'compareOnly')
    const canStart = $derived(
        onReview && tool.phase === 'ready' && !tool.starting && !tool.acceptance.blocked && copies + deletes > 0,
    )
    const blank = $derived.by((): string | null => {
        if (tool.phase === 'failed' && tool.failure !== null) return problemText(tool.failure)
        if (counts === null || tool.grid.count > 0) return null
        if (counts.duplicates + counts.singles === 0) return tString('sync.empty.bothEmpty')
        if (differences === 0 && !tool.filters.equal) return tString('sync.empty.match')
        return tString('sync.empty.filtered')
    })

    function focusGrid(): void {
        untrack(() => bodyEl?.querySelector<HTMLElement>('[role="treegrid"]')?.focus())
    }

    onMount(() => {
        void tool.open()
        void tool.loadPresets()
        void getHomeFolder().then((home) => {
            userHomePath = home
        })
        requestAnimationFrame(focusGrid)
        const releases = [
            // F2 is File > Rename's accelerator, ⌘A Select all's.
            claimMenuCommand('file.rename', () => {
                presetsControl?.pressOpenKey('menu')
            }),
            claimMenuCommand('selection.selectAll', () => {
                if (onReview) return false
                tool.grid.selectAll()
                return true
            }),
        ]
        return () => {
            for (const release of releases) release()
        }
    })

    onDestroy(() => {
        if (refusalAnchor !== null) hideTooltipFor(refusalAnchor)
        tool.dispose()
    })

    function close(): void {
        closeSyncDialog()
        void Promise.resolve().then(() => host?.refocus())
    }

    function actionSetWords(applied: number, action: string): string {
        return tString('sync.announce.actionSet', { count: applied, countText: formatInteger(applied), action })
    }

    async function view(side: SyncSide): Promise<void> {
        const path = await tool.pathOf(tool.grid.cursorIndex, side)
        if (path === null) {
            announcer?.announce(tString('sync.view.noFile', { side }))
            return
        }
        await openFileViewer(path, side === 'left' ? tool.left.volumeId : tool.right.volumeId)
    }

    /** The row a refusal is shown on and the cursor it stood for, so the cursor moving on takes it down. */
    let refusalAnchor: HTMLElement | null = null
    let refusalCursor = -1

    /** The cursor row as drawn; the list itself while that row isn't (scrolled away, or reloading). */
    function cursorRowElement(): HTMLElement | null {
        const list = bodyEl?.querySelector<HTMLElement>('[role="treegrid"]') ?? null
        const index = String(tool.grid.cursorIndex)
        return list?.querySelector<HTMLElement>(`.column-list-row[data-index="${index}"]`) ?? list
    }

    /**
     * A press on the list that didn't happen: said on the cursor row as a transient warning tooltip
     * (gone on the next key, click, scroll, or cursor move), and aloud. It's about the press, not
     * the state, so it never takes the Show row's status slot.
     */
    function refuse(words: string): void {
        announcer?.announce(words)
        void tick().then(() => {
            const anchor = cursorRowElement()
            if (anchor === null) return
            refusalAnchor = anchor
            refusalCursor = tool.grid.cursorIndex
            showTooltipNow(anchor, { text: words, tone: 'warning' }, { transient: true })
        })
    }

    // The cursor moving on takes a refusal down, whatever moved it.
    $effect(() => {
        const cursor = tool.grid.cursorIndex
        untrack(() => {
            if (refusalAnchor === null || cursor === refusalCursor) return
            hideTooltipFor(refusalAnchor)
            refusalAnchor = null
        })
    })

    /** Compare by content on the cursor row: its two files, each read through its own side's volume. */
    async function compareFiles(): Promise<void> {
        const inputs = await tool.compareInputsOf(tool.grid.cursorIndex)
        if (inputs === null) {
            refuse(tString('sync.compareByContent.needsTwoFiles'))
            return
        }
        await openCompareWindow(inputs.left, inputs.right)
    }

    async function runRow(action: RowActionKind, lead?: number): Promise<void> {
        const deviationBefore = modeDeviationWords
        const outcome = await tool.act(action, lead)
        if (outcome.refusal !== null) refuse(outcome.refusal)
        else if (outcome.applied > 0) {
            const words =
                outcome.action === null ? tString('commands.synchronizeFoldersResetAction.label') : actionWords(outcome.action)
            const set = actionSetWords(outcome.applied, words)
            // A pick that newly breaks the mode's promise says so too, as the Mode control's sign does.
            const deviation = modeDeviationWords
            const news = deviation !== null && deviation !== deviationBefore
            announcer?.announce(news ? joinSentences([set, deviation]) : set)
        }
    }

    /** The intents that carry nothing beyond their kind. */
    const PLAIN: Record<Exclude<SyncKeyIntent['kind'], 'row' | 'view' | 'extend' | 'filter'>, () => unknown> = {
        selectAll: () => {
            tool.grid.selectAll()
        },
        refresh: () => tool.refresh(),
        swap: () => tool.swapSides(),
        cycleCompareBy: () => {
            tool.cycleCompareBy()
        },
        toggleSubfolders: () => {
            tool.setOptions({ subfolders: !tool.options.subfolders })
        },
        toggleHiddenFiles: () => {
            tool.setOptions({ includeHidden: !tool.options.includeHidden })
        },
        presets: () => {
            presetsControl?.pressOpenKey('keyboard')
        },
        savePreset: () => {
            presetsControl?.openSave()
        },
        review: () => goToReview(),
        start: () => start(),
        compareFiles: () => compareFiles(),
    }

    async function run(intent: SyncKeyIntent): Promise<void> {
        if (intent.kind === 'row') await runRow(intent.action, intent.lead)
        else if (intent.kind === 'view') await view(intent.side)
        else if (intent.kind === 'extend') tool.grid.extend(intent.delta)
        else if (intent.kind === 'filter') await tool.toggleFilter(intent.key)
        else await PLAIN[intent.kind]()
    }

    async function goToReview(): Promise<void> {
        if (!canReview) return
        await tool.goToReview()
        await keepKeys()
    }

    /**
     * What held focus may be gone (the list on the way to the review; the switch with its refusal), which
     * drops it to <body>, where Enter (Start) and Escape (Back) reach nothing. The scrim takes it, as on open.
     */
    async function keepKeys(): Promise<void> {
        await tick()
        const overlay = bodyEl?.closest<HTMLElement>('.modal-overlay')
        if (onReview && !overlay?.contains(document.activeElement)) overlay?.focus()
    }

    async function backToGrid(): Promise<void> {
        tool.backToGrid()
        await tick()
        focusGrid()
    }

    function toastsFor(answer: SyncStartedAnswer): void {
        if (answer.changedSinceComparison > 0) {
            const count = answer.changedSinceComparison
            addToast(tString('sync.started.leftOut', { count, countText: formatInteger(count) }), { level: 'warn' })
        }
        if (answer.heldBack > 0) {
            addToast(tString('sync.started.heldBack', { count: answer.heldBack, countText: formatInteger(answer.heldBack) }), { level: 'warn' })
        }
    }

    async function start(acceptHiddenLinks = false): Promise<void> {
        if (!canStart) return
        const answer = await tool.start(acceptHiddenLinks)
        if (answer === null) {
            if (tool.notice !== null) announcer?.announce(tool.notice)
            await keepKeys()
            return
        }
        toastsFor(answer)
        const [left, right] = [tool.left, tool.right]
        closeSyncDialog()
        // After the dialog is gone: the progress dialog takes the main window's one modal slot.
        void tick().then(() => {
            host?.foregroundOperation({
                operationId: answer.operationId,
                operationType: 'sync',
                sourcePath: left.path,
                destinationPath: right.path,
                reverses: null,
            })
        })
    }

    function handleKeydown(e: KeyboardEvent): void {
        const inGrid = e.target instanceof Element && e.target.closest('[role="treegrid"]') !== null
        const intent = syncKeyOf(e, { inGrid, onReview })
        if (intent === null) return
        claimKey(e)
        void run(intent)
    }
</script>

{#snippet showCount(key: keyof SyncCounts)}
    <span class="show-count type-caption">{tString('sync.show.count', { countText: formatInteger(counts?.[key] ?? 0) })}</span>
{/snippet}

<ModalDialog
    titleId="synchronize-folders-title"
    dialogId="synchronize-folders"
    resizable
    fillBody
    containerStyle="width: min(1100px, 94vw); min-width: 720px; height: min(760px, 88vh)"
    onclose={close}
    onescape={onReview ? () => void backToGrid() : undefined}
    onkeydown={handleKeydown}
    keyScope="Main window/Synchronize folders"
    {startedBy}
>
    {#snippet title()}
        <span>{tString('sync.title')}</span>
    {/snippet}

    <div class="sheet" bind:this={bodyEl}>
        <!-- The two folders on one row, read-only, each path drawn as the location bar draws it, beside
             its label; the swap button sits between them, as tall as the row. -->
        <div class="folders type-small">
            <span class="folder-label">{tString('sync.leftFolder')}</span>
            <span class="folder-path"><BreadcrumbPath segments={pathSegments(tool.left)} separator={shownSeparator(tool.left.path)} /></span>
            {#if onReview}
                <span class="direction" aria-hidden="true"><Icon name="arrow-right" size={14} /></span>
            {:else}
                <span class="swap">
                    <!-- Named through its glyph: an `aria-label` beside the key chip would fail WCAG 2.5.3. -->
                    <Button
                        size="mini"
                        keyHint={{ commandId: 'synchronizeFolders.swapSides' }}
                        tooltipContent={tipWithKey('sync.swapSides.tooltip', 'synchronizeFolders.swapSides')}
                        onclick={() => { void tool.swapSides() }}
                    >
                        <span class="swap-glyph"><Icon name="arrow-left-right" size={14} aria-label={tString('sync.swapSides')} /></span>
                    </Button>
                </span>
            {/if}
            <span class="folder-label">{tString('sync.rightFolder')}</span>
            <span class="folder-path"><BreadcrumbPath segments={pathSegments(tool.right)} separator={shownSeparator(tool.right.path)} /></span>
        </div>

        {#if !onReview}
            <!-- What is compared: which entries take part. -->
            <div class="what">
                <span class="option" use:tooltip={tipWithKey('sync.subfolders.tooltip', 'synchronizeFolders.toggleSubfolders')}>
                    <!-- One flex item: `Checkbox` renders more than one element. -->
                    <span class="option-box">
                        <Checkbox checked={tool.options.subfolders} onCheckedChange={(on: boolean) => { tool.setOptions({ subfolders: on }) }}>
                            {tString('sync.subfolders')}
                        </Checkbox>
                    </span>
                    <span class="option-key" aria-hidden="true">
                        <ShortcutChip commandId="synchronizeFolders.toggleSubfolders" clickable={false} size="sm" />
                    </span>
                </span>
                <span class="option" use:tooltip={tipWithKey('sync.hiddenFiles.tooltip', 'synchronizeFolders.toggleHiddenFiles')}>
                    <span class="option-box">
                        <Checkbox checked={tool.options.includeHidden} onCheckedChange={(on: boolean) => { tool.setOptions({ includeHidden: on }) }}>
                            {tString('sync.hiddenFiles')}
                        </Checkbox>
                    </span>
                    <span class="option-key" aria-hidden="true">
                        <ShortcutChip commandId="synchronizeFolders.toggleHiddenFiles" clickable={false} size="sm" />
                    </span>
                </span>
                <label class="option filter" use:tooltip={{ text: tString('sync.filter.tooltip') }}>
                    <span class="type-caption">{tString('sync.filter.label')}</span>
                    <TextInput
                        value={tool.filterText}
                        size="compact"
                        mono
                        containerStyle="flex: 1 1 auto; min-width: 0"
                        oninput={(e: Event) => { tool.setFilterText((e.currentTarget as HTMLInputElement).value) }}
                        ariaLabel={tString('sync.filter.label')}
                    />
                </label>
            </div>
        {/if}

        {#if !onReview}
            <!-- How they're compared: the mode, what tells two files apart, and the clock rules. -->
            <div class="how">
                <ToggleGroup
                    semantics="toggles"
                    value={tool.mode}
                    options={modeOptions}
                    onChange={(value: string) => { tool.setMode(value as SyncMode) }}
                    ariaLabel={tString('sync.mode.label')}
                />
                <!-- Its key lives in the tooltip only: a chip beside a dropdown reads as part of it. -->
                <span class="option" use:tooltip={tipWithKey('sync.compareBy.tooltip', 'synchronizeFolders.cycleCompareBy')}>
                    <Select
                        items={compareByItems}
                        value={tool.options.by}
                        onChange={(value: string) => { tool.setOptions({ by: value as CompareBy }) }}
                        ariaLabel={tString('sync.compareBy.label')}
                    />
                </span>
                <!-- The clock rules only mean something when dates are compared. -->
                {#if tool.options.by === 'dateAndSize'}
                    <span class="option">
                        <span class="type-caption">{tString('sync.timeOffset')}</span>
                        <NumberInput
                            value={tool.options.timeOffsetSecs / 3600}
                            min={-24}
                            max={24}
                            step={0.25}
                            size="compact"
                            unit={tString('sync.timeOffset.unit')}
                            ariaLabel={tString('sync.timeOffset')}
                            onChange={(hours: number) => { tool.setOptions({ timeOffsetSecs: Math.round(hours * 3600) }) }}
                        />
                    </span>
                    <span class="option-box" use:tooltip={{ text: tString('sync.ignoreHourShift.tooltip') }}>
                        <Checkbox checked={tool.options.ignoreHourShift} onCheckedChange={(on: boolean) => { tool.setOptions({ ignoreHourShift: on }) }}>
                            {tString('sync.ignoreHourShift')}
                        </Checkbox>
                    </span>
                {/if}
            </div>

            <div class="show-row">
                <span class="type-caption show-label">{tString('sync.show.label')}</span>
                <!-- Each chip reads name (or arrow), key, then its count in parens, smaller and fainter:
                     "On one side ⌘6 (19)". -->
                {#each GLYPH_FILTERS as filter (filter.key)}
                    <Chip
                        variant="toggle"
                        pressed={tool.filters[filter.key]}
                        label=""
                        keyHint={{ commandId: FILTER_COMMANDS[filter.key] }}
                        tooltipContent={tipWithKey(filter.tip, FILTER_COMMANDS[filter.key])}
                        onActivate={() => { void tool.toggleFilter(filter.key) }}
                    >
                        {#snippet leading()}<span class="show-glyph" data-filter={filter.key}><Icon name={filter.icon} size={14} aria-label={tString(filter.name)} /></span>{/snippet}
                        {#snippet trailing()}{@render showCount(filter.key)}{/snippet}
                    </Chip>
                {/each}
                <span class="show-gap"></span>
                {#each PRESENCE_FILTERS as filter (filter.key)}
                    <Chip
                        variant="toggle"
                        pressed={tool.filters[filter.key]}
                        label={tString(filter.label)}
                        keyHint={{ commandId: FILTER_COMMANDS[filter.key] }}
                        tooltipContent={tipWithKey(filter.tip, FILTER_COMMANDS[filter.key])}
                        onActivate={() => { void tool.toggleFilter(filter.key) }}
                    >
                        {#snippet trailing()}{@render showCount(filter.key)}{/snippet}
                    </Chip>
                {/each}
                <SyncStatusSlot {tool} />
                {#if tool.working}
                    <Button size="mini" onclick={() => { void tool.stop() }}>{tString('sync.stop')}</Button>
                {:else}
                    <Button
                        size="mini"
                        keyHint={{ commandId: 'synchronizeFolders.refresh' }}
                        tooltipContent={tipWithKey('sync.refresh.tooltip', 'synchronizeFolders.refresh')}
                        onclick={() => { void tool.refresh() }}
                    >
                        {tString('sync.refresh')}
                    </Button>
                {/if}
            </div>
        {/if}

        {#if onReview && tool.notice !== null}
            <p class="review-notice type-caption" role="alert">{tool.notice}</p>
            {#if tool.hiddenLinks !== null}
                {@const why = tool.hiddenLinks.why}
                <div class="hidden-links-choices">
                    {#if !isSwitchedOff(why)}
                        <Button size="mini" onclick={() => { void start(true) }}
                            >{tString('fileOperations.errorDialog.goOnAnyway')}</Button
                        >
                    {/if}
                    {#if connectingMayHelp(why)}
                        <Button size="mini" onclick={() => { tool.connectAndReviewAgain() }}
                            >{tString(
                                isSwitchedOff(why)
                                    ? 'fileOperations.errorDialog.turnOnDirectConnection'
                                    : 'fileOperations.errorDialog.connectDirectly',
                            )}</Button
                        >
                    {/if}
                </div>
            {/if}
        {/if}

        {#if onReview && tool.review !== null}
            <SyncReview review={tool.review} acceptance={tool.acceptance} busy={tool.phase !== 'ready' || tool.starting} onAccept={tool.acceptRemovals} />
        {:else if !onReview}
            <div class="well">
                {#if blank !== null}
                    <div class="blank type-description" class:is-problem={tool.failure !== null && isSideProblem(tool.failure)}>
                        <p>{blank}</p>
                    </div>
                {:else}
                    <SyncGrid {tool} onIntent={(intent: SyncKeyIntent) => { void run(intent) }} onRefusal={refuse} />
                {/if}
            </div>
        {/if}

        <LiveAnnouncer bind:this={announcer} />
    </div>

    {#snippet footerLeading()}
        <div class="footer-leading">
            <PresetsControl bind:this={presetsControl} host={syncPresetsHost(tool)} />
            <span class="summary type-caption" role="status">
                {#if plan !== null && tool.mode !== 'compareOnly'}
                    {#if copies + deletes + plan.undecided === 0}
                        {tString('sync.summary.nothing')}
                    {:else}
                        {#if copies > 0}<span>{tString('sync.summary.copies', { count: copies, countText: formatInteger(copies) })}</span>{/if}
                        {#if deletes > 0}<span>{tString('sync.summary.deletes', { count: deletes, countText: formatInteger(deletes) })}</span>{/if}
                        {#if plan.undecided > 0}<span>{tString('sync.summary.undecided', { count: plan.undecided, countText: formatInteger(plan.undecided) })}</span>{/if}
                    {/if}
                {/if}
            </span>
        </div>
    {/snippet}
    {#snippet footer()}
        {#if onReview}
            <Button onclick={() => { void backToGrid() }}>{tString('sync.back')}</Button>
            <Button
                variant="primary"
                isDefault
                disabled={!canStart}
                tooltipContent={canStart ? undefined : { text: tString('sync.start.blockedTip') }}
                onclick={() => { void start() }}
            >
                {tString('sync.start')}
            </Button>
        {:else}
            <Button onclick={close}>{tString('sync.cancel')}</Button>
            <Button
                variant="primary"
                disabled={!canReview}
                keyHint={{ commandId: 'synchronizeFolders.review' }}
                tooltipContent={tool.mode === 'compareOnly' ? { text: tString('sync.review.compareOnlyTip') } : undefined}
                onclick={() => { void goToReview() }}
            >
                {tString('sync.review')}
            </Button>
        {/if}
    {/snippet}
</ModalDialog>

<style>
    /* The modal body clips at its edge, so the first row's focus rings (the swap button) need
       room above them: the ring's width plus its offset. */
    .sheet {
        display: flex;
        flex-direction: column;
        gap: var(--spacing-sm);
        height: 100%;
        min-height: 0;
        padding-top: calc(var(--spacing-focus-ring-width) + var(--spacing-focus-ring-offset));
        box-sizing: border-box;
    }

    /* One row: label and path per side, the swap button (or the review's arrow) between them. */
    .folders {
        display: grid;
        grid-template-columns: auto minmax(0, 1fr) auto auto minmax(0, 1fr);
        align-items: center;
        column-gap: var(--spacing-sm);
    }

    .folder-label {
        color: var(--color-text-secondary);
    }

    /* A flex box so the path's `flex: 1` fills the cell and its fit measures the cell's width. */
    .folder-path {
        display: flex;
        min-width: 0;
    }

    .swap,
    .direction {
        display: flex;
        align-items: center;
        margin: 0 var(--spacing-sm);
    }

    /* The glyph and its key chip centered in the button. */
    .swap :global(.btn) {
        display: inline-flex;
        align-items: center;
        gap: var(--spacing-xs);
    }

    .swap-glyph {
        display: inline-flex;
    }

    .what,
    .how,
    .show-row {
        display: flex;
        flex-wrap: wrap;
        align-items: center;
        gap: var(--spacing-sm) var(--spacing-md);
    }

    .option {
        display: flex;
        align-items: center;
        gap: var(--spacing-sm);
    }

    .option-box {
        display: flex;
    }

    .option-key {
        display: flex;
    }

    .option-key :global(.shortcut-chip) {
        color: var(--color-text-tertiary);
        background: transparent;
    }

    /* A chip's count is secondary: smaller, fainter, and figures that don't jiggle as it counts. */
    .show-count {
        color: var(--color-text-secondary);
        font-variant-numeric: tabular-nums;
    }

    /* Total Commander's colors: → green, ← blue, ≠ red, = the plain text color. */
    .show-glyph {
        display: inline-flex;
        color: var(--color-text-primary);
    }

    .show-glyph[data-filter='leftToRight'] {
        color: var(--color-sync-to-right);
    }

    .show-glyph[data-filter='rightToLeft'] {
        color: var(--color-sync-to-left);
    }

    .show-glyph[data-filter='differs'] {
        color: var(--color-error-text);
    }

    .filter {
        flex: 1 1 160px;
        min-width: 0;
    }

    .show-row {
        gap: var(--spacing-xs);
    }

    .show-label {
        color: var(--color-text-secondary);
        margin-right: var(--spacing-xs);
    }

    .show-gap {
        width: var(--spacing-sm);
    }

    .hidden-links-choices {
        display: flex;
        gap: var(--spacing-sm);
    }

    .review-notice {
        margin: 0;
        color: var(--color-warning-text);
    }

    .well {
        display: flex;
        flex-direction: column;
        flex: 1 1 auto;
        min-height: 150px;
        border: 1px solid var(--color-border-subtle);
        border-radius: var(--radius-md);
        background: var(--color-bg-primary);
        overflow: hidden;
    }

    .blank {
        flex: 1 1 auto;
        display: flex;
        align-items: center;
        justify-content: center;
        padding: var(--spacing-xl);
        text-align: center;
    }

    .blank p {
        margin: 0;
    }

    .blank.is-problem {
        color: var(--color-warning-text);
    }

    .footer-leading {
        display: flex;
        align-items: center;
        gap: var(--spacing-md);
        min-width: 0;
    }

    .summary {
        display: flex;
        gap: var(--spacing-sm);
        color: var(--color-text-secondary);
        white-space: nowrap;
    }
</style>
