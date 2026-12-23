/**
 * Tier 3 a11y tests for `InArchiveLine.svelte`, the delete dialog's line about the archive the
 * items were just packed into.
 */

import { describe, it } from 'vitest'
import { mount, tick } from 'svelte'
import InArchiveLine from './InArchiveLine.svelte'
import { expectNoA11yViolations } from '#lib/test-a11y.js'

describe('InArchiveLine a11y', () => {
  it('has no violations', async () => {
    const target = document.createElement('div')
    document.body.appendChild(target)
    mount(InArchiveLine, { target, props: { archiveName: 'qa1.zip', count: 2 } })
    await tick()
    await expectNoA11yViolations(target)
  })
})
