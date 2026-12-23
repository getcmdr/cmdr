import { readFileSync } from 'fs'
import { fileURLToPath } from 'url'
import { dirname, join } from 'path'

const __filename = fileURLToPath(import.meta.url)
const __dirname = dirname(__filename)

// Use absolute paths to avoid issues when IDE runs stylelint from different directories
const appCss = join(__dirname, 'src/app.css')

// The `--theme-*` inputs the theme module writes inline, from the one key file cmdr-theme
// generates, so `app-theme.css` can read them and nothing can read a name that isn't one.
const themeInputs = JSON.parse(readFileSync(join(__dirname, 'src/lib/theme/theme-keys.generated.json'), 'utf8'))
  .keys.filter((key) => key.type === 'color')
  .map((key) => [key.input, 'transparent'])

export default {
  extends: ['stylelint-config-standard'],
  plugins: ['stylelint-value-no-unknown-custom-properties', 'stylelint-declaration-block-no-ignored-properties'],
  // Shrink-wrap for disable comments: a `stylelint-disable` that no longer
  // suppresses anything is an error, so stale opt-outs can't linger.
  reportNeedlessDisables: true,
  overrides: [
    // Only `.svelte` needs `postcss-html` (to reach its `<style>` blocks). Set
    // for every file, it parses a plain `.css` as HTML, finds no `<style>`, and
    // checks nothing (#1056). The `stylelint` check probes for this regression.
    { files: ['**/*.svelte'], customSyntax: 'postcss-html' },
    {
      // The token files, where every color is defined. `app-menu.css`, `app-window-material.css`, and the `app-controls*.css`
      // files copy WinUI's ARGB values byte for byte, so they write hex like `app.css` does.
      files: ['**/app.css', '**/app-menu.css', '**/app-controls*.css', '**/app-window-material.css'],
      rules: {
        'color-no-hex': null,
        'function-disallowed-list': null,
      },
    },
    {
      // The theme layer: every token there is `var(--theme-<input>, <formula>)`, so the
      // fallback ban doesn't apply, and it alone reads the `--theme-*` inputs.
      files: ['**/app-theme.css'],
      rules: {
        'declaration-property-value-disallowed-list': null,
        'custom-property-pattern': '^(color|theme|glass)-.+',
        'csstools/value-no-unknown-custom-properties': [
          true,
          { importFrom: [appCss, { customProperties: Object.fromEntries(themeInputs) }] },
        ],
      },
    },
  ],
  rules: {
    'color-no-hex': true,
    'function-disallowed-list': ['rgba', 'rgb', 'hsl', 'hsla'],
    'csstools/value-no-unknown-custom-properties': [
      true,
      {
        importFrom: [appCss],
      },
    ],
    // Forbid var() with fallback values - all colors should be in app.css
    'declaration-property-value-disallowed-list': {
      '/.*/': ['/var\\(--[\\w-]+\\s*,/'],
      // Ban only raw px values that ALREADY have a design token, i.e. "if a token
      // exists for this exact value, use it." Sub-grid nudges (1px borders, -1px
      // overlaps) and token-less display sizes have no token and stay raw without
      // a disable. Keep these value lists in sync with the --spacing-* /
      // --font-size-* / --radius-* scales in `app.css`.
      '/^(padding|margin|gap|row-gap|column-gap)(-\\w+)?$/': ['/\\b(2|4|8|12|16|24|32)px\\b/'], // --spacing-*
      'font-size': ['/\\b(10|12|14|16|20)px\\b/'], // --font-size-*
      'border-radius': ['/\\b(2|4|6|8|20|29)px\\b/'], // --radius-*
      'z-index': ['/^\\d{2,}/'],
      // Leading is a property of the type style, not a per-component decision:
      // use a --font-line-height-* token (see `docs/design-system.md` § Leading).
      // A raw `0` stays legal, it collapses a box rather than setting a rhythm.
      'line-height': ['/^(?!0$)[\\d.]+$/'],
      'font-family': ['/^(?!var\\(|inherit|unset|initial)/'],
      cursor: ['pointer'],
      // --color-accent has insufficient contrast as text on light backgrounds.
      // Use --color-accent-text for foreground text (auto-darkened for a11y).
      color: ['/var\\(--color-accent\\)/'],
    },
    // Container queries need Safari 16; Cmdr's WebKit floor is Safari 15 (see
    // `build.target` in `vite.config.js`). Old WebKit drops an `@container`
    // block whole and in silence, so the styling inside it just never applies
    // and nothing says so. Measure instead: `useInlineSize` in
    // `src/lib/utils/inline-size-action.ts` reports the same content box a size
    // query reads, so a threshold ports over unchanged.
    'at-rule-disallowed-list': ['container'],
    'property-disallowed-list': ['container', 'container-type', 'container-name'],
    'declaration-no-important': true,
    'declaration-property-value-allowed-list': {
      'font-weight': [
        'var(--font-weight-regular)',
        'var(--font-weight-medium)',
        'var(--font-weight-semibold)',
        // The file pane rows' weight: regular unless a custom theme sets `pane-font-weight`.
        'var(--font-weight-pane)',
        'inherit',
      ],
      opacity: ['/^(0|0\\.3|0\\.4|0\\.5|0\\.6|0\\.7|0\\.8|1|inherit)$/'],
    },
    // `pane-` holds the pane-tint mix shares (`--pane-tint-*-pct`): percentages, so no other namespace fits.
    // `tier-` holds the App color tiers' readable floors (`--tier-floor*`), percentages too.
    'custom-property-pattern': '^(color|spacing|font|radius|shadow|transition|z|sheet|titlebar|glass|pane|tier)-.+',
    // `@import './x.css'`, the plain string form; the standard config wants `url()`.
    'import-notation': 'string',
    'declaration-block-no-duplicate-custom-properties': true,
    'selector-class-pattern': null,
    'no-descending-specificity': null,
    'color-hex-length': null,
    'color-function-notation': null,
    'alpha-value-notation': null,
    'value-keyword-case': null,
    'property-no-vendor-prefix': null,
    'selector-pseudo-element-colon-notation': null,
    'font-family-no-duplicate-names': null,
    'declaration-property-value-keyword-no-deprecated': null,
    'declaration-block-no-redundant-longhand-properties': null,
    'plugin/declaration-block-no-ignored-properties': true,
    'comment-empty-line-before': null,
    'color-function-alias-notation': null,
    'keyframes-name-pattern': null,
    'rule-empty-line-before': null,
    'comment-whitespace-inside': null,
    'selector-pseudo-class-no-unknown': [
      true,
      {
        ignorePseudoClasses: ['global'],
      },
    ],
    'shorthand-property-no-redundant-values': null,
  },
  ignoreFiles: ['dist/**', 'build/**', '.svelte-kit/**', 'node_modules/**', 'src-tauri/target/**'],
}
