/** Space pauses and resumes, so the button keeps the keyboard while either is on its way. */

import { afterEach, expect, it, vi } from 'vitest'
import { mount, tick, unmount } from 'svelte'
import { tString } from '#lib/intl/messages.svelte.js'
import TransferRunningActions from './TransferRunningActions.svelte'

let mounted: ReturnType<typeof mount> | null = null

afterEach(() => {
  if (mounted) void unmount(mounted)
  mounted = null
  document.body.replaceChildren()
})

it('stays focusable while a pause is on its way (WebKit takes the focus off a disabled button)', async () => {
  mounted = mount(TransferRunningActions, {
    target: document.body,
    props: {
      progress: {
        phase: 'copying',
        isPaused: false,
        pauseInFlight: true,
        canPauseOrQueue: true,
        isCancelling: false,
        cancelEventReceived: false,
        operationSettled: false,
        isRollingBack: false,
        handlePauseResume: () => Promise.resolve(),
        handleQueue: () => {},
        handleCancel: () => Promise.resolve(),
        dismiss: () => {},
      },
      rollback: {
        variant: 'stopAndDelete',
        liveTooltip: 'test text',
        blockedTooltip: null,
        confirming: false,
        request: vi.fn(),
        confirm: vi.fn(),
        dismiss: vi.fn(),
      },
      queueHasOtherWork: false,
      offersRollback: false,
    },
  })
  await tick()

  const label = tString('fileOperations.transferProgress.pauseAria')
  const pause = document.querySelector<HTMLButtonElement>(`button[aria-label="${label}"]`)
  expect(pause?.disabled).toBe(false)
  expect(pause?.getAttribute('aria-disabled')).toBe('true')
})
