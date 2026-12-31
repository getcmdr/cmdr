/** Each kind of question, said out loud: what a person reads before they answer. */

import { describe, expect, it } from 'vitest'
import type { AskFacts, IndexingAction } from '#lib/ipc/bindings.js'
import { askSentence } from './tool-ask-sentence'

function open(facts: Partial<Extract<AskFacts, { kind: 'openFile' }>>): AskFacts {
  return {
    kind: 'openFile',
    path: '/Users/me/run.command',
    shownPath: '/Users/me/run.command',
    name: 'run.command',
    isBundle: false,
    opener: 'Terminal',
    ...facts,
  }
}

describe('askSentence', () => {
  it('a `.command` file names the app that runs it, and where it is', () => {
    const sentence = askSentence(open({}))
    expect(sentence.body).toContain('run.command')
    expect(sentence.body).toContain('Terminal')
    expect(sentence.detail).toBe('/Users/me/run.command')
  })

  it('a file nothing claims says so, rather than leaving a blank', () => {
    const sentence = askSentence(open({ opener: null }))
    expect(sentence.body).toContain('run.command')
    expect(sentence.body).not.toContain('null')
    expect(sentence.body).toContain('can’t tell')
  })

  it('a bundle says it runs: nothing opens it', () => {
    const sentence = askSentence(open({ name: 'Thing.app', isBundle: true, opener: null }))
    expect(sentence.body).toContain('Thing.app')
    expect(sentence.body).toContain('runs')
  })

  it('a setting names itself, then each value by its friendly name and its raw id', () => {
    const sentence = askSentence({
      kind: 'setSetting',
      id: 'behavior.textEditorApp',
      label: 'Text editor',
      oldValue: { raw: 'system', name: { kind: 'systemDefault' } },
      newValue: { raw: 'com.apple.TextEdit', name: { kind: 'named', text: 'TextEdit' } },
    })
    expect(sentence.body).toBe('Text editor')
    expect(sentence.values).toEqual([
      { caption: 'Old value:', name: 'System default', code: 'system' },
      { caption: 'New value:', name: 'TextEdit', code: 'com.apple.TextEdit' },
    ])
  })

  it('a value with no friendly name shows its raw id alone, and an empty one reads as nothing', () => {
    const { values } = askSentence({
      kind: 'setSetting',
      id: 'askCmdr.interactiveModel',
      label: 'Ask Cmdr model',
      oldValue: { raw: '', name: null },
      newValue: { raw: 'some-model', name: null },
    })
    expect(values).toEqual([
      { caption: 'Old value:', name: 'nothing', code: null },
      { caption: 'New value:', name: null, code: 'some-model' },
    ])
  })

  it('quit says what happens to what is running', () => {
    expect(askSentence({ kind: 'quit' }).body).toContain('running')
  })

  it('eject names the volume, and says when it is the whole disk', () => {
    const one = askSentence({ kind: 'eject', volumeId: 'd', name: 'Backup', wholeDisk: false }).body
    const whole = askSentence({ kind: 'eject', volumeId: 'd', name: 'Backup', wholeDisk: true }).body
    expect(one).toContain('Backup')
    expect(whole).toContain('Backup')
    expect(whole).toContain('whole disk')
    expect(one).not.toContain('whole disk')
  })

  it('removing a server names it', () => {
    expect(askSentence({ kind: 'removeServer', hostId: 'h', name: 'Testnas' }).body).toContain('Testnas')
  })

  it.each<IndexingAction>(['enable', 'disable', 'rescan', 'forget'])('indexing `%s` names the volume', (action) => {
    const { title, body } = askSentence({ kind: 'indexing', action, volumeId: 'v', name: 'Backup' })
    expect(title.length).toBeGreaterThan(0)
    expect(body).toContain('Backup')
  })

  it('a disk-wide tag rename names the old and new tag and how far it reaches', () => {
    const sentence = askSentence({ kind: 'tagRename', from: 'Project Alpha', to: 'Project Beta' })
    expect(sentence.body).toContain('Project Alpha')
    expect(sentence.body).toContain('Project Beta')
    expect(sentence.notes?.length).toBe(1)
  })

  describe('a path write', () => {
    function pathWrite(facts: Partial<Extract<AskFacts, { kind: 'pathWrite' }>>): AskFacts {
      return {
        kind: 'pathWrite',
        action: 'copy',
        itemCount: 1,
        items: [{ name: 'report.pdf', folder: '/Users/me/Downloads', newName: null }],
        shownDestination: '/Users/me/Backup',
        destinationIsNew: false,
        resolvedDestination: null,
        destinationVolume: 'Macintosh HD',
        onClash: 'skip',
        cautions: [],
        leavesBehind: null,
        undo: 'yes',
        foldersMerge: true,
        ...facts,
      }
    }

    it('one item is listed with its folder, and the destination and its volume are said', () => {
      const sentence = askSentence(pathWrite({}))
      expect(sentence.title).toBe('Copy this item?')
      expect(sentence.body).toBe('This copies 1 item to /Users/me/Backup.')
      expect(sentence.list).toEqual(['report.pdf in /Users/me/Downloads'])
      expect(sentence.notes).toEqual([
        'The destination is on Macintosh HD.',
        'If a folder meets a folder with the same name, they merge. A file whose name is already taken stays where it is.',
        'You can undo all of this afterward.',
      ])
    })

    it('every item the facts carry is listed, then the count of the rest, with a thousands separator', () => {
      const sentence = askSentence(
        pathWrite({
          action: 'move',
          itemCount: 1203,
          items: [
            { name: 'a.txt', folder: '/x', newName: null },
            { name: 'Application Support', folder: '/Users/me/Library', newName: null },
            { name: 'c.txt', folder: '/y', newName: null },
          ],
        }),
      )
      expect(sentence.title).toBe('Move these items?')
      expect(sentence.body).toBe('This moves 1,203 items to /Users/me/Backup.')
      expect(sentence.list).toEqual([
        'a.txt in /x',
        'Application Support in /Users/me/Library',
        'c.txt in /y',
        'and 1,200 more',
      ])
    })

    it('each caution names the item it is about, before anything else, in its own words', () => {
      const sentence = askSentence(
        pathWrite({
          action: 'move',
          cautions: [
            { why: 'holdsPrivateData', path: '/Users/me/code/proj/.env', inside: null, more: 0 },
            { why: 'landsInAutostart', path: '/Users/me/code/app/.git/hooks', inside: null, more: 0 },
          ],
        }),
      )
      expect(sentence.notes?.[0]).toBe(
        '/Users/me/code/proj/.env holds private data, like a browser’s saved logins, mail, or keys. Moving it takes all of that along.',
      )
      expect(sentence.notes?.[1]).toBe(
        'Something would land in /Users/me/code/app/.git/hooks, where programs start by themselves, so it could run later.',
      )
      const one = (why: 'holdsAutostart' | 'landsInPrivateData'): string | undefined =>
        askSentence(pathWrite({ cautions: [{ why, path: '/x/Library', inside: null, more: 0 }] })).notes?.[0]
      expect(one('holdsAutostart')).toBe(
        '/x/Library holds a place where programs start by themselves. Moving it takes that along.',
      )
      expect(one('landsInPrivateData')).toBe(
        'Something would land in /x/Library, among private data like a browser’s saved logins, mail, or keys.',
      )
    })

    it('with a caution showing, the undo line says undo can’t take back what already went elsewhere', () => {
      const notes = askSentence(
        pathWrite({
          action: 'move',
          cautions: [{ why: 'holdsPrivateData', path: '/Users/me/proj/.env', inside: null, more: 0 }],
        }),
      ).notes
      expect(notes).toContain(
        'You can undo this afterward, but not what a synced or shared folder already sent somewhere else.',
      )
      expect(notes).not.toContain('You can undo all of this afterward.')
    })

    it('a caution the walk found says which entry inside, and how many more', () => {
      const note = (
        why: 'holdsPrivateData' | 'holdsAutostart' | 'landsInPrivateData' | 'landsInAutostart',
        more: number,
      ) =>
        askSentence(
          pathWrite({ action: 'move', cautions: [{ why, path: '/a/proj', inside: '/a/proj/deploy/.env', more }] }),
        ).notes?.[0]
      expect(note('holdsPrivateData', 2)).toBe(
        '/a/proj holds private data: /a/proj/deploy/.env and 2 more. Moving it takes that along.',
      )
      expect(note('holdsAutostart', 0)).toBe(
        '/a/proj holds a place where programs start by themselves: /a/proj/deploy/.env. Moving it takes that along.',
      )
      expect(note('landsInAutostart', 0)).toBe(
        'Moving this would put something in /a/proj/deploy/.env, where programs start by themselves, so it could run later.',
      )
      expect(note('landsInPrivateData', 1)).toBe(
        'Moving this would put something in /a/proj/deploy/.env and 1 more, among private data like a browser’s saved logins, mail, or keys.',
      )
    })

    describe('a move that copies leaves private data where it is (#2276)', () => {
      const why = 'A move like this leaves private data, links, and some code that runs by itself behind.'
      const note = (first: string | null, more: number, mayBeMore: boolean) =>
        askSentence(pathWrite({ action: 'move', leavesBehind: { first, more, mayBeMore } })).notes?.[0]

      it('names the one entry that stays, with no number', () => {
        expect(note('/a/proj/.env', 0, false)).toBe(`/a/proj/.env stays where it is. ${why}`)
      })

      it('names the first of several and counts the rest, with a thousands separator', () => {
        expect(note('/a/proj/.env', 1, false)).toBe(`/a/proj/.env and 1 more stay where they are. ${why}`)
        expect(note('/a/proj/.env', 1200, false)).toBe(`/a/proj/.env and 1,200 more stay where they are. ${why}`)
      })

      it('says there may be more when Cmdr couldn’t look everywhere, never that this is all', () => {
        expect(note('/a/proj/.env', 0, true)).toBe(
          `/a/proj/.env stays where it is, and there may be more. Cmdr couldn’t check everything up front. ${why}`,
        )
        expect(note('/a/proj/.env', 2, true)).toBe(
          `/a/proj/.env and 2 more stay where they are, and there may be others. Cmdr couldn’t check everything up front. ${why}`,
        )
      })

      it('says some may stay when it found none in the part it looked at', () => {
        expect(note(null, 0, true)).toBe(
          'Some items may stay where they are. Cmdr couldn’t check everything up front, and a move like this leaves private data, links, and some code that runs by itself behind.',
        )
      })

      it('says nothing when everything moves', () => {
        const notes = askSentence(pathWrite({ action: 'move' })).notes?.join(' ')
        expect(notes).not.toContain('A move like this')
      })
    })

    it('a move whose folders don’t merge says a taken folder stays where it is', () => {
      const notes = (onClash: 'skip' | 'keepBoth') =>
        askSentence(pathWrite({ action: 'move', foldersMerge: false, onClash })).notes
      expect(notes('skip')).toContain('A folder or file whose name is already taken there stays where it is.')
      expect(notes('keepBoth')).toContain(
        'A folder whose name is already taken there stays where it is. A file whose name is taken lands beside it with “(1)” after its name.',
      )
      expect(notes('skip')?.join(' ')).not.toContain('merge')
    })

    it('beside code that could run, the undo line says undo can’t take that back either', () => {
      const notes = askSentence(
        pathWrite({
          action: 'move',
          cautions: [{ why: 'landsInAutostart', path: '/c/app', inside: '/c/app/.git/hooks', more: 0 }],
        }),
      ).notes
      expect(notes).toContain(
        'You can undo this afterward, but not what a synced or shared folder already sent somewhere else, or anything that already ran.',
      )
    })

    it('a destination that isn’t there yet says so first', () => {
      const notes = askSentence(pathWrite({ destinationIsNew: true })).notes
      expect(notes?.[0]).toBe('The destination folder doesn’t exist yet. Cmdr will create it.')
    })

    it('a destination that is really somewhere else says where', () => {
      const notes = askSentence(pathWrite({ resolvedDestination: '/Volumes/share/public' })).notes
      expect(notes).toContain('That folder is really /Volumes/share/public.')
    })

    it('each clash and undo answer reads as itself', () => {
      expect(askSentence(pathWrite({ onClash: 'keepBoth' })).notes?.join(' ')).toContain('“(1)”')
      expect(askSentence(pathWrite({ undo: 'no' })).notes?.join(' ')).toContain('can’t be undone')
      expect(askSentence(pathWrite({ undo: 'unknown' })).notes?.join(' ')).toContain('can’t tell yet')
    })

    it('a trash and a rename land nowhere, so they name no destination and no clash', () => {
      for (const action of ['trash', 'rename'] as const) {
        const sentence = askSentence(pathWrite({ action, shownDestination: null, destinationVolume: null }))
        expect(sentence.body).toContain('1 item')
        expect(sentence.notes).toEqual(['You can undo all of this afterward.'])
      }
    })

    it('a rename lists each old name beside the new one, so the person sees what every item becomes', () => {
      const sentence = askSentence(
        pathWrite({
          action: 'rename',
          shownDestination: null,
          destinationVolume: null,
          itemCount: 2,
          items: [
            { name: 'a.txt', folder: '/x', newName: 'b.txt' },
            { name: 'c.txt', folder: '/y', newName: null },
          ],
        }),
      )
      expect(sentence.list).toEqual(['a.txt in /x, to be called b.txt', 'c.txt in /y'])
    })

    it('a compress names the archive it makes', () => {
      const sentence = askSentence(pathWrite({ action: 'compress', shownDestination: '/Users/me/out.zip' }))
      expect(sentence.title).toBe('Compress this item?')
      expect(sentence.body).toBe('This compresses 1 item into /Users/me/out.zip.')
      expect(sentence.notes?.join(' ')).not.toContain('merge')
    })
  })

  describe('a rollback question', () => {
    function rollback(facts: Partial<Extract<AskFacts, { kind: 'rollback' }>>): AskFacts {
      return {
        kind: 'rollback',
        operationId: 'op-1',
        opKind: 'copy',
        archiveSubkind: null,
        editedFile: null,
        startedBy: 'aiClient',
        itemCount: 3,
        itemsDone: 3,
        itemsSkipped: 0,
        itemsBroughtBefore: 0,
        executionStatus: 'done',
        rest: false,
        cautions: [],
        ...facts,
      }
    }

    it('says what the operation was in the log’s words, who started it, and what undo never does', () => {
      const sentence = askSentence(rollback({}))
      expect(sentence.title).toBe('Roll back an operation?')
      expect(sentence.body).toBe('An agent wants to roll back this operation: Copied 3 items')
      expect(sentence.notes).toEqual([
        'Started by: AI client',
        'Anything that changed since, or whose old place is taken, stays where it is. Nothing is overwritten.',
      ])
    })

    it('says what happened to an operation that ended early, not what was planned', () => {
      const sentence = askSentence(rollback({ itemsDone: 2, executionStatus: 'canceled' }))
      expect(sentence.body).toBe(
        'An agent wants to roll back this operation: Copied 2 items, then canceled (3 planned)',
      )
    })

    it('names the protected place a restore would land in', () => {
      const sentence = askSentence(
        rollback({
          opKind: 'move',
          cautions: [
            { why: 'landsInAutostart', path: '/Users/me/Library/LaunchAgents/x.plist', inside: null, more: 0 },
          ],
        }),
      )
      expect(sentence.notes?.join(' ')).toContain('/Users/me/Library/LaunchAgents/x.plist')
    })

    it('says a partial one picks up the rest', () => {
      const sentence = askSentence(rollback({ rest: true, startedBy: 'user' }))
      expect(sentence.notes?.[0]).toBe('Started by: You')
      expect(sentence.notes?.[1]).toBe('Part of it was already rolled back, so this picks up the rest.')
    })
  })

  describe('a create or a tag an agent may not do by itself', () => {
    function lightWrite(facts: Partial<Extract<AskFacts, { kind: 'lightWrite' }>>): AskFacts {
      return {
        kind: 'lightWrite',
        action: 'createFolder',
        itemCount: 1,
        items: [{ name: 'Invoices', folder: '/Users/me/Documents', newName: null }],
        leadsTo: null,
        undo: null,
        ...facts,
      }
    }

    it('names the new entry and its folder, and says nothing was checked yet', () => {
      for (const action of ['createFolder', 'createFile'] as const) {
        const sentence = askSentence(lightWrite({ action }))
        expect(sentence.body).toContain('Invoices')
        expect(sentence.body).toContain('/Users/me/Documents')
        expect(sentence.list).toBeUndefined()
        expect(sentence.notes).toEqual(['Cmdr checks this when you say yes.'])
      }
    })

    it('says where a link leads, since the path as written hides it', () => {
      expect(askSentence(lightWrite({ leadsTo: '/Users/me/Private' })).notes?.[0]).toContain('/Users/me/Private')
    })

    it('a place the agent has, but beyond undo, says so instead', () => {
      expect(askSentence(lightWrite({ undo: 'no' })).notes).toEqual(['Part of this can’t be undone.'])
    })

    it('a tag lists its items and counts the rest', () => {
      const sentence = askSentence(lightWrite({ action: 'tag', itemCount: 1200 }))
      expect(sentence.body).toContain('1,200')
      expect(sentence.list).toHaveLength(2)
      expect(sentence.list?.[1]).toContain('1,199')
    })
  })
})
