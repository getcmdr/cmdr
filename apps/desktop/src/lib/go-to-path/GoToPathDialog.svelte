<script lang="ts">
    /**
     * "Go to folder" (⌘G). One box, and a list under it that follows what's in the box:
     *
     * - **Empty**: the recents, each with its digit. Nothing is highlighted.
     * - **A folder's name** (`isPathText` says which): the places it offers, ranked by the backend.
     *   `folder-lookup.svelte.ts` holds what's highlighted and what Enter opens.
     * - **A path**: the one place it leads to, and a line under the list when that isn't what the
     *   text says. Enter goes by the text, as the row does.
     * - **Folders to choose from**, once Tab found several for a typed path (`path-completion.svelte.ts`).
     *   None is highlighted until ↑ or ↓ picks one, so Enter goes by the text until then.
     *
     * The list keeps its height, so the dialog never jumps while someone types.
     */
    import { onMount, onDestroy, tick, untrack } from 'svelte'
    import ModalDialog from '#lib/ui/ModalDialog.svelte'
    import TextInput from '#lib/ui/TextInput.svelte'
    import Button from '#lib/ui/Button.svelte'
    import Icon from '#lib/ui/Icon.svelte'
    import Spinner from '#lib/ui/Spinner.svelte'
    import LiveAnnouncer from '#lib/ui/LiveAnnouncer.svelte'
    import { focusNextStop, OWN_TAB_ATTRIBUTE } from '#lib/ui/focus-trap.js'
    import { isPlainEnter } from '#lib/ui/dialog-keys.js'
    import { tooltip } from '#lib/tooltip/tooltip.js'
    import { eventMatchesCommand } from '#lib/shortcuts/index.js'
    import { createDebounce, withTimeout } from '#lib/utils/timing.js'
    import {
        completeTypedPath,
        findFoldersByName,
        forgetFolderVisits,
        getHomeFolder,
        readClipboardTextToGoTo,
        resolveGoToPath,
        stopPathCompletion,
    } from '#lib/tauri-commands/index.js'
    import type { GoToPathResolution, GoToText, PaneRows, PlaceKind, TextPart } from '#lib/ipc/bindings.js'
    import { getAppLogger } from '#lib/logging/logger.js'
    import { shouldPrefillClipboard } from './go-to-path'
    import { createFolderLookup, SEARCH_ROW, type Pick } from './folder-lookup.svelte'
    import { createPathCompletion } from './path-completion.svelte'
    import { cutBeforeLastFolder, isPathText, shownPlace } from './place-text'
    import { namedPlaces } from './place-names'
    import { completedFace, foundFace, pathFace, recentFace, type Row } from './list-rows'
    import { previewSchemeInput, readSchemeInput, type GoToPathOutcome } from './scheme-intercept'
    import {
        getRecentPathsList,
        loadRecentPaths,
        removeRecentPath as removeRecentPathFromState,
    } from './recent-paths-state.svelte'
    import { formatInteger } from '#lib/intl/number-format.js'
    import { tString } from '#lib/intl/messages.svelte.js'

    interface Props {
        /** The focused pane's current path; relative input resolves against it. */
        baseDir: string
        /** The rows the focused pane shows right now, `null` while it has none. Asked with every letter. */
        getPaneRows: () => PaneRows | null
        /** Whether the file search can look through the pane's drive: without it, "Search files for…" isn't offered. */
        canSearchFiles: boolean
        /**
         * Jump handler. Closes the dialog on a successful (non-invalid) jump. `readAs`: the box's own
         * text (`path`), or a row's exact place (`listed`).
         */
        onGo: (input: string, readAs: GoToText) => Promise<GoToPathOutcome | undefined>
        onCancel: () => void
        /** "Search files for…": the host closes this dialog and opens the file search on `text`. */
        onSearchFiles: (text: string) => void
    }

    const { baseDir, getPaneRows, canSearchFiles, onGo, onCancel, onSearchFiles }: Props = $props()

    const log = getAppLogger('go-to-path')

    /** Debounce for the path preview's resolve. Long enough not to thrash a hung mount. */
    const RESOLVE_DEBOUNCE_MS = 200
    /** Hard cap so a slow mount can never freeze typing (per the plan). */
    const RESOLVE_TIMEOUT_MS = 2000
    /** How long the list has to rest before a screen reader hears how much is in it. */
    const ANNOUNCE_REST_MS = 400
    const LIST_ID = 'go-to-path-list'
    const PINNED_ID = 'go-to-path-more'

    let inputValue = $state('')
    let inputRef: HTMLInputElement | undefined = $state()
    let scrollerRef: HTMLElement | undefined = $state()
    let announcer: { announce: (message: string) => void } | undefined = $state()
    let home = $state('')
    /**
     * The line below the list, or `null` when there's none.
     *
     * ❗ Two tones, because two outcomes: `warning` is the nearest-ancestor case,
     * where the box does NOT name what the user will land on. `info` is a server
     * address, or a `..` past a link (the path exists; the line only says where it
     * really leads). Painting those yellow tells a person the good outcome is a problem.
     */
    let hint = $state<{ text: string; tone: 'warning' | 'info' } | null>(null)
    /** Where the typed path leads, and for which text, read from which folder. */
    let pathTarget = $state.raw<{ path: string; kind: PlaceKind; text: string; base: string } | null>(null)
    let isGoing = $state(false)
    let pickedRecent = $state<number | null>(null)

    const lookup = createFolderLookup({
        resolve: async (text) => {
            const resolution = await resolveOrNull(text, 'name')
            const leadsPastLink =
                (resolution?.kind === 'directory' || resolution?.kind === 'file') && resolution.crossedLink
            if (leadsPastLink && text === inputValue.trim()) hint = hintFor(resolution)
            return resolution
        },
        find: (text, namedHere, wait) => 
            findFoldersByName({ input: text, baseDir, namedHere, pane: getPaneRows(), places, wait }),
        canSearch: () => canSearchFiles,
        onPick: (pick) => { openPick(pick) },
    })

    const completion = createPathCompletion({
        ask: ({ text, how, question }) => completeTypedPath({ input: text, baseDir, ask: how, question }),
        stop: (question) => void stopPathCompletion(question),
        fill: (text) => { void fillBox(text) },
        moveOn: () => { if (inputRef && document.activeElement === inputRef) focusNextStop(inputRef) },
        onListGone: () => { if (mode === 'name') void lookup.ask(typed) },
    })

    const typed = $derived(inputValue.trim())
    /** What the box's text is. */
    const reading = $derived(typed === '' ? 'recents' : isPathText(typed) ? 'path' : 'name')
    /** What the list shows. */
    const mode = $derived(completion.folders.length > 0 ? 'completed' : reading)
    const offersSearch = $derived(mode === 'name' && canSearchFiles)
    const recents = $derived(getRecentPathsList().slice(0, 10))
    const places = $derived(namedPlaces([baseDir, ...recents.map(({ path }) => path)]))

    /** The whole text of a cell, for its tooltip once the row shortens it. */
    const wholeOf = (parts: TextPart[]) => ({ text: parts.map((part) => part.text).join(''), overflowOnly: true })

    const rows = $derived.by((): Row[] => {
        if (mode === 'recents') {
            return recents.map((recent, index) => ({
                ...recentFace(recent, index, home, places),
                remove: {
                    label: tString('goToPath.dialog.removeFromList'),
                    run: () => removeRecentPathFromState(recent.id),
                },
                go: () => void goTo(recent.path, 'listed'),
            }))
        }
        if (mode === 'path') {
            if (!pathTarget) return []
            const { text } = pathTarget
            return [{ ...pathFace(pathTarget, baseDir, home, places), remove: null, go: () => void goTo(text, 'path') }]
        }
        if (mode === 'completed') {
            return completion.folders.map((folder) => ({
                ...completedFace(folder, baseDir, home, places),
                remove: null,
                go: () => void goTo(folder.path, 'listed'),
            }))
        }
        return lookup.rows.map((place, index) => ({
            ...foundFace(place),
            remove:
                place.visited && lookup.selection === index
                    ? { label: tString('goToPath.dialog.forgetVisits'), run: () => forgetFolderVisits(place.path) }
                    : null,
            go: () => void goTo(place.path, 'listed'),
        }))
    })

    /** Whether the rows on screen still belong to older text, or a path's to the folder the pane has left. */
    const stale = $derived(
        mode === 'name'
            ? lookup.phase === 'asking'
            : mode === 'completed'
              ? completion.stale
              : mode === 'path' && pathTarget !== null && (pathTarget.text !== typed || pathTarget.base !== baseDir),
    )
    const selected = $derived.by((): number | typeof SEARCH_ROW | null => {
        if (mode === 'recents') return pickedRecent
        if (mode === 'name') return lookup.selection
        if (mode === 'completed') return completion.selection
        return rows.length > 0 && !stale ? 0 : null
    })
    /** A new list gets new ids: a screen reader says nothing when `aria-activedescendant` stays put. */
    const rowId = (index: number): string =>
        `go-to-path-row-${mode}-${String(mode === 'completed' ? completion.answer : lookup.answer)}-${String(index)}`
    const activeId = $derived(
        selected === null ? undefined : selected === SEARCH_ROW ? `go-to-path-search-${String(lookup.answer)}` : rowId(selected),
    )
    const nothingFound = $derived(mode === 'name' && lookup.phase === 'done')
    const canGo = $derived(!isGoing && (selected !== null || (typed !== '' && !nothingFound)))

    /** What the list says when it has no rows, `''` while that isn't known. */
    const emptyText = $derived.by(() => {
        if (rows.length > 0) return ''
        if (mode === 'recents') return tString('goToPath.dialog.noRecents')
        if (mode === 'name' && lookup.phase === 'done') return tString('goToPath.dialog.noMatch', { query: typed })
        return ''
    })
    /** The line below the list while more may come. */
    const progressText = $derived.by(() => {
        if (completion.looking) return tString('goToPath.dialog.lookingInFolder')
        if (mode !== 'name') return null
        if (lookup.waiting) return tString('goToPath.dialog.goingSoon')
        return lookup.phase === 'adding' ? tString('goToPath.dialog.stillLooking') : null
    })

    /** A path that's half typed leads nowhere yet, which is no news over the folders it can become. */
    const pathLine = $derived(mode === 'completed' ? null : hint)
    /** The line about a Tab, which says more than one about where the text leads. */
    const completionLine = $derived.by(() => {
        if (completion.unanswered) return tString('goToPath.dialog.folderNoAnswer')
        const { total, folders } = completion
        if (total <= folders.length || completion.stale) return null
        return tString('goToPath.dialog.firstFolders', {
            shown: formatInteger(folders.length),
            count: total,
            countText: formatInteger(total),
        })
    })

    /** Reads the typed path for its row and its line. Wrapped in `withTimeout` so a hung mount never blocks. */
    async function previewPath(value: string): Promise<void> {
        const text = value.trim()
        if (text === '' || !isPathText(text)) return
        // ❗ A scheme input never reaches the local resolver, here or on the jump:
        // it would answer "this path doesn't exist" about an address that is
        // about to work.
        const intent = await withTimeout(readSchemeInput(text), RESOLVE_TIMEOUT_MS, null)
        if (value !== inputValue) return
        if (intent) {
            pathTarget = null
            hint = { text: previewSchemeInput(intent), tone: 'info' }
            return
        }

        const base = baseDir
        const resolution = await withTimeout(resolveOrNull(text, 'path'), RESOLVE_TIMEOUT_MS, null)
        // A later keystroke may have changed the box while we awaited, or the pane moved
        // on; only apply if what we resolved is still current.
        if (value !== inputValue || base !== baseDir) return
        pathTarget = targetOf(resolution, text, base)
        hint = hintFor(resolution)
    }

    function targetOf(resolution: GoToPathResolution | null, text: string, base: string): typeof pathTarget {
        switch (resolution?.kind) {
            case 'directory':
                return { path: resolution.path, kind: 'folder', text, base }
            case 'file':
                return { path: resolution.path, kind: 'file', text, base }
            case 'nearestAncestor':
                return { path: resolution.ancestorDir, kind: 'folder', text, base }
            default:
                return null
        }
    }

    /** The line a resolution earns: where a path that doesn't exist leads instead, or
     * where a `..` past a link really leads (the box's text alone would say otherwise). */
    function hintFor(resolution: GoToPathResolution | null): typeof hint {
        if (resolution?.kind === 'nearestAncestor') {
            return { text: tString('goToPath.dialog.ancestorHint', { dir: shownPlace(resolution.ancestorDir, home, places) }), tone: 'warning' }
        }
        if ((resolution?.kind === 'directory' || resolution?.kind === 'file') && resolution.crossedLink) {
            return { text: tString('goToPath.dialog.throughLinkHint', { dir: shownPlace(resolution.path, home, places) }), tone: 'info' }
        }
        return null
    }

    /** Whether nobody has typed or picked a recent yet. A function so the TS literal-narrowing
     * across `await` boundaries doesn't flatten the post-await re-checks to constants. */
    function isUntouched(): boolean {
        return inputValue === '' && pickedRecent === null && !isGoing
    }

    async function resolveOrNull(input: string, readAs: GoToText): Promise<GoToPathResolution | null> {
        const result = await resolveGoToPath(input, baseDir, readAs)
        return result.status === 'ok' ? result.data : null
    }

    const debouncedPreview = createDebounce(() => {
        void previewPath(inputValue)
    }, RESOLVE_DEBOUNCE_MS)

    // A pane that navigates while a path is in the box: `./src` may lead elsewhere now.
    $effect(() => {
        const folder = baseDir
        untrack(() => {
            const hadList = mode === 'completed'
            completion.clear()
            if (hadList && reading === 'name') void lookup.ask(typed)
            if (reading === 'path' && pathTarget?.base !== folder) debouncedPreview.call()
        })
    })

    /** The box says something new, typed or filled in. */
    function handleInput(): void {
        pickedRecent = null
        completion.typed(inputValue)
        if (reading !== 'path') {
            debouncedPreview.cancel()
            pathTarget = null
            hint = null
        }
        scrollerRef?.scrollTo({ top: 0 })
        if (mode === 'name') {
            void lookup.ask(typed)
            return
        }
        lookup.clear()
        if (reading === 'path') debouncedPreview.call()
    }

    /** Tab completed the path: the box says so, ready for the next letter. */
    async function fillBox(text: string): Promise<void> {
        inputValue = text
        // The folder is there, so "This path doesn't exist" about the letters before it goes at once.
        pathTarget = null
        hint = null
        handleInput()
        if (mode !== 'completed') announcer?.announce(tString('goToPath.dialog.filledIn', { path: text }))
        await tick()
        inputRef?.setSelectionRange(text.length, text.length)
        // The caret moves without the box following it, and a long path ends out of sight.
        if (inputRef) inputRef.scrollLeft = inputRef.scrollWidth
    }

    /** Goes where `input` says. `invalid` keeps the dialog open (the user should fix their input). */
    async function goTo(input: string, readAs: GoToText): Promise<void> {
        if (!input || isGoing) return
        isGoing = true
        completion.left()
        try {
            const outcome = await onGo(input, readAs)
            // ❗ A hand-off's sheet opens only AFTER the close, or it sits under this
            // dialog (`GoToPathOutcome`).
            if (outcome && outcome.kind !== 'invalid') {
                onCancel()
                if (outcome.kind === 'handed_off') void outcome.openSheet()
            }
        } finally {
            isGoing = false
        }
    }

    function openPick(pick: Pick): void {
        if (pick.kind === 'search') onSearchFiles(pick.text)
        else void goTo(pick.place.path, 'listed')
    }

    /** Enter, and the "Go" button. */
    function confirmGo(): void {
        if (isGoing) return
        // ❗ Enter means the text as it is: a Tab's late answer would change it, and end `lookup`'s wait.
        completion.left()
        if (mode === 'name') lookup.enter()
        else if (mode === 'path') void goTo(typed, 'path')
        else if (mode === 'completed') {
            if (completion.selection === null) void goTo(typed, 'path')
            else rows[completion.selection].go()
        } else if (pickedRecent !== null) rows[pickedRecent]?.go()
    }

    /** ↑ and ↓ go around, a page stops at the ends. */
    function move(by: number): void {
        if (mode === 'name') {
            if (Math.abs(by) === 1) lookup.move(by)
            else lookup.pageBy(by > 0 ? 1 : -1)
        } else if (mode === 'completed') {
            completion.move(by)
        } else if (mode === 'recents' && recents.length > 0) {
            const last = recents.length - 1
            const from = pickedRecent ?? (by > 0 ? -1 : last + 1)
            const to = from + by
            pickedRecent = Math.abs(by) === 1 ? (to + last + 1) % (last + 1) : Math.max(0, Math.min(last, to))
        }
        void tick().then(() => {
            if (activeId) document.getElementById(activeId)?.scrollIntoView({ block: 'nearest' })
        })
    }

    const MOVES: Partial<Record<string, number>> = { ArrowDown: 1, ArrowUp: -1, PageDown: 9, PageUp: -9 }

    /** Keys from anywhere in the dialog, the box included. */
    function handleKeydown(event: KeyboardEvent): void {
        if (event.isComposing) return
        // ⌘G again: back to the box, whatever has focus, and the next letter starts over.
        if (eventMatchesCommand(event, 'nav.goToPath')) {
            event.preventDefault()
            inputRef?.focus()
            inputRef?.select()
            return
        }
        const by = MOVES[event.key]
        if (by === undefined || event.metaKey || event.ctrlKey || event.altKey || event.shiftKey) return
        event.preventDefault()
        inputRef?.focus()
        move(by)
    }

    function handleInputKeydown(event: KeyboardEvent): void {
        const { altKey, ctrlKey, metaKey, shiftKey } = event
        const isPlainTab = event.key === 'Tab' && !(altKey || ctrlKey || metaKey || shiftKey || event.isComposing)
        if (isPlainTab && completion.takesTab) {
            event.preventDefault()
            completion.tab()
            return
        }
        // Bare Enter only: ⌘Enter and friends aren't "go", and swallowing them here
        // would shadow whatever combo the user actually pressed.
        if (!isPlainEnter(event)) return
        event.preventDefault()
        event.stopPropagation()
        confirmGo()
    }

    /** Where the pointer was. A list that changes under a resting pointer must not move the highlight. */
    let pointer: { x: number; y: number } | null = null
    function handleRowPointer(event: MouseEvent, row: number | typeof SEARCH_ROW): void {
        const before = pointer
        pointer = { x: event.clientX, y: event.clientY }
        if (mode !== 'name' || !before || (before.x === pointer.x && before.y === pointer.y)) return
        lookup.point(row)
    }

    /** The box keeps focus: a click on a row is a pick, not a move of the caret. */
    function keepBoxFocused(event: MouseEvent): void {
        event.preventDefault()
    }

    async function handleRemove(event: MouseEvent, remove: NonNullable<Row['remove']>): Promise<void> {
        // The next row's × slides under the pointer, and forgotten visits don't come back: a
        // double-click takes one folder's. A key press counts as 0 clicks.
        if (mode === 'name' && event.detail > 1) return
        const text = typed
        await remove.run()
        pickedRecent = null
        // Asked again rather than taken out here: a folder can stay in the list for another
        // reason, and one that couldn't be forgotten stays with its clock.
        if (mode === 'name' && text === typed) void lookup.ask(text)
        // Keep keyboard focus inside the dialog after the row disappears.
        inputRef?.focus()
    }

    $effect(() => {
        // Longer lists have a line under them, which is read as it changes.
        if (mode !== 'completed' || completion.stale || completionLine !== null) return
        const text = tString('goToPath.dialog.folderCount', { count: completion.total })
        const timer = setTimeout(() => { announcer?.announce(text) }, ANNOUNCE_REST_MS)
        return () => { clearTimeout(timer) }
    })

    $effect(() => {
        if (mode !== 'name' || lookup.phase === 'asking') return
        const count = rows.length
        const text =
            count === 0
                ? emptyText
                : tString(lookup.more ? 'goToPath.dialog.resultCountMore' : 'goToPath.dialog.resultCount', { count })
        // Read so that a new list with as many rows is announced too.
        const list = lookup.answer
        const timer = setTimeout(() => {
            if (text !== '' && list === lookup.answer) announcer?.announce(text)
        }, ANNOUNCE_REST_MS)
        return () => { clearTimeout(timer) }
    })

    /** Puts `text` in the box, selected, so typing replaces it. */
    async function prefill(text: string): Promise<void> {
        inputValue = text
        handleInput()
        await tick()
        inputRef?.select()
    }

    onMount(async () => {
        await tick()
        inputRef?.focus()

        // Load recents and try a clipboard prefill in parallel.
        void loadRecentPaths()
        void getHomeFolder().then(
            (folder) => { home = folder },
            () => { /* Paths show whole, without a `~`. */ },
        )

        try {
            const clip = (await readClipboardTextToGoTo())?.trim() ?? ''
            // Only prefill while the dialog is untouched (the user may have typed or
            // picked a recent already, here or after the resolve await: Enter
            // belongs to that) and the clipboard resolves to something on disk.
            if (clip && isUntouched()) {
                // A copied server address is exactly what someone opened this
                // box to paste, so it prefills without asking the local resolver
                // (which would call it unresolvable).
                if (await readSchemeInput(clip)) {
                    if (isUntouched()) await prefill(clip)
                    return
                }
                const resolution = await resolveOrNull(clip, 'path')
                if (resolution && shouldPrefillClipboard(resolution) && isUntouched()) await prefill(clip)
            }
        } catch (error) {
            log.debug('Clipboard prefill skipped: {error}', { error })
        }
    })

    onDestroy(() => {
        debouncedPreview.cancel()
        lookup.clear()
        completion.clear()
    })
