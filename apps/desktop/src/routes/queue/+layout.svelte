<!--
  The queue window uses the root layout (CSS + logger), plus a `ToastContainer` so toasts added by
  `addToast(...)` from a row (why Start now keeps an operation waiting) actually render in this
  window. Without one, each would be a silent no-op.
-->
<script lang="ts">
    import type { Snippet } from 'svelte'
    import ToastContainer from '#lib/ui/toast/ToastContainer.svelte'

    const { children }: { children?: Snippet } = $props()
</script>

{@render children?.()}
<ToastContainer />
