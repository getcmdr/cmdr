<!--
  The compare window uses the root layout (CSS + logger), plus a `ToastContainer` so toasts added
  by `addToast(...)` from the page actually render in this window. Without one here, every toast
  the compare window adds would be a silent no-op.
-->
<script lang="ts">
    import type { Snippet } from 'svelte'
    import ToastContainer from '#lib/ui/toast/ToastContainer.svelte'

    const { children }: { children?: Snippet } = $props()
</script>

<!--
  Like the viewer, the compare window's title bar is its own toolbar, taller than the main window's.
  Override `--titlebar-height` for the whole subtree so the toolbar AND every modal backdrop in this
  window read the same height: backdrops start exactly below the toolbar, keeping the OS
  window-drag region live while a dialog is open. `display: contents` sets the var without adding a
  layout box. Only under an overlay title bar: elsewhere the OS draws the title bar and a backdrop
  covers the toolbar like the rest of the window (`app.css` § Window chrome without an overlay title bar).
-->
<div class="compare-window-root">
    {@render children?.()}
    <ToastContainer />
</div>

<style>
    .compare-window-root {
        display: contents;
    }

    :global(:root[data-overlay-title-bar]) .compare-window-root {
        --titlebar-height: 35px;
    }
</style>
