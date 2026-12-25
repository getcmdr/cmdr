import { readFileSync } from 'node:fs'
import { test, expect, type Page } from '@playwright/test'
import { readSettingLink, triesAppByItself, type SettingLinks } from '../src/lib/setting-links'
import { emulateVisitor, visitors } from './visitor'

// The `/go/settings/` page: first the pure rules in `src/lib/setting-links.ts` (no page), then the built page.
// `e2e/serve.json` gives this server the fallback nginx has, so any path below `/go/settings/` reaches the page.

const links: SettingLinks = {
  'Indexing > Drive indexing': { 'indexing.askForEachDrive': 'Ask for each drive' },
  Viewer: { 'files.useTrash': { label: 'Use the trash', windows: 'Use the Recycle Bin' } },
}
const known = {
  kind: 'known',
  appLink: 'cmdr://settings/indexing.askForEachDrive',
  section: 'Indexing > Drive indexing',
  label: 'Ask for each drive',
}

test.describe('setting links: reading the address', () => {
  test('the last segment alone decides, whatever the decoration says', () => {
    for (const path of [
      '/go/settings/indexing.askForEachDrive',
      '/go/settings/indexing.askForEachDrive/',
      '/go/settings/indexing/drive-indexing/indexing.askForEachDrive',
      '/go/settings/a/stale/viewer.wordWrap/%3Cb%3E/indexing.askForEachDrive',
    ]) {
      expect(readSettingLink(path, links, null), path).toEqual(known)
    }
  })

  test('no segment means Settings itself', () => {
    for (const path of ['/go/settings', '/go/settings/', '/go/settings//']) {
      expect(readSettingLink(path, links, null), path).toEqual({ kind: 'settings', appLink: 'cmdr://settings' })
    }
  })

  test('an ID it doesn’t know still goes to the app, which may know it', () => {
    for (const id of ['some.newSetting', 'constructor', '__proto__']) {
      expect(readSettingLink(`/go/settings/${id}`, links, null), id).toEqual({
        kind: 'unknown',
        appLink: `cmdr://settings/${id}`,
      })
    }
  })

  test('a malformed ID never reaches the app link', () => {
    for (const id of ['%3Cimg%20src=x%3E', 'a b', 'a%2Fb', 'javascript:alert(1)', 'a@b', 'ä', 'x'.repeat(129)]) {
      expect(readSettingLink(`/go/settings/${id}`, links, null), id).toEqual({
        kind: 'unknown',
        appLink: 'cmdr://settings',
      })
    }
  })

  test('names a setting the way the visitor’s OS does', () => {
    const label = (os: 'macos' | 'windows' | 'linux' | null) => {
      const link = readSettingLink('/go/settings/files.useTrash', links, os)
      return link.kind === 'known' ? link.label : null
    }
    expect(label('windows')).toBe('Use the Recycle Bin')
    expect(label('macos')).toBe('Use the trash')
    expect(label('linux')).toBe('Use the trash')
    expect(label(null)).toBe('Use the trash')
  })
})

test('setting links: Safari waits for a click, since it alerts when no app claims the link', () => {
  const mac = 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)'
  const safari = `${mac} AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.5 Safari/605.1.15`
  const chrome = `${mac} AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36`
  const firefox = 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10.15; rv:140.0) Gecko/20100101 Firefox/140.0'
  expect(triesAppByItself({ userAgent: safari })).toBe(false)
  expect(triesAppByItself({ userAgent: chrome })).toBe(true)
  expect(triesAppByItself({ userAgent: firefox })).toBe(true)
  expect(triesAppByItself({ userAgent: 'Mozilla/5.0 (iPhone; CPU iPhone OS 18_5 like Mac OS X)' })).toBe(false)
})

/** The `cmdr://` addresses the page itself navigates to, from now on. */
async function appLaunches(page: Page): Promise<string[]> {
  const launches: string[] = []
  const cdp = await page.context().newCDPSession(page)
  await cdp.send('Page.enable')
  cdp.on('Page.frameRequestedNavigation', ({ url }) => {
    if (url.startsWith('cmdr:')) launches.push(url)
  })
  return launches
}

