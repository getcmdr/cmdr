<script lang="ts">
    /**
     * The Compare by content window: reads the two files from the URL, opens them through
     * `compare_open`, shows how far the open has got, and hands the result to the text or byte
     * pane. Everything the panes draw is theirs; this is the window shell (init, open, failure,
     * close), modelled on the viewer's.
     */
    import { onMount, onDestroy, tick } from 'svelte'
    import { getCurrentWindow } from '@tauri-apps/api/window'
    import type { UnlistenFn } from '@tauri-apps/api/event'
    import {
        compareOpen,
        compareClose,
        onCompareOpenProgress,
        DEFAULT_COMPARE_VIEW,
        type CompareMode,
        type CompareOpenResult,
        type CompareProgress,
    } from '#lib/tauri-commands/index.js'
    import { showSelfWindow } from '#lib/child-window-show.js'
    import { closeSelfWindow } from '#lib/child-window-close.js'
    import { initWindowSettings, initWindowLanguageSync } from '#lib/settings/window-settings.js'
    import { initAccentColor, cleanupAccentColor } from '#lib/accent-color.js'
    import { initGlassMaterial, cleanupGlassMaterial } from '#lib/glass-material.js'
    import { initDisplayAccessibility, cleanupDisplayAccessibility } from '#lib/display-accessibility.js'
    import { initTextSize, cleanupTextSize } from '#lib/text-size.svelte.js'
    import { initializeShortcuts } from '#lib/shortcuts/index.js'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { getAppLogger } from '#lib/logging/logger.js'
    import { lastName } from '#lib/path/grammar.js'
    import Button from '#lib/ui/Button.svelte'
    import CompareOpenProgress from './CompareOpenProgress.svelte'
    import CompareTextPane from './CompareTextPane.svelte'
    import CompareBinaryPane from './CompareBinaryPane.svelte'
    import { handleCompareOpenFailure, type CompareOpenFailure } from './compare-open-failure'
    import { readCompareOptions, type CompareOptions } from './compare-prefs'

    const log = getAppLogger('compare')

    /** A quick local open never flashes the progress panel; only one still going after this does. */
    const PROGRESS_DELAY_MS = 400

    let left = $state<{ path: string; volumeId: string } | null>(null)
    let right = $state<{ path: string; volumeId: string } | null>(null)
    let result = $state<CompareOpenResult | null>(null)
    /** The remembered options the open laid out for, handed to the text pane with its result. */
    let openedOptions = $state<CompareOptions | null>(null)
    let failure = $state<CompareOpenFailure | null>(null)
    let loading = $state(true)
    let progress = $state<CompareProgress | null>(null)
    let showProgress = $state(false)
    let windowReady = $state(false)
    let progressTimer: ReturnType<typeof setTimeout> | undefined
    let unlistenProgress: UnlistenFn | undefined
    let unsubscribeLanguage: (() => void) | undefined
    let destroyed = false
    /** The mode of the open in flight, so Retry repeats it. */
    let lastMode: CompareMode = 'auto'

    /** The names in the title: the files' own once open, the paths' last parts until then. */
    const names = $derived(
        result
            ? { left: result.left.fileName, right: result.right.fileName }
            : left && right
              ? { left: lastName(left.path), right: lastName(right.path) }
              : null,
    )

    function closeSession(sessionId: string): void {
        compareClose(sessionId).catch((e: unknown) => {
            log.warn("Couldn't close compare session {sessionId}: {error}", { sessionId, error: e })
        })
    }

    function closeWindow(): void {
        // ❌ Never `getCurrentWindow().close()` here (see `#lib/child-window-close`).
        void closeSelfWindow()
    }

    async function open(mode: CompareMode): Promise<void> {
        if (!left || !right) return
        lastMode = mode
        loading = true
        failure = null
        progress = null
        showProgress = false
        clearTimeout(progressTimer)
        progressTimer = setTimeout(() => {
            showProgress = true
        }, PROGRESS_DELAY_MS)
        try {
            const options = readCompareOptions()
            const view = {
                ...DEFAULT_COMPARE_VIEW,
                ignoreWhitespace: options.ignoreWhitespace,
                ignoreLineEndings: options.ignoreLineEndings,
                showAll: options.showAll,
            }
            const opened = await compareOpen(getCurrentWindow().label, left, right, mode, view)
            if (destroyed) {
                closeSession(opened.sessionId)
                return
            }
            openedOptions = options
            result = opened
        } catch (e) {
            const handled = handleCompareOpenFailure(log, 'Open', e)
            if (!handled.silent) failure = handled
        } finally {
            clearTimeout(progressTimer)
            loading = false
        }
    }

    function handleWindowKeyDown(e: KeyboardEvent): void {
        // A pane that used Escape for something of its own (closing a find bar) claims it first.
        if (e.key === 'Escape' && !e.defaultPrevented) {
            e.preventDefault()
            closeWindow()
        }
    }

    onMount(async () => {
        const loadingScreen = document.getElementById('loading-screen')
        if (loadingScreen) loadingScreen.style.display = 'none'

        // Restricted path: this window has no store capability (`window-settings.ts`).
        // First, since the accent reads `appearance.appColor` once and no change event follows.
        await initWindowSettings()
        await initAccentColor()
        await initGlassMaterial()
        await initDisplayAccessibility()
        // This webview has its own i18n runtime; until the files open, the opener's title stays.
        unsubscribeLanguage = initWindowLanguageSync({
            title: () => (names ? tString('compare.window.title', { leftName: names.left, rightName: names.right }) : null),
        })
        await initializeShortcuts({ restrictedWindow: true })
        await initTextSize()

        // The opener creates this window hidden; it looks right now, so show it. The files may take
        // minutes (a phone pull), so the show doesn't wait for them.
        await tick()
        showSelfWindow()

        const params = new URLSearchParams(window.location.search)
        const leftPath = params.get('left')
        const rightPath = params.get('right')
        if (!leftPath || !rightPath) {
            failure = { message: tString('compare.open.noFiles'), canRetry: false, offersBytes: false, silent: false }
            loading = false
            // `setTimeout(0)`, never rAF: unfocused windows starve it (`docs/testing.md` § "rAF in unfocused windows").
            setTimeout(() => (windowReady = true), 0)
            return
        }
        // A missing volume param means the local drive.
        left = { path: leftPath, volumeId: params.get('leftVolume') || 'root' }
        right = { path: rightPath, volumeId: params.get('rightVolume') || 'root' }

        unlistenProgress = await onCompareOpenProgress(getCurrentWindow(), (next) => {
            progress = next
        })
        await open('auto')
        setTimeout(() => {
            windowReady = true
            log.debug('Window ready')
        }, 0)
    })

    onDestroy(() => {
        destroyed = true
        clearTimeout(progressTimer)
        unlistenProgress?.()
        unsubscribeLanguage?.()
        cleanupAccentColor()
        cleanupGlassMaterial()
        cleanupDisplayAccessibility()
        cleanupTextSize()
        if (result) closeSession(result.sessionId)
    })
