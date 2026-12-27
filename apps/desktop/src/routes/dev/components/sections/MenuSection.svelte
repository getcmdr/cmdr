<script lang="ts">
    import SectionCard from '#lib/ui/SectionCard.svelte'
    import Menu from '#lib/ui/Menu.svelte'
    import type { MenuRowContext, MenuSection } from '#lib/ui/menu-types.js'
    import { createMenu } from '#lib/ui/menu-controller.svelte.js'
    import DemoAnchor from '../DemoAnchor.svelte'

    /** The demo's own copy of the reorderable section, so a drag or ⌥↑/⌥↓ visibly moves a row. */
    let places = $state([
        { value: 'downloads', label: 'Downloads' },
        { value: 'projects', label: 'Projects' },
        { value: 'screenshots', label: 'Screenshots' },
    ])

    /** The submenu's two toggles: one starts on and one off, so both states show at once. */
    const shareToggles = $state({ fast: true, reconnect: false })

    /** The submenu's color grid: one choice of several, with "No color" as text under it. */
    const COLORS = ['Red', 'Orange', 'Amber', 'Green', 'Teal', 'Blue', 'Purple', 'Pink']
    let shareColor = $state<string | null>('Teal')

    let lastChoice = $state<string | null>(null)
    let renaming = $state<string | null>(null)
    let renameDraft = $state('')

    let anchorEl = $state<HTMLButtonElement>()
    let acceleratorAnchorEl = $state<HTMLButtonElement>()
    let lastAccelerated = $state<string | null>(null)

    const sections = $derived<MenuSection[]>([
        {
            id: 'places',
            heading: 'Places',
            reorderable: true,
            emptyLabel: '(Your places will show here)',
            items: places.map((place) => ({
                ...place,
                icon: { lucide: 'folder' as const },
                tooltip: `${place.label} — drag or ⌥↑/⌥↓ to reorder`,
            })),
        },
        {
            id: 'volumes',
            heading: 'Volumes',
            items: [
                { value: 'macintosh-hd', label: 'Macintosh HD', check: { kind: 'current' }, icon: { lucide: 'server' } },
                { value: 'backup', label: 'Backup (unavailable)', disabled: true, icon: { lucide: 'server' } },
                {
                    value: 'share',
                    label: 'Team share',
                    icon: { lucide: 'globe' },
                    submenu: [
                        {
                            value: 'eject',
                            label: 'Eject (busy)',
                            icon: { lucide: 'eject' },
                            disabled: true,
                            tooltip: 'A copy is still using this share',
                        },
                        { value: 'pin', label: 'Pin to switcher', icon: { lucide: 'pin' }, keepsMenuOpen: true },
                        { value: 'forget', label: 'Forget this share', icon: { lucide: 'trash-2' } },
                        {
                            value: 'fast-connection',
                            label: 'Use the fast connection',
                            check: { kind: 'toggle', checked: shareToggles.fast },
                            separatorBefore: true,
                        },
                        {
                            value: 'auto-reconnect',
                            label: 'Reconnect on wake',
                            check: { kind: 'toggle', checked: shareToggles.reconnect },
                        },
                        ...COLORS.map((name, index) => ({
                            value: `color-${name}`,
                            label: name,
                            swatch: `var(--color-tint-${name.toLowerCase()})`,
                            check: { kind: 'choice' as const, checked: shareColor === name },
                            separatorBefore: index === 0,
                            groupHeading: index === 0 ? 'Color' : undefined,
                        })),
                        { value: 'color-none', label: 'No color', check: { kind: 'choice', checked: shareColor === null } },
                    ],
                },
            ],
        },
        { id: 'empty', heading: 'Nothing here', items: [], emptyLabel: '(This section is empty)' },
    ])

    const menu = createMenu({
        getSections: () => sections,
        onSelect: (item) => {
            lastChoice = item.label
            if (item.value === 'fast-connection') shareToggles.fast = !shareToggles.fast
            if (item.value === 'auto-reconnect') shareToggles.reconnect = !shareToggles.reconnect
            if (item.check?.kind === 'choice') shareColor = item.swatch === undefined ? null : item.label
        },
        onReorder: ({ orderedValues }) => {
            places = orderedValues.map((value) => places.find((place) => place.value === value)).filter((p) => p != null)
        },
        isEditing: () => renaming !== null,
        restoreFocus: () => anchorEl?.focus(),
    })

    function startRename(value: string, label: string): void {
        renaming = value
        renameDraft = label
    }

    /** A second menu, for the accelerator column alone: digits activate, a mixed row shows alignment. */
    const acceleratorSections: MenuSection[] = [
        {
            id: 'numbered',
            heading: 'Type a digit',
            items: [
                { value: 'first', label: 'First place', accelerator: '1', icon: { lucide: 'folder' } },
                { value: 'second', label: 'Second place', accelerator: '2', icon: { lucide: 'folder' } },
                {
                    value: 'unavailable',
                    label: 'Third place (disabled, 3 does nothing)',
                    accelerator: '3',
                    disabled: true,
                    icon: { lucide: 'folder' },
                },
                { value: 'unnumbered', label: 'Past the digits, no number', icon: { lucide: 'folder' } },
            ],
        },
        {
            id: 'add',
            items: [{ value: 'add', label: 'Add something here', accelerator: '0', icon: { lucide: 'plus' } }],
        },
    ]

    const acceleratorMenu = createMenu({
        getSections: () => acceleratorSections,
        onSelect: (item) => {
            lastAccelerated = item.label
        },
        restoreFocus: () => acceleratorAnchorEl?.focus(),
    })
</script>