</script>

{#snippet marked(parts: TextPart[])}{#each parts as part, index (index)}{#if part.matched}<b>{part.text}</b>{:else}{part.text}{/if}{/each}{/snippet}

<!-- The head gives way in a narrow row, the last folder stays whole. -->
{#snippet shortened(parts: TextPart[])}
    {@const { head, tail } = cutBeforeLastFolder(parts)}<span class="head">{@render marked(head)}</span><span class="tail"
        >{@render marked(tail)}</span
    >
{/snippet}

<ModalDialog
    titleId="go-to-path-title"
    dialogId="go-to-path"
    onclose={onCancel}
    onkeydown={handleKeydown}
    containerStyle="width: 560px"
    resizable="horizontal"
    fillBody
>
    {#snippet title()}{tString('goToPath.dialog.title')}{/snippet}

    <div class="dialog-body">
        <TextInput
            bind:inputElement={inputRef}
            bind:value={inputValue}
            mono
            warning={pathLine?.tone === 'warning'}
            ariaLabel={tString('goToPath.dialog.inputAriaLabel')}
            role="combobox"
            aria-expanded="true"
            aria-autocomplete="list"
            aria-controls={offersSearch ? `${LIST_ID} ${PINNED_ID}` : LIST_ID}
            aria-activedescendant={activeId}
            aria-describedby="go-to-path-hint"
            spellcheck={false}
            autocomplete="off"
            autocapitalize="off"
            placeholder={tString('goToPath.dialog.inputPlaceholder')}
            onkeydown={handleInputKeydown}
            oninput={handleInput}
            onblur={completion.left}
            {...{ [OWN_TAB_ATTRIBUTE]: completion.takesTab ? '' : undefined }}
        />

        <div class="well" class:stale>
            <div class="scroller" bind:this={scrollerRef}>
                {#if emptyText !== ''}
                    <p class="empty type-description">{emptyText}</p>
                {/if}
                <!-- The box has the keyboard (`handleKeydown`), so the rows only take the mouse. -->
                <!-- svelte-ignore a11y_click_events_have_key_events -->
                <div
                    id={LIST_ID}
                    role="listbox"
                    aria-label={mode === 'recents' ? tString('goToPath.dialog.recentsAriaLabel') : tString('goToPath.dialog.listAriaLabel')}
                >
                    {#each rows as row, index (row.key)}
                        <div
                            id={rowId(index)}
                            class="row"
                            class:selected={selected === index}
                            role="option"
                            tabindex="-1"
                            aria-selected={selected === index}
                            onmousedown={keepBoxFocused}
                            onmousemove={(event) => { handleRowPointer(event, index) }}
                            onclick={row.go}
                        >
                            {#if row.digit !== null}
                                <span class="digit-chip type-fine-print" aria-hidden={mode === 'recents'}>{row.digit}</span>
                            {:else if row.icon}
                                <span class="glyph"><Icon name={row.icon} size={16} aria-hidden="true" /></span>
                            {/if}
                            {#if row.whole}
                                <span class="recent" use:tooltip={wholeOf(row.name)}
                                    >{@render shortened(row.name)}</span
                                >
                            {:else}
                                <span class="name" use:tooltip={wholeOf(row.name)}>{@render marked(row.name)}</span>
                                <span class="where type-hint" use:tooltip={wholeOf(row.parent)}>{@render shortened(row.parent)}</span>
                            {/if}
                            {#if row.here}<span class="tag type-hint">{tString('goToPath.dialog.youAreHere')}</span>{/if}
                            <span class="end">
                                {#if row.visited && !row.remove}<Icon name="clock" size={13} aria-hidden="true" />{/if}
                            </span>
                        </div>
                    {/each}
                </div>
                <!-- Beside the list, over the rows' ends: a list's option can't hold a button. -->
                {#each rows as row, index (row.key)}
                    {#if row.remove}
                        {@const remove = row.remove}
                        <button
                            type="button"
                            class="remove-button"
                            style:top="calc({index} * var(--spacing-row-height) + (var(--spacing-row-height) - 22px) / 2)"
                            tabindex={selected === index ? 0 : -1}
                            aria-label={remove.label}
                            use:tooltip={remove.label}
                            onclick={(event) => void handleRemove(event, remove)}
                        >
                            <Icon name="x" size={14} />
                        </button>
                    {/if}
                {/each}
            </div>
            {#if offersSearch}
                <!-- svelte-ignore a11y_click_events_have_key_events -->
                <div id={PINNED_ID} class="pinned" role="listbox" aria-label={tString('goToPath.dialog.moreAriaLabel')}>
                    <div
                        id="go-to-path-search-{lookup.answer}"
                        class="row"
                        class:selected={selected === SEARCH_ROW}
                        role="option"
                        tabindex="-1"
                        aria-selected={selected === SEARCH_ROW}
                        onmousedown={keepBoxFocused}
                        onmousemove={(event) => { handleRowPointer(event, SEARCH_ROW) }}
                        onclick={() => { onSearchFiles(typed) }}
                    >
                        <span class="glyph"><Icon name="search" size={16} aria-hidden="true" /></span>
                        <span class="name wide">{tString('goToPath.dialog.searchFiles', { query: typed })}</span>
                    </div>
                </div>
            {/if}
        </div>

        <!-- One line with a place of its own, so the list never moves for it. Always there: a live
             region added together with its text says nothing. -->
        <div
            id="go-to-path-hint"
            class="hint type-caption"
            class:warning={pathLine?.tone === 'warning' && !progressText && !completionLine}
            role="status"
        >
            {#if progressText}
                <Spinner size="sm" />
                <span class="hint-text">{progressText}</span>
            {:else if completionLine}
                <span class="hint-text" use:tooltip={{ text: completionLine, overflowOnly: true }}>{completionLine}</span>
            {:else if pathLine}
                <span class="hint-text" use:tooltip={{ text: pathLine.text, overflowOnly: true }}>{pathLine.text}</span>
            {/if}
        </div>
        <LiveAnnouncer bind:this={announcer} />
    </div>

    {#snippet footer()}
        <Button variant="secondary" onclick={onCancel}>{tString('goToPath.dialog.cancel')}</Button>
        <Button variant="primary" isDefault onclick={confirmGo} disabled={!canGo}
            >{tString('goToPath.dialog.confirm')}</Button
        >
    {/snippet}
</ModalDialog>

<style>
    .dialog-body {
        --spacing-row-height: calc(28px * var(--font-scale));

        display: flex;
        flex-direction: column;
        flex: 1 1 auto;
        min-height: 0;
        /* Room for the box's focus ring: the dialog's body would cut the ring off. */
        padding-top: var(--spacing-xxs);
    }

    /* Ten rows and the pinned one, whatever is in it. A low window takes rows from the list, so the
       pinned one and the line below stay in sight. */
    .well {
        margin-top: var(--spacing-md);
        flex: 0 1 calc(11 * var(--spacing-row-height));
        min-height: calc(3 * var(--spacing-row-height));
        display: flex;
        flex-direction: column;
        overflow: hidden;
        background: var(--color-bg-primary);
        border-radius: var(--radius-md);
    }

    .scroller {
        position: relative;
        flex: 1 1 0;
        min-height: 0;
        overflow-y: auto;
        overscroll-behavior: contain;
        /* Rows on screen stay put when more come in below. */
        overflow-anchor: none;
    }

    .pinned {
        flex: 0 0 auto;
        border-top: 1px solid var(--color-border-subtle);
    }

    .empty {
        margin: 0;
        padding: var(--spacing-xl) var(--spacing-lg);
        text-align: center;
        overflow-wrap: anywhere;
    }

    .row {
        display: flex;
        align-items: center;
        gap: var(--spacing-sm);
        height: var(--spacing-row-height);
        padding: 0 var(--spacing-sm) 0 var(--spacing-md);
        white-space: nowrap;
    }

    .row.selected {
        background: var(--color-accent-subtle);
    }

    /* The answer is usually there within a frame: without the pause the highlight would blink with
       every letter. Enter already waits for the answer by then. */
    .stale .row {
        transition: background-color 0s 60ms;
    }

    .glyph {
        flex: 0 0 auto;
        display: inline-flex;
        color: var(--color-text-secondary);
    }

    .name {
        flex: 0 1 auto;
        max-width: 62%;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: pre;
    }

    .name.wide {
        max-width: 100%;
    }

    .where,
    .recent {
        flex: 1 1 0;
        min-width: 0;
        display: flex;
        overflow: hidden;
        white-space: pre;
    }

    .where b {
        font-weight: var(--font-weight-semibold);
        color: var(--color-text-primary);
    }

    .row.selected .where {
        color: var(--color-text-primary);
    }

    .head,
    .tail {
        overflow: hidden;
        text-overflow: ellipsis;
    }

    .head {
        flex: 0 1 auto;
    }

    .tail {
        flex: 0 0 auto;
        max-width: 75%;
    }

    .recent {
        /* allowed-typography: monospace path */
        font-size: var(--font-size-sm);
        font-family: var(--font-mono);
    }

    .tag {
        flex: 0 0 auto;
    }

    .digit-chip {
        flex: 0 0 auto;
        display: inline-flex;
        align-items: center;
        justify-content: center;
        width: 16px;
        height: 16px;
        font-family: var(--font-mono);
        color: var(--color-text-secondary);
        background: var(--color-bg-tertiary);
        border-radius: var(--radius-xs);
    }

    /* The clock's place, and the ×'s, which sits over it (`.remove-button`). */
    .end {
        flex: 0 0 22px;
        display: inline-flex;
        align-items: center;
        justify-content: center;
        color: var(--color-text-tertiary);
    }

    .remove-button {
        position: absolute;
        right: var(--spacing-sm);
        display: inline-flex;
        align-items: center;
        justify-content: center;
        width: 22px;
        height: 22px;
        padding: 0;
        color: var(--color-text-tertiary);
        background: none;
        border: none;
        border-radius: var(--radius-xs);
    }

    .remove-button:hover {
        color: var(--color-text-primary);
        background: var(--color-bg-tertiary);
    }

    .hint {
        flex: 0 0 auto;
        display: flex;
        align-items: center;
        gap: var(--spacing-xs);
        height: calc(26px * var(--font-scale));
        padding-top: var(--spacing-xs);
    }

    .hint.warning {
        color: var(--color-warning);
    }

    .hint-text {
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
    }
</style>
