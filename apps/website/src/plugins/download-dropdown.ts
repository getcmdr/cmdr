/**
 * Rehype plugin: turn the inline marker `[download](cmdr:download)` in a blog post into the same
 * arch-aware download dropdown the site uses elsewhere (see DownloadButton.astro). The text styles
 * as a normal prose link with a download glyph to its right; clicking it opens a menu of every
 * offered OS's builds (only the Macs' Apple silicon / Intel / Universal while macOS is the one
 * offered, `src/lib/download-platforms.ts`). The global picker and dropdown-toggle scripts in
 * Layout.astro auto-wire any element carrying the `data-download-*` attributes, so no per-post JS is
 * needed; the shared look lives in src/styles/download-button.css.
 *
 * Why read latest.json directly instead of importing src/lib/release.ts: this plugin is loaded by
 * Astro's config loader, whose `import.meta.env` carries only the built-in `BASE_URL`/`MODE`/`DEV`/
 * `PROD`/`SSR` (no `PUBLIC_*` vars). release.ts derives its URLs from `PUBLIC_DOWNLOAD_BASE_URL`,
 * which is therefore always undefined here, so it can't be the source of truth in this context. The
 * links below are release.ts's no-download-base branch: direct links to the EU mirror
 * (`download.getcmdr.com`), so these carry no download telemetry. Filenames and sizes come from
 * `src/lib/release-downloads.ts`, which both share.
 *
 * Register this AFTER rehype-external-links in astro.config.ts: that way external-links never sees
 * the mirror option links we create, so it won't add `target="_blank"` (and the prose `↗` arrow) to
 * what are really download links.
 */

import { readFileSync } from 'node:fs'
import type { Root, Element, Text, ElementContent, Properties } from 'hast'
import {
  macChipMenuHint,
  offeredPlatforms,
  parsePublicDownloadOses,
  type DownloadOption,
} from '../lib/download-platforms'
import type { UpdateManifest } from '../lib/release-downloads'

const MARKER = 'cmdr:download'

// `latest.json` is written by our own release pipeline, so the shape is trusted rather than
// validated; the assertion marks that as a choice instead of an unchecked `any` assignment.
const latest = JSON.parse(readFileSync(new URL('../../public/latest.json', import.meta.url), 'utf-8')) as UpdateManifest
const version = latest.version

// The same gate as every other download button (`src/lib/download-platforms.ts`): the OSes the API
// server serves, read off its `wrangler.toml`, that the release carries. Links go to the EU mirror.
const publicOses = parsePublicDownloadOses(
  readFileSync(new URL('../../../api-server/wrangler.toml', import.meta.url), 'utf-8'),
)
const platforms = offeredPlatforms(latest, publicOses, (d) => `https://download.getcmdr.com/v${version}/${d.file}`)
const byOs = Object.fromEntries(
  platforms.map((p) => [p.os, { name: p.name, defaultArch: p.defaultArch, options: p.options }]),
)

/** Build a hast element node. */
function el(tagName: string, properties: Properties, children: ElementContent[] = []): Element {
  return { type: 'element', tagName, properties, children }
}

function text(value: string): Text {
  return { type: 'text', value }
}

/** Lucide `download` glyph (https://lucide.dev/icons/download), shared by the trigger and options. */
function downloadIcon(className: string): Element {
  return el(
    'svg',
    { className: [className], fill: 'none', stroke: 'currentColor', viewBox: '0 0 24 24', ariaHidden: 'true' },
    [
      el('path', {
        strokeLinecap: 'round',
        strokeLinejoin: 'round',
        strokeWidth: '2',
        d: 'M4 16v1a3 3 0 003 3h10a3 3 0 003-3v-1m-4-4l-4 4m0 0l-4-4m4 4V4',
      }),
    ],
  )
}

/** One file's row in the dropdown. */
function option(os: string, o: DownloadOption): Element {
  return el(
    'a',
    {
      href: o.url,
      role: 'menuitem',
      tabIndex: -1,
      'data-os': os,
      'data-arch': o.arch,
      'data-kind': o.kind,
      'data-umami-event': 'download',
      'data-umami-event-version': version,
      'data-umami-event-arch': o.arch,
      className: ['split-btn__option'],
    },
    [
      downloadIcon('split-btn__option-icon'),
      el('span', { className: ['split-btn__option-name'] }, [text(o.label)]),
      ...(o.size ? [el('span', { className: ['split-btn__option-size'] }, [text(o.size)])] : []),
    ],
  )
}

/** Every offered OS's rows, each under its OS's name once there's more than one. */
function options(): Element[] {
  const grouped = platforms.length > 1
  return platforms.flatMap((p) => [
    ...(grouped ? [el('span', { className: ['split-btn__group'], role: 'presentation' }, [text(p.name)])] : []),
    ...p.options.map((o) => option(p.os, o)),
  ])
}

/** The full inline trigger + dropdown, mirroring DownloadButton.astro's menu in a prose-safe (no
 * block elements inside the host `<p>`) shape: spans throughout, displayed via CSS. */
function buildDropdown(): Element {
  const wrapper = {
    className: ['split-btn', 'split-btn--inline'],
    'data-download-split-btn': '',
    'data-downloads': JSON.stringify(byOs),
  }
  return el('span', wrapper, [
    el(
      'button',
      {
        type: 'button',
        className: ['split-btn__inline-trigger'],
        'aria-haspopup': 'true',
        'aria-expanded': 'false',
        'data-download-chevron': '',
      },
      [
        el('span', { className: ['split-btn__inline-text'] }, [text('download')]),
        downloadIcon('split-btn__inline-icon'),
      ],
    ),
    el(
      'span',
      { className: ['split-btn__dropdown'], role: 'menu', hidden: true, 'data-download-dropdown': '' },
      // Shown only to a Mac whose chip is unknown (src/styles/download-button.css). No `aria-describedby` to it: a post
      // may hold several of these menus, and ids must be unique.
      [...options(), el('span', { className: ['split-btn__menu-hint'], role: 'none' }, [text(macChipMenuHint)])],
    ),
  ])
}

/** Replace every `<a href="cmdr:download">` in the tree with the dropdown. */
function replaceMarkers(node: Root | Element): void {
  const children = node.children as ElementContent[]
  for (let i = 0; i < children.length; i++) {
    const child = children[i]
    if (child.type === 'element' && child.tagName === 'a' && child.properties.href === MARKER) {
      children[i] = buildDropdown()
    } else if (child.type === 'element') {
      replaceMarkers(child)
    }
  }
}

export function rehypeDownloadDropdown(): (tree: Root) => void {
  return (tree: Root) => replaceMarkers(tree)
}
