/**
 * Fixtures for `tool-ask` (`#lib/tool-ask/ToolAskDialog.svelte`): one state per kind of question, plus
 * a value long enough to prove the buttons stay on screen.
 */

import type { AskFacts, Initiator } from '#lib/ipc/bindings.js'

export interface ToolAskFixture {
  facts: AskFacts
  startedBy: Initiator
}

const EXAMPLE_PATH = '/Users/you/Downloads/install.command'

export const toolAskFixtures: Record<string, ToolAskFixture | undefined> = {
  openFile: {
    startedBy: 'agent',
    facts: {
      kind: 'openFile',
      path: EXAMPLE_PATH,
      shownPath: EXAMPLE_PATH,
      name: 'install.command',
      isBundle: false,
      opener: 'Terminal',
    },
  },
  openFileUnknownApp: {
    startedBy: 'aiClient',
    facts: {
      kind: 'openFile',
      path: '/Users/you/Downloads/mystery',
      shownPath: '/Users/you/Downloads/mystery',
      name: 'mystery',
      isBundle: false,
      opener: null,
    },
  },
  openBundle: {
    startedBy: 'agent',
    facts: {
      kind: 'openFile',
      path: '/Applications/Thing.app',
      shownPath: '/Applications/Thing.app',
      name: 'Thing.app',
      isBundle: true,
      opener: null,
    },
  },
  setSetting: {
    startedBy: 'agent',
    facts: {
      kind: 'setSetting',
      id: 'fileOperations.defaultConflictPolicy',
      label: 'When a file already exists',
      oldValue: { raw: 'stop', name: { kind: 'named', text: 'Stop and ask' } },
      newValue: { raw: 'overwrite', name: { kind: 'named', text: 'Overwrite all' } },
    },
  },
  setSettingApp: {
    startedBy: 'agent',
    facts: {
      kind: 'setSetting',
      id: 'behavior.textEditorApp',
      label: 'Edit files in',
      oldValue: { raw: 'system', name: { kind: 'systemDefault' } },
      newValue: { raw: 'com.apple.TextEdit', name: { kind: 'named', text: 'TextEdit' } },
    },
  },
  setSettingRawAndEmpty: {
    startedBy: 'aiClient',
    facts: {
      kind: 'setSetting',
      id: 'askCmdr.interactiveModel',
      label: 'Ask Cmdr model',
      oldValue: { raw: '', name: null },
      newValue: { raw: 'claude-sonnet-5', name: null },
    },
  },
  setSettingLongValue: {
    startedBy: 'aiClient',
    facts: {
      kind: 'setSetting',
      id: 'behavior.openTerminalHereApp',
      label: 'Open terminal in',
      oldValue: { raw: 'com.apple.Terminal', name: { kind: 'named', text: 'Terminal' } },
      newValue: {
        raw: `/Users/you/Applications/${'a-very-long-folder-name-'.repeat(6)}/Some Terminal With A Long Name.app`,
        name: { kind: 'named', text: 'Some Terminal With A Long Name' },
      },
    },
  },
  quit: { startedBy: 'agent', facts: { kind: 'quit' } },
  eject: { startedBy: 'agent', facts: { kind: 'eject', volumeId: 'disk2s1', name: 'Backup', wholeDisk: false } },
  ejectWholeDisk: {
    startedBy: 'agent',
    facts: { kind: 'eject', volumeId: 'disk2s1', name: 'Backup', wholeDisk: true },
  },
  removeServer: { startedBy: 'agent', facts: { kind: 'removeServer', hostId: 'nas', name: 'Home NAS' } },
  indexingEnable: { startedBy: 'agent', facts: { kind: 'indexing', action: 'enable', volumeId: 'v', name: 'Backup' } },
  indexingDisable: {
    startedBy: 'agent',
    facts: { kind: 'indexing', action: 'disable', volumeId: 'v', name: 'Backup' },
  },
  indexingRescan: { startedBy: 'agent', facts: { kind: 'indexing', action: 'rescan', volumeId: 'v', name: 'Backup' } },
  indexingForget: { startedBy: 'agent', facts: { kind: 'indexing', action: 'forget', volumeId: 'v', name: 'Backup' } },
  pathWriteCopy: {
    startedBy: 'agent',
    facts: {
      kind: 'pathWrite',
      action: 'copy',
      itemCount: 3,
      items: [
        { name: 'Invoice 2026-12.pdf', folder: '/Users/you/Downloads', newName: null },
        { name: 'Receipt.pdf', folder: '/Users/you/Downloads', newName: null },
        { name: 'Notes', folder: '/Users/you/Documents', newName: null },
      ],
      shownDestination: '/Users/you/Documents/Taxes',
      destinationIsNew: false,
      resolvedDestination: null,
      destinationVolume: 'Macintosh HD',
      onClash: 'skip',
      cautions: [],
      leavesBehind: null,
      undo: 'yes',
      foldersMerge: true,
    },
  },
  pathWriteMoveKeepBoth: {
    startedBy: 'aiClient',
    facts: {
      kind: 'pathWrite',
      action: 'move',
      itemCount: 1,
      items: [{ name: 'Holiday photos', folder: '/Users/you/Pictures', newName: null }],
      shownDestination: '/Users/you/nas-pictures/2026',
      destinationIsNew: false,
      resolvedDestination: '/Volumes/Home NAS/Pictures/2026',
      destinationVolume: 'Home NAS',
      onClash: 'keepBoth',
      cautions: [],
      leavesBehind: null,
      undo: 'unknown',
      foldersMerge: true,
    },
  },
  pathWriteMoveHoldsPrivateData: {
    startedBy: 'agent',
    facts: {
      kind: 'pathWrite',
      action: 'move',
      itemCount: 2,
      items: [
        { name: 'Containers', folder: '/Users/you/Library', newName: null },
        { name: 'Archive', folder: '/Users/you/Desktop', newName: null },
      ],
      shownDestination: '/Users/you/Desktop/Stuff',
      destinationIsNew: false,
      resolvedDestination: null,
      destinationVolume: 'Macintosh HD',
      onClash: 'skip',
      cautions: [
        { why: 'holdsPrivateData', path: '/Users/you/Library/Containers', inside: null, more: 0 },
        {
          why: 'landsInAutostart',
          path: '/Users/you/Desktop/Stuff/Archive',
          inside: '/Users/you/Desktop/Stuff/Archive/.git/hooks',
          more: 0,
        },
      ],
      leavesBehind: null,
      undo: 'yes',
      foldersMerge: false,
    },
  },
  pathWriteMoveLeavesBehind: {
    startedBy: 'agent',
    facts: {
      kind: 'pathWrite',
      action: 'move',
      itemCount: 1,
      items: [{ name: 'Website', folder: '/Users/you/Projects', newName: null }],
      shownDestination: '/backups/2026',
      destinationIsNew: false,
      resolvedDestination: null,
      destinationVolume: 'Home NAS',
      onClash: 'skip',
      cautions: [],
      leavesBehind: { first: '/Users/you/Projects/Website/.env', more: 2, mayBeMore: true },
      undo: 'yes',
      foldersMerge: true,
    },
  },
  pathWriteTrash: {
    startedBy: 'agent',
    facts: {
      kind: 'pathWrite',
      action: 'trash',
      itemCount: 1201,
      items: [
        { name: 'old-build.log', folder: '/Users/you/projects/app', newName: null },
        { name: 'old-build-2.log', folder: '/Users/you/projects/app', newName: null },
        { name: 'old-build-3.log', folder: '/Users/you/projects/app', newName: null },
      ],
      shownDestination: null,
      destinationIsNew: false,
      resolvedDestination: null,
      destinationVolume: null,
      onClash: 'skip',
      cautions: [],
      leavesBehind: null,
      undo: 'no',
      foldersMerge: true,
    },
  },
  pathWriteCompress: {
    startedBy: 'agent',
    facts: {
      kind: 'pathWrite',
      action: 'compress',
      itemCount: 2,
      items: [
        { name: 'Project', folder: '/Users/you/Desktop', newName: null },
        { name: 'Readme.md', folder: '/Users/you/Desktop', newName: null },
      ],
      shownDestination: `/Users/you/Desktop/${'a-very-long-folder-name-'.repeat(4)}/Project.zip`,
      destinationIsNew: false,
      resolvedDestination: null,
      destinationVolume: 'Macintosh HD',
      onClash: 'skip',
      cautions: [],
      leavesBehind: null,
      undo: 'yes',
      foldersMerge: true,
    },
  },
  pathWriteRename: {
    startedBy: 'agent',
    facts: {
      kind: 'pathWrite',
      action: 'rename',
      itemCount: 2,
      items: [
        { name: 'IMG_0001.jpg', folder: '/Users/you/Pictures', newName: null },
        { name: 'IMG_0002.jpg', folder: '/Users/you/Pictures', newName: null },
      ],
      shownDestination: null,
      destinationIsNew: false,
      resolvedDestination: null,
      destinationVolume: null,
      onClash: 'skip',
      cautions: [],
      leavesBehind: null,
      undo: 'yes',
      foldersMerge: true,
    },
  },
  createFolderOutside: {
    startedBy: 'aiClient',
    facts: {
      kind: 'lightWrite',
      action: 'createFolder',
      itemCount: 1,
      items: [{ name: 'Invoices', folder: '/Users/you/Documents', newName: null }],
      leadsTo: null,
      undo: null,
    },
  },
  createFileThroughLink: {
    startedBy: 'aiClient',
    facts: {
      kind: 'lightWrite',
      action: 'createFile',
      itemCount: 1,
      items: [{ name: 'notes.txt', folder: '/Users/you/Work/shared', newName: null }],
      leadsTo: '/Users/you/Documents/shared',
      undo: null,
    },
  },
  tagOutside: {
    startedBy: 'aiClient',
    facts: {
      kind: 'lightWrite',
      action: 'tag',
      itemCount: 5,
      items: [
        { name: 'report.pdf', folder: '/Users/you/Documents', newName: null },
        { name: 'budget.xlsx', folder: '/Users/you/Documents', newName: null },
        { name: 'plan.md', folder: '/Users/you/Documents', newName: null },
      ],
      leadsTo: null,
      undo: null,
    },
  },
}
