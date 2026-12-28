/**
 * The drive status button's rules, as one table: what every state shows, and which of two states
 * speaks when a drive is in both.
 */
import { afterAll, beforeAll, beforeEach, describe, expect, it } from 'vitest'
import { _setLocaleForTests } from '#lib/intl/locale.js'
import { withPlatform } from '#lib/platform/test-platform.js'
import type { MediaIndexVolumeState, VolumeIndexStatus } from '#lib/ipc/bindings.js'
import { deriveSteps } from '#lib/indexing/indexing-steps.js'
import type { ReconnectStatus } from '../network/smb-reconnect-manager.svelte'
import {
  RANKED_STATES,
  driveStatus,
  type ConnectionFacts,
  type DriveStatus,
  type DriveStatusFacts,
  type ImageFacts,
  type IndexFacts,
  type SpeakingState,
} from './drive-status'

const NOW = 1_800_000_000
const DAY = 86_400

function connection(patch: Partial<ConnectionFacts> = {}): ConnectionFacts {
  return { state: 'direct', hasOsMountFallback: true, cycle: null, wantsDirect: true, canSignIn: true, ...patch }
}

type IndexPatch = Partial<Omit<IndexFacts, 'status'>> & { status?: Partial<VolumeIndexStatus> }

function index({ status, ...patch }: IndexPatch = {}): IndexFacts {
  return {
    status: {
      volumeId: 'v',
      enabled: true,
      freshness: 'fresh',
      failure: null,
      scanCompletedAt: NOW - 2 * DAY,
      scanDurationMs: 192_000,
      coalescedSignalsSinceSweep: 0,
      unreadableLocations: 0,
      unreadableRetried: false,
      unreadableSettled: true,
      nextSweepDueAt: null,
      liveWatch: true,
      holdsIndexStorage: false,
      ...status,
    },
    masterEnabled: true,
    answers: true,
    run: null,
    steps: [],
    found: 0,
    ...patch,
  }
}

function images(patch: Partial<MediaIndexVolumeState> = {}, enabled = true): ImageFacts {
  return {
    enabled,
    enrichActivity: undefined,
    volumeState: {
      enabled: true,
      indexing: false,
      enrichedCount: 4812,
      qualifyingCount: 4812,
      networkOptIn: false,
      alwaysIndexed: false,
      paused: false,
      waitingForImportance: false,
      coveredQualifyingCount: 4812,
      keptCount: null,
      onlineOnlyCount: null,
      ...patch,
    },
  }
}

function facts(patch: Partial<DriveStatusFacts> = {}): DriveStatusFacts {
  return { name: 'Backup SSD', connection: null, index: null, images: null, usbSpeed: null, nowSecs: NOW, ...patch }
}

function statusOf(patch: Partial<DriveStatusFacts>): DriveStatus {
  const status = driveStatus(facts(patch))
  if (status === null) throw new Error('expected a status')
  return status
}

const outdated = (days: number): IndexFacts =>
  index({ status: { freshness: 'stale', scanCompletedAt: NOW - days * DAY } })

/** The facts that put a drive in each state, by itself. `Record`, so a new state needs its row. */
const PUTS_IN: Record<SpeakingState, Partial<DriveStatusFacts>> = {
  keyChanged: { connection: connection({ state: 'needs_host_key_approval', hasOsMountFallback: false }) },
  signedOut: { connection: connection({ state: 'needs_sign_in' }) },
  cantConnect: { connection: connection({ state: 'disconnected', cycle: 'gave-up' }) },
  reconnecting: { connection: connection({ state: 'disconnected', cycle: 'waiting' }) },
  indexStopped: { index: index({ status: { enabled: false, freshness: 'failed' } }) },
  indexPaused: { index: index({ status: { freshness: 'paused' } }) },
  indexing: { index: index({ run: 'firstScan', status: { freshness: 'scanning', scanCompletedAt: null } }) },
  indexOutdated: { index: outdated(12) },
  slowConnection: { connection: connection({ state: 'os_mount' }) },
  slowUsb: { usbSpeed: 'full' },
  indexOff: { index: index({ status: { enabled: false, freshness: null } }) },
}

