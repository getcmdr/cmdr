import { describe, expect, it } from 'vitest'
import cases from '../../../../../crates/cmdr-search/src/words_cases.json'
import { asPhrase, parseWords } from './words'

describe('parseWords', () => {
  it.each(cases.split)('splits $text as Rust does', ({ text, backslashSeparates, words, phrase }) => {
    expect(parseWords(text, backslashSeparates ?? false)).toEqual({ words, phrase })
  })
})

describe('asPhrase', () => {
  it('reads back as the one phrase it was, whatever is in it', () => {
    for (const text of ['report', 'holiday photos', 'a/b', '12" vinyl', '"quoted"', '"']) {
      expect(parseWords(asPhrase(text), false)).toEqual({ words: [text], phrase: text })
    }
  })

  it('leaves out the spaces around it, which the dialog never searched for', () => {
    expect(asPhrase(' rep ')).toBe('"rep"')
  })

  it('leaves a pattern as it was typed, and nothing as nothing', () => {
    expect(asPhrase('*.pdf')).toBe('*.pdf')
    expect(asPhrase('a b?')).toBe('a b?')
    expect(asPhrase('')).toBe('')
  })
})