const place = (page: Page) => page.locator('[data-setting-place]')
const openButton = (page: Page) => page.getByRole('link', { name: 'Open in Cmdr' })
const unknownNote = (page: Page) => page.locator('[data-setting-unknown]')

test.describe('setting links: the page', () => {
  test('names the setting, offers the app link, and tries it once', async ({ page }) => {
    await emulateVisitor(page, visitors.macArm)
    const launches = await appLaunches(page)
    await page.goto('/go/settings/indexing/drive-indexing/indexing.askForEachDrive')
    await expect(place(page)).toHaveText('Settings > Indexing > Drive indexing > Ask for each drive')
    await expect(openButton(page)).toHaveAttribute('href', 'cmdr://settings/indexing.askForEachDrive')
    await expect(unknownNote(page)).toBeHidden()
    await expect.poll(() => launches).toEqual(['cmdr://settings/indexing.askForEachDrive'])
    await expect(page.locator('main [data-download-link]')).toBeVisible()
    await expect(page.locator('meta[name="robots"]')).toHaveAttribute('content', /noindex/)
  })

  test('works on the bare address', async ({ page }) => {
    await page.goto('/go/settings')
    await expect(place(page)).toHaveText('Settings')
    await expect(openButton(page)).toHaveAttribute('href', 'cmdr://settings')
    await expect(unknownNote(page)).toBeHidden()
  })

  test('says so when it doesn’t know the setting, and shows nothing from the address', async ({ page }) => {
    await page.goto('/go/settings/call-this-number/%3Cb%3Eyour-mac-is-infected%3C%2Fb%3E')
    await expect(unknownNote(page)).toBeVisible()
    await expect(openButton(page)).toHaveAttribute('href', 'cmdr://settings')
    await page.goto('/go/settings/call-this-number/your-mac-is-infected')
    await expect(unknownNote(page)).toBeVisible()
    await expect(page.locator('body')).not.toContainText(/infected|call-this-number/)
  })

  test('doesn’t try the app on a phone, and says where the link works', async ({ page }) => {
    await emulateVisitor(page, visitors.android)
    const launches = await appLaunches(page)
    await page.goto('/go/settings/indexing.askForEachDrive')
    await expect(page.locator('[data-setting-other-device]')).toBeVisible()
    await expect(page.locator('main')).toHaveAttribute('data-app-link-handled', '')
    expect(launches).toEqual([])
  })

  test('going back to the page doesn’t open the app again', async ({ page }) => {
    await emulateVisitor(page, visitors.macArm)
    const launches = await appLaunches(page)
    await page.goto('/go/settings/indexing.askForEachDrive')
    await expect.poll(() => launches.length).toBe(1)
    await page.locator('main').getByRole('link', { name: 'See what Cmdr does' }).click()
    await expect(page).toHaveURL(/\/features/)
    await page.goBack()
    await expect(place(page)).toHaveText('Settings > Indexing > Drive indexing > Ask for each drive')
    await expect(page.locator('main')).toHaveAttribute('data-app-link-handled', '')
    expect(launches).toHaveLength(1)
  })

  test('every setting the generated file names is one the page can link', () => {
    const file = new URL('../src/lib/setting-links.generated.json', import.meta.url)
    const real = JSON.parse(readFileSync(file, 'utf8')) as SettingLinks
    const ids = Object.values(real).flatMap((settings) => Object.keys(settings))
    expect(ids.length).toBeGreaterThan(100)
    for (const id of ids) expect(readSettingLink(`/go/settings/${id}`, real, null).kind, id).toBe('known')
  })
})

test.describe('setting links: with JavaScript off', () => {
  test.use({ javaScriptEnabled: false })

  test('still opens Settings and says how to find the setting', async ({ page }) => {
    await page.goto('/go/settings/indexing/drive-indexing/indexing.askForEachDrive')
    await expect(place(page)).toHaveText('Settings')
    await expect(page.locator('main noscript p')).toBeVisible()
    await expect(openButton(page)).toHaveAttribute('href', 'cmdr://settings')
    await expect(unknownNote(page)).toBeHidden()
    await expect(page.locator('main [data-download-link]')).toBeVisible()
  })
})