beforeAll(() => {
  _setLocaleForTests('en-US')
})
afterAll(() => {
  _setLocaleForTests(null)
})
beforeEach(() => withPlatform('macos'))

describe('every state by itself', () => {
  it.each<
    [SpeakingState, Pick<DriveStatus, 'glyph' | 'words' | 'tone' | 'tooltip'> & { opensOn: DriveStatus['opensOn'] }]
  >([
    [
      'keyChanged',
      {
        glyph: 'key',
        words: 'Key changed',
        tone: 'stopped',
        tooltip:
          'Key changed\nThe server was reinstalled, or something sits between you and it. Check the key before you connect.',
        opensOn: { fact: 'connection', action: 'check-key' },
      },
    ],
    [
      'signedOut',
      {
        glyph: 'user',
        words: 'Signed out',
        tone: 'waits',
        tooltip: 'Signed out\nThe server wants you to sign in again.',
        opensOn: { fact: 'connection', action: 'sign-in' },
      },
    ],
    [
      'cantConnect',
      {
        glyph: 'unplug',
        words: 'Can’t connect',
        tone: 'waits',
        tooltip: 'Can’t connect\nCmdr tried several times, but the server didn’t come back.',
        opensOn: { fact: 'connection', action: 'retry' },
      },
    ],
    [
      'reconnecting',
      {
        glyph: 'spinner',
        words: 'Reconnecting…',
        tone: 'news',
        tooltip: 'Reconnecting…\nThe connection dropped. Cmdr is working on getting it back.',
        opensOn: { fact: 'connection', action: 'retry' },
      },
    ],
    [
      'indexStopped',
      {
        glyph: 'circle-x',
        words: 'Index stopped',
        tone: 'stopped',
        tooltip: 'Index stopped\nCmdr couldn’t save this drive’s index. A rescan builds it anew.',
        opensOn: { fact: 'index', action: 'rescan' },
      },
    ],
    [
      'indexPaused',
      {
        glyph: 'circle-pause',
        words: 'Index paused',
        tone: 'waits',
        tooltip:
          'Index paused\nIndexing is paused because your startup disk, where Cmdr keeps its index, is almost full. Folder sizes on this drive may be out of date until it resumes, which it does by itself once there’s more free space there.',
        // ❗ Never on "Turn off", the first action it has.
        opensOn: { fact: 'index', action: null },
      },
    ],
    [
      'indexing',
      {
        glyph: 'spinner',
        words: 'Indexing…',
        tone: 'news',
        tooltip: 'Indexing…\nFolder sizes fill in as Cmdr gets to them.',
        opensOn: { fact: 'index', action: null },
      },
    ],
    [
      'indexOutdated',
      {
        glyph: 'clock',
        words: 'Index outdated',
        tone: 'outdated',
        tooltip: 'Index outdated\nLast full scan 12 days ago. Sizes and search might be a bit off.',
        opensOn: { fact: 'index', action: 'rescan' },
      },
    ],
    [
      'slowConnection',
      {
        glyph: 'gauge',
        words: 'Slow connection',
        tone: 'news',
        tooltip: 'Slow connection\nmacOS’s own connection to this share is slower than Cmdr’s.',
        opensOn: { fact: 'connection', action: 'connect-directly' },
      },
    ],
    [
      'slowUsb',
      {
        glyph: 'gauge',
        words: 'Slow USB',
        tone: 'news',
        tooltip: 'Slow USB\nThat’s very slow. Try another cable or port.',
        opensOn: { fact: 'usb', action: null },
      },
    ],
    [
      'indexOff',
      {
        glyph: 'search-slash',
        words: null,
        tone: 'quiet',
        tooltip: 'Indexing is off for this drive. Turn it on to see folder sizes and search here.',
        opensOn: { fact: 'index', action: 'enable' },
      },
    ],
  ])('%s', (state, shown) => {
    expect(statusOf(PUTS_IN[state])).toMatchObject({ state, ...shown })
  })

  it('a drive with nothing going on is a quiet glyph that opens on its first line', () => {
    expect(statusOf({ index: index(), images: images() })).toMatchObject({
      state: 'fine',
      glyph: 'info',
      words: null,
      tone: 'quiet',
      tooltip: 'Nothing on this drive needs you.',
      spokenName: 'Backup SSD, drive status: nothing needs you',
      opensOn: { fact: 'index', action: null },
    })
  })

  it('a place with no facts at all has no status', () => {
    expect(driveStatus(facts())).toBeNull()
  })
})

