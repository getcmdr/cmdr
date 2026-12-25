<!--
  The warning a model's take carries, by how far Rust says the model can be trusted: nothing for `trusted`, red with an
  alert icon for one known to be often wrong (with a link to change it), yellow with an info icon for one nobody tested.
  Icon and words, so color is never the only signal. The card (`AboutVerdict`) and Ask Cmdr's copy of the card draw it.
-->
<script lang="ts">
    import type { ModelTrust } from '#lib/ipc/bindings.js'
    import { tString } from '#lib/intl/messages.svelte.js'
    import Icon from '#lib/ui/Icon.svelte'
    import LinkButton from '#lib/ui/LinkButton.svelte'
    import { openSettingsWindow } from '#lib/settings/settings-window.js'
    import { getAppLogger } from '#lib/logging/logger.js'

    interface Props {
        trust: ModelTrust
    }

    const { trust }: Props = $props()

    const log = getAppLogger('aboutThis')

    function openProviderSettings(): void {
        openSettingsWindow('about-this-card', ['AI', 'Provider']).catch((e: unknown) => {
            log.warn('opening the AI settings failed: {error}', { error: e })
        })
    }
</script>

{#if trust === 'oftenWrong'}
    <p class="trust type-fine-print often-wrong" data-verdict-trust="oftenWrong">
        <span class="trust-glyph" aria-hidden="true"><Icon name="triangle-alert" size={14} /></span>
        <span>
            {tString('aboutThis.verdict.trust.oftenWrong')}
            <LinkButton onclick={openProviderSettings}>{tString('aboutThis.verdict.trust.changeModel')}</LinkButton>
        </span>
    </p>
{:else if trust === 'untested'}
    <p class="trust type-fine-print untested" data-verdict-trust="untested">
        <span class="trust-glyph" aria-hidden="true"><Icon name="circle-alert" size={14} /></span>
        <span>{tString('aboutThis.verdict.trust.untested')}</span>
    </p>
{/if}

<style>
    /* In the warning roles' text tokens (AA on this surface in both themes). */
    .trust {
        display: flex;
        gap: var(--spacing-xs);
        align-items: flex-start;
        margin: 0;
    }

    .trust-glyph {
        display: inline-flex;
        /* Centers the 14px glyph on the first line of text. */
        padding-top: 1px;
    }

    .often-wrong {
        color: var(--color-error-text);
    }

    .untested {
        color: var(--color-warning-text);
    }
</style>
