/**
 * The viewer's "fetching this file" panel, in its cloud variant (getcmdr/cmdr#1934): while a
 * cloud provider downloads a cloud-only file, the panel names the provider over a spinner,
 * with no byte line, since the provider reports nothing Cmdr can count.
 */
import { afterEach, describe, expect, it, vi } from 'vitest'
import { mount, unmount } from 'svelte'

import PullProgressPanel from './PullProgressPanel.svelte'
import { tString } from '#lib/intl/messages.svelte.js'
import type { CloudDownload } from '#lib/ipc/bindings.js'
import { formatByteSize } from '#lib/units/index.js'

const mounted: { component: ReturnType<typeof mount>; target: HTMLElement }[] = []

function render(cloud: CloudDownload | null, { checking = false, onCancel = vi.fn() } = {}) {
  const target = document.createElement('div')
  document.body.appendChild(target)
  const component = mount(PullProgressPanel, {
    target,
    props: {
      fileName: 'big.log',
      bytesDone: 0,
      bytesTotal: null,
      fraction: null,
      stalled: false,
      cloud,
      checking,
      onCancel,
    },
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
    const { target } = render({ fileName: 'big.log', provider: 'OneDrive', bytes: 400_000_000 })

    expect(target.querySelector('.pull-title')?.textContent).toBe(
      tString('viewer.pull.cloudTitle', { fileName: 'big.log', provider: 'OneDrive' }),
    )
    expect(target.querySelector('.pull-bytes')).toBeNull()
  })

  it('says "the cloud" when Cmdr does not know who holds the file', () => {
    const { target } = render({ fileName: 'big.log', provider: null, bytes: 1 })

    expect(target.querySelector('.pull-title')?.textContent).toBe(
      tString('viewer.pull.cloudTitleUnknownProvider', { fileName: 'big.log' }),
    )
  })

  // F3 on an entry inside a cloud-only zip downloads the ZIP, so the panel names it.
  it('names the file that downloads, which for an entry inside an archive is the archive', () => {
    const { target } = render({ fileName: 'backup.zip', provider: 'OneDrive', bytes: 3_000_000_000 })

    expect(target.querySelector('.pull-title')?.textContent).toBe(
      tString('viewer.pull.cloudTitle', { fileName: 'backup.zip', provider: 'OneDrive' }),
    )
  })

  it('shows the download size and that closing the window does not stop it', () => {
    const { target } = render({ fileName: 'big.log', provider: 'OneDrive', bytes: 400_000_000 })

    expect(target.querySelector('.pull-cloud-detail')?.textContent).toBe(
      tString('viewer.pull.cloudDetail', { size: formatByteSize(400_000_000) }),
    )
  })

  it('says that the disk image around the file is being checked', () => {
    const { target } = render(null, { checking: true })

    expect(target.querySelector('.pull-title')?.textContent).toBe(
      tString('fileOperations.transferProgress.stageCheckingDiskImage'),
    )
  })

  it('keeps the ordinary fetching title for a pull', () => {
    const { target } = render(null)

    expect(target.querySelector('.pull-title')?.textContent).toBe(tString('viewer.pull.title', { fileName: 'big.log' }))
    expect(target.querySelector('.pull-bytes')).not.toBeNull()
  })

  it('cancels from the cloud wait too', () => {
    const { target, onCancel } = render({ fileName: 'big.log', provider: 'iCloud Drive', bytes: 1 })

    target.querySelector<HTMLButtonElement>('button')?.click()

    expect(onCancel).toHaveBeenCalledTimes(1)
  })
})