/** Each two states a drive can be in at once, ❌ not two states of one line: a drive has one connection and one index. */
const PAIRS = RANKED_STATES.flatMap((first, at) =>
  RANKED_STATES.slice(at + 1).map((second) => [first, second] as const),
)
const sharesLine = (first: SpeakingState, second: SpeakingState): boolean =>
  Object.keys(PUTS_IN[first])[0] === Object.keys(PUTS_IN[second])[0]

describe('every pair of states', () => {
  // Pinned by hand: the pairs below follow whatever order the rules have.
  it('ranks them as designed', () => {
    expect(RANKED_STATES).toEqual([
      'keyChanged',
      'signedOut',
      'cantConnect',
      'reconnecting',
      'indexStopped',
      'indexPaused',
      'indexing',
      'indexOutdated',
      'slowConnection',
      'slowUsb',
      'indexOff',
    ])
  })

  it('covers them all', () => {
    expect(PAIRS).toHaveLength((RANKED_STATES.length * (RANKED_STATES.length - 1)) / 2)
  })

  it.each(PAIRS.filter(([first, second]) => !sharesLine(first, second)))('%s speaks before %s', (first, second) => {
    const both = statusOf({ ...PUTS_IN[second], ...PUTS_IN[first] })
    const alone = statusOf(PUTS_IN[first])
    const other = statusOf(PUTS_IN[second])
    expect(both).toMatchObject({ state: first, glyph: alone.glyph, words: alone.words, tone: alone.tone })
    expect(both.tooltip).toBe(alone.tooltip)
    expect(both.opensOn).toEqual(alone.opensOn)
    // The menu always lists the one that stayed quiet, and a screen reader hears it, the person's own "off" aside.
    expect(both.menu.map((fact) => fact.kind)).toEqual(expect.arrayContaining([alone.menu[0].kind, other.menu[0].kind]))
    const also = second === 'indexOff' ? '' : `. Also: ${other.spokenState}`
    expect(both.spokenName).toBe(`Backup SSD, drive status: ${alone.spokenState}${also}`)
  })

  it.each(PAIRS.filter(([first, second]) => sharesLine(first, second)))(
    '%s and %s are two answers to one question, so a drive is never in both',
    (first, second) => {
      expect(statusOf(PUTS_IN[first]).menu).toHaveLength(1)
      expect(statusOf(PUTS_IN[second]).menu[0].kind).toBe(statusOf(PUTS_IN[first]).menu[0].kind)
    },
  )
})

