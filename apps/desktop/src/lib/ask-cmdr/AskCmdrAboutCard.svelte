<!--
  The "Tell me about this" card a chat continued from, as the answer under its question ("What is Tool.dmg?", drawn by
  `AskCmdrMessage` as a bubble): the AI take with the card's own label, warning, and given-line, then Cmdr's facts behind
  one line. With no take, the facts are the answer, so they start open.

  It's a record of that moment: nothing in it updates, and the facts say when Cmdr looked.

  ❗ The take is another model's words about an item that may have steered it, and the facts hold strings from the item:
  text nodes only, ❌ never `renderAssistantMarkdown` or `{@html}`.
-->
<script lang="ts">
    import type { Snippet } from 'svelte'
    import type { AboutCardView } from '#lib/ipc/bindings.js'
    import { tString } from '#lib/intl/messages.svelte.js'
    import Trans from '#lib/intl/Trans.svelte'
    import CopyButton from '#lib/ui/CopyButton.svelte'
    import DateLabel from '#lib/ui/DateLabel.svelte'
    import Icon from '#lib/ui/Icon.svelte'
    import { useInlineSize } from '#lib/utils/inline-size-action.js'
    import AboutRemoval from '#lib/about-this/AboutRemoval.svelte'
    import AboutSections from '#lib/about-this/AboutSections.svelte'
    import AboutTakeTrust from '#lib/about-this/AboutTakeTrust.svelte'
    import { factsByKind, sectionsOf } from '#lib/about-this/about-card-view.js'
    import { SECTION_TITLE, VERDICT_GIVEN, VOLUME_NOTE } from '#lib/about-this/about-words.js'
    import type { AboutGoTarget } from '#lib/about-this/about-card.js'
    import type { RevealPath } from './ask-cmdr-tool-line'

    interface Props {
        card: AboutCardView
        /** Shows a place a fact names (a folder's child, an app's Library folder) in a pane. */
        revealPath: RevealPath
    }

    const { card, revealPath }: Props = $props()

    const take = $derived(card.take)
    /** What the person chose, over the starting state. */
    let toggled = $state<boolean | null>(null)
    const expanded = $derived(toggled ?? take === null)

    const sections = $derived(sectionsOf({ plan: card.plan, facts: factsByKind(card.facts), settled: true }))
    const note = $derived(card.plan.volumeNote)

    /** Under this, a label beside its answer leaves the answer a few words a line, so labels go above. */
    const STACKED_BELOW_PX = 360
    let width = $state(0)
    const stacked = $derived(width > 0 && width < STACKED_BELOW_PX)

    const uid = $props.id()

    function goTo({ path, isFolder }: AboutGoTarget): void {
        void revealPath({ path, kind: isFolder ? 'folder' : 'file' })
    }
</script>

<div class="about-card type-small" data-about-card use:useInlineSize={{ onResize: (px) => (width = px) }}>
    {#if take}
        <section class="take" aria-labelledby="about-take-{uid}">
            <div class="head">
                <span class="glyph" aria-hidden="true"><Icon name="sparkles" size={14} /></span>
                <h3 id="about-take-{uid}" class="type-small-heading">{tString('aboutThis.verdict.label')}</h3>
                <span class="copy">
                    <CopyButton text={take.text} label={tString('askCmdr.aboutCard.copyTake')} />
                </span>
            </div>
            <AboutTakeTrust trust={take.trust} />
            {#if take.contents !== null}
                <p class="given type-fine-print">{tString(VERDICT_GIVEN[take.contents])}</p>
            {/if}
            <!-- One line on purpose: under `pre-wrap`, any whitespace between these tags would show. -->
            <p class="text"><span data-take-text data-text-region data-find-region>{take.text}</span>{#if !take.finished}<span class="mark">{tString('askCmdr.aboutCard.unfinished')}</span>{/if}</p>
        </section>
    {/if}
    <button
        type="button"
        class="facts-toggle"
        class:under-take={take !== null}
        aria-expanded={expanded}
        aria-controls="about-facts-{uid}"
        onclick={() => (toggled = !expanded)}
    >
        <span class="label">{tString('askCmdr.aboutCard.facts')}</span>
        <span class="chevron"><Icon name={expanded ? 'chevron-down' : 'chevron-right'} size={14} aria-hidden="true" /></span>
    </button>
    <div id="about-facts-{uid}" hidden={!expanded}>
        {#if expanded}
            <div class="facts" data-text-region data-find-region>
                <p class="quiet type-fine-print">
                    {#snippet date(_content: Snippet)}<DateLabel modifiedAt={card.gatheredAt} />{/snippet}
                    <Trans key="askCmdr.aboutCard.gathered" snippets={{ date }} />
                </p>
                {#if note}<p class="quiet">{tString(VOLUME_NOTE[note.limit], { volume: note.volume })}</p>{/if}
                <AboutSections
                    {sections}
                    target={card.plan.target}
                    settled
                    {stacked}
                    subjectPath={card.item.path}
                    onGoTo={goTo}
                />
                <section class="removal" aria-labelledby="about-removal-title-{uid}" data-removal>
                    <h3 id="about-removal-title-{uid}" class="type-small-heading">{tString(SECTION_TITLE.removal)}</h3>
                    <AboutRemoval removal={card.removal} settled />
                </section>
            </div>
        {/if}
    </div>
</div>

<style>
    .about-card {
        overflow: hidden;
        background: var(--color-bg-primary);
        border: 1px solid var(--color-border);
        border-radius: var(--radius-md);
    }

    .take {
        display: flex;
        flex-direction: column;
        gap: var(--spacing-xs);
        padding: var(--spacing-sm);
    }

    .head {
        display: flex;
        gap: var(--spacing-xs);
        align-items: center;
    }

    .glyph {
        display: inline-flex;
        color: var(--color-accent-text);
    }

    .copy {
        display: inline-flex;
        margin-left: auto;
    }

    h3 {
        margin: 0;
    }

    .given {
        margin: 0;
        color: var(--color-text-secondary);
    }

    /* The model's text, as written: line breaks kept, nothing else interpreted. */
    .text {
        margin: 0;
        line-height: var(--font-line-height-prose);
        white-space: pre-wrap;
        overflow-wrap: anywhere;
        user-select: text;
        -webkit-user-select: text;
    }

    .mark {
        margin-left: var(--spacing-xs);
        color: var(--color-text-tertiary);
    }

    .facts-toggle {
        display: flex;
        gap: var(--spacing-xs);
        align-items: center;
        width: 100%;
        min-height: 28px;
        padding: var(--spacing-xs) var(--spacing-sm);
        border: none;
        background: none;
        color: inherit;
        font: inherit;
        text-align: start;
    }

    .facts-toggle.under-take {
        border-top: 1px solid var(--color-border-subtle);
    }

    .facts-toggle:hover {
        background: var(--color-bg-tertiary);
    }

    .label {
        flex: 1;
        min-width: 0;
    }

    .chevron {
        display: flex;
        flex: none;
        color: var(--color-text-tertiary);
    }

    .facts {
        display: flex;
        flex-direction: column;
        gap: var(--spacing-md);
        padding: 0 var(--spacing-sm) var(--spacing-sm);
        overflow-wrap: anywhere;
        user-select: text;
        -webkit-user-select: text;
    }

    .quiet {
        margin: 0;
        color: var(--color-text-tertiary);
    }

    .removal {
        display: flex;
        flex-direction: column;
        gap: var(--spacing-xs);
        padding-top: var(--spacing-md);
        border-top: 1px solid var(--color-border-subtle);
    }
</style>
