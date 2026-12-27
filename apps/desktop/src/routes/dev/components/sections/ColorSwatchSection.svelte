<script lang="ts">
    import SectionCard from '#lib/ui/SectionCard.svelte'
    import ColorSwatch from '#lib/ui/ColorSwatch.svelte'
    import LabeledRow from '../LabeledRow.svelte'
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
</SectionCard>

<style>
    .swatches {
        display: flex;
        gap: var(--spacing-md);
    }
</style>
