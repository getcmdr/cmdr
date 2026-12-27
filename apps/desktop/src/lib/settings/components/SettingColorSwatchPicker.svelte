<script lang="ts">
    import { onMount, tick } from 'svelte'
    import {
        getSetting,
        setSetting,
        onSpecificSettingChange,
        VOLUME_TINT_COLORS,
        type SettingId,
        type VolumeTintColor,
    } from '#lib/settings/index.js'
    import { nextSwatchIndex } from './swatch-keyboard'
    import ColorSwatch from '#lib/ui/ColorSwatch.svelte'
    import { trapFocus } from '#lib/ui/focus-trap.js'
    import { tString } from '#lib/intl/messages.svelte.js'

    interface Props {
        id: SettingId
        label: string
    }

    const { id, label }: Props = $props()

    let value = $state(getSetting(id) as VolumeTintColor)
    let open = $state(false)
    let buttonEl: HTMLButtonElement | undefined = $state()
    let popoverEl: HTMLDivElement | undefined = $state()

    onMount(() => {
        return onSpecificSettingChange(id, (newValue) => {
            value = newValue as VolumeTintColor
        })
    })

    function colorLabel(c: VolumeTintColor): string {
        return tString(`settings.tint.${c}`)
    }

    function openPopover() {
        open = true
        void tick().then(() => {
            // Focus the currently-selected swatch, or the first one
            const target = popoverEl?.querySelector<HTMLButtonElement>('[data-selected="true"]') ??
                popoverEl?.querySelector<HTMLButtonElement>('button[role="option"]')
            target?.focus()
        })
    }

    function closePopover(returnFocus = true) {
        open = false
        if (returnFocus) {
            // Return focus to the trigger
            void tick().then(() => buttonEl?.focus())
        }
    }

    function selectColor(color: VolumeTintColor) {
        value = color
        setSetting(id, color)
        closePopover()
    }

    function handleTriggerKeydown(event: KeyboardEvent) {
        if (event.key === 'Enter' || event.key === ' ' || event.key === 'ArrowDown') {
            event.preventDefault()
            openPopover()
        }
    }

    function handlePopoverKeydown(event: KeyboardEvent) {
        if (event.key === 'Escape') {
            event.preventDefault()
            closePopover()
            return
        }

        const items = Array.from(popoverEl?.querySelectorAll<HTMLButtonElement>('button[role="option"]') ?? [])
        if (items.length === 0) return

        const currentIndex = items.findIndex((el) => el === document.activeElement)
        const colsPerRow = 4

        const nextIndex = nextSwatchIndex(event.key, currentIndex, items.length, colsPerRow)
        if (nextIndex === null) return

        event.preventDefault()
        items[nextIndex]?.focus()
    }

    function handleDocumentPointerDown(event: PointerEvent) {
        if (!open) return
        const t = event.target as Node | null
        if (!t) return
        if (popoverEl?.contains(t) || buttonEl?.contains(t)) return
        closePopover(false)
    }

    $effect(() => {
        if (!open) return
        document.addEventListener('pointerdown', handleDocumentPointerDown, true)
        return () => { document.removeEventListener('pointerdown', handleDocumentPointerDown, true); }
    })

    const triggerLabel = $derived(
        tString('settings.appearance.tintTriggerAria', { label, colorName: colorLabel(value) }),
    )
</script>

<div class="picker-wrapper">
    <button
        bind:this={buttonEl}
        type="button"
        class="trigger"
        class:is-none={value === 'none'}
        aria-haspopup="dialog"
        aria-expanded={open}
        aria-label={triggerLabel}
        style={value === 'none' ? undefined : `background-color: var(--color-tint-${value})`}
        onclick={() => {
            if (open) closePopover()
            else openPopover()
        }}
        onkeydown={handleTriggerKeydown}
    ></button>

    {#if open}
        <!-- A focus-trapped popover: focus sits on its swatch buttons, never the dialog itself. -->
        <!-- svelte-ignore a11y_interactive_supports_focus -->
        <div
            bind:this={popoverEl}
            role="dialog"
            aria-label={tString('settings.appearance.tintSwatchAria', { label })}
            class="popover"
            onkeydown={handlePopoverKeydown}
            use:trapFocus={{ onEscape: () => { closePopover(); } }}
        >
            <div class="swatch-grid" role="listbox" aria-label={tString('settings.appearance.tintColorsAria')}>
                <button
                    type="button"
                    role="option"
                    aria-selected={value === 'none'}
                    aria-label={tString('settings.tint.none')}
                    data-selected={value === 'none'}
                    class="swatch"
                    onclick={() => { selectColor('none'); }}
                >
                    <ColorSwatch color={null} selected={value === 'none'} />
                </button>
                {#each VOLUME_TINT_COLORS as color (color)}
                    <button
                        type="button"
                        role="option"
                        aria-selected={value === color}
                        aria-label={colorLabel(color)}
                        data-selected={value === color}
                        class="swatch"
                        onclick={() => { selectColor(color); }}
                    >
                        <ColorSwatch color={`var(--color-tint-${color})`} selected={value === color} />
                    </button>
                {/each}
            </div>
        </div>
    {/if}
</div>

<style>
    .picker-wrapper {
        position: relative;
        display: inline-block;
    }

    .trigger {
        width: 20px;
        height: 20px;
        border-radius: var(--radius-full);
        border: 1px solid var(--color-border-strong);
        background: transparent;
        cursor: default;
        padding: 0;
        display: inline-block;
    }

    .trigger:hover {
        transform: scale(1.1);
    }

    .popover {
        position: absolute;
        top: calc(100% + var(--spacing-xs));
        right: 0;
        z-index: var(--z-dropdown);
        background: var(--color-bg-primary);
        border: 1px solid var(--color-border);
        border-radius: var(--radius-md);
        padding: var(--spacing-sm);
        box-shadow: var(--shadow-md);
    }

    .swatch-grid {
        display: grid;
        grid-template-columns: repeat(4, 24px);
        gap: var(--spacing-xs);
    }

    .swatch {
        border: none;
        border-radius: var(--radius-full);
        background: none;
        padding: 0;
        cursor: default;
    }

    .swatch:hover {
        transform: scale(1.15);
    }

    /* The hover grow eases in only when motion is welcome; under Reduce motion it snaps. */
    @media (prefers-reduced-motion: no-preference) {
        .trigger,
        .swatch {
            transition: transform var(--transition-fast);
        }
    }
</style>
