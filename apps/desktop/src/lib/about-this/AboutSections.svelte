<!--
  The card's evidence sections in the plan's order: each one's heading, then its rows as a `<dl>`, or the one muted line
  of a section with nothing on record. The live card and Ask Cmdr's copy of it draw them, so a fact reads the same in both.
-->
<script lang="ts">
    import type { AboutTarget } from '#lib/ipc/bindings.js'
    import { t } from '#lib/intl/messages.svelte.js'
    import AboutRow from './AboutRow.svelte'
    import type { AboutGoTarget } from './about-card'
    import { collapsedLine, type SectionView } from './about-card-view'
    import { SECTION_TITLE } from './about-words'

    interface Props {
        sections: SectionView[]
        target: AboutTarget
        settled: boolean
        /** The card's item, so What's inside can say where under it a deep file sits. */
        subjectPath: string
        /** What's inside's exact height while the facts land (`null` or absent: its own). */
        contentsHeight?: string | null
        onGoTo: (target: AboutGoTarget) => void
        /** `AboutRow`'s. Absent where the item's attributes can't be changed from here. */
        onChangeAttributes?: () => void
        /** `AboutRow`'s: each label goes above its answer. */
        stacked?: boolean
    }

    const {
        sections,
        target,
        settled,
        subjectPath,
        contentsHeight = null,
        onGoTo,
        onChangeAttributes,
        stacked = false,
    }: Props = $props()

    const uid = $props.id()
</script>

{#each sections as view (view.section)}
    <section class="section" aria-labelledby="about-section-{view.section}-{uid}" data-section={view.section}>
        <h3 id="about-section-{view.section}-{uid}" class="type-small-heading">{t(SECTION_TITLE[view.section])}</h3>
        {#if view.collapsed}
            <p class="quiet">{t(collapsedLine(view))}</p>
        {:else}
            {@const held = view.section === 'contents' && !settled ? contentsHeight : null}
            <dl class:held={held !== null} class:stacked style:min-height={held} style:max-height={held}>
                {#each view.rows as row (row.kind)}
                    <AboutRow {row} {target} {settled} {subjectPath} {onGoTo} {onChangeAttributes} {stacked} />
                {/each}
            </dl>
        {/if}
    </section>
{/each}

<style>
    .section {
        display: flex;
        flex-direction: column;
        gap: var(--spacing-xs);
    }

    h3 {
        margin: 0;
    }

    dl {
        margin: 0;
        display: flex;
        flex-direction: column;
        gap: var(--spacing-xxs);
    }

    /* No list indent where every bit of width counts. */
    dl.stacked {
        padding: 0;
    }

    /* Cut at the reservation until the settle; `hidden` so focus still scrolls a place row past the cut into view. */
    dl.held {
        overflow: hidden;
    }

    .quiet {
        margin: 0;
        color: var(--color-text-tertiary);
    }
</style>
