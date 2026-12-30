import { afterEach, describe, expect, it, vi } from 'vitest'
import { flushSync, mount, unmount } from 'svelte'
import { expectNoA11yViolations } from '#lib/test-a11y.js'
import LeftFilesTree from './LeftFilesTree.svelte'
import { leftFilesOf } from './left-files'
import { FOUR, leftItem, leftList } from './test-left-behind'

vi.mock('#lib/stores/volume-store.svelte.js', () => ({
  getVolumes: () => [{ id: 'test-phone:65537', name: 'Test phone', path: 'mtp://test-phone/65537' }],
}))

let instance: ReturnType<typeof mount> | undefined
const target = document.createElement('div')
document.body.appendChild(target)

function show(list = FOUR): HTMLElement {
  instance = mount(LeftFilesTree, { target, props: { left: leftFilesOf(list) } })
  flushSync()
  const tree = target.querySelector<HTMLElement>('[role="tree"]')
  if (!tree) throw new Error('no tree')
  return tree
}

afterEach(async () => {
  if (instance) await unmount(instance)
  instance = undefined
  target.innerHTML = ''
})

const rows = (): HTMLElement[] => [...target.querySelectorAll<HTMLElement>('[role="treeitem"]')]
const active = (tree: HTMLElement): HTMLElement | null =>
  target.querySelector(`#${CSS.escape(tree.getAttribute('aria-activedescendant') ?? 'none')}`)

function press(tree: HTMLElement, key: string): KeyboardEvent {
  const event = new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true })
  tree.dispatchEvent(event)
  flushSync()
  return event
}

describe('LeftFilesTree', () => {
  it('says each reason’s count and what to do about it', () => {
    show()
    expect(rows()[0].textContent).toContain('No permission')
    expect(rows()[0].textContent).toContain('4 files')
    expect(target.querySelector('.hint')?.textContent).toContain('then retry')
  })

  it('names the phone whose top folder the only file is in', () => {
    show(leftList([leftItem('mtp://test-phone/65537/IMG_1.raw')]))
    expect(rows()[1].textContent).toContain('Test phone/IMG_1.raw')
  })

  it('is one tab stop whose arrows walk, open, and shut', () => {
    const tree = show()
    expect(target.querySelectorAll('[tabindex="0"]')).toHaveLength(1)
    press(tree, 'ArrowDown')
    expect(active(tree)?.getAttribute('aria-expanded')).toBe('true')
    press(tree, 'ArrowLeft')
    expect(active(tree)?.getAttribute('aria-expanded')).toBe('false')
    expect(rows()).toHaveLength(3)
    press(tree, 'ArrowLeft')
    expect(active(tree)).toBe(rows()[0])
    press(tree, 'End')
    expect(active(tree)).toBe(rows()[2])
  })

  it('leaves Return and R to the dialog', () => {
    const tree = show()
    expect(press(tree, 'Enter').defaultPrevented).toBe(false)
    expect(press(tree, 'r').defaultPrevented).toBe(false)
  })

  it('stays short with 2,400 files', () => {
    const items = Array.from({ length: 500 }, (_, at) => leftItem(`/card/${String(at % 5)}/${String(at)}`))
    show(leftList(items, { files: 2_400, reasons: [{ reason: 'permissionDenied', files: 2_400 }] }))
    expect(rows()).toHaveLength(7)
    expect(rows()[0].textContent).toContain('2,400 files')
    expect(rows()[6].textContent).toContain('and 1,900 more files')
  })

  it('has no accessibility violations', async () => {
    show()
    await expectNoA11yViolations(target)
  })
})
