<script lang="ts">
    /**
     * "Copy link to this setting": the one context menu every settings row inside it shares. A row
     * takes part by carrying `data-setting-id` (`SettingRow` and the Advanced rows do), so a section
     * wires nothing. Opened by a right-click or the platform's context-menu key.
     *
     * Decisions (house menu, keys, Tab stops): `DETAILS.md` § Copy link to this setting.
     */
    import { onDestroy, type Snippet } from 'svelte'
    import Menu from '#lib/ui/Menu.svelte'
    import { createMenu } from '#lib/ui/menu-controller.svelte.js'
    import { captureFocusOrigin, restoreFocus, type FocusOrigin } from '#lib/ui/focus-restore.js'
    import { addToast } from '#lib/ui/toast/index.js'
    import { copyToClipboard } from '#lib/tauri-commands/index.js'
    import { eventMatchesDefaultKey } from '#lib/shortcuts/index.js'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { getAppLogger } from '#lib/logging/logger.js'
    import { getSettingDefinition } from '#lib/settings/settings-registry.js'
    import { settingWebLink } from '#lib/settings/setting-link.js'
    import type { SettingDefinition } from '#lib/settings/types.js'
    import { provideSettingLinkHost } from './setting-link-host'

    interface Props {
        children: Snippet
    }

    const { children }: Props = $props()

    const log = getAppLogger('settings')

    /** One id for both outcomes, so a retry's answer replaces the last one. */
    const TOAST_ID = 'setting-link-copy'

    provideSettingLinkHost()

    let host: HTMLDivElement | undefined = $state()
    let setting = $state.raw<SettingDefinition | null>(null)
    let focusBeforeOpen: FocusOrigin | null = null

    const menu = createMenu({
        getSections: () => [
            {
                id: 'setting-link',
                items: [{ value: 'copy-link', label: tString('settings.control.copyLink'), icon: { lucide: 'link' } }],
            },
        ],
        onSelect: () => {
            if (setting) void copyLink(setting)
        },
        restoreFocus: () => {
            restoreFocus(focusBeforeOpen)
            focusBeforeOpen = null
        },
    })

    async function copyLink({ id }: SettingDefinition): Promise<void> {
        try {
            await copyToClipboard(settingWebLink(id))
            addToast(tString('settings.control.linkCopied'), { id: TOAST_ID, level: 'success' })
        } catch (error) {
            log.warn("Couldn't copy the link to {id}: {error}", { id, error })
            addToast(tString('settings.control.linkCopyRefused'), { id: TOAST_ID, level: 'warn' })
        }
    }

    /** The row an event landed in, with its setting; `null` outside every settings row. */
    function rowOf(target: EventTarget | null): { row: HTMLElement; setting: SettingDefinition } | null {
        const row = target instanceof Element ? target.closest<HTMLElement>('[data-setting-id]') : null
        const definition = row && getSettingDefinition(row.dataset.settingId ?? '')
        return row && definition ? { row, setting: definition } : null
    }

    function openMenu(definition: SettingDefinition, point: { x: number; y: number }): void {
        focusBeforeOpen = captureFocusOrigin()
        setting = definition
        menu.openAt(point)
    }

    /** A text field's right-click never gets here: `#lib/context-menu-ownership.ts` stops it for the edit menu. */
    function handleContextMenu(event: MouseEvent): void {
        const hit = rowOf(event.target)
        if (hit) openMenu(hit.setting, { x: event.clientX, y: event.clientY })
    }

    /** The OS's own context-menu keys, ❌ not a rebind: see `DETAILS.md`. */
    function isContextMenuKey(event: KeyboardEvent): boolean {
        return !event.isComposing && eventMatchesDefaultKey(event, 'file.contextMenu')
    }

    function handleKeydown(event: KeyboardEvent): void {
        if (!isContextMenuKey(event)) return
        const hit = rowOf(event.target)
        if (!hit) return
        event.preventDefault()
        event.stopPropagation()
        // Under the label, so a screen magnifier or a glance finds it beside the name it acts on.
        const label = (hit.row.querySelector('[data-setting-label]') ?? hit.row).getBoundingClientRect()
        openMenu(hit.setting, { x: label.left, y: label.bottom })
    }

    // Attached here rather than in the markup: the wrapper isn't a control, it hears its rows' events.
    $effect(() => {
        const el = host
        if (!el) return
        el.addEventListener('contextmenu', handleContextMenu)
        // Capture: the focused control would otherwise take the Enter in ⌃⏎ for itself first.
        el.addEventListener('keydown', handleKeydown, true)
        return () => {
            el.removeEventListener('contextmenu', handleContextMenu)
            el.removeEventListener('keydown', handleKeydown, true)
        }
    })

    onDestroy(() => {
        menu.destroy()
    })
</script>

<div bind:this={host}>
    {@render children()}
</div>
<!-- Named for the setting it acts on, which is what a screen reader needs to hear. -->
<Menu {menu} ariaLabel={setting?.label ?? ''} />
