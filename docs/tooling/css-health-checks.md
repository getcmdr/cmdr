# CSS health checks

We have two complementary tools for CSS quality:

1. **Stylelint** - Validates CSS syntax and catches undefined variables
2. **CSS unused checker** - Finds unused/undefined CSS classes and variables

## Stylelint

Checks for:

- Undefined CSS variables (typos, hallucinations)
- Variable naming pattern `--color-*`, `--spacing-*`, or `--font-*`
- CSS syntax errors
- General CSS best practices

Run: `pnpm stylelint:fix` or via `pnpm check`

### Config

Stylelint is configured in `.stylelintrc.mjs` with:

1. **`postcss-html` syntax** - Parses `<style>` blocks in `.svelte` files
2. **`stylelint-value-no-unknown-custom-properties` plugin** - Validates CSS variables
3. **Absolute path to `src/app.css`** - Uses `import.meta.url` for IDE compatibility

## CSS unused checker

A Go-based tool that detects:

- **Unused CSS variables** - Defined in `app.css` but never used with `var(--name)`
- **Unused CSS classes** - Defined in `<style>` but never used in templates
- **Undefined CSS classes** - Used in templates but no CSS definition exists

Run: `pnpm check css-unused` (or via `pnpm check --fast`)

### How it works

1. Scans `app.css`, other `.css` files, `.ts` files, and all `.svelte` files in `apps/desktop/src/` in-process inside
   the Go check runner
2. Extracts CSS class and variable definitions from stylesheets and `<style>` sections
3. Extracts class usages from templates (outside `<script>` and `<style>`)
4. Reports mismatches

### Allowlist

Some classes/variables are used dynamically and can't be detected statically. Add them to
`scripts/check/checks/desktop-svelte-css-unused-allowlist.go`:

```go
var cssUnusedAllowedClasses = map[string]bool{
    "size-bytes": true, // Applied dynamically via triad.tierClass
}

var cssUnusedAllowedVariables = map[string]bool{
    // Add variables here with a comment explaining why
}

var cssUnusedAllowedUndefinedClasses = map[string]bool{
    // Classes used for JS selection or third-party libs
}
```

### Limitations

- Only scans the desktop app (not website - it uses Tailwind)
- Doesn't detect class usages in TypeScript files (too many false positives)
- Dynamic class bindings like `class={someVar}` aren't detected (use allowlist)

### File structure

- `scripts/check/checks/desktop-svelte-css-unused.go`: in-process CSS/Svelte scanner, parser, and reporter
  (`desktop-svelte-css-unused` / `css-unused`)
- `scripts/check/checks/desktop-svelte-css-unused-allowlist.go`: allowlists for dynamic classes and custom properties
- `scripts/check/checks/desktop-svelte-btn-restyle.go`: companion in-process check (`desktop-svelte-btn-restyle` /
  `btn-restyle`) forbidding scoped `.btn-*` color/background overrides outside `Button.svelte`
