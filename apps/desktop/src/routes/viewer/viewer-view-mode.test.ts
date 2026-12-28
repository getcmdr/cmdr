import { describe, expect, it } from 'vitest'
import { modeForKey, pickOverNatural } from './viewer-view-mode'

describe('viewer mode keys', () => {
  it('maps unmodified 1, 2, and 3 to text, binary, and hex', () => {
    expect(modeForKey(new KeyboardEvent('keydown', { key: '1' }), false)).toBe('text')
    expect(modeForKey(new KeyboardEvent('keydown', { key: '2' }), false)).toBe('binary')
    expect(modeForKey(new KeyboardEvent('keydown', { key: '3' }), false)).toBe('hex')
  })

  it('maps 0 to media only when the file has a dedicated viewer', () => {
    expect(modeForKey(new KeyboardEvent('keydown', { key: '0' }), true)).toBe('media')
    expect(modeForKey(new KeyboardEvent('keydown', { key: '0' }), false)).toBeNull()
  })

  it('leaves modified digits and other keys alone', () => {
    expect(modeForKey(new KeyboardEvent('keydown', { key: '0', metaKey: true }), true)).toBeNull()
    expect(modeForKey(new KeyboardEvent('keydown', { key: '2', metaKey: true }), false)).toBeNull()
    // ⇧3 on a US keyboard types `#`, which is no mode's key.
    expect(modeForKey(new KeyboardEvent('keydown', { key: '#', shiftKey: true, code: 'Digit3' }), false)).toBeNull()
    expect(modeForKey(new KeyboardEvent('keydown', { key: '4' }), false)).toBeNull()
  })

  // The keys match what they TYPE, as every registry key does: French AZERTY types the
  // digits with Shift held, which the old hand-rolled `!shiftKey` check shut out.
  it('answers a digit typed with Shift, as on a French keyboard', () => {
    expect(modeForKey(new KeyboardEvent('keydown', { key: '3', shiftKey: true, code: 'Digit3' }), false)).toBe('hex')
  })
})

describe('the view kept from file to file', () => {
  it('keeps the raw views over any file, and text only over one with a view of its own', () => {
    expect(pickOverNatural('hex', false)).toBe('hex')
    expect(pickOverNatural('binary', true)).toBe('binary')
    expect(pickOverNatural('text', true)).toBe('text')
  })

  it('forgets the pick once the file shows its natural view again', () => {
    expect(pickOverNatural('media', true)).toBeNull()
    expect(pickOverNatural('text', false)).toBeNull()
  })
})