describe('an outdated index', () => {
  it('is an amber clock at once, and gets its words after seven days', () => {
    expect(statusOf({ index: outdated(2) })).toMatchObject({
      state: 'indexOutdated',
      glyph: 'clock',
      tone: 'outdated',
      words: null,
      tooltip:
        'Index outdated\nLast full scan 2 days ago. Changes made while the drive was away show up after a rescan.',
      spokenName: 'Backup SSD, drive status: Index outdated',
      opensOn: { fact: 'index', action: 'rescan' },
    })
    expect(statusOf({ index: outdated(6.99) }).words).toBeNull()
    expect(statusOf({ index: outdated(7) }).words).toBe('Index outdated')
  })

  it('stays a clock when nobody knows when the last scan was', () => {
    const status = statusOf({ index: index({ status: { freshness: 'stale', scanCompletedAt: null } }) })
    expect(status.words).toBeNull()
    expect(status.tooltip).toBe('Index outdated\nChanges made while the drive was away show up after a rescan.')
  })

  it('shows on a phone nothing can watch too, and blames no disconnect', () => {
    const status = statusOf({
      index: index({ status: { freshness: 'stale', liveWatch: false, scanCompletedAt: NOW - 3 * 3600 } }),
    })
    expect(status).toMatchObject({ glyph: 'clock', words: null })
    expect(status.tooltip).toBe(
      'Index outdated\nLast full scan 3 hours ago. Cmdr keeps this index current with the changes it makes. Changes made on the phone itself show up after a rescan.',
    )
  })

  it('offers no rescan while the drive isn’t connected, so the menu opens on the line', () => {
    const status = statusOf({ index: { ...outdated(12), answers: false } })
    expect(status.menu[0].actions).toEqual(['disable', 'forget'])
    expect(status.opensOn).toEqual({ fact: 'index', action: null })
  })
})

describe('what stays quiet', () => {
  it.each<[string, Partial<DriveStatusFacts>]>([
    ['checking for changes', { index: index({ run: 'changeCheck', status: { freshness: 'scanning' } }) }],
    ['a quick update', { index: index({ run: 'update', status: { freshness: 'scanning' } }) }],
    ['images being indexed', { index: index(), images: images({ enrichedCount: 1204 }) }],
    ['image search off', { index: index(), images: images({}, false) }],
    ['USB 2.0', { index: index(), usbSpeed: 'high' }],
    ['the slower connection by choice', { connection: connection({ state: 'os_mount', wantsDirect: false }) }],
    ['a live session', { connection: connection() }],
    ['a saved place', { connection: connection({ state: 'saved' }) }],
  ])('%s', (_name, patch) => {
    expect(statusOf(patch)).toMatchObject({ state: 'fine', words: null, tone: 'quiet', glyph: 'info' })
  })

  it('a scan nobody classified still says it’s indexing', () => {
    expect(statusOf({ index: index({ status: { freshness: 'scanning' } }) }).state).toBe('indexing')
  })
})

describe('the connection line', () => {
  const line = (patch: Partial<ConnectionFacts>) => {
    const { value, tone, notes, actions } = statusOf({ connection: connection(patch) }).menu[0]
    return { value, tone, notes, actions }
  }

  it('says which of two ways in a share uses, and only "Connected" where there’s one', () => {
    expect(line({})).toEqual({ value: 'Direct', tone: 'plain', notes: [], actions: [] })
    expect(line({ hasOsMountFallback: false }).value).toBe('Connected')
    expect(line({ state: 'os_mount', wantsDirect: false })).toEqual({
      value: 'Through macOS',
      tone: 'plain',
      notes: ['You switched Cmdr’s direct connection off.'],
      actions: ['connect-directly'],
    })
    expect(line({ state: 'saved' })).toMatchObject({ value: 'Not connected', notes: ['Saved. Open it to connect.'] })
    expect(line({ state: 'switched_off' }).value).toBe('Not connected')
  })

  it('names the OS it runs through', () => {
    withPlatform('windows')
    expect(line({ state: 'os_mount' }).value).toBe('Through Windows')
    withPlatform('linux')
    expect(line({ state: 'os_mount' }).value).toBe('Through your system')
  })

  it.each<[ReconnectStatus | null, SpeakingState, string[]]>([
    [null, 'reconnecting', ['retry', 'disconnect']],
    ['waiting', 'reconnecting', ['retry', 'disconnect']],
    ['attempting', 'reconnecting', ['retry', 'disconnect']],
    ['gave-up', 'cantConnect', ['retry', 'disconnect']],
    ['needs-auth', 'signedOut', ['sign-in', 'disconnect']],
    ['needs-host-key', 'keyChanged', ['check-key', 'disconnect']],
    ['guest-refused', 'cantConnect', ['sign-in', 'disconnect']],
    // The server answers these the same way every time, so there's nothing to retry.
    ['encryption-required', 'cantConnect', ['disconnect']],
    ['negotiation-invalid', 'cantConnect', ['disconnect']],
    ['encryption-unavailable', 'cantConnect', ['disconnect']],
  ])('a dropped session whose cycle is %s reads as %s', (cycle, state, actions) => {
    const status = statusOf({ connection: connection({ state: 'disconnected', cycle }) })
    expect(status.state).toBe(state)
    expect(status.menu[0].actions).toEqual(actions)
    expect(status.menu[0].notes).toHaveLength(1)
  })

  it('offers no sign-in where there’s nothing to type, and says why', () => {
    const { notes, actions } = line({ state: 'needs_sign_in', canSignIn: false })
    expect(actions).toEqual(['disconnect'])
    expect(notes[0]).toContain('nothing to type')
  })
})

