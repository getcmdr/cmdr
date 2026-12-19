<script lang="ts">
    /**
     * "Cmdr keeps running in the menu bar": the one-time sheet the first time the main window
     * closes while background mode is on. Agent access turns the mode on as a side effect, so
     * some people won't expect the window to go and the process to stay. A toast can't say it:
     * its window is closing. Later closes are silent.
     *
     * Prop-driven and inert: it renders and calls back (`background-close.svelte.ts` answers).
     */
    import ModalDialog from '#lib/ui/ModalDialog.svelte'
    import Button from '#lib/ui/Button.svelte'
    import { tString } from '#lib/intl/messages.svelte.js'

    interface Props {
        /** "Got it", and what Escape and the × do: the window closes, Cmdr keeps running. */
        onKeepRunning: () => void
        /** "Quit Cmdr". */
        onQuit: () => void
    }

    const { onKeepRunning, onQuit }: Props = $props()
</script>

<ModalDialog
    titleId="background-close-title"
    ariaDescribedby="background-close-body"
    role="alertdialog"
    dialogId="background-close"
    topmost
    onclose={onKeepRunning}
    containerStyle="width: 440px"
>
    {#snippet title()}{tString('main.backgroundClose.title')}{/snippet}

    <p id="background-close-body" class="body type-description">{tString('main.backgroundClose.body')}</p>

    {#snippet footer()}
        <Button variant="secondary" onclick={onQuit}>{tString('main.backgroundClose.quit')}</Button>
        <!-- The default button: Return presses it (`ModalDialog`). -->
        <Button variant="primary" isDefault onclick={onKeepRunning}>{tString('main.backgroundClose.gotIt')}</Button>
    {/snippet}
</ModalDialog>

<style>
    .body {
        margin: 0;
        line-height: var(--font-line-height-prose);
    }
</style>