</script>

<svelte:window on:keydown={handleWindowKeyDown} />

<main class="compare-window" data-window-ready={windowReady ? (failure ? 'error' : 'loaded') : 'loading'}>
    <h1 class="sr-only">{tString('compare.window.heading')}</h1>
    {#if result}
        {#if result.kind === 'text' && openedOptions}
            <CompareTextPane {result} opened={openedOptions} />
        {:else if result.kind !== 'text'}
            <CompareBinaryPane {result} />
        {/if}
    {:else}
        <!-- The panes draw their own title-bar toolbar; until one exists this strip keeps the window draggable. -->
        <div class="compare-drag-strip" data-tauri-drag-region></div>
        {#if loading}
            {#if showProgress}
                <CompareOpenProgress {progress} onCancel={closeWindow} />
            {/if}
        {:else if failure}
            <div class="compare-failure" role="alert">
                <p class="compare-failure-message">{failure.message}</p>
                <div class="compare-failure-actions">
                    {#if failure.offersBytes}
                        <Button variant="primary" onclick={() => void open('bytes')}>{tString('compare.open.compareBytes')}</Button>
                    {:else if failure.canRetry}
                        <Button variant="primary" onclick={() => void open(lastMode)}>{tString('compare.open.retry')}</Button>
                    {/if}
                    <Button variant="secondary" onclick={closeWindow}>{tString('compare.open.cancel')}</Button>
                </div>
            </div>
        {/if}
    {/if}
</main>

<style>
    .compare-window {
        display: flex;
        flex-direction: column;
        height: 100vh;
        font-family: var(--font-system) sans-serif;
        background: var(--color-bg-primary);
        color: var(--color-text-primary);
    }

    .compare-drag-strip {
        flex-shrink: 0;
        min-height: var(--titlebar-height);
    }

    .compare-failure {
        display: flex;
        flex: 1;
        flex-direction: column;
        align-items: center;
        justify-content: center;
        gap: var(--spacing-md);
        padding: var(--spacing-xl);
        text-align: center;
    }

    .compare-failure-message {
        max-width: 480px;
        margin: 0;
        overflow-wrap: anywhere;
    }

    .compare-failure-actions {
        display: flex;
        gap: var(--spacing-sm);
    }
</style>
