<!-- ❗ Runes mode spelled out: with no rune in it, this would compile as a LEGACY component, and
     loading one flips Svelte's global legacy flag, which changes effect scheduling for the whole
     app (`place-connect.svelte.test.ts` caught an effect that stopped re-running). -->
<svelte:options runes />

<script lang="ts">
    /** The "You'll only see this once." line of a once-ever toast (`toast-once-note.svelte.ts`). */
    import { tString } from '#lib/intl/messages.svelte.js'
</script>

<p class="toast-once-note" data-toast-once-note>{tString('ui.toast.onceNote')}</p>

<style>
    .toast-once-note {
        margin: var(--spacing-md) 0 0;
        /* Right, like the action row it sits on, so the two read as one group. Also when the
           toast has no row, so the note sits in the same spot on every once-ever toast. */
        text-align: right;
        font-size: var(--font-size-xs);
        color: var(--color-text-tertiary);
    }
</style>
