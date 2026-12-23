/** Catalog text without its tags, for a surface that renders none: an agent's answer, a notice. */
export function plainText(html: string): string {
  return new DOMParser().parseFromString(html, 'text/html').body.textContent
}
