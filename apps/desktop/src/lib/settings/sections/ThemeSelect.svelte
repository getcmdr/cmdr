<script lang="ts">
    /**
     * The control of the "Theme" row in Settings > Appearance: the dropdown of themes, plus
     * "Create starter theme" under it.
     *
     * The options are whatever the themes folder holds right now, so the row asks Rust on mount,
     * after every write of `theme.active`, after every theme answer (a save can rename a theme),
     * and when the window comes back into focus (the author may have dropped a file into the
     * folder meanwhile). There's no refresh button.
     *
     * "Open themes folder" is the dropdown's last row, an action: it shows the folder in the main
     * window's focused pane, the way "Open memory folder" does (this window has no panes).
     *
     * Rationale: `DETAILS.md` § "The theme row".
     */
    import { onMount } from 'svelte'
    import Select from '#lib/ui/Select.svelte'
    import LinkButton from '#lib/ui/LinkButton.svelte'
    import { getSetting, setSetting, onSpecificSettingChange } from '#lib/settings/index.js'
    import { createStarterTheme, listThemes, openThemesFolder, requestRevealPath } from '#lib/tauri-commands/index.js'
    import type { ThemeFolderError, ThemeList } from '#lib/ipc/bindings.js'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { getAppLogger } from '#lib/logging/logger.js'
    import { addToast } from '#lib/ui/toast/index.js'
    import { nextStepToast } from '#lib/ui/toast/next-step-toast.js'
    import { openFileInEditor } from '#lib/text-editor/open-file-in-editor.js'
    import { onThemeAdopted } from '#lib/theme/theme.js'
    import { BUILT_IN_NAME_KEYS, OPEN_THEMES_FOLDER_VALUE, themeItems } from './theme-options'

    interface Props {
        /** The row's accessible name, from the registry label. */
        ariaLabel: string
        /** Themes can't apply here (old WebKit): the dropdown and the starter both turn off. */
        disabled?: boolean
        /** Id of the row's note explaining why it's disabled. */
        ariaDescribedBy?: string
        /** The theme list's own problems (`TooManyFiles`), for the status line. */
        onList?: (list: ThemeList) => void
    }

    const { ariaLabel, disabled = false, ariaDescribedBy, onList }: Props = $props()

    const log = getAppLogger('settings')
    const TOAST_ID = 'theme-folder'

    let list = $state<ThemeList | null>(null)
    let selection = $state(getSetting('theme.active'))
    let latestRequest = 0
    let creating = $state(false)

    async function refresh(): Promise<void> {
        const request = ++latestRequest
        try {
            const next = await listThemes()
            if (request !== latestRequest) return
            list = next
            onList?.(next)
        } catch (error) {
            log.warn("Couldn't list the themes: {error}", { error })
        }
    }

    onMount(() => {
        void refresh()
        const stopSetting = onSpecificSettingChange('theme.active', (value) => {
            selection = value
            void refresh()
        })
        const stopAdopted = onThemeAdopted(() => void refresh())
        const onFocus = (): void => void refresh()
        window.addEventListener('focus', onFocus)
        return () => {
            stopSetting()
            stopAdopted()
            window.removeEventListener('focus', onFocus)
        }
    })

    const items = $derived(
        list === null
            ? []
            : themeItems(list, selection, {
                  house: tString('settings.theme.option.house'),
                  builtIn: (theme) => tString(BUILT_IN_NAME_KEYS[theme]),
                  withFileName: ({ name, fileName }) => tString('settings.theme.option.withFileName', { name, fileName }),
                  openFolder: tString('settings.theme.option.openFolder'),
              }),
    )

    function sayFolderProblem(error: ThemeFolderError): void {
        const message =
            error.type === 'timedOut'
                ? tString('settings.theme.folderProblem.timedOut')
                : tString('settings.theme.folderProblem.unwritable')
        addToast(message, { level: 'warn', ...(error.type === 'timedOut' ? { id: TOAST_ID } : nextStepToast(TOAST_ID)) })
    }

    async function showThemesFolder(): Promise<void> {
        const folder = await openThemesFolder()
        if (folder.status === 'error') {
            sayFolderProblem(folder.error)
            return
        }
        try {
            await requestRevealPath(folder.data)
        } catch (error) {
            log.warn("Couldn't show the themes folder: {error}", { error })
        }
    }

    function handleChange(next: string): void {
        if (next === OPEN_THEMES_FOLDER_VALUE) {
            void showThemesFolder()
            return
        }
        selection = next
        setSetting('theme.active', next)
    }

    /** Writes a starter file at the current colors, opens it for editing, then switches to it. */
    async function createStarter(): Promise<void> {
        if (creating) return
        creating = true
        try {
            const starter = await createStarterTheme()
            if (starter.status === 'error') {
                sayFolderProblem(starter.error)
                return
            }
            await openFileInEditor(starter.data.path)
            selection = starter.data.selection
            setSetting('theme.active', starter.data.selection)
        } finally {
            creating = false
        }
    }
</script>

<div class="theme-control">
    <Select
        {items}
        value={list === null ? '' : selection}
        onChange={handleChange}
        placeholder={tString('settings.theme.checking')}
        disabled={disabled || list === null}
        {ariaLabel}
        {ariaDescribedBy}
    />
    <LinkButton disabled={disabled || creating} onclick={() => void createStarter()}
        >{tString('settings.theme.createStarter')}</LinkButton
    >
</div>

<style>
    .theme-control {
        display: flex;
        flex-direction: column;
        align-items: flex-end;
        gap: var(--spacing-xs);
    }
</style>
