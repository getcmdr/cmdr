import { expect, it } from 'vitest'
import { flushSync, mount, unmount } from 'svelte'
import { expectNoA11yViolations } from '#lib/test-a11y.js'
import { FOUR, keptRow, leftItem, leftList, tally } from '../partly-done/test-left-behind'
import QueueRowLeftBehind from './QueueRowLeftBehind.svelte'

const target = document.createElement('div')
document.body.appendChild(target)

it('says how many stayed, why, and why a Retry didn’t start', async () => {
  const instance = mount(QueueRowLeftBehind, {
    target,
    props: { snapshot: keptRow(), refusal: 'Backup isn’t connected' },
  })
  flushSync()
  expect(target.textContent).toContain('4 files couldn’t be copied.')
  expect(target.querySelector('[role="alert"]')?.textContent).toBe('Backup isn’t connected')
  await expectNoA11yViolations(target)
  await unmount(instance)
})

it('counts the reasons when there are several, and says nothing of a list with no files', async () => {
  const two = leftList([leftItem('/a'), leftItem('/b', 'inUse')])
  let instance = mount(QueueRowLeftBehind, {
    target,
    props: { snapshot: keptRow({ notTransferred: two }), refusal: null },
  })
  flushSync()
  expect(target.textContent).toContain('2 different reasons.')
  await unmount(instance)
  const none = { ...FOUR, files: 0, items: [], reasons: [], tally: tally() }
  instance = mount(QueueRowLeftBehind, {
    target,
    props: { snapshot: keptRow({ notTransferred: none }), refusal: null },
  })
  flushSync()
  expect(target.textContent.trim()).toBe('')
  await unmount(instance)
})
