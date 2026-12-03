/**
 * The connected layout's ribbons: for each change block on screen, a shape in the strip between
 * the two number columns from the block's rows on the left to its rows on the right. The long
 * edges are cubic béziers with horizontal tangents at both ends, so a ribbon leaves and enters
 * each side flat. A block empty on one side narrows to that side's insertion line. One ribbon per
 * BLOCK: a modified block's pair and gap segments (Rust cuts it for the aligned layout) merge back
 * into one (`ribbonBlocks`). Pure geometry to SVG path strings (`compare-ribbons.test.ts`);
 * `CompareConnector.svelte` draws them.
 */
import type { CompareSegment, CompareSegmentKind } from '#lib/tauri-commands/index.js'

export type RibbonKind = Extract<CompareSegmentKind, 'modified' | 'inserted' | 'deleted'>

export interface Ribbon {
  kind: RibbonKind
  /** The change's number, a stable key while scrolling. */
  change: number
  /** The closed shape, filled with the block's tint. */
  fill: string
  /** The two long edges only (no vertical ends), stroked 1 px in the block's stronger hue. */
  edges: string
  /** The current change's ribbon, edged in the accent color. */
  current: boolean
}

export function isRibbonKind(kind: CompareSegmentKind): kind is RibbonKind {
  return kind === 'modified' || kind === 'inserted' || kind === 'deleted'
}

type RibbonSegment = Pick<CompareSegment, 'kind' | 'left' | 'right' | 'change'>

/**
 * The change blocks among `segments`, each block's consecutive segments (same number, touching on
 * both sides) merged into one spanning them; unchanged segments pass through.
 */
export function ribbonBlocks(segments: readonly RibbonSegment[]): RibbonSegment[] {
  const out: RibbonSegment[] = []
  for (const segment of segments) {
    const last = out.at(-1)
    if (
      last !== undefined &&
      segment.change !== null &&
      last.change === segment.change &&
      last.left.end === segment.left.start &&
      last.right.end === segment.right.start
    ) {
      out[out.length - 1] = {
        ...last,
        left: { start: last.left.start, end: segment.left.end },
        right: { start: last.right.start, end: segment.right.end },
      }
    } else {
      out.push(segment)
    }
  }
  return out
}

/** Two decimals is sub-pixel enough and keeps the strings short. */
const n = (value: number): string => String(Math.round(value * 100) / 100)

function curve(x0: number, y0: number, x1: number, y1: number): string {
  const mid = (x0 + x1) / 2
  return `C${n(mid)} ${n(y0)} ${n(mid)} ${n(y1)} ${n(x1)} ${n(y1)}`
}

/**
 * The ribbons for the change segments that reach into a strip `height` px tall and `width` px
 * wide, with the left side scrolled to `leftTop` and the right to `rightTop` (fractional rows).
 * A 1 px edge sits half a pixel inside its block so it lands on whole pixels; an insertion
 * point's edges sit where its 1 px line does, on the row boundary's lower pixel.
 */
export function ribbonGeometry({
  segments,
  leftTop,
  rightTop,
  rowHeight,
  width,
  height,
  currentChange = null,
}: {
  segments: readonly RibbonSegment[]
  /** The current change's number, whose ribbon is marked `current`. */
  currentChange?: number | null
  leftTop: number
  rightTop: number
  rowHeight: number
  width: number
  height: number
}): Ribbon[] {
  const ribbons: Ribbon[] = []
  for (const segment of ribbonBlocks(segments)) {
    if (!isRibbonKind(segment.kind) || segment.change === null) continue
    const lt = (segment.left.start - leftTop) * rowHeight
    const lb = (segment.left.end - leftTop) * rowHeight
    const rt = (segment.right.start - rightTop) * rowHeight
    const rb = (segment.right.end - rightTop) * rowHeight
    if (Math.max(lb, rb) < 0 || Math.min(lt, rt) > height) continue
    const [lTop, lBottom] = edgeYs(lt, lb)
    const [rTop, rBottom] = edgeYs(rt, rb)
    ribbons.push({
      kind: segment.kind,
      change: segment.change,
      fill: `M0 ${n(lt)} ${curve(0, lt, width, rt)} L${n(width)} ${n(rb)} ${curve(width, rb, 0, lb)} Z`,
      edges: `M0 ${n(lTop)} ${curve(0, lTop, width, rTop)} M0 ${n(lBottom)} ${curve(0, lBottom, width, rBottom)}`,
      current: segment.change === currentChange,
    })
  }
  return ribbons
}

/** Where a block's top and bottom 1 px edges are centered. */
function edgeYs(top: number, bottom: number): [number, number] {
  if (bottom <= top) return [top + 0.5, top + 0.5]
  return [top + 0.5, bottom - 0.5]
}
