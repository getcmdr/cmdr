<script lang="ts">
    import SectionCard from '#lib/ui/SectionCard.svelte'
    import ColorSwatch from '#lib/ui/ColorSwatch.svelte'
    import MenuSwatches from '#lib/ui/MenuSwatches.svelte'
    import LabeledRow from '../LabeledRow.svelte'

    const COLORS = ['Red', 'Orange', 'Amber', 'Green', 'Teal', 'Blue', 'Purple', 'Pink']
    let picked = $state('Teal')
    let hovered = $state<string | null>(null)
</script>

<SectionCard id="components-color-swatch" label="Color swatch">
    <LabeledRow label="Plain, selected, no color, and no color selected">
        <div class="swatches">
            <ColorSwatch color="var(--color-tint-teal)" />
            <ColorSwatch color="var(--color-tint-teal)" selected />
            <ColorSwatch color={null} />
            <ColorSwatch color={null} selected />
        </div>
    </LabeledRow>
    <!-- The grid a `Menu` submenu draws; the menu itself brings the keys (see the Menu section). -->
    <LabeledRow label="As a menu's color grid">
        <div role="menu" aria-label="Demo colors">
            <MenuSwatches
                items={COLORS.map((name) => ({
                    value: name,
                    label: name,
                    swatch: `var(--color-tint-${name.toLowerCase()})`,
                    check: { kind: 'choice', checked: picked === name },
                }))}
                highlightedValue={hovered}
                rowId={(value: string) => `demo-swatch-${value}`}
                onhover={(value: string) => {
                    hovered = value
                }}
                onpick={(value: string) => {
                    picked = value
                }}
            />
        </div>
    </LabeledRow>
</SectionCard>

<style>
    .swatches {
        display: flex;
        gap: var(--spacing-md);
    }
</style>
