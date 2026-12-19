<script lang="ts">
    // The AI activity window (#198): what Ask Cmdr and outside AI clients decided, read, and
    // wrote, newest first, over the stores that already keep a record plus the agent's own table
    // (`src-tauri/src/agent/activity/`). Read-only: filter chips, wide rows, "Show older".
    //
    // Honest about gaps: a store that wouldn't open is NAMED above the list, never a silently
    // shorter history; a read refused outright says so with a retry.
    import { onMount, onDestroy, tick } from 'svelte'
    import { closeSelfWindow } from '#lib/child-window-close.js'
    import { showSelfWindow } from '#lib/child-window-show.js'
    import { initWindowSettings, initWindowLanguageSync } from '#lib/settings/window-settings.js'
    import { initAccentColor, cleanupAccentColor } from '#lib/accent-color.js'
    import { initGlassMaterial, cleanupGlassMaterial } from '#lib/glass-material.js'
    import { initDisplayAccessibility, cleanupDisplayAccessibility } from '#lib/display-accessibility.js'
    import { initTextSize, cleanupTextSize } from '#lib/text-size.svelte.js'
    import { trackOwnRect } from '#lib/window-positioning.js'
    import { getAppLogger } from '#lib/logging/logger.js'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { hasCapability } from '#lib/platform/index.js'
    import Button from '#lib/ui/Button.svelte'
    import Chip from '#lib/ui/Chip.svelte'
    import Icon from '#lib/ui/Icon.svelte'
    import LinkButton from '#lib/ui/LinkButton.svelte'
    import WindowEmptyState from '#lib/ui/WindowEmptyState.svelte'
    import ActivityRow from '#lib/activity/ActivityRow.svelte'
    import { createActivityFeed } from '#lib/activity/activity-feed.svelte.js'
    import {
        KIND_FILTERS,
        SOURCE_FILTERS,
        gapNotice,
        kindFilterLabel,
        sourceFilterLabel,
    } from '#lib/activity/activity-labels.js'
    import { ACTIVITY_WINDOW_LABEL } from '#lib/activity/activity-window.js'

    const log = getAppLogger('activity')

    const feed = createActivityFeed()

    let initialized = $state(false)
    let unlistenRectTracking: (() => void) | undefined
    let unsubscribeLanguage: (() => void) | undefined

    const gap = $derived(gapNotice(feed.unavailable))
    const isEmpty = $derived(!feed.loading && !feed.loadProblem && feed.entries.length === 0)

    function handleKeydown(event: KeyboardEvent): void {
        if (event.defaultPrevented || event.key !== 'Escape') return
        event.preventDefault()
        void closeSelfWindow()
    }

    onMount(async () => {
        const loadingScreen = document.getElementById('loading-screen')
        if (loadingScreen) loadingScreen.style.display = 'none'

        try {
            // Restricted path (no store grant): the backend snapshot plus change events.
            await initWindowSettings()
            unsubscribeLanguage = initWindowLanguageSync({ title: () => tString('activity.windowTitle') })
            await initAccentColor()
            await initGlassMaterial()
            await initDisplayAccessibility()
            await initTextSize()
            initialized = true
            await feed.start()

            await tick()
            showSelfWindow()
            unlistenRectTracking = await trackOwnRect(ACTIVITY_WINDOW_LABEL)
        } catch (error) {
            log.error('Failed to initialize the AI activity window: {error}', { error })
        }
    })

    onDestroy(() => {
        feed.dispose()
        unlistenRectTracking?.()
        unsubscribeLanguage?.()
        cleanupAccentColor()
        cleanupGlassMaterial()
        cleanupDisplayAccessibility()
        cleanupTextSize()
    })
</script>

<svelte:window onkeydown={handleKeydown} />

