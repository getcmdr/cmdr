<script lang="ts">
    /**
     * A round color sample, the one look every color grid shares (Settings > Pane tints, a volume's
     * color in the volume switcher). Decoration only: the cell around it carries the color's name,
     * whether it's picked, and the pointer and keyboard behavior.
     */
    interface Props {
        /** A CSS color, or `null` for "no color", drawn as a struck-through empty circle. */
        color: string | null
        /** The picked one, ringed. */
        selected?: boolean
    }

    const { color, selected = false }: Props = $props()
</script>

<span
    class="color-swatch"
    class:is-none={color === null}
    class:is-selected={selected}
    style:background-color={color}
    aria-hidden="true"
></span>

<style>
    .color-swatch {
        display: block;
        box-sizing: border-box;
        width: 24px;
        height: 24px;
        flex-shrink: 0;
        border: 1px solid var(--color-border);
        border-radius: var(--radius-full);
    }

    .color-swatch.is-selected {
        border-color: var(--color-text-primary);
        box-shadow: 0 0 0 2px var(--color-bg-primary), 0 0 0 3px var(--color-accent);
    }

    .color-swatch.is-none {
        background: linear-gradient(
            to top right,
            transparent calc(50% - 1px),
            var(--color-border-strong) calc(50% - 1px),
            var(--color-border-strong) calc(50% + 1px),
            transparent calc(50% + 1px)
        ),
        var(--color-bg-primary);
    }

    /* Windows contrast themes replace backgrounds, and here the color IS the content. */
    @supports (forced-color-adjust: none) {
        .color-swatch {
            forced-color-adjust: none;
        }
    }
</style>
