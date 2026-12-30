/**
 * Keeping the toast stack off the row the keyboard is on (WCAG 2.4.11, focus not obscured), and
 * off any open dialog, where a toast once ate the click on "Copy".
 *
 * The stack sits at the top right, over the right pane's first rows. While it would cover the
 * FOCUSED element's cursor row (the element named by the focused element's
 * `aria-activedescendant`, the file list's model, or the focused element itself), it moves to
 * the bottom right, as long as the bottom is clear. It stays wherever it's clear rather than
 * snapping back the moment the cursor moves on, so arrowing down a list doesn't bounce it, and
 * the container puts it back at the top once the last toast goes. In the common case (the cursor
 * isn't under a toast) nothing moves. At the bottom it sits above any window chrome marked
 * `data-toast-bottom-inset` (the function key bar), measured, so a hidden bar costs nothing and a
 * larger text size moves it with the bar.
 *
 * While a dialog is open, that's what the stack keeps clear of. Where neither edge has room, each
 * toast that would lie over the dialog is HELD BACK: unseen, its clock stopped, until there's room or
 * the dialog closes. The others stay.
 *
 * Event-driven, and only while toasts are up: focus moves, the focused element's
 * `aria-activedescendant` changes, scrolling, window resizes, the stack's own size, and a dialog's
 * size and place. One measurement per frame at most.
 */

export type ToastEdge = 'top' | 'bottom'

export interface Box {
  top: number
  bottom: number
  left: number
  right: number
}

/** What marks window chrome along the bottom edge that the stack must sit above. */
const BOTTOM_CHROME_SELECTOR = '[data-toast-bottom-inset]'

/** What a modal layer shows: its panel, and any menu it opened. The layer itself is the whole window's scrim. */
const DIALOG_SELECTOR = '[aria-modal="true"] > *'
/** On each toast's frame, naming it. */
const TOAST_ID_ATTRIBUTE = 'data-toast-id'

/** How far up from the window's bottom edge the bottom chrome reaches; 0 when none is rendered. */
export function bottomChromeInset(viewportHeight: number): number {
  let inset = 0
  for (const element of document.querySelectorAll(BOTTOM_CHROME_SELECTOR)) {
    inset = Math.max(inset, viewportHeight - element.getBoundingClientRect().top)
  }
  return Math.max(0, Math.round(inset))
}

/**
 * Where the stack would sit at each edge: the measured one, and its mirror at the same gap
 * from the other edge. At the bottom, the gap counts from the top of the bottom chrome.
 */
export function placementRects(
  stack: Box,
  current: ToastEdge,
  viewportHeight: number,
  bottomInset = 0,
): Record<ToastEdge, Box> {
  const height = stack.bottom - stack.top
  const floor = viewportHeight - bottomInset
  const gap = current === 'top' ? stack.top : floor - stack.bottom
  const at = (top: number): Box => ({ top, bottom: top + height, left: stack.left, right: stack.right })
  return { top: at(gap), bottom: at(floor - gap - height) }
}

function overlaps(a: Box, b: Box): boolean {
  return a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom
}

/** Stay where the row is clear; move only when the other edge is clear and this one isn't. */
export function pickToastEdge({
  current,
  rects,
  keepClear,
}: {
  current: ToastEdge
  rects: Record<ToastEdge, Box>
  keepClear: readonly Box[]
}): ToastEdge {
  const covers = (edge: ToastEdge) => keepClear.some((box) => overlaps(rects[edge], box))
  if (!covers(current)) return current
  const other: ToastEdge = current === 'top' ? 'bottom' : 'top'
  return covers(other) ? current : other
}

/** The toasts of `stack` that would lie over one of `dialogs` where the stack sits now. */
function toastsOver(stack: HTMLElement, dialogs: readonly Box[]): Set<string> {
  const over = new Set<string>()
  if (dialogs.length === 0) return over
  const { right } = stack.getBoundingClientRect()
  for (const toast of stack.querySelectorAll(`[${TOAST_ID_ATTRIBUTE}]`)) {
    const { top, bottom, width } = toast.getBoundingClientRect()
    // Off the stack's right edge, which each toast hugs: its own is still moving while it slides in.
    const box = { top, bottom, left: right - width, right }
    if (dialogs.some((dialog) => overlaps(box, dialog))) over.add(toast.getAttribute(TOAST_ID_ATTRIBUTE) ?? '')
  }
  return over
}