<SectionCard id="components-menu" label="Menu">
    <div class="cell">
        <p class="caption type-fine-print">
            The house menu: sections with headings, a checkmark column, disabled rows, an empty section, a submenu,
            and a reorderable section (drag a place, or ⌥↑/⌥↓). Hover or right-click "Team share", or press → on it:
            its submenu holds a greyed action with a tooltip, a "Pin" that keeps the menu open when picked, a plain
            action, a rule, two toggles (one on, one off) that flip when picked, and a color grid. The three row snippets are all in
            use below: a rename field for <code>label</code>, a badge for <code>trailing</code>, and a disk-space line
            for <code>below</code>.
        </p>
        <DemoAnchor
            bind:el={anchorEl}
            onclick={() => {
                if (anchorEl) menu.toggleUnder(anchorEl)
            }}>Open menu</DemoAnchor
        >
        {#if lastChoice}<p class="caption type-fine-print">Last choice: {lastChoice}</p>{/if}

        <Menu {menu} ariaLabel="Demo menu" minWidth={260}>
            {#snippet label(context: MenuRowContext)}
                {#if renaming === context.item.value}
                    <!-- eslint-disable-next-line cmdr/prefer-ui-primitive -- Dense inline editor inside a menu row, the shape the switcher's favorite rename uses: it inherits the row's font and sits at row height, which the framed `TextInput`'s padding would blow past. -->
                    <input
                        class="rename-input"
                        bind:value={renameDraft}
                        aria-label="Rename place"
                        onkeydown={(event: KeyboardEvent) => {
                            event.stopPropagation()
                            if (event.key === 'Enter' || event.key === 'Escape') renaming = null
                        }}
                        onblur={() => {
                            renaming = null
                        }}
                    />
                {:else}
                    <span class="row-label">{context.item.label}</span>
                {/if}
            {/snippet}

            {#snippet trailing(context: MenuRowContext)}
                {#if context.section.id === 'places'}
                    <button
                        type="button"
                        class="row-button"
                        onclick={() => {
                            startRename(context.item.value, context.item.label)
                        }}>Rename</button
                    >
                {:else if context.item.value === 'macintosh-hd'}
                    <span class="row-badge type-fine-print">APFS</span>
                {/if}
            {/snippet}

            {#snippet below(context: MenuRowContext)}
                {#if context.item.value === 'macintosh-hd'}
                    <div class="space-line">
                        <div class="space-bar"><div class="space-fill"></div></div>
                        <span class="space-text type-fine-print">312 GB free</span>
                    </div>
                {/if}
            {/snippet}

            {#snippet footer()}
                <div class="menu-footer">Some volumes may still be loading.</div>
            {/snippet}
        </Menu>
    </div>

    <div class="cell">
        <p class="caption type-fine-print">
            The accelerator column. A row with <code>accelerator</code> shows its digit in a leading column and opens
            when that digit is typed (number row or numpad, Shift allowed, no ⌘/⌃/⌥). The column appears only where
            something uses it, and rows without one reserve a blank so the labels stay aligned. A disabled row's digit
            does nothing, and the menu still swallows it.
        </p>
        <DemoAnchor
            bind:el={acceleratorAnchorEl}
            onclick={() => {
                if (acceleratorAnchorEl) acceleratorMenu.toggleUnder(acceleratorAnchorEl)
            }}>Open numbered menu</DemoAnchor
        >
        {#if lastAccelerated}<p class="caption type-fine-print">Last choice: {lastAccelerated}</p>{/if}

        <Menu menu={acceleratorMenu} ariaLabel="Numbered demo menu" minWidth={260} />
    </div>
</SectionCard>

<style>
    .caption {
        margin: 0 0 var(--spacing-sm);
    }

    .row-label {
        flex: 1;
        min-width: 0;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
    }

    .rename-input {
        flex: 1;
        min-width: 0;
        font: inherit;
        color: var(--color-text-primary);
        background-color: var(--color-bg-primary);
        border: 1px solid var(--color-accent);
        border-radius: var(--radius-sm);
        padding: 0 var(--spacing-xxs);
    }

    .rename-input:focus {
        outline: none; /* allowed-focus-ring: the accent border is always on, so the input needs no extra ring */
    }

    .row-button {
        flex-shrink: 0;
        background: none;
        border: none;
        padding: 0 var(--spacing-xs);
        color: var(--color-text-secondary); /* allowed-typography: dev gallery sample: not an app text style */
        font-size: var(--font-size-xs); /* allowed-typography: dev gallery sample: not an app text style */
        border-radius: var(--radius-sm);
    }

    .row-button:hover {
        background-color: var(--color-bg-tertiary);
        color: var(--color-text-primary);
    }

    .row-badge {
        flex-shrink: 0;
        margin-left: auto;
    }

    .space-line {
        display: flex;
        align-items: center;
        gap: var(--spacing-sm);
        /* stylelint-disable-next-line declaration-property-value-disallowed-list -- left pad aligns to the row's computed checkmark+icon offset; 14px/16px are measured widths */
        padding: 0 var(--spacing-md) var(--spacing-xs) calc(14px + var(--spacing-sm) + 16px + var(--spacing-sm));
    }

    .space-bar {
        flex: 1;
        height: 2px;
        background-color: var(--color-disk-track);
        border-radius: var(--radius-sm);
    }

    .space-fill {
        width: 40%;
        height: 100%;
        border-radius: var(--radius-sm);
        background-color: var(--color-allow);
    }

    .space-text {
        flex-shrink: 0;
        white-space: nowrap;
    }

    .menu-footer {
        padding: var(--spacing-xs) var(--spacing-md);
        font-size: var(--font-size-xs); /* allowed-typography: dev gallery sample: not an app text style */
        color: var(--color-warning);
    }
</style>
