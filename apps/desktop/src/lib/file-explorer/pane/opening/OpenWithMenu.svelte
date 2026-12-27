<script lang="ts">
    /**
     * The pane's "Open with" menu (⌃O): the apps that can open the selection, by digit or letter.
     * The house `Menu` owns every interaction; the rows and what they do are
     * `open-with-menu.svelte.ts`'s.
     */
    import { onMount } from 'svelte'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { getAppLogger } from '#lib/logging/logger.js'
    import { onSendToChanged } from '#lib/tauri-commands/index.js'
    import { tooltip } from '#lib/tooltip/tooltip.js'
    import Menu from '#lib/ui/Menu.svelte'
    import type { MenuRowContext } from '#lib/ui/menu-types.js'
    import RowShortcutField from '../../navigation/RowShortcutField.svelte'
    import { createOpenWithMenu, type OpenWithMenuRow } from './open-with-menu.svelte'
    import type { OpenWithRows } from './open-with-rows'

    interface Props {
        getPaneElement: () => HTMLElement | null
        readRows: () => Promise<OpenWithRows | null>
        restoreFocus: () => void
    }

    const { getPaneElement, readRows, restoreFocus }: Props = $props()

    const log = getAppLogger('fileExplorer')

    let shortcutInputRef: HTMLInputElement | undefined = $state()

    const openWith = createOpenWithMenu({
        getPaneElement: () => getPaneElement(),
        readRows: () => readRows(),
        getShortcutInput: () => shortcutInputRef,
        restoreFocus: () => { restoreFocus() },
    })

    export function toggle(): Promise<void> {
        return openWith.toggle()
    }

    export function getIsOpen(): boolean {
        return openWith.menu.isOpen
    }

    /** The rows arrive after the menu went up, so their number re-fits it. */
    const rowCount = $derived(openWith.menu.sections.reduce((sum, section) => sum + section.items.length, 0))

    onMount(() => {
        const lifetime: { disposed: boolean; stop: (() => void) | null } = { disposed: false, stop: null }
        // A removal in Settings, or a late lookup that found an app after all.
        onSendToChanged(() => void openWith.reload()).then(
            (stop) => {
                if (lifetime.disposed) stop()
                else lifetime.stop = stop
            },
            (err: unknown) => {
                log.warn('Following the remembered apps did not work: {err}', { err })
            },
        )
        return () => {
            lifetime.disposed = true
            lifetime.stop?.()
            openWith.dispose()
        }
    })
</script>

<Menu menu={openWith.menu} ariaLabel={tString('commands.fileOpenWith.label')} maxWidth={360} refitKey={String(rowCount)}>
    {#snippet label(ctx: MenuRowContext<OpenWithMenuRow>)}
        <span
            class="app-label"
            class:is-missing={ctx.item.data?.kind === 'app' && ctx.item.data.missing}
            use:tooltip={{ text: ctx.item.label, overflowOnly: true }}>{ctx.item.label}</span
        >
    {/snippet}
    {#snippet trailing(ctx: MenuRowContext<OpenWithMenuRow>)}
        {@const row = ctx.item.data}
        {#if row?.kind === 'app'}
            <RowShortcutField
                letters={openWith.letters}
                rowId={ctx.item.value}
                name={row.app.displayName}
                bind:shortcutInput={shortcutInputRef}
            />
        {/if}
    {/snippet}
</Menu>

<style>
    .app-label {
        flex: 1;
        min-width: 0;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
    }

    .app-label.is-missing {
        color: var(--color-text-tertiary);
    }
</style>
