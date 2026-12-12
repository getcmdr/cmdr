/**
 * The viewer's "fetching this file" panel, in its cloud variant (getcmdr/cmdr#1934): while a
 * cloud provider downloads a cloud-only file, the panel names the provider over a spinner,
 * with no byte line, since the provider reports nothing Cmdr can count.
 */
import { afterEach, describe, expect, it, vi } from 'vitest'
import { mount, unmount } from 'svelte'

import PullProgressPanel from './PullProgressPanel.svelte'
import { tString } from '#lib/intl/messages.svelte.js'
import type { CloudWait } from './viewer-pull.svelte'

const mounted: { component: ReturnType<typeof mount>; target: HTMLElement }[] = []

function render(cloud: CloudWait | null, onCancel = vi.fn()) {
  const target = document.createElement('div')
  document.body.appendChild(target)
  const component = mount(PullProgressPanel, {
    target,
    props: { fileName: 'big.log', bytesDone: 0, bytesTotal: null, fraction: null, stalled: false, cloud, onCancel },
  })
  mounted.push({ component, target })
  return { target, onCancel }
}

afterEach(() => {
  for (const { component, target } of mounted.splice(0)) {
    void unmount(component)
    target.remove()
  }
})

describe('PullProgressPanel', () => {
  it('names the cloud provider that downloads the file, with no byte line', () => {
    const { target } = render({ provider: 'OneDrive' })

    expect(target.querySelector('.pull-title')?.textContent).toBe(
      tString('viewer.pull.cloudTitle', { fileName: 'big.log', provider: 'OneDrive' }),
    )
    expect(target.querySelector('.pull-bytes')).toBeNull()
  })

  it('says "the cloud" when Cmdr does not know who holds the file', () => {
    const { target } = render({ provider: null })

    expect(target.querySelector('.pull-title')?.textContent).toBe(
      tString('viewer.pull.cloudTitleUnknownProvider', { fileName: 'big.log' }),
    )
  })

  it('keeps the ordinary fetching title for a pull', () => {
    const { target } = render(null)

    expect(target.querySelector('.pull-title')?.textContent).toBe(tString('viewer.pull.title', { fileName: 'big.log' }))
    expect(target.querySelector('.pull-bytes')).not.toBeNull()
  })

  it('cancels from the cloud wait too', () => {
    const { target, onCancel } = render({ provider: 'iCloud Drive' })

    target.querySelector<HTMLButtonElement>('button')?.click()

    expect(onCancel).toHaveBeenCalledTimes(1)
  })
})