describe('the index line', () => {
  const line = (patch: IndexPatch) => statusOf({ index: index(patch) }).menu[0]

  it('says when and how long the last scan took', () => {
    const fact = line({ status: { scanCompletedAt: Date.UTC(2026, 11, 27, 12) / 1000 } })
    expect(fact).toMatchObject({ title: 'Index', value: 'Up to date', actions: ['rescan', 'disable', 'forget'] })
    expect(fact.notes).toEqual(['Last indexed 2026-12-27, took 3 min, 12 s.'])
  })

  it('keeps saying it in every other settled state', () => {
    for (const freshness of ['stale', 'paused', 'failed'] as const) {
      expect(line({ status: { freshness } }).notes.join('\n')).toMatch(
        /Last indexed \d{4}-\d{2}-\d{2}, took 3 min, 12 s\./,
      )
    }
  })

  it('tells a week-old index from one a few days behind', () => {
    expect(statusOf({ index: outdated(2) }).menu[0].value).toBe('May be a bit behind')
    expect(statusOf({ index: outdated(12) }).menu[0].value).toBe('Outdated')
  })

  it('says how often the OS lost track, and which places it couldn’t read, without making it a state', () => {
    const status = statusOf({ index: index({ status: { coalescedSignalsSinceSweep: 1284, unreadableLocations: 3 } }) })
    expect(status.state).toBe('fine')
    expect(status.menu[0].notes.join('\n')).toContain('macOS lost track of file system changes 1,284 times')
    expect(status.menu[0].notes.join('\n')).toContain('Cmdr couldn’t read 3 spots on this drive')
  })

  it('points at the check that’s running, when one is', () => {
    const fact = line({
      run: 'changeCheck',
      status: { freshness: 'scanning', scanCompletedAt: null, coalescedSignalsSinceSweep: 4 },
    })
    expect(fact).toMatchObject({ value: 'Checking for changes', showsProgress: true, actions: ['stop', 'forget'] })
    expect(fact.notes[0]).toBe('Your folder sizes stay visible while this runs.')
    expect(fact.notes[1]).toContain('the check running right now will put them right')
  })

  it('says a check’s reassurance once: the checklist has it while files are being found', () => {
    const steps = deriveSteps({
      runKind: 'local',
      phase: 'scanning',
      aggregationSubPhase: undefined,
      scanRunKind: 'change_check',
    })
    const fact = line({ run: 'changeCheck', steps, status: { freshness: 'scanning' } })
    expect(fact.notes).toEqual([])
    expect(fact.spoken).toContain('Your folder sizes stay visible while this runs.')
  })

  it('says a scan’s steps aloud, since the surface only draws them', () => {
    const steps = deriveSteps({ runKind: 'network', phase: 'scanning', aggregationSubPhase: undefined })
    const fact = line({ run: 'firstScan', steps, found: 412_118, status: { freshness: 'scanning' } })
    expect(fact.spoken).toBe(
      'Index: Indexing. Find files, In progress. Compute folder sizes, Not started. 412,118 found. Folder sizes fill in as Cmdr gets to them.',
    )
  })

  it('names the drive that’s full when it’s this one', () => {
    expect(line({ status: { freshness: 'paused', holdsIndexStorage: true } }).notes[0]).toContain(
      'this drive is almost full',
    )
  })

  it('says it’s off everywhere while the master switch is, and offers nothing it would refuse', () => {
    const status = statusOf({ index: index({ masterEnabled: false }) })
    expect(status).toMatchObject({ state: 'indexOff', glyph: 'search-slash', words: null, tone: 'quiet' })
    expect(status.tooltip).toBe('Drive indexing is off in Settings, so no drive is indexed right now.')
    expect(status.menu[0].actions).toEqual([])
    expect(status.menu[0].notes[0]).toContain('this drive picks up where it left off')
    expect(status.opensOn).toEqual({ fact: 'index', action: null })
  })

  it('asks to connect a drive that isn’t, rather than offer to index it', () => {
    const fact = line({ answers: false, status: { enabled: false, freshness: null } })
    expect(fact.actions).toEqual([])
    expect(fact.notes[0]).toBe('Backup SSD isn’t connected right now. Connect it, then turn on indexing.')
  })
})

