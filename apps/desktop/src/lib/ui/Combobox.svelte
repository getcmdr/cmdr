<script lang="ts" module>
    /** One suggestion in a `Combobox`. `value` is the stable identity; `label` is the visible text. */
    export interface ComboboxItem {
        value: string
        label: string
        /** A quieter second line: what the person should know before picking it. */
        description?: string
        /** Listed but not pickable. Say why in `description`. */
        disabled?: boolean
    }
</script>

<script lang="ts">
    /**
     * Presentational text-field-with-suggestions built on Ark UI's `Combobox`. Pick from the list OR
     * type your own; the list can be empty (cold start) or load async, and the field stays usable
     * throughout. The AI model picker (settings + onboarding) is the consumer.
     *
     * Critical value model (per the dropdown-uniformization plan, finding #4): this is NOT a
     * value-bound select. Ark's default `selectionBehavior: "replace"` runs `stringifyMany` on every
     * `value` change, which DROPS any value not in the collection and BLANKS the input — exactly the
     * regression we forbid on empty/mid-fetch lists and custom model names. So:
     * - The displayed text is `inputValue` (the saved/typed string), controlled separately from
     *   `value` and NEVER derived from collection membership.
     * - `selectionBehavior="preserve"` keeps a typed custom value through a list sync. Its flip
     *   side: selecting an item does NOT touch the input text, so we bridge Ark's selection event
     *   (`onValueChange`) into `onInputValueChange` ourselves, or clicking a suggestion would be a
     *   silent no-op (issue #29).
     * - `allowCustomValue` accepts the custom value on close.
     * - `value` is left uncontrolled (we never pass it back, so a typed custom value persists); we
     *   only read its change event to learn which suggestion the user picked.
     *
     * Open state is owned entirely by Ark (uncontrolled) with `openOnClick`: clicking the text opens
     * it, the chevron `Trigger` toggles it, typing opens it (`openOnChange`). Don't reintroduce a
     * controlled `open` driven from the input's focus: the `Trigger` focuses the input on click, so a
     * focus-open handler races the trigger's own toggle and flashes the popup shut. `loading` is OUR
     * in-field spinner overlay (Ark has no loading prop). The open popup portals out of the field's
     * subtree (`portal-target.ts`), so no ancestor clip or stacking context can bury it. No entrance
     * animation by default.
     *
     * `filterAsTyped` is for a field where most typing isn't about the list (a server address that
     * may be a known name): the list narrows to what matches, and steps aside when nothing does.
     * There the popup's open state is Ark's wish AND something to show, so `open` is controlled, but
     * only ever by Ark's own open and close events, ❌ never by focus.
     */
    import { Combobox, createListCollection } from '@ark-ui/svelte/combobox'
    import { Portal } from '@ark-ui/svelte/portal'
    import { usePortalTarget } from '#lib/ui/portal-target.js'
    import Icon from '#lib/ui/Icon.svelte'
    import Spinner from '#lib/ui/Spinner.svelte'
    import { tString } from '#lib/intl/messages.svelte.js'

    interface Props {
        items: ComboboxItem[]
        /** The displayed/typed text. Controlled by the consumer (the saved or typed value). */
        inputValue: string
        onInputValueChange: (inputValue: string) => void
        /** Shows an in-field spinner overlay while the suggestion list is being fetched. */
        loading?: boolean
        disabled?: boolean
        placeholder?: string
        ariaLabel: string
        /** Shown in the popup when there are no suggestions (cold start or no match). */
        emptyText?: string
        /** The input's id, for a `<label for>`. */
        id?: string
        invalid?: boolean
        /** The input's `aria-describedby`. */
        describedBy?: string
        /** Show only the rows whose label holds the typed text, and no popup when none does. */
        filterAsTyped?: boolean
        /** Take a picked row's `value` here, and leave the text to the consumer. Without it, a pick
         *  arrives through `onInputValueChange`. */
        onPick?: (value: string) => void
        inputElement?: HTMLInputElement
    }

    /* eslint-disable prefer-const -- $bindable() requires `let` destructuring */
    let {
        items,
        inputValue,
        onInputValueChange,
        loading = false,
        disabled = false,
        placeholder,
        ariaLabel,
        emptyText,
        id,
        invalid = false,
        describedBy,
        filterAsTyped = false,
        onPick,
        inputElement = $bindable(),
    }: Props = $props()

    const resolvedEmptyText = $derived(emptyText ?? tString('ui.combobox.emptyText'))

    const portalTarget = usePortalTarget()

    /** Whether the text is something typed since the popup last opened by hand, so it filters. */
    let typing = $state(false)
    let wantsOpen = $state(false)

    const shown = $derived.by(() => {
        const text = inputValue.trim().toLowerCase()
        if (!filterAsTyped || !typing || text === '') return items
        return items.filter((item) => item.label.toLowerCase().includes(text))
    })
    const open = $derived(filterAsTyped ? wantsOpen && shown.length > 0 : undefined)

    const collection = $derived(
        createListCollection({
            items: shown,
            isItemDisabled: (item: ComboboxItem) => item.disabled ?? false,
            itemToString: (item: ComboboxItem) => item.label,
            itemToValue: (item: ComboboxItem) => item.value,
        }),
    )

    function handleInputValueChange(details: { inputValue: string }): void {
        typing = true
        onInputValueChange(details.inputValue)
    }

    // Opened by a click or an arrow key, the list is there to browse, so it shows whole.
    function handleOpenChange(details: { open: boolean; reason?: string }): void {
        wantsOpen = details.open
        if (details.open && details.reason !== 'input-change') typing = false
    }

    // Bridge a list selection into the displayed text. `selectionBehavior="preserve"` deliberately
    // leaves the input untouched on select, so without this a click would never reach the consumer.
    function handleValueChange(details: { value: string[] }): void {
        const selected = details.value.at(0)
        if (selected !== undefined && !onPick) {
            onInputValueChange(selected)
        }
    }

    // Ark's per-pick event: `onValueChange` stays silent when the same row is picked twice, and a
    // consumer that rewrote the text needs the second one too.
    function handleSelect(details: { itemValue: string }): void {
        onPick?.(details.itemValue)
    }
