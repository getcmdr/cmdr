import { describe, expect, it } from 'vitest'
import { dropChoiceOf, dropChoiceRows } from './drop-choice-menu'

function rowIds(rows: ReturnType<typeof dropChoiceRows>): string[] {
  return rows.map((row) => (row.kind === 'separator' ? '---' : row.kind === 'item' ? row.id : row.kind))
}

describe('the right-button drop menu', () => {
  it('puts the plain drop’s operation first, then Cancel after a line, as Explorer does', () => {
    expect(rowIds(dropChoiceRows('copy'))).toEqual([
      'drop_choice_copy',
      'drop_choice_move',
      '---',
      'drop_choice_cancel',
    ])
    expect(rowIds(dropChoiceRows('move'))).toEqual([
      'drop_choice_move',
      'drop_choice_copy',
      '---',
      'drop_choice_cancel',
    ])
  })

  it('reads each pick back, and Cancel as no choice', () => {
    expect(dropChoiceOf('drop_choice_copy')).toBe('copy')
    expect(dropChoiceOf('drop_choice_move')).toBe('move')
    expect(dropChoiceOf('drop_choice_cancel')).toBeNull()
    expect(dropChoiceOf('file_copy')).toBeNull()
  })

  it('offers every row, none greyed and none with a key', () => {
    for (const row of dropChoiceRows('copy')) {
      if (row.kind !== 'item') continue
      expect(row.enabled).toBe(true)
      expect(row.shortcut).toBeNull()
    }
  })
})
