<script lang="ts">
  /**
   * Inline image view for the file viewer's `image` kind. Renders an `<img>` served
   * from the backend's `cmdr-media://` scheme (no virtual-scroll line machinery).
   *
   * Interactions (all keyboard-reachable):
   *   - Fit-to-window by default; click (or Enter / Space) toggles 100% / fit.
   *   - Scroll / pinch to zoom (`+` / `-` keys too); drag to pan; `0` resets to fit.
   *   - The keys reach it from anywhere in the window: the page routes them through
   *     `handleKey` before its own shortcuts, so they work without clicking the image
   *     first. `1`–`3` stay the viewer's mode keys (Text / Binary / Hex); actual size
   *     is Enter / Space. Those are the defaults: every key here comes from the
   *     shortcuts registry (`Viewer window`), so the user can rebind it.
   *   - Checkerboard behind transparency, fixed in screen space.
   *
   * Loading + error states ship from the start: a spinner until `load` / `error`
   * fires, and a friendly inline message on `error`.
   */
  import Spinner from '#lib/ui/Spinner.svelte'
  import { clampZoom, nextClickZoom, type ImageViewMode } from './media-view'
  import { tString } from '#lib/intl/messages.svelte.js'
  import { eventMatchesCommand } from '#lib/shortcuts/index.js'
  import type { CommandId } from '#lib/commands/index.js'

  const CONTROL_SELECTOR =
    'button, a[href], input, textarea, select, [contenteditable="true"], [role="combobox"], [role="listbox"], [role="option"]'

  type Props = {
    /** `cmdr-media://localhost/<token>` URL for the image bytes. */
    src: string
    /** Filename, used as the image's alt text. */
    fileName: string
  }

  const { src, fileName }: Props = $props()

  type LoadState = 'loading' | 'loaded' | 'error'
  let loadState = $state<LoadState>('loading')

  // `fit` lets the `<img>` shrink to the viewport via CSS; `actual` honors `zoom`.
  let mode = $state<ImageViewMode>('fit')
  let zoom = $state(1)
  let panX = $state(0)
  let panY = $state(0)

  // Drag-to-pan state. Only active in `actual` mode (fit has nothing to pan).
  let dragging = $state(false)
  let dragPointerId: number | null = null
  let dragStartX = 0
  let dragStartY = 0
  let dragStartPanX = 0
  let dragStartPanY = 0

  function resetToFit(): void {
    mode = 'fit'
    zoom = 1
    panX = 0
    panY = 0
  }

  function handleImgLoad(): void {
    loadState = 'loaded'
  }

  /**
   * A picture the page loaded ahead (`viewer-step-open.ts`) is complete as it mounts, but its
   * `load` event comes a task later, and a frame of bare backdrop can slip in between.
   */
  function showIfReady(img: HTMLImageElement): void {
    if (img.complete && img.naturalWidth > 0) loadState = 'loaded'
  }

  function handleImgError(): void {
    loadState = 'error'
  }

  function toggleClickZoom(): void {
    const next = nextClickZoom(mode)
    mode = next.mode
    if (next.zoom !== null) zoom = next.zoom
    if (next.mode === 'fit') {
      panX = 0
      panY = 0
    }
  }

  function zoomBy(factor: number): void {
    // Any zoom interaction switches out of fit so the explicit factor takes effect.
    if (mode === 'fit') mode = 'actual'
    zoom = clampZoom(zoom * factor)
  }

  function handleWheel(e: WheelEvent): void {
    // Ctrl/Cmd-less wheel still zooms here: the viewer image has nothing to scroll,
    // so a plain wheel reads as "zoom" (Preview.app behaves the same). preventDefault
    // stops the page from rubber-banding.
    e.preventDefault()
    const factor = e.deltaY < 0 ? 1.1 : 1 / 1.1
    zoomBy(factor)
  }

  /**
   * The image's keys, routed here by the page's window-level keydown so they work
   * whatever has focus. Returns true when it consumed the key.
   *
   * A focused control keeps its own keys: Enter / Space on the toolbar's mode picker
   * opens it, and Ark's listbox picks an option on Enter (and marks it handled), so
   * neither may also toggle the zoom.
   */
  export function handleKey(e: KeyboardEvent): boolean {
    if (e.defaultPrevented) return false
    if (e.target instanceof Element && e.target.closest(CONTROL_SELECTOR)) return false
    const action = IMAGE_KEYS.find(({ command }) => eventMatchesCommand(e, command))?.run
    if (!action) return false
    action()
    e.preventDefault()
    return true
  }

  /** The image's commands, keyed from the shortcuts registry (`Viewer window`), so each can be rebound or turned off. */
  const IMAGE_KEYS: readonly { command: CommandId; run: () => void }[] = [
    { command: 'viewer.toggleImageZoom', run: () => { toggleClickZoom() } },
    { command: 'viewer.zoomIn', run: () => { zoomBy(1.25) } },
    { command: 'viewer.zoomOut', run: () => { zoomBy(1 / 1.25) } },
    // The viewer's "media" mode key, which this view already is: it fits the image back.
    { command: 'viewer.viewAsMedia', run: resetToFit },
  ]

  function handlePointerDown(e: PointerEvent): void {
    // Pan only in actual mode; in fit mode a pointerdown is a no-op (click toggles).
    if (mode !== 'actual') return
    if (e.button !== 0) return
    dragging = true
    dragPointerId = e.pointerId
    dragStartX = e.clientX
    dragStartY = e.clientY
    dragStartPanX = panX
    dragStartPanY = panY
    ;(e.currentTarget as HTMLElement).setPointerCapture(e.pointerId)
  }

  function handlePointerMove(e: PointerEvent): void {
    if (!dragging || e.pointerId !== dragPointerId) return
    panX = dragStartPanX + (e.clientX - dragStartX)
    panY = dragStartPanY + (e.clientY - dragStartY)
  }

  function endDrag(e: PointerEvent): void {
    if (e.pointerId !== dragPointerId) return
    dragging = false
    dragPointerId = null
  }

  // A small move means "click" (toggle zoom); a real drag pans and swallows the click.
  let pointerDownX = 0
  let pointerDownY = 0
  function recordPointerDown(e: PointerEvent): void {
    pointerDownX = e.clientX
    pointerDownY = e.clientY
    handlePointerDown(e)
  }
  function handleClick(e: MouseEvent): void {
    const moved = Math.abs(e.clientX - pointerDownX) + Math.abs(e.clientY - pointerDownY)
    if (moved > 4) return // was a drag, not a click
    toggleClickZoom()
  }

  const imgTransform = $derived(
    mode === 'fit'
      ? 'none'
      : `translate(${String(panX)}px, ${String(panY)}px) scale(${String(zoom)})`,
  )