describe('the image search and USB lines', () => {
  it('counts what’s indexed, and what’s only in the cloud', () => {
    const value = (patch: Partial<MediaIndexVolumeState>) => {
      const fact = statusOf({ images: images(patch) }).menu[0]
      return [fact.value, ...fact.notes]
    }
    expect(value({})).toEqual(['All 4,812 images indexed'])
    expect(value({ enrichedCount: 1204 })).toEqual(['1,204 of 4,812 images indexed'])
    expect(value({ enrichedCount: 4800, onlineOnlyCount: 12 })).toEqual([
      '4,800 of 4,812 images indexed',
      '12 photos are only in the cloud, so they aren’t indexed.',
    ])
  })

  it('has no image line on a drive with no images', () => {
    expect(driveStatus(facts({ images: images({ qualifyingCount: 0 }) }))).toBeNull()
    expect(driveStatus(facts({ images: images({ qualifyingCount: null }) }))).toBeNull()
  })

  it('says the link’s generation and speed, and what they depend on', () => {
    const line = (usbSpeed: DriveStatusFacts['usbSpeed']) => {
      const { value, notes } = statusOf({ usbSpeed }).menu[0]
      return [value, ...notes]
    }
    const negotiated = 'Negotiated for this cable, port, and device.'
    const slow = 'That’s very slow. Try another cable or port.'
    expect(line('low')).toEqual(['USB 1.0 low-speed, up to 0.2 MB/s', slow, negotiated])
    expect(line('full')).toEqual(['USB 1.1 full-speed, up to 1.5 MB/s', slow, negotiated])
    expect(line('high')).toEqual(['USB 2.0, up to 60 MB/s', negotiated])
    expect(line('super')).toEqual(['USB 3.2 Gen 1, up to 625 MB/s', negotiated])
    expect(line('super_plus')).toEqual(['USB 3.2 Gen 2, up to 1,250 MB/s', negotiated])
  })

  it('keeps the menu’s lines in one order', () => {
    const status = statusOf({ usbSpeed: 'high', images: images(), index: index(), connection: connection() })
    expect(status.menu.map((fact) => fact.kind)).toEqual(['connection', 'index', 'images', 'usb'])
  })
})

it('hears everything else that waits, in order', () => {
  const status = statusOf({
    connection: connection({ state: 'os_mount' }),
    index: index({ status: { freshness: 'failed', enabled: false } }),
    usbSpeed: 'low',
  })
  expect(status.spokenName).toBe('Backup SSD, drive status: Index stopped. Also: Slow connection, Slow USB')
})
