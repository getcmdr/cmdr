<script lang="ts">
    /**
     * The "Remembered apps" card (internally "Send to") in `Behavior > Opening files`: the apps remembered from
     * Open with → Other… (and from picks on folders or mixed selections), which the Open with
     * submenu lists first. The menus are the only way in, so the card has no Add button: it shows
     * the list, each app's letter for the pane's own "Open with" menu, and removes entries.
     *
     * ❗ **Not a registry setting.** The list lives in the backend's own file
     * (`send-to-apps.json`). The card reads it on mount, renders whatever a removal returns,
     * and follows `send-to-changed` for writes from anywhere else (the menu). It owns its card
     * frame, gates itself on search (`SendToCard.rows.ts`), and renders nothing where the OS
     * has no Open with (`openWithRules`, the capability the rules card uses).
     *
     * A removal is spoken through a live region, since the row that said what changed is
     * gone; focus moves to the Remove now in that slot, or to the card heading past the end.
     * A removal names the app, not its row, and its Remove reads unavailable (and ignores a
     * press) until the answer lands, so a double-click can't take a second app; it stays
     * focusable, so keyboard focus isn't dropped mid-removal. Every answer and event carries the
     * list's revision and build number (`seq`), and the card keeps the newest, whichever arrives
     * first. An app shows as found, "isn't installed", or "couldn't check in time"; the last
     * corrects itself when the backend's late lookup lands (`send-to-changed`).
     *
     * Rationale: `sections/DETAILS.md` § "Remembered apps (Send to)".
     */
    import { onMount, tick } from 'svelte'
    import SectionCard from '#lib/ui/SectionCard.svelte'
    import Button from '#lib/ui/Button.svelte'
    import Icon from '#lib/ui/Icon.svelte'
    import ShortcutChip from '#lib/ui/ShortcutChip.svelte'
    import LiveAnnouncer from '#lib/ui/LiveAnnouncer.svelte'
    import { tooltip } from '#lib/tooltip/tooltip.js'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { getAppLogger } from '#lib/logging/logger.js'
    import { createShouldShow } from '#lib/settings/settings-search.js'
    import { hasCapability } from '#lib/platform/index.js'
    import {
        onSendToChanged,
        sendToList,
        sendToRemove,
        type RuleApp,
        type SendToList,
        type SendToView,
    } from '#lib/tauri-commands/index.js'

    interface Props {
        searchQuery: string
    }

    const { searchQuery }: Props = $props()

    const log = getAppLogger('settings')
    const offered = hasCapability('openWithRules')
    const shouldShow = $derived(createShouldShow(searchQuery))

    /** `null` until the first answer lands, so the empty state never flashes before a real list. */
    let apps = $state<SendToView[] | null>(null)
    /** The revision and build number `apps` is, so an older answer can't replace a newer one. */
    let shown: { revision: number; seq: number } | null = null
    /** The apps whose removal is on its way, by `appKey`. */
    let removing = $state<ReadonlySet<string>>(new Set())
    let announcer: { announce: (message: string) => void } | undefined = $state()
    let cardElement = $state<HTMLElement | undefined>()

    /**
     * Takes `list` unless the card already shows a later revision, or, at the same revision, a
     * later build: a late lookup's list (same revision, higher `seq`) corrects "not checked yet".
     */
    function accept(list: SendToList): void {
        if (
            shown !== null &&
            (list.revision < shown.revision || (list.revision === shown.revision && list.seq < shown.seq))
        ) {
            return
        }
        shown = { revision: list.revision, seq: list.seq }
        apps = list.apps
    }

    /** The status line under an app, or `null` for one that was found. */
    function statusLine(view: SendToView): string | null {
        switch (view.status.kind) {
            case 'found':
                return null
            case 'notFound':
                return tString('settings.sendTo.appMissing', { appName: view.app.displayName })
            case 'notCheckedYet':
                return tString('settings.sendTo.appNotChecked', { appName: view.app.displayName })
        }
    }

    /** One app's identity in the list, as the backend matches it: bundle id, else path. */
    function appKey(app: RuleApp): string {
        return app.bundleId === null ? `path:${app.path}` : `id:${app.bundleId.toLowerCase()}`
    }

    onMount(() => {
        if (!offered) return
        let unlisten: (() => void) | null = null
        // An object, so TypeScript doesn't narrow the flag to `false` inside the async reader.
        const lifetime = { disposed: false }
        void (async () => {
            // Listening first, so a change between the read and the listener isn't lost.
            try {
                const stop = await onSendToChanged(accept)
                if (lifetime.disposed) stop()
                else unlisten = stop
            } catch (err) {
                log.warn('Following the Send to apps did not work: {err}', { err })
            }
            if (lifetime.disposed) return
            try {
                accept(await sendToList())
            } catch (err) {
                // No better place to say so: the card reads as empty, and the log has why.
                log.warn('Listing the Send to apps did not work: {err}', { err })
                apps ??= []
            }
        })()
        return () => {
            lifetime.disposed = true
            unlisten?.()
        }
    })

    function rowTextId(index: number): string {
        return `send-to-app-${String(index)}`
    }

    /**
     * Focuses the Remove in slot `index` once the DOM settles, else the card heading, which takes
     * focus for that moment only and goes back to being a plain heading when it loses it.
     */
    async function focusAfterRemove(index: number): Promise<void> {
        await tick()
        const next = cardElement?.querySelector<HTMLElement>(`[data-remove-index="${String(index)}"] button`)
        if (next) {
            next.focus()
            return
        }
        const heading = cardElement?.closest('section')?.querySelector<HTMLElement>('.section-card-label')
        if (!heading) return
        heading.setAttribute('tabindex', '-1')
        heading.addEventListener(
            'blur',
            () => {
                heading.removeAttribute('tabindex')
            },
            { once: true },
        )
        heading.focus()
    }

    async function remove(index: number, view: SendToView): Promise<void> {
        const key = appKey(view.app)
        if (removing.has(key)) return
        removing = new Set([...removing, key])
        try {
            accept(await sendToRemove(view.app))
        } catch (err) {
            // An app that's already gone (removed from another window) leaves nothing to do;
            // the change event brings the list in line.
            log.warn('Removing {app} from Send to did not work: {err}', { app: view.app.displayName, err })
            return
        } finally {
            removing = new Set([...removing].filter((pending) => pending !== key))
        }
        announcer?.announce(tString('settings.sendTo.announce.removed', { appName: view.app.displayName }))
        void focusAfterRemove(index)
    }
