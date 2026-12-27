/**
 * Bytes the demo makes for itself instead of downloading: small PDFs and a zip, for `demo-contents.ts`.
 * A document costs its text this way, not the 50 KB of an asset.
 */

/** ASCII only: a PDF's cross-reference table counts bytes, and the built-in Helvetica here has no other letters. */
const ascii = (text: string) => Uint8Array.from(text, (char) => char.charCodeAt(0))

/** A PDF literal string: its parentheses and backslashes escaped. */
const literal = (text: string) => `(${text.replace(/[\\()]/g, '\\$&')})`

/**
 * A one-page A4 PDF: a title over its lines, behind a gray diagonal FAKE. The stamp and the footer aren't options, so
 * no made-up invoice or ticket can leave here looking real, and nothing is compressed, so its bytes say FAKE too.
 */
export function fakePdf(title: string, lines: readonly string[]): Uint8Array {
  const page = [
    'q 0.9 g BT /F1 190 Tf 0.707 0.707 -0.707 0.707 150 300 Tm (FAKE) Tj ET Q',
    `BT /F1 26 Tf 72 740 Td ${literal(title)} Tj ET`,
    `BT /F1 12 Tf 20 TL 72 700 Td ${lines.map((line) => `${literal(line)} Tj T*`).join(' ')} ET`,
    'BT /F1 9 Tf 72 60 Td (FAKE: a sample document for the Cmdr demo. Everything on it is made up.) Tj ET',
  ].join('\n')
  const objects = [
    '<< /Type /Catalog /Pages 2 0 R >>',
    '<< /Type /Pages /Kids [3 0 R] /Count 1 >>',
    '<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>',
    '<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>',
    `<< /Length ${String(page.length)} >>\nstream\n${page}\nendstream`,
  ]
  let body = '%PDF-1.4\n'
  let offsets = ''
  objects.forEach((object, i) => {
    offsets += `${String(body.length).padStart(10, '0')} 00000 n \n`
    body += `${String(i + 1)} 0 obj\n${object}\nendobj\n`
  })
  const count = String(objects.length + 1)
  return ascii(
    `${body}xref\n0 ${count}\n0000000000 65535 f \n${offsets}` +
      `trailer\n<< /Size ${count} /Root 1 0 R >>\nstartxref\n${String(body.length)}\n%%EOF\n`,
  )
}

/** The zip format's checksum (CRC-32, the reflected 0xEDB88320 polynomial). */
function crc32(bytes: Uint8Array): number {
  let crc = 0xffffffff
  for (const byte of bytes) {
    crc ^= byte
    for (let bit = 0; bit < 8; bit++) crc = (crc >>> 1) ^ (crc & 1 ? 0xedb88320 : 0)
  }
  return (crc ^ 0xffffffff) >>> 0
}

/** Little-endian fields, each a `[value, byte count]`. */
const fields = (...pairs: [value: number, bytes: number][]) =>
  pairs.flatMap(([value, bytes]) => Array.from({ length: bytes }, (_, i) => (value >>> (8 * i)) & 0xff))

/** A real zip of text files, by name. Stored, not deflated: a deflater would weigh more than it saves here. */
export function storedZip(files: Readonly<Record<string, string>>): Uint8Array {
  const encoder = new TextEncoder()
  /** 1980-01-01, the zip format's own "no date". */
  const date = 0x21
  /** Names are UTF-8. */
  const flags = 0x0800
  const local: number[] = []
  const central: number[] = []
  for (const [name, text] of Object.entries(files)) {
    const nameBytes = encoder.encode(name)
    const bytes = encoder.encode(text)
    // Both headers share these: version, flags, method (0, stored), time, date, checksum, sizes, name and extra lengths.
    const shared = fields(
      [20, 2],
      [flags, 2],
      [0, 2],
      [0, 2],
      [date, 2],
      [crc32(bytes), 4],
      [bytes.length, 4],
      [bytes.length, 4],
      [nameBytes.length, 2],
      [0, 2],
    )
    central.push(
      ...fields([0x02014b50, 4], [20, 2]),
      ...shared,
      // Comment length, disk, internal and external attributes, then where the local header starts.
      ...fields([0, 2], [0, 2], [0, 2], [0, 4], [local.length, 4]),
      ...nameBytes,
    )
    local.push(...fields([0x04034b50, 4]), ...shared, ...nameBytes, ...bytes)
  }
  const count = Object.keys(files).length
  const end = fields(
    [0x06054b50, 4],
    [0, 2],
    [0, 2],
    [count, 2],
    [count, 2],
    [central.length, 4],
    [local.length, 4],
    [0, 2],
  )
  return Uint8Array.from([...local, ...central, ...end])
}
