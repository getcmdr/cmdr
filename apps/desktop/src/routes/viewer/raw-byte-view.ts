/** The two fixed-width views over the file's original bytes. */
export type RawViewMode = 'binary' | 'hex'

/** A byte range to read: `count` bytes from `offset`. */
export interface ByteRange {
  offset: number
  count: number
}

/** What a `bind:this` on a `RawByteView` can call (a `.ts` type, since the typed lint can't resolve one from a `.svelte` module). */
export interface RawByteViewAPI {
  /** A programmatic jump: puts the row holding `offset` on top, without calling `onOffsetChange`. */
  scrollToOffset: (offset: number) => void
}

export const RAW_ROW_HEIGHT = 20
export const MAX_RAW_SCROLL_HEIGHT = 8_000_000

export function bytesPerRawRow(mode: RawViewMode): number {
  return mode === 'hex' ? 16 : 64
}

export function rawRowCount(totalBytes: number, mode: RawViewMode): number {
  return Math.ceil(totalBytes / bytesPerRawRow(mode))
}

/** One byte remains one display character, even when it is a newline or invalid UTF-8. */
export function byteCharacters(bytes: readonly number[]): string {
  return bytes
    .map((byte) =>
      (byte >= 0x20 && byte <= 0x7e) || (byte >= 0xa1 && byte !== 0xad) ? String.fromCharCode(byte) : '·',
    )
    .join('')
}

export interface RawRow {
  offset: string
  hex: string
  characters: string
  /** Per-byte cells with the peer comparison; set only when the chunk carries `peer` bytes. */
  cells?: RawCell[]
}

/** One byte of a row, marked when the peer file holds a different byte at the same offset. */
export interface RawCell {
  hex: string
  character: string
  differs: boolean
}

/**
 * The row's bytes as per-byte cells, each flagged when `peer` differs at that position.
 * A byte the peer has no counterpart for (it ended sooner) counts as different.
 */
export function formatRawRowCells(bytes: readonly number[], peer: readonly number[]): RawCell[] {
  return bytes.map((byte, i) => ({
    hex: byte.toString(16).toUpperCase().padStart(2, '0'),
    character: byteCharacters([byte]),
    differs: peer[i] !== byte,
  }))
}

export function formatRawRow(
  bytes: readonly number[],
  byteOffset: number,
  totalBytes: number,
  mode: RawViewMode,
): RawRow {
  const width = Math.max(8, Math.ceil(Math.log2(Math.max(1, totalBytes)) / 4))
  return {
    offset: byteOffset.toString(16).toUpperCase().padStart(width, '0'),
    hex:
      mode === 'hex'
        ? bytes
            .map((byte) => byte.toString(16).toUpperCase().padStart(2, '0'))
            .join(' ')
            .padEnd(47, ' ')
        : '',
    characters: byteCharacters(bytes),
  }
}

/** A fetched window of original bytes, starting at a whole row. */
export interface RawChunk {
  startRow: number
  bytes: number[]
  /** The other file's bytes over the same range, when comparing. */
  peer?: number[]
}

/** The rows `chunk` covers, each labeled with its own byte offset. */
export function rawChunkRows({
  chunk,
  mode,
  totalBytes,
}: {
  chunk: RawChunk
  mode: RawViewMode
  totalBytes: number
}): RawRow[] {
  const perRow = bytesPerRawRow(mode)
  const rows: RawRow[] = []
  for (let start = 0; start < chunk.bytes.length; start += perRow) {
    const offset = (chunk.startRow + start / perRow) * perRow
    const bytes = chunk.bytes.slice(start, start + perRow)
    const row = formatRawRow(bytes, offset, totalBytes, mode)
    if (chunk.peer) row.cells = formatRawRowCells(bytes, chunk.peer.slice(start, start + perRow))
    rows.push(row)
  }
  return rows
}

/**
 * Past `MAX_RAW_SCROLL_HEIGHT` one scrollbar pixel spans many rows, so the view steps
 * the top row itself for wheel and keys, and the scrollbar only serves big jumps.
 */
export function isRawScrollScaled(totalRows: number, rowHeight: number = RAW_ROW_HEIGHT): boolean {
  return totalRows * rowHeight > MAX_RAW_SCROLL_HEIGHT
}

/** Whole rows a wheel event moves; the sub-row pixel remainder carries to the next event. */
export function wheelRowStep({
  deltaY,
  deltaMode,
  viewportRows,
  carry,
  rowHeight = RAW_ROW_HEIGHT,
}: {
  deltaY: number
  deltaMode: number
  viewportRows: number
  carry: number
  /** The row's pixel height; the raw views' own by default. */
  rowHeight?: number
}): { rows: number; carry: number } {
  if (deltaMode === WheelEvent.DOM_DELTA_LINE) return { rows: Math.trunc(deltaY), carry: 0 }
  if (deltaMode === WheelEvent.DOM_DELTA_PAGE) return { rows: Math.trunc(deltaY * viewportRows), carry: 0 }
  const pixels = carry + deltaY
  const rows = Math.trunc(pixels / rowHeight)
  return { rows, carry: pixels - rows * rowHeight }
}

export function clampRawTopRow(row: number, viewportRows: number, totalRows: number): number {
  return Math.max(0, Math.min(row, totalRows - viewportRows))
}

/** The top row after a navigation key, or `null` when the key doesn't navigate. */
export function rawKeyTopRow({
  key,
  topRow,
  viewportRows,
  totalRows,
}: {
  key: string
  topRow: number
  viewportRows: number
  totalRows: number
}): number | null {
  const page = Math.max(1, viewportRows - 1)
  const next: Record<string, number> = {
    ArrowDown: topRow + 1,
    ArrowUp: topRow - 1,
    PageDown: topRow + page,
    PageUp: topRow - page,
    Home: 0,
    End: totalRows,
  }
  return key in next ? clampRawTopRow(next[key], viewportRows, totalRows) : null
}

/** Maps the bounded DOM scrollbar onto an arbitrarily large row range. */
export function firstRawRow(
  scrollTop: number,
  viewportHeight: number,
  totalRows: number,
  rowHeight: number = RAW_ROW_HEIGHT,
): number {
  if (totalRows === 0) return 0
  const naturalHeight = totalRows * rowHeight
  const scrollHeight = Math.min(naturalHeight, MAX_RAW_SCROLL_HEIGHT)
  const maxScroll = Math.max(0, scrollHeight - viewportHeight)
  const maxFirst = Math.max(0, totalRows - Math.ceil(viewportHeight / rowHeight))
  if (naturalHeight <= MAX_RAW_SCROLL_HEIGHT) return Math.min(maxFirst, Math.floor(scrollTop / rowHeight))
  return maxScroll === 0 ? 0 : Math.min(maxFirst, Math.floor((scrollTop / maxScroll) * maxFirst))
}

export function scrollTopForRawRow(
  row: number,
  viewportHeight: number,
  totalRows: number,
  rowHeight: number = RAW_ROW_HEIGHT,
): number {
  const naturalHeight = totalRows * rowHeight
  const scrollHeight = Math.min(naturalHeight, MAX_RAW_SCROLL_HEIGHT)
  const maxScroll = Math.max(0, scrollHeight - viewportHeight)
  const maxFirst = Math.max(0, totalRows - Math.ceil(viewportHeight / rowHeight))
  if (naturalHeight <= MAX_RAW_SCROLL_HEIGHT) return Math.min(maxScroll, row * rowHeight)
  return maxFirst === 0 ? 0 : (Math.min(row, maxFirst) / maxFirst) * maxScroll
}