</script>

{#if offered && shouldShow('row:behavior.sendTo')}
    <SectionCard id="settings-send-to" label={tString('settings.sendTo.card.title')}>
        <div bind:this={cardElement}>
            <p class="send-to-intro">{tString('settings.sendTo.intro')}
                {tString('settings.sendTo.keys')}
                <ShortcutChip commandId="file.openWith" /></p>

            {#if apps !== null}
                {#if apps.length === 0}
                    <p class="send-to-empty type-hint">{tString('settings.sendTo.empty')}</p>
                {:else}
                    <ul class="send-to-list" aria-label={tString('settings.sendTo.card.title')}>
                        {#each apps as view, index (appKey(view.app))}
                            {@const status = statusLine(view)}
                            <li class="send-to-row">
                                <span class="send-to-icon" aria-hidden="true">
                                    {#if view.icon !== null}
                                        <img src={view.icon} alt="" width="24" height="24" />
                                    {:else}
                                        <Icon name="app-window" size={20} />
                                    {/if}
                                </span>
                                <span class="send-to-text" id={rowTextId(index)}>
                                    <span
                                        class="send-to-app"
                                        use:tooltip={{ text: view.app.displayName, overflowOnly: true }}
                                        >{view.app.displayName}</span
                                    >
                                    {#if status !== null}
                                        <span class="send-to-missing type-hint">
                                            <Icon name="triangle-alert" size={12} aria-hidden="true" />
                                            <span>{status}</span>
                                        </span>
                                    {/if}
                                </span>
                                {#if view.letter !== null}
                                    <ShortcutChip key={view.letter} />
                                {/if}
                                <span class="send-to-actions" data-remove-index={index}>
                                    <Button
                                        size="mini"
                                        aria-describedby={rowTextId(index)}
                                        ariaDisabled={removing.has(appKey(view.app))}
                                        onclick={() => void remove(index, view)}
                                        >{tString('settings.sendTo.remove')}</Button
                                    >
                                </span>
                            </li>
                        {/each}
                    </ul>
                {/if}
            {/if}
        </div>
        <LiveAnnouncer bind:this={announcer} />
    </SectionCard>
{/if}

<style>
    .send-to-intro {
        margin: 0 0 var(--spacing-sm);
        color: var(--color-text-secondary);
    }

    .send-to-empty {
        margin: 0;
    }

    .send-to-list {
        list-style: none;
        margin: 0;
        padding: 0;
    }

    .send-to-row {
        display: flex;
        align-items: center;
        gap: var(--spacing-sm);
        padding: var(--spacing-xs) 0;
        border-bottom: 1px solid var(--color-border-subtle);
    }

    .send-to-row:last-child {
        border-bottom: none;
    }

    .send-to-icon {
        display: flex;
        flex: none;
        align-items: center;
        justify-content: center;
        width: var(--spacing-xl);
        height: var(--spacing-xl);
        color: var(--color-text-tertiary);
    }

    .send-to-icon img {
        width: 100%;
        height: 100%;
    }

    .send-to-text {
        display: flex;
        flex: 1;
        flex-direction: column;
        min-width: 0;
    }

    .send-to-app {
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
    }

    .send-to-missing {
        display: inline-flex;
        align-items: center;
        gap: var(--spacing-xxs);
        color: var(--color-warning-text);
    }

    .send-to-actions {
        display: flex;
        flex: none;
    }
</style>