</script>

<!--
  The stage is a focusable region so keyboard users can zoom/pan. role="img" with the
  filename as the label keeps the announcement meaningful while the interactive
  handlers live on the container. Its keys (Enter / Space toggle zoom, + / - / 0) arrive
  through `handleKey` from the window-level router in `+page.svelte`.
-->
<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_noninteractive_element_interactions -->
<div
  class="media-image-stage"
  class:actual={mode === 'actual'}
  class:dragging
  role="img"
  aria-label={fileName}
  tabindex="0"
  onwheel={handleWheel}
  onpointerdown={recordPointerDown}
  onpointermove={handlePointerMove}
  onpointerup={endDrag}
  onpointercancel={endDrag}
  onclick={handleClick}
>
  {#if loadState === 'loading'}
    <div class="media-status type-caption" role="status">
      <Spinner size="lg" />
      <span class="sr-only">{tString('viewer.image.loading')}</span>
    </div>
  {/if}
  {#if loadState === 'error'}
    <div class="media-status media-error type-caption" role="alert">
      <p>{tString('viewer.image.error')}</p>
    </div>
  {/if}
  <!--
    Always in the DOM (even while loading) so the load / error events fire. Hidden
    until loaded so the broken-image glyph never flashes. The checkerboard sits behind
    it via the stage background, so transparency reads correctly.
  -->
  <img
    {@attach showIfReady}
    class="media-image"
    class:hidden={loadState !== 'loaded'}
    {src}
    alt={fileName}
    draggable="false"
    style="transform: {imgTransform}"
    onload={handleImgLoad}
    onerror={handleImgError}
  />
</div>

<style>
  .media-image-stage {
    position: relative;
    flex: 1;
    min-height: 0;
    display: flex;
    align-items: center;
    justify-content: center;
    overflow: hidden;
    outline: none;
    /* Checkerboard behind transparency. Four layered hard-stop gradients make the
       classic 2-tone checker, in the dedicated `--color-checkerboard-*` pair from
       `app.css` (the general surface tokens sit ~1.2:1 apart, too faint to read as
       a checker).

       `background-repeat: repeat` is LOAD-BEARING: the `ress` reset in
       `app-reset.css` sets `background-repeat: no-repeat` on `*`, so without this
       line the four 20px tiles paint once each in the top-left corner and the rest
       of the stage is flat base color. That looks exactly like "transparency renders
       as opaque", and it reproduces only inside the app, never in a standalone
       snippet of this rule. */
    background-color: var(--color-checkerboard-base);
    background-image:
      linear-gradient(45deg, var(--color-checkerboard-tile) 25%, transparent 25%),
      linear-gradient(-45deg, var(--color-checkerboard-tile) 25%, transparent 25%),
      linear-gradient(45deg, transparent 75%, var(--color-checkerboard-tile) 75%),
      linear-gradient(-45deg, transparent 75%, var(--color-checkerboard-tile) 75%);
    background-repeat: repeat;
    background-size: 20px 20px;
    background-position:
      0 0,
      0 10px,
      10px -10px,
      -10px 0;
  }

  .media-image-stage:focus-visible {
    /* allowed-focus-ring: inset ring; the stage fills the window and clips its overflow */
    outline: 2px solid var(--color-accent-ring);
    outline-offset: -2px;
  }

  .media-image-stage.actual {
    cursor: grab;
  }

  .media-image-stage.dragging {
    cursor: grabbing;
  }

  .media-image {
    max-width: 100%;
    max-height: 100%;
    /* WebKit applies EXIF orientation by default (CSS `image-orientation: from-image`),
       so phone photos display upright. Keep the default. */
    transform-origin: center center;
    user-select: none;
    -webkit-user-select: none;
  }

  @media (prefers-reduced-motion: no-preference) {
    .media-image {
      transition: transform var(--transition-base);
    }
  }

  /* While dragging, drop the transition so panning tracks the pointer 1:1. */
  .media-image-stage.dragging .media-image {
    transition: none;
  }

  .media-image.hidden {
    visibility: hidden;
  }

  .media-status {
    position: absolute;
    inset: 0;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: var(--spacing-sm);
    padding: var(--spacing-lg);
    text-align: center;
  }

  .media-error {
    color: var(--color-error);
  }

  .media-error p {
    margin: 0;
    max-width: 28rem;
    line-height: var(--font-line-height-normal);
  }
</style>
