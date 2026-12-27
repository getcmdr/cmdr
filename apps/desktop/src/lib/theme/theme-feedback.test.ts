/**
 * The author's toast: raised for a file theme whose save didn't fully apply, updated in place
 * under one id, cleared on a clean save and on switching away; file-level notes that aren't about
 * the last save (renamed, absent at launch) stay on the status line. And "Reload theme".
 */

import { describe, it, expect, vi, beforeEach } from 'vitest'
import type { ActiveTheme, ThemeProblem } from '#lib/ipc/bindings.js'
import { PROBLEM_SAMPLES } from './theme-problem-fixtures'

const mocks = vi.hoisted(() => ({
  adopted: [] as ((theme: ActiveTheme) => void)[],
  current: null as ActiveTheme | null,
  addToast: vi.fn(),
  dismissToast: vi.fn(),
  reloadTheme: vi.fn(),
  openThemesFolder: vi.fn(),
  openFileInEditor: vi.fn(),
  setting: 'cmdr',
}))

vi.mock('./theme', () => ({
  currentTheme: () => mocks.current,
  onThemeAdopted: (listener: (theme: ActiveTheme) => void) => {
    mocks.adopted.push(listener)
    return () => {}
  },
}))
vi.mock('#lib/ui/toast/index.js', () => ({ addToast: mocks.addToast, dismissToast: mocks.dismissToast }))
vi.mock('#lib/tauri-commands/index.js', () => ({
  reloadTheme: mocks.reloadTheme,
  openThemesFolder: mocks.openThemesFolder,
}))
vi.mock('#lib/text-editor/open-file-in-editor.js', () => ({ openFileInEditor: mocks.openFileInEditor }))
vi.mock('#lib/settings/index.js', () => ({ getSetting: () => mocks.setting }))
vi.mock('#lib/settings/settings-window.js', () => ({
  openSettingsWindow: vi.fn(() => Promise.resolve()),
  settingAnchorId: (id: string) => `setting-${id}`,
}))

const { initThemeFeedback, reloadSelectedTheme, THEME_TOAST_ID } = await import('./theme-feedback')

function answer(partial: Partial<ActiveTheme> = {}): ActiveTheme {
  return {
    selection: 'file:ocean.toml',
    payload: null,
    problems: [],
    accentOverridden: false,
    appearanceOverridden: false,
    ...partial,
  }
}

function withParseProblems(...problems: ThemeProblem[]): ActiveTheme {
  return answer({
    payload: {
      appearance: 'system',
      light: null,
      dark: null,
      fonts: {},
      statuses: [],
      problems,
    },
  })
}

const unknownKey = PROBLEM_SAMPLES.unknownKey.problem as ThemeProblem
const reserved = PROBLEM_SAMPLES.reservedKey.problem as ThemeProblem

function publish(theme: ActiveTheme): void {
  for (const listener of mocks.adopted) listener(theme)
}

/** The props of the last toast raised. */
function lastToastProps(): Record<string, unknown> {
  const call = mocks.addToast.mock.calls.at(-1)
  return (call?.[1] as { props: Record<string, unknown> }).props
}

beforeEach(() => {
  vi.clearAllMocks()
  mocks.adopted.length = 0
  mocks.current = null
  mocks.setting = 'cmdr'
  initThemeFeedback()
  // Start every case with nothing raised.
  publish(answer({ selection: 'cmdr' }))
  vi.clearAllMocks()
})

describe('the theme toast', () => {
  it('raises one persistent toast for a save with problems, leaving informational notes out', () => {
    publish(withParseProblems(unknownKey, reserved))
    expect(mocks.addToast).toHaveBeenCalledTimes(1)
    const [, options] = mocks.addToast.mock.calls[0] as [unknown, { id: string; dismissal: string; level: string }]
    expect(options).toMatchObject({ id: THEME_TOAST_ID, dismissal: 'persistent', level: 'warn' })
    expect(lastToastProps()).toMatchObject({ fileName: 'ocean.toml', problems: [unknownKey] })
    expect(lastToastProps().onOpenFile).toBeTypeOf('function')
  })

  it('updates the same toast on the next save', () => {
    publish(withParseProblems(unknownKey))
    publish(withParseProblems(unknownKey, PROBLEM_SAMPLES.badColor.problem))
    const ids = mocks.addToast.mock.calls.map((call) => (call[1] as { id: string }).id)
    expect(ids).toEqual([THEME_TOAST_ID, THEME_TOAST_ID])
  })

  it('clears it on a clean save', () => {
    publish(withParseProblems(unknownKey))
    publish(withParseProblems())
    expect(mocks.dismissToast).toHaveBeenCalledWith(THEME_TOAST_ID)
  })

  it('clears it on switching away from the file', () => {
    publish(withParseProblems(unknownKey))
    publish(answer({ selection: 'retro-blue' }))
    expect(mocks.dismissToast).toHaveBeenCalledWith(THEME_TOAST_ID)
  })

  it('says nothing when there was nothing to clear', () => {
    publish(withParseProblems())
    expect(mocks.dismissToast).not.toHaveBeenCalled()
    expect(mocks.addToast).not.toHaveBeenCalled()
  })

  it('raises it for a file gone mid-session, with no "Open file"', () => {
    publish(answer({ problems: [PROBLEM_SAMPLES.fileMissing.problem] }))
    expect(mocks.addToast).toHaveBeenCalledTimes(1)
    expect(lastToastProps().onOpenFile).toBeUndefined()
  })

  it.each(['fileRenamed', 'missingAtStartup', 'folderMissing'] as const)('leaves %s to the status line', (type) => {
    publish(answer({ problems: [PROBLEM_SAMPLES[type].problem] }))
    expect(mocks.addToast).not.toHaveBeenCalled()
  })

  it('never raises it for a built-in', () => {
    publish(answer({ selection: 'neon', problems: [PROBLEM_SAMPLES.unknownBuiltIn.problem] }))
    expect(mocks.addToast).not.toHaveBeenCalled()
  })

  it('"Open file" opens the theme file in the text editor', async () => {
    mocks.openThemesFolder.mockResolvedValue({ status: 'ok', data: '/test/data/themes' })
    publish(withParseProblems(unknownKey))
    ;(lastToastProps().onOpenFile as () => void)()
    await vi.waitFor(() => {
      expect(mocks.openFileInEditor).toHaveBeenCalledWith('/test/data/themes/ocean.toml')
    })
  })
})

describe('Reload theme', () => {
  it('says so when no theme file is selected', async () => {
    mocks.current = answer({ selection: 'cmdr' })
    await reloadSelectedTheme()
    expect(mocks.reloadTheme).not.toHaveBeenCalled()
    expect(mocks.addToast).toHaveBeenCalledWith(
      'No theme file is selected, so there’s nothing to reload. Pick one in Settings > Appearance > Colors and formats.',
      { id: THEME_TOAST_ID, level: 'info', timeoutMs: 15_000 },
    )
  })

  it('says a clean reload found nothing, in the same toast slot', async () => {
    mocks.current = answer()
    mocks.reloadTheme.mockResolvedValue(withParseProblems())
    await reloadSelectedTheme()
    expect(mocks.addToast).toHaveBeenCalledWith('Reloaded your theme file. Everything checks out.', {
      id: THEME_TOAST_ID,
      level: 'success',
    })
  })

  it('raises the problem toast for a reload with problems', async () => {
    mocks.current = answer()
    mocks.reloadTheme.mockResolvedValue(withParseProblems(unknownKey))
    await reloadSelectedTheme()
    expect(lastToastProps()).toMatchObject({ problems: [unknownKey] })
  })
})
