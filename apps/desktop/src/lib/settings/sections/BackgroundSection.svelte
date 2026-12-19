<script lang="ts">
    /**
     * Settings > Behavior > Background: what happens when someone closes Cmdr's window.
     *
     * One card, two rows:
     *
     * - **Keep Cmdr running when you close the window** (`behavior.keepRunningInBackground`), a
     *   registry switch the backend reads fresh (`src-tauri/src/background/`).
     * - **Open Cmdr at login**, an OS-backed row: the login item lives in the OS (System Settings
     *   > General > Login Items on macOS), where anyone can switch it off without Cmdr hearing,
     *   so the row reads through on every mount and owns no store key
     *   (`lib/settings/DETAILS.md` § OS-backed rows). It's greyed out while the first switch is
     *   off: a login launch starts with no window, which only background mode can keep, and
     *   turning background mode off takes the login item away too (backend side).
     */
    import { onMount } from 'svelte'
    import SettingsSection from '../components/SettingsSection.svelte'
    import SettingSwitchRow from '../components/SettingSwitchRow.svelte'
    import SectionCard from '#lib/ui/SectionCard.svelte'
    import Switch from '#lib/ui/Switch.svelte'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { tooltip } from '#lib/tooltip/tooltip.js'
    import { getSetting, onSpecificSettingChange } from '#lib/settings/index.js'
    import { createShouldShow, anyVisible } from '#lib/settings/settings-search.js'
    import { getOpenAtLogin, setOpenAtLogin, type LoginItemState } from '#lib/tauri-commands/index.js'

    interface Props {
        searchQuery: string
    }

    const { searchQuery }: Props = $props()

    const shouldShow = $derived(createShouldShow(searchQuery))

    /** The switch's own element id, so the visible label points at the control. */
    const LOGIN_SWITCH_ID = 'open-at-login-switch'

    let keepRunning = $state(getSetting('behavior.keepRunningInBackground'))
    /** `null` until the OS has answered, so the switch never flashes the wrong way first. */
    let loginState = $state<LoginItemState | null>(null)
    /** True while a change is in flight; the switch stays put meanwhile. */
    let applying = $state(false)

    onMount(() => {
        void (async () => {
            loginState = await getOpenAtLogin()
        })()
        return onSpecificSettingChange('behavior.keepRunningInBackground', (value) => {
            keepRunning = value
            // The backend takes the login item away when the mode goes off; show what it left.
            void (async () => {
                loginState = await getOpenAtLogin()
            })()
        })
    })

    /**
     * The switch's own on/off. Writable, because the switch flips itself on click and a refused
     * change has to land back on the OS's answer (`RevealHandlerCard.svelte` § the same shape).
     */
    let loginOn = $derived(loginState === 'on' || loginState === 'needsApproval')

    const loginDisabled = $derived(applying || !keepRunning || loginState === null || loginState === 'unavailable')
    const loginNote = $derived.by(() => {
        if (loginState === 'needsApproval') return tString('settings.behavior.openAtLogin.needsApproval')
        if (loginState === 'unavailable') return tString('settings.behavior.openAtLogin.unavailable')
        return null
    })
    const loginLabel = $derived(tString('settings.behavior.openAtLogin.label'))

    async function handleLoginChange(next: boolean): Promise<void> {
        if (applying) return
        applying = true
        try {
            // The answer is what the OS was LEFT in; a refusal comes back `null`, so re-read.
            loginState = (await setOpenAtLogin(next)) ?? (await getOpenAtLogin())
        } finally {
            applying = false
        }
    }
</script>

<SettingsSection title={tString('settings.section.background')}>
    {#if anyVisible(shouldShow, 'behavior.keepRunningInBackground', 'row:behavior.openAtLogin')}
        <SectionCard>
            <SettingSwitchRow id="behavior.keepRunningInBackground" {searchQuery} />
            {#if shouldShow('row:behavior.openAtLogin')}
                <!-- Hand-built in `SettingRow`'s shape: that component's `id` is a `SettingId`,
                     and this row has none. The tooltip sits on the whole row because a disabled
                     control takes no pointer events. -->
                <div class="login-row" use:tooltip={loginState === 'unavailable' ? (loginNote ?? '') : ''}>
                    <div class="login-header">
                        <label class="type-field-label" for={LOGIN_SWITCH_ID}>{loginLabel}</label>
                        <Switch
                            id={LOGIN_SWITCH_ID}
                            bind:checked={loginOn}
                            disabled={loginDisabled}
                            ariaLabel={loginLabel}
                            onCheckedChange={(next: boolean) => void handleLoginChange(next)}
                            data-test="open-at-login-switch"
                        />
                    </div>
                    <p class="login-description type-caption">{tString('settings.behavior.openAtLogin.description')}</p>
                    {#if loginNote}
                        <p class="login-note type-caption" data-test="open-at-login-note">{loginNote}</p>
                    {/if}
                </div>
            {/if}
        </SectionCard>
    {/if}
</SettingsSection>

<style>
    /* Mirrors `SettingRow`'s frame, as `RevealHandlerCard.svelte` does. */
    .login-row {
        padding: var(--spacing-sm) 0;
    }

    .login-header {
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: var(--spacing-md);
    }

    .login-description,
    .login-note {
        margin: var(--spacing-xs) 0 0;
    }
</style>
