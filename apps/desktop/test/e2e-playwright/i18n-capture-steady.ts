/**
 * Keeps the machine and the moment out of a containerized capture's pictures, so two runs write the
 * same bytes: what no container flag can hide (the host disk's size) and what moves on its own (a
 * caret, a spinner, a clock). Every function does nothing in a macOS run (`capturePlatform`).
 */

import type { TauriPage } from '@srsholmes/tauri-playwright'
import { capturePlatform } from './i18n-capture-config.js'
import { stubIpcAnswer } from './i18n-capture-ipc-stub.js'
import { waitBudget } from './wait-budget.js'

const GB = 1_000_000_000
/** The disk every volume claims to be on. */
const STEADY_SPACE = { kind: 'bounded', totalBytes: 512 * GB, availableBytes: 303 * GB, usedBytes: 209 * GB }

/**
 * Makes every volume answer with one disk size, for the life of this launch. Call once per launch.
 *
 * The backend also PUSHES the real size: as a pane starts to watch its disk, and as it changes. So a
 * new watch is answered without starting, and no change is ever big enough to send. The one push
 * that can still come is from a watch the panes asked for as they opened: `holdStill` overwrites it
 * before each shot, and `showsHostDisk` catches it landing in between.
 */
export async function steadyDiskSpace(main: TauriPage): Promise<void> {
  if (capturePlatform === '') return
  await stubIpcAnswer(main, 'get_volume_space', { ok: { data: STEADY_SPACE, timedOut: false } })
  await stubIpcAnswer(main, 'watch_volume_space', { ok: { key: 'root', root: '/' } })
  await main.evaluate(`window.__TAURI_INTERNALS__.invoke('set_disk_space_threshold', { mb: 1000000000 })`)
  await main.waitForSelector('.file-entry', waitBudget(15000))
}

/**
 * Right before a shot: restates the steady disk size to the panes, hides the text caret, and parks
 * every endless animation (a spinner) on its first frame. The caller settles the paint after.
 */
export async function holdStill(page: TauriPage): Promise<void> {
  if (capturePlatform === '') return
  await page.evaluate(`(async function() {
    if (!window.__captureCaretHidden) {
      var sheet = new CSSStyleSheet();
      sheet.replaceSync('* { caret-color: transparent !important; }');
      document.adoptedStyleSheets = document.adoptedStyleSheets.concat(sheet);
      window.__captureCaretHidden = true;
    }
    document.getAnimations().forEach(function(animation) {
      if (animation.effect.getTiming().iterations !== Infinity) return;
      animation.pause();
      animation.currentTime = 0;
    });
    // The panes are the main window's, and a viewer may not emit.
    if (window.__TAURI_INTERNALS__.metadata.currentWindow.label !== 'main') return;
    await window.__TAURI_INTERNALS__.invoke('plugin:event|emit', {
      event: 'volume-space-changed',
      payload: ${JSON.stringify({ key: 'root', space: STEADY_SPACE })}
    });
  })()`)
}

/**
 * Whether a pane shows another disk size than the steady one, asked after a shot: then the host's
 * landed in between, and the frame has to go.
 */
export async function showsHostDisk(page: TauriPage): Promise<boolean> {
  if (capturePlatform === '') return false
  return page.evaluate<boolean>(
    `Array.from(document.querySelectorAll('.disk-space-text')).some(function(el) { return !el.textContent.includes('512 GB'); })`,
  )
}

/**
 * Stops a window's clock, so a time estimate that counts from "now" reads the same on every run. For
 * a window the capture opened itself: the next one starts afresh.
 */
export async function stopClock(page: TauriPage): Promise<void> {
  if (capturePlatform === '') return
  await page.evaluate(`(function() {
    var now = Date.now();
    Date.now = function() { return now; };
  })()`)
}
