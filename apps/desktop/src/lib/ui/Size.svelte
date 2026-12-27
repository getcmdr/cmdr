<script lang="ts">
    import { sizeDisplayParts } from './size-display'

    interface Props {
        /** Byte count. `null`/`undefined` renders nothing. */
        bytes: number | null | undefined
        /** The live form: a tenth below ten, whole units above ("1.7 GB",
         *  "24 GB", not "1.70 GB"). For a LIVE readout, where a number changing
         *  several times a second reads better coarse; a size someone compares
         *  or copies keeps its two decimals. */
        rounded?: boolean
    }

    const { bytes, rounded = false }: Props = $props()
    // The inline `<Size>` component always renders the friendly dynamic form,
    // independent of the user's `listing.sizeUnit` choice. The setting is for
    // the file-list size column where apples-to-apples comparison matters;
    // tooltips, dialogs, breadcrumbs, etc. read more clearly with the
    // self-describing dynamic format.
    const parts = $derived(bytes == null ? null : sizeDisplayParts(bytes, rounded))
</script>

{#if parts}{#each parts as p, i (i)}<span class={p.tierClass}>{p.value}</span>{/each}{/if}
