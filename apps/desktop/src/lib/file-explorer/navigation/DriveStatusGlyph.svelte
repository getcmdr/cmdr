<script lang="ts">
    /** A drive status's glyph (`drive-status.ts`): an icon, or the spinner for work going on right now. Decorative. */
    import Icon from '#lib/ui/Icon.svelte'
    import Spinner from '#lib/ui/Spinner.svelte'
    import type { DriveStatusGlyph } from './drive-status'

    interface Props {
        glyph: DriveStatusGlyph
        /** The icon's size in px; the spinner has one size. */
        size: number
    }

    const { glyph, size }: Props = $props()
</script>

{#if glyph === 'spinner'}
    <Spinner size="sm" />
{:else}
    <Icon name={glyph} {size} />
{/if}
