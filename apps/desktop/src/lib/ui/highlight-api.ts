interface HighlightRegistry {
  set: (name: string, highlight: unknown) => void
  delete: (name: string) => void
}

type HighlightConstructor = new (...ranges: Range[]) => unknown

/** The CSS Custom Highlight API, which paints ranges without touching the text nodes; `null` where the engine has none. */
export function highlightApi(): { registry: HighlightRegistry; Highlight: HighlightConstructor } | null {
  const registry = (globalThis.CSS as { highlights?: HighlightRegistry } | undefined)?.highlights
  const Highlight = (globalThis as { Highlight?: HighlightConstructor }).Highlight
  if (!registry || !Highlight) return null
  return { registry, Highlight }
}
