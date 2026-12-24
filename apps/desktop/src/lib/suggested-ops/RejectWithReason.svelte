<script lang="ts">
    // "Reject with reason…": a no that tells Ask Cmdr why, so its next suggestions steer by it
    // (#1927). The button opens a floating field that takes focus; ⌘⏎ (Ctrl+Enter off the Mac) or
    // Reject sends the reason, Escape or a click outside drops it. The (i) beside the button says
    // why a reason is worth typing. The reason lands in the agent's memory, so the backend caps it
    // and quotes it as data; nothing here renders it back.
    //
    // ❌ The field only ever holds what the person typed. Everything on a server card is the AI's or
    // a stranger's server's, so nothing from a card may fill it, suggest text for it, or be sent
    // with it: that would reach the agent's memory as the person's own words. So this takes no
    // card text at all, only which kind of card it's on.
    import Button from '#lib/ui/Button.svelte'
    import InfoTip from '#lib/ui/InfoTip.svelte'
    import Popover from '#lib/ui/Popover.svelte'
    import TextArea from '#lib/ui/TextArea.svelte'
    import { tString } from '#lib/intl/messages.svelte.js'
    import { holdsOnlyPrimaryModifier } from '#lib/shortcuts/primary-modifier.js'
    import { rejectGroup } from './suggested-ops-trigger.svelte'
    import { REJECT_REASON_MAX_CHARS } from './suggested-ops-copy'

    interface Props {
        groupId: number
        /** On a server card, which shows a sample reason of its own: the other one is about files. */
        server: boolean
        disabled: boolean
    }

    const { groupId, server, disabled }: Props = $props()

    let anchor = $state<HTMLElement>()
    let open = $state(false)
    let reason = $state('')
    const fieldId = $derived(`reject-reason-${String(groupId)}`)
    const noteId = $derived(`${fieldId}-note`)

    function close(): void {
        open = false
    }

    function submit(): void {
        open = false
        void rejectGroup(groupId, reason)
    }

    /** Exactly ⌘⏎ / Ctrl+Enter sends; a plain Return is a new line in the field. */
    function handleKeydown(event: KeyboardEvent): void {
        if (event.key !== 'Enter' || event.isComposing || !holdsOnlyPrimaryModifier(event)) return
        event.preventDefault()
        // The dialog treats ⌘⏎ as its own key from anywhere inside it.
        event.stopPropagation()
        submit()
    }
</script>

<span class="reject-with-reason" bind:this={anchor}>
    <Button
        {disabled}
        aria-expanded={open}
        aria-controls={open ? fieldId : undefined}
        onclick={() => {
            open = !open
        }}
    >
        {tString('suggestedOps.rejectWithReason')}
    </Button>
    <InfoTip
        label={tString('suggestedOps.rejectWithReason.infoLabel')}
        text={tString('suggestedOps.rejectWithReason.info')}
    />
</span>

{#if anchor}
    <Popover {anchor} {open} onClose={close} ariaLabel={tString('suggestedOps.rejectWithReason.popoverLabel')} surface="solid">
        <div class="reason-form">
            <TextArea
                id={fieldId}
                bind:value={reason}
                ariaLabel={tString('suggestedOps.rejectWithReason.fieldLabel')}
                aria-describedby={noteId}
                placeholder={server
                    ? tString('suggestedOps.rejectWithReason.serverPlaceholder')
                    : tString('suggestedOps.rejectWithReason.placeholder')}
                maxlength={REJECT_REASON_MAX_CHARS}
                rows={3}
                resizable={false}
                containerStyle="width: 320px"
                onkeydown={handleKeydown}
            />
            <!-- Always in view, ❌ never behind the (i): a plain word used as a password is one the
                 backend can't spot, so the person has to know where this goes before they type. -->
            <p id={noteId} class="reason-note type-caption">{tString('suggestedOps.rejectWithReason.note')}</p>
            <div class="reason-actions">
                <Button size="mini" onclick={close}>{tString('suggestedOps.rejectWithReason.cancel')}</Button>
                <Button size="mini" {disabled} onclick={submit}>{tString('suggestedOps.reject')}</Button>
            </div>
        </div>
    </Popover>
{/if}

<style>
    .reject-with-reason {
        display: inline-flex;
        align-items: center;
        gap: var(--spacing-xxs);
    }

    .reason-form {
        display: flex;
        flex-direction: column;
        gap: var(--spacing-sm);
    }

    /* As wide as the field: the text wraps under it rather than stretching the popover. */
    .reason-note {
        max-width: 320px;
        margin: 0;
        color: var(--color-text-secondary);
    }

    .reason-actions {
        display: flex;
        justify-content: flex-end;
        gap: var(--spacing-sm);
    }
</style>
