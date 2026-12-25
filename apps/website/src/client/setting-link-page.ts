// The browser half of `src/pages/go/settings.astro`: names the setting in the address, points the button
// at the app link, and tries that link once. Whether the app opened is something no browser tells a page,
// so nothing here says it did or didn't.

import { detectVisitorOs } from '../lib/download-platforms'
import { readSettingLink, triesAppByItself, type SettingLink } from '../lib/setting-links'
import settingLinks from '../lib/setting-links.generated.json'

/** Back and Forward show the page again, but the visitor didn't ask for the app a second time. */
let arrivedByHistory = performance
  .getEntriesByType('navigation')
  .some((entry) => (entry as PerformanceNavigationTiming).type === 'back_forward')

function currentLink(): SettingLink {
  return readSettingLink(window.location.pathname, settingLinks, detectVisitorOs(navigator))
}

function fillPage(): void {
  const page = document.querySelector<HTMLElement>('[data-setting-link-page]')
  if (!page) return
  const link = currentLink()
  page.querySelector('[data-setting-open]')?.setAttribute('href', link.appLink)
  if (link.kind === 'known') {
    const label = document.createElement('strong')
    label.textContent = link.label
    page.querySelector('[data-setting-place]')?.replaceChildren(`Settings > ${link.section} > `, label)
  }
  page.querySelector('[data-setting-unknown]')?.toggleAttribute('hidden', link.kind !== 'unknown')
  page.querySelector('[data-setting-other-device]')?.toggleAttribute('hidden', detectVisitorOs(navigator) !== null)
}

function tryApp(): void {
  const page = document.querySelector<HTMLElement>('[data-setting-link-page]')
  if (!page) return
  if (!arrivedByHistory && triesAppByItself(navigator)) window.location.href = currentLink().appLink
  // For the E2E: past this point, the page has made its one try or decided against it.
  page.dataset.appLinkHandled = ''
}

// The names go in right away; the app link waits for `astro:page-load` (the window's load event on a full
// load), so it can't cut short what's still loading.
fillPage()
document.addEventListener('astro:after-swap', fillPage)
document.addEventListener('astro:page-load', tryApp)
document.addEventListener('astro:before-preparation', (event) => {
  arrivedByHistory = event.navigationType === 'traverse'
})
