<!--
  The card's AI take, in its own column beside the facts (below them on a narrow card): a labeled block, set apart from
  the fact rows by its surface, holding two or three sentences a model wrote from the card's facts. Or, when AI is on
  but gives none this time, one quiet line saying why (the local model not running, the organization's policy, too
  many in a minute). The reasons a setting fixes are `AboutAiHint`'s, under the footer.

  Every model writes; Rust sends how far it can be trusted with `verdictPlanned`, and below `trusted` the block carries
  a warning line from its first frame (`AboutTakeTrust`).

  ❗ The text is untrusted (a hostile filename can steer it): it renders as ONE text node, ❌ never Markdown, `{@html}`,
  or a link. Nothing else on the card reads it.

  Drawn with no verdict (`null`), it's the take's place before the backend has said whether one runs: the block in its
  waiting look, without Stop (the head holds Stop's height either way), so a card shown before the answer has the
  column it'll fill.

  ❗ Nothing moves: the block reserves three lines for the text and one for the line saying what it was given, from its
  first frame. The text may grow past three lines while it streams, downward only. Its end marks ("Stopped", a
  provider's answer) sit inline after the text. Nothing animates.
-->
<script lang="ts">
    import { tString } from '#lib/intl/messages.svelte.js'
    import Button from '#lib/ui/Button.svelte'
    import Icon from '#lib/ui/Icon.svelte'
    import { managedAiRefusalMessage } from '#lib/managed-policy/ai-refusal.js'
    import { shortcutAsText } from '#lib/shortcuts/reactive-shortcuts.svelte.js'
    import AboutTakeTrust from './AboutTakeTrust.svelte'
    import { verdictPhase, verdictProblem, type AboutVerdict } from './about-verdict'
    import { VERDICT_GIVEN, VERDICT_PROBLEM } from './about-words'

    interface Props {
        /** The take, or `null` while its answer isn't in (the waiting look, no Stop). */
        verdict: AboutVerdict | null
        /** The Stop button: stops the verdict alone; the card stays. */
        onStop: () => void
    }

    const { verdict, onStop }: Props = $props()

    /** Stop's key (⌥S, fixed), for its tooltip. The card's keydown answers it. */
    const stopShortcut = $derived(shortcutAsText('aboutThis.stopVerdict', 'tooltip'))
</script>

{#if verdict === null}
    <section class="verdict" aria-labelledby="about-verdict-label" data-verdict="pending">
        <div class="head">
            <span class="glyph" aria-hidden="true"><Icon name="sparkles" size={14} /></span>
            <h3 id="about-verdict-label" class="type-small-heading">{tString('aboutThis.verdict.label')}</h3>
        </div>
        <p class="given type-fine-print"></p>
        <p class="text"><span class="quiet">{tString('aboutThis.verdict.writing')}</span></p>
    </section>
{:else if verdict.status === 'planned'}
    {@const phase = verdictPhase(verdict)}
    {@const problem = verdictProblem(verdict)}
    <section class="verdict" aria-labelledby="about-verdict-label" data-verdict={phase}>
        <div class="head">
            <span class="glyph" aria-hidden="true"><Icon name="sparkles" size={14} /></span>
            <h3 id="about-verdict-label" class="type-small-heading">{tString('aboutThis.verdict.label')}</h3>
            {#if phase === 'fromEarlier'}
                <span class="tag">{tString('aboutThis.verdict.fromEarlier')}</span>
            {/if}
            {#if phase === 'waiting' || phase === 'streaming'}
                <span class="stop">
                    <Button
                        variant="secondary"
                        size="mini"
                        tooltipContent={{ text: tString('aboutThis.verdict.stopTooltip'), shortcut: stopShortcut }}
                        onclick={onStop}>{tString('aboutThis.verdict.stop')}</Button
                    >
                </span>
            {/if}
        </div>
        <AboutTakeTrust trust={verdict.trust} />
        <p class="given type-fine-print">{verdict.given === null ? '' : tString(VERDICT_GIVEN[verdict.given])}</p>
        <!-- One line on purpose: under `pre-wrap`, any whitespace between these tags would show. -->
        <p class="text">{#if phase === 'waiting'}<span class="quiet">{tString('aboutThis.verdict.writing')}</span>{:else if verdict.text !== ''}<span data-verdict-text>{verdict.text}</span>{/if}{#if phase === 'stopped'}<span class="mark">{tString('aboutThis.verdict.stopped')}</span>{:else if problem !== null}<span class="mark">{tString(VERDICT_PROBLEM[problem])}</span>{/if}</p>
    </section>
{:else if verdict.why.kind === 'notReady'}
    <p class="unavailable" data-verdict="notReady">{tString('aboutThis.verdict.unavailable.notReady')}</p>
{:else if verdict.why.kind === 'managed'}
    <p class="unavailable" data-verdict="managed">{managedAiRefusalMessage(verdict.why.refusal)}</p>
{:else if verdict.why.kind === 'tooManyRequests'}
    <p class="unavailable" data-verdict="tooManyRequests">{tString('aboutThis.verdict.unavailable.tooManyRequests')}</p>
{/if}

<style>
    /* Its own surface, never a row's look: a model's sentence must not pass for one of Cmdr's facts. */
    .verdict {
        display: flex;
        flex-direction: column;
        gap: var(--spacing-xxs);
        padding: var(--spacing-sm) var(--spacing-md);
        border: 1px solid var(--color-border);
        border-radius: var(--radius-md);
        background: var(--color-bg-secondary);
    }

    .head {
        display: flex;
        gap: var(--spacing-xs);
        align-items: center;
        /* The Stop button's height, held after it goes, so the text below never moves up. */
        min-height: var(--spacing-xl);
    }

    .glyph {
        display: inline-flex;
        color: var(--color-accent-text);
    }

    h3 {
        margin: 0;
    }

    .tag {
        color: var(--color-text-tertiary);
    }

    .stop {
        margin-left: auto;
    }

    .given {
        margin: 0;
        min-height: calc(var(--font-line-height-normal) * 1em);
        color: var(--color-text-secondary);
    }

    /* The model's text, as written: line breaks kept, nothing else interpreted. */
    .text {
        margin: 0;
        min-height: calc(3 * var(--font-line-height-normal) * 1em);
        white-space: pre-wrap;
        overflow-wrap: anywhere;
    }

    .quiet {
        color: var(--color-text-tertiary);
    }

    .mark {
        margin-left: var(--spacing-xs);
        color: var(--color-text-tertiary);
    }

    .mark:first-child {
        margin-left: 0;
    }

    .unavailable {
        margin: 0;
        color: var(--color-text-secondary);
    }
</style>
