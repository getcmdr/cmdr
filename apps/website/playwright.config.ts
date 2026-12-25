import { defineConfig, devices } from '@playwright/test'

// One port per run, so two worktrees running the suites at once never share one. The
// `website-e2e` and `website-demo-e2e` checks pass a free port they probed in 10000–29999
// (`scripts/check/checks/website-e2e.go`); a direct `playwright test` picks one in the same range.
// Set on `process.env` so the workers, which re-read this file, inherit the same port.
const port = (process.env.CMDR_WEBSITE_E2E_PORT ??= String(10000 + Math.floor(Math.random() * 20000)))
const baseURL = `http://127.0.0.1:${port}`

export default defineConfig({
  testDir: './e2e',
  // VISUAL_FULL=1 (see e2e/visual.spec.ts) captures throwaway full-page shots for diffing an Astro
  // major upgrade. They go to their own gitignored directory rather than a `full/` subpath in the
  // snapshot name: Playwright flattens a `/` in the name into a `-`, so `full/home.png` would land
  // beside the committed baselines as `full-home-...png` and get committed with them.
  ...(process.env.VISUAL_FULL
    ? { snapshotPathTemplate: '{testDir}/visual-full-snapshots/{arg}{-projectName}{-snapshotSuffix}{ext}' }
    : {}),
  fullyParallel: true,
  forbidOnly: !!process.env.CI,
  retries: process.env.CI ? 2 : 0,
  workers: process.env.CI ? 1 : undefined,
  reporter: process.env.CI ? 'github' : 'html',
  use: {
    baseURL,
    trace: 'on-first-retry',
  },
  // Two suites (the `website-e2e` and `website-demo-e2e` checks each pick theirs): `chromium` is
  // every spec but the full browser demo suite, so it passes against an older released demo; `demo`,
  // `demo-mac`, and `demo-linux` are that suite plus its smoke, for a demo built from the same
  // sources. The demo answers for the visitor's own OS, read off the user agent, so its keys, copy,
  // and window chrome differ per visitor: `demo` is a Windows visitor (Desktop Chrome's user agent),
  // `demo-mac` a Mac one, `demo-linux` a Linux one. Running with no `--project` runs all four, the
  // smoke four times. `e2e/demo-support.ts` says where each runs.
  projects: [
    {
      name: 'chromium',
      testIgnore: '**/demo.spec.ts',
      use: { ...devices['Desktop Chrome'] },
    },
    {
      name: 'demo',
      testMatch: ['**/demo-smoke.spec.ts', '**/demo.spec.ts'],
      use: { ...devices['Desktop Chrome'] },
    },
    {
      name: 'demo-mac',
      testMatch: ['**/demo-smoke.spec.ts', '**/demo.spec.ts'],
      use: {
        ...devices['Desktop Chrome'],
        userAgent: devices['Desktop Chrome'].userAgent.replace(/\([^)]*\)/, '(Macintosh; Intel Mac OS X 10_15_7)'),
      },
    },
    {
      name: 'demo-linux',
      testMatch: ['**/demo-smoke.spec.ts', '**/demo.spec.ts'],
      use: {
        ...devices['Desktop Chrome'],
        userAgent: devices['Desktop Chrome'].userAgent.replace(/\([^)]*\)/, '(X11; Linux x86_64)'),
      },
    },
  ],
  webServer: {
    // ❗ The bin shim, never `pnpm exec serve`: pnpm 11.27 starts an exec'd child in its own process
    // group, so Playwright's stop signal misses `serve`, which keeps the output pipe open and hangs
    // the run after the last test until CI's timeout (verified on pnpm 11.27.1, macOS and the CI
    // container, 2026-09-24). The shim `exec`s node, so `serve` stays the process Playwright started.
    // Bound to 127.0.0.1 only, never every interface.
    // `serve.json` holds the one fallback the site's pages rely on (nginx's `/go/settings/`); `serve` resolves its
    // path from `dist`.
    command: `./node_modules/.bin/serve dist -c ../e2e/serve.json -l tcp://127.0.0.1:${port}`,
    url: baseURL,
    // ❗ Never reuse a server already on the port: anything listening there (a stray `astro dev`, a
    // desktop E2E app) would get tested in place of `dist`, and the run fails on a dozen unrelated
    // assertions. With this off, a taken port stops the run at startup and names the port. `serve`
    // starts in under a second, so reuse saves nothing.
    reuseExistingServer: false,
    timeout: 120000,
  },
})
