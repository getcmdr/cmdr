<script lang="ts">
    import type { SettingId } from '#lib/settings/index.js'
    import { tooltip } from '#lib/tooltip/tooltip.js'
    import { tString } from '#lib/intl/messages.svelte.js'
    import Icon from '#lib/ui/Icon.svelte'
    import TextInput from '#lib/ui/TextInput.svelte'
    import { useSettingLock } from './setting-lock.svelte'

    interface Props {
        /** The setting whose organization lock the field follows. Its stored value is never read or written here. */
        id: SettingId
        placeholder?: string
        ariaLabel?: string
        disabled?: boolean
        value: string
        /** Called with the whole new value on every edit. The caller stores it. */
        onchange: (value: string) => void
    }

    const {
        id,
        placeholder = '',
        ariaLabel,
        disabled: ownDisabled = false,
        value,
        onchange,
    }: Props = $props()
    const lock = useSettingLock(id)
    const disabled = $derived(ownDisabled || lock.locked)

    // What's typed shows at once, until the caller passes a new value.
    let currentValue = $derived(value)
    let revealed = $state(false)
    let focused = $state(false)

    function handleInput(event: Event) {
        const input = event.target as HTMLInputElement
        currentValue = input.value
        onchange(input.value)
    }

    function toggleReveal() {
        revealed = !revealed
    }

    /** Masks all but the last 4 characters (like "••••••••sk-1234"). */
    function maskValue(val: string): string {
        const revealChars = 4
        if (val.length <= revealChars) return '\u2022'.repeat(val.length)
        return '\u2022'.repeat(val.length - revealChars) + val.slice(-revealChars)
    }

    // When not focused and not revealed, show a masked preview with last 4 chars visible.
    // When focused, use native password masking for secure input.
    // When revealed, show the full value as plain text.
    const inputType = $derived(focused && !revealed ? 'password' : 'text')
    const displayValue = $derived(revealed || focused ? currentValue : maskValue(currentValue))

    const toggleTooltip = $derived(tString(revealed ? 'settings.control.hideValue' : 'settings.control.showValue'))
</script>

<TextInput
    type={inputType}
    value={displayValue}
    oninput={handleInput}
    onfocus={() => (focused = true)}
    onblur={() => (focused = false)}
    {placeholder}
    {disabled}
    ariaLabel={ariaLabel}
    aria-describedby={lock.describedBy()}
    autocomplete="off"
    spellcheck={false}
    containerStyle="min-width: 180px"
>
    {#snippet trailing()}
        <button
            class="reveal-toggle hit-target"
            type="button"
            onclick={toggleReveal}
            {disabled}
            aria-label={toggleTooltip}
            use:tooltip={toggleTooltip}
        >
            <Icon name={revealed ? 'eye-off' : 'eye'} size={14} aria-hidden="true" />
        </button>
    {/snippet}
</TextInput>

<style>
    /* Icon button sized to the field's text line, so the trailing control
       doesn't stretch the field taller than every other one. */
    .reveal-toggle {
        display: flex;
        align-items: center;
        justify-content: center;
        width: 20px;
        height: 20px;
        border: none;
        border-radius: var(--radius-sm);
        background: transparent;
        color: var(--color-text-tertiary);
    }

    .reveal-toggle:hover:not(:disabled) {
        color: var(--color-text-primary);
        background: var(--color-bg-tertiary);
    }

    .reveal-toggle:disabled {
        opacity: 0.5;
        cursor: not-allowed;
    }
</style>