</script>

<div class="combobox-wrapper">
    <Combobox.Root
        {collection}
        {inputValue}
        {disabled}
        {invalid}
        {open}
        ids={id ? { input: id } : undefined}
        openOnClick
        positioning={{ gutter: 2 }}
        selectionBehavior="preserve"
        allowCustomValue
        onInputValueChange={handleInputValueChange}
        onValueChange={handleValueChange}
        onSelect={handleSelect}
        onOpenChange={handleOpenChange}
    >
        <Combobox.Control class="combobox-control">
            <Combobox.Input
                class="combobox-input"
                {placeholder}
                aria-label={ariaLabel}
                aria-describedby={describedBy}
                bind:ref={() => inputElement ?? null, (node) => (inputElement = node ?? undefined)}
            />
            {#if loading}
                <span class="combobox-spinner">
                    <Spinner size="sm" label={tString('ui.combobox.loadingSuggestions')} />
                </span>
            {/if}
            <Combobox.Trigger class="combobox-trigger" aria-label={tString('ui.combobox.showSuggestions')}>
                <span class="combobox-indicator"><Icon name="chevron-down" size={16} /></span>
            </Combobox.Trigger>
        </Combobox.Control>
        <Portal container={portalTarget()}>
            <Combobox.Positioner>
                <Combobox.Content
                    class="combobox-content"
                    onkeydown={(e: KeyboardEvent) => {
                        // Keep Escape scoped to the popup so a host dialog's capture-phase Escape doesn't
                        // also close the whole dialog.
                        if (e.key === 'Escape') e.stopPropagation()
                    }}
                >
                    {#each shown as item (item.value)}
                        <Combobox.Item {item} class="combobox-item">
                            <span class="combobox-item-body">
                                <Combobox.ItemText>{item.label}</Combobox.ItemText>
                                {#if item.description}
                                    <span class="type-caption">{item.description}</span>
                                {/if}
                            </span>
                            <Combobox.ItemIndicator class="combobox-item-indicator"><Icon name="check" size={14} aria-hidden="true" /></Combobox.ItemIndicator>
                        </Combobox.Item>
                    {/each}
                    {#if shown.length === 0}
                        <!-- A non-actionable `option` so the `role="listbox"` content satisfies axe's
                             `aria-required-children` on a cold-start / no-match empty list, instead of an
                             empty listbox (axe flags that even when hidden). Reads as a "no matches" row. -->
                        <div class="combobox-empty type-hint" role="option" aria-disabled="true" aria-selected="false">
                            {resolvedEmptyText}
                        </div>
                    {/if}
                </Combobox.Content>
            </Combobox.Positioner>
        </Portal>
    </Combobox.Root>
</div>

<style>
    .combobox-wrapper {
        min-width: 180px;
        width: 100%;
    }

    /* Same visual contract as `TextInput` (`app.css` § Text fields): Ark renders its
       own input here, so the frame can't delegate to the primitive; it reads the
       same tokens instead, and every field in the app stays identical. */
    :global(.combobox-control) {
        position: relative;
        display: flex;
        align-items: center;
        gap: var(--spacing-xs);
        width: 100%;
        min-height: var(--spacing-field-min-height);
        border: 1px solid var(--color-field-border);
        border-bottom-color: var(--color-field-border-bottom);
        border-radius: var(--radius-input);
        background: var(--color-field-bg);
        transition:
            border-color var(--transition-base),
            box-shadow var(--transition-base);
    }

    :global(.combobox-control:focus-within) {
        border-color: var(--color-field-border-focus);
        border-bottom-color: var(--color-field-border-bottom-focus);
        background: var(--color-field-bg-focus);
        box-shadow: var(--shadow-field-focus);
    }

    :global(.combobox-input) {
        flex: 1;
        min-width: 0;
        padding: var(--spacing-field-padding);
        border: none;
        background: transparent;
        color: var(--color-text-primary); /* allowed-typography: field text follows the control tokens */
        font-size: var(--font-size-input); /* allowed-typography: field text follows the control tokens */
        line-height: var(--font-line-height-tight);
    }

    :global(.combobox-input:focus) {
        outline: none; /* allowed-focus-ring: the field border or the highlighted row is the indicator */
    }

    :global(.combobox-input[data-disabled]) {
        cursor: not-allowed;
        opacity: 0.5;
    }

    /* Decorative overlay, not a flex child: floats just left of the chevron and passes clicks
       through to the input beneath, so a click on the spinner still opens the suggestions. */
    .combobox-spinner {
        position: absolute;
        right: 28px;
        pointer-events: none;
    }

    /* Full-height, padded hit area: the whole right side toggles the list, not just the icon. */
    :global(.combobox-trigger) {
        display: inline-flex;
        align-items: center;
        justify-content: center;
        align-self: stretch;
        flex-shrink: 0;
        padding: 0 var(--spacing-sm);
        border: none;
        background: transparent;
        cursor: default;
    }

    :global(.combobox-indicator) {
        display: inline-flex;
        align-items: center;
        justify-content: center;
        color: var(--color-text-tertiary);
    }

    :global(.combobox-content) {
        /* The dropdown rung sits on the CONTENT on purpose: zag lifts it onto the positioner.
           `Select.svelte`'s `.select-content` comment is the long version. */
        z-index: var(--z-dropdown);
        background: var(--color-combobox-content-bg);
        -webkit-backdrop-filter: var(--glass-combobox-content-backdrop);
        backdrop-filter: var(--glass-combobox-content-backdrop);
        border: var(--spacing-combobox-content-border) solid var(--color-combobox-content-border);
        border-radius: var(--radius-combobox-content);
        box-shadow: var(--shadow-combobox-content);
        padding: var(--spacing-xs) 0;
        max-height: 300px;
        overflow-y: auto;
        min-width: 180px;
        width: max-content;
        outline: none;
    }

    /* The Safari 15.4 floor's guard (`scripts/vite-webkit-css-floor.ts`): every engine with contrast
       themes reads it. */
    @supports (forced-color-adjust: none) {
        :global(.combobox-content) {
            forced-color-adjust: var(--color-forced-adjust);
        }
    }

    :global(.combobox-content:focus),
    :global(.combobox-content:focus-visible) {
        outline: none; /* allowed-focus-ring: the field border or the highlighted row is the indicator */
    }

    :global(.combobox-item) {
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: var(--spacing-sm);
        margin: var(--spacing-combobox-item-margin);
        padding: var(--spacing-combobox-item-padding);
        border-radius: var(--radius-combobox-item);
        cursor: default;
        font-size: var(--font-combobox-item-size); /* allowed-typography: size follows a control token the Windows look overrides */
        outline: none; /* allowed-focus-ring: the field border or the highlighted row is the indicator */
    }

    :global(.combobox-item[data-highlighted]) {
        background: var(--color-combobox-item-bg-highlighted);
        color: var(--color-combobox-item-fg-highlighted);
    }

    :global(.combobox-item[data-state='checked']) {
        background: var(--color-combobox-item-bg-highlighted);
        color: var(--color-combobox-item-fg-highlighted);
    }

    :global(.combobox-item[data-highlighted]:hover),
    :global(.combobox-item[data-state='checked']:hover) {
        background: var(--color-combobox-item-bg-highlighted-hover);
    }

    .combobox-item-body {
        display: flex;
        flex-direction: column;
        min-width: 0;
    }

    :global(.combobox-item[data-disabled]) {
        color: var(--color-text-secondary);
    }

    :global(.combobox-control[data-invalid]) {
        border-color: var(--color-error);
    }

    :global(.combobox-item-indicator) {
        display: inline-flex;
        align-items: center;
        justify-content: center;
        min-width: 1em;
        visibility: hidden;
    }

    :global(.combobox-item[data-state='checked'] .combobox-item-indicator),
    :global(.combobox-item[data-highlighted] .combobox-item-indicator) {
        visibility: visible;
        color: var(--color-combobox-item-fg-highlighted);
    }

    :global(.combobox-empty) {
        padding: var(--spacing-xs) var(--spacing-sm);
    }
</style>
