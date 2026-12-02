// Git browser commands and event listeners

import { commands, events } from '#lib/ipc/bindings.js'
import { forwardIpc, listenEvent, unwrapIpc } from './ipc-types'

export const getGitRepoInfo = forwardIpc(() => commands.getGitRepoInfo)

export const subscribeGitState = unwrapIpc(() => commands.subscribeGitState)

export const unsubscribeGitState = forwardIpc(() => commands.unsubscribeGitState)

export const fillGitCommitCounts = forwardIpc(() => commands.fillGitCommitCounts)

export const countAllGitCommits = forwardIpc(() => commands.countAllGitCommits)

export const getGitStatusForPaths = forwardIpc(() => commands.getGitStatusForPaths)

export const onGitStateChanged = listenEvent(() => events.gitStateChanged)