<main class="activity-window type-small" tabindex="-1">
    <h1 class="sr-only">{tString('activity.windowTitle')}</h1>
    <!-- The title shares the traffic lights' line, like the queue's, and the strip drags the window. -->
    {#if hasCapability('overlayTitleBar')}
        <div class="title-bar" data-tauri-drag-region>
            <span class="title" data-tauri-drag-region aria-hidden="true">{tString('activity.heading')}</span>
        </div>
    {/if}

    <header class="activity-header">
        <div class="chips" role="group" aria-label={tString('activity.filters.aria')}>
            {#each KIND_FILTERS as kind (kind)}
                <Chip
                    variant="toggle"
                    label={kindFilterLabel(kind)}
                    pressed={feed.kinds.has(kind)}
                    onActivate={() => {
                        feed.toggleKind(kind)
                    }}
                />
            {/each}
            <span class="chip-divider" aria-hidden="true"></span>
            {#each SOURCE_FILTERS as source (source)}
                <Chip
                    variant="toggle"
                    label={sourceFilterLabel(source)}
                    pressed={feed.sources.has(source)}
                    onActivate={() => {
                        feed.toggleSource(source)
                    }}
                />
            {/each}
            {#if feed.filtered}
                <LinkButton onclick={() => { feed.clearFilters() }}>{tString('activity.filter.clear')}</LinkButton>
            {/if}
        </div>
    </header>

    {#if gap}
        <p class="gap type-caption" role="status">
            <span class="gap-glyph" aria-hidden="true"><Icon name="triangle-alert" size={13} /></span>{gap}
        </p>
    {/if}

    {#if initialized && !feed.loading}
        {#if feed.loadProblem && feed.entries.length === 0}
            <WindowEmptyState role="status" body={tString('activity.loadProblem')} bodyMaxWidth={360}>
                <Button size="mini" onclick={() => void feed.refresh()}>{tString('activity.retry')}</Button>
            </WindowEmptyState>
        {:else if isEmpty}
            {#if feed.filtered}
                <WindowEmptyState
                    icon="history"
                    title={tString('activity.emptyFiltered.title')}
                    body={tString('activity.emptyFiltered.body')}
                    bodyMaxWidth={360}
                />
            {:else}
                <WindowEmptyState
                    icon="history"
                    title={tString('activity.empty.title')}
                    body={tString('activity.empty.body')}
                    bodyMaxWidth={360}
                />
            {/if}
        {:else}
            <div class="scroller">
                {#if feed.loadProblem}
                    <!-- A later read was refused: the rows below are what the last one returned. -->
                    <div class="inline-problem" role="status">
                        <span class="type-caption">{tString('activity.loadProblem')}</span>
                        <Button size="mini" onclick={() => void feed.refresh()}>{tString('activity.retry')}</Button>
                    </div>
                {/if}
                <ol class="activity-list" aria-label={tString('activity.list.aria')}>
                    {#each feed.entries as entry (`${entry.key.store}:${entry.key.id}`)}
                        <ActivityRow {entry} />
                    {/each}
                </ol>
                {#if feed.hasMore}
                    <div class="older">
                        <Button size="mini" disabled={feed.loadingOlder} onclick={() => void feed.loadOlder()}>
                            {feed.loadingOlder ? tString('activity.loading') : tString('activity.loadOlder')}
                        </Button>
                    </div>
                {/if}
            </div>
        {/if}
    {/if}
</main>

<style>
    .activity-window {
        width: 100%;
        height: 100vh;
        /* The queue's utility-window frame: the same glass over the same material, for a sibling window. */
        background: var(--color-bg-queue-window);
        font-family: var(--font-system);
        overflow: hidden;
        display: flex;
        flex-direction: column;
    }

    .title-bar {
        height: var(--titlebar-height);
        display: flex;
        align-items: center;
        justify-content: center;
        padding-top: var(--spacing-xxs);
        flex-shrink: 0;
    }

    .title {
        font-size: min(var(--font-size-sm), 18px); /* allowed-typography: deliberate cap at large text sizes so the fixed-height title bar holds */
        font-weight: var(--font-weight-medium); /* allowed-typography: deliberate cap at large text sizes so the fixed-height title bar holds */
        color: var(--color-text-secondary); /* allowed-typography: deliberate cap at large text sizes so the fixed-height title bar holds */
        user-select: none;
    }

    .activity-header {
        padding: 0 var(--spacing-md) var(--spacing-sm);
        border-bottom: 1px solid var(--color-border-glass);
        flex-shrink: 0;
    }

    .chips {
        display: flex;
        flex-wrap: wrap;
        align-items: center;
        gap: var(--spacing-xs);
    }

    .chip-divider {
        width: 1px;
        align-self: stretch;
        margin: var(--spacing-xxs) var(--spacing-xxs);
        background: var(--color-border-glass);
    }

    .gap {
        display: flex;
        align-items: baseline;
        gap: var(--spacing-xs);
        margin: 0;
        padding: var(--spacing-sm) var(--spacing-md);
        border-bottom: 1px solid var(--color-border-glass);
        flex-shrink: 0;
    }

    .gap-glyph {
        color: var(--color-warning-text);
        align-self: center;
    }

    .scroller {
        flex: 1;
        overflow-y: auto;
        scrollbar-gutter: stable;
    }

    .inline-problem {
        display: flex;
        align-items: center;
        gap: var(--spacing-sm);
        padding: var(--spacing-sm) var(--spacing-md);
        border-bottom: 1px solid var(--color-border-glass);
    }

    .activity-list {
        margin: 0;
        padding: 0;
    }

    .older {
        display: flex;
        justify-content: center;
        padding: var(--spacing-md);
    }

</style>
