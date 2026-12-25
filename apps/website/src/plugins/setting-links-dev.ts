/**
 * The dev server's half of the `/go/settings/` fallback: every path below it answers with
 * `src/pages/go/settings.astro`, as `nginx.conf` does in production and `e2e/serve.json` in the E2E.
 */

import type { AstroIntegration } from 'astro'

const PAGE = '/go/settings/'

export function settingLinksDevIntegration(): AstroIntegration {
  return {
    name: 'setting-links-dev',
    hooks: {
      'astro:server:setup': ({ server }) => {
        server.middlewares.use((req, _res, next) => {
          if (req.url?.startsWith(PAGE)) {
            const query = req.url.indexOf('?')
            req.url = query === -1 ? PAGE : PAGE + req.url.slice(query)
          }
          next()
        })
      },
    },
  }
}