function sameIds(a: ReadonlySet<string>, b: ReadonlySet<string>): boolean {
  return a.size === b.size && [...a].every((id) => b.has(id))
}

/** Where the stack goes, and which of its toasts have no room there. */
export interface ToastPlacement {
  edge: ToastEdge
  bottomInset: number
  heldBack: ReadonlySet<string>
}

/** The element the keyboard is on: the focused element's active descendant, else the focused element. */
function keyboardTarget(stack: HTMLElement): Element | null {
  const active = document.activeElement
  if (!active || active === document.body || stack.contains(active)) return null
  const descendantId = active.getAttribute('aria-activedescendant')
  if (descendantId) return document.getElementById(descendantId)
  return active
}

/**
 * Watches what the stack must keep clear and reports each change of placement. The first call
 * reports only when something differs from the top with no inset and nothing held back. Returns the
 * stop, and `remeasure` for a change no event announces (the function key bar shown or hidden, a
 * dialog opened or closed).
 */
export function watchToastPlacement(
  stack: HTMLElement,
  onPlacement: (placement: ToastPlacement) => void,
): { stop: () => void; remeasure: () => void } {
  let edge: ToastEdge = 'top'
  let bottomInset = 0
  let heldBack: ReadonlySet<string> = new Set()
  let frame: number | null = null

  const measure = (): void => {
    frame = null
    const panels = [...document.querySelectorAll(DIALOG_SELECTOR)]
    followDialogs(panels)
    const dialogs = panels.map((panel) => panel.getBoundingClientRect())
    // With a dialog open, the keyboard is in it.
    const target = dialogs.length === 0 ? keyboardTarget(stack) : null
    const inset = bottomChromeInset(window.innerHeight)
    const next = pickToastEdge({
      current: edge,
      // Measured against the inset in force now, which is where the stack actually sits.
      rects: placementRects(stack.getBoundingClientRect(), edge, window.innerHeight, bottomInset),
      keepClear: target ? [target.getBoundingClientRect()] : dialogs,
    })
    // An edge is only ever left for one with room for the whole stack.
    const over = next === edge ? toastsOver(stack, dialogs) : new Set<string>()
    if (next === edge && inset === bottomInset && sameIds(over, heldBack)) return
    // Where the stack lands is measured once it's there.
    if (next !== edge || inset !== bottomInset) schedule()
    edge = next
    bottomInset = inset
    heldBack = over
    onPlacement({ edge, bottomInset, heldBack })
  }
  const schedule = (): void => {
    frame ??= requestAnimationFrame(measure)
  }

  // The focused element's cursor moves by its `aria-activedescendant`; follow whichever has focus.
  const cursorWatch = new MutationObserver(schedule)
  const followFocus = (): void => {
    cursorWatch.disconnect()
    const active = document.activeElement
    if (active && active !== document.body) {
      cursorWatch.observe(active, { attributes: true, attributeFilter: ['aria-activedescendant'] })
    }
    schedule()
  }
  // eslint-disable-next-line no-restricted-syntax -- already deferred: `schedule` measures in an animation frame
  const sizeWatch = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(schedule)
  sizeWatch?.observe(stack)

  // A dialog moves by its inline style as it's dragged, grows with its body, and shrinks to nothing
  // as it closes.
  const dialogMoves = new MutationObserver(schedule)
  let followed: Element[] = []
  const followDialogs = (panels: Element[]): void => {
    if (panels.length === followed.length && panels.every((panel, index) => panel === followed[index])) return
    dialogMoves.disconnect()
    for (const panel of followed) sizeWatch?.unobserve(panel)
    for (const panel of panels) {
      dialogMoves.observe(panel, { attributes: true, attributeFilter: ['style'] })
      sizeWatch?.observe(panel)
    }
    followed = panels
  }

  document.addEventListener('focusin', followFocus)
  document.addEventListener('scroll', schedule, { capture: true, passive: true })
  window.addEventListener('resize', schedule)
  followFocus()

  return {
    stop: () => {
      if (frame !== null) cancelAnimationFrame(frame)
      cursorWatch.disconnect()
      dialogMoves.disconnect()
      sizeWatch?.disconnect()
      document.removeEventListener('focusin', followFocus)
      document.removeEventListener('scroll', schedule, { capture: true })
      window.removeEventListener('resize', schedule)
    },
    remeasure: schedule,
  }
}
