export type Kind = 'ask' | 'test' | 'failed' | 'blocked' | 'waiting' | 'merged' | 'note'

export type Stated = { kind: Kind; ask?: string; recommend?: string; test?: string }

export type Entry = {
  agentId: string
  name: string
  kind?: Kind
  headline: string
  recommend?: string
  ask?: string
  test?: string
  isAssumed?: true
  stated?: Stated
  report: string
  at: number
  isWorking: boolean
  isDismissed: boolean
  project?: string
  successor?: string
  launcher?: string
  resumedFrom?: string
  isStoppedByUser?: boolean
  isClosed?: true
  isParked?: true
  isInterrupted?: boolean
  isRunOver?: true
  key?: string
  isDone?: boolean
  hasNewReply?: boolean
  writes?: number
  task?: string
  doneWhen?: string
  heldAt?: number
}

export type Pull = {
  agentId: string
  pullRequest: string
  number?: number
  mergeCommit?: string
  isWatched: boolean
}

export type PullState = 'open' | 'draft' | 'closed' | 'merged'

export type CheckResult = 'pass' | 'fail' | 'running'

export type PullDetail = {
  at: number
  state: PullState
  passed: number
  failed: number
  running: number
  total: number
  review?: CheckResult
  liveTest?: 'needed' | 'not needed'
  merge?: 'auto' | 'queued'
  title?: string
}

export type RateWindow = { kind: string; percentUsed: number; resetsAt?: number }

export type AccountLimits = { at?: number; windows: RateWindow[] }

export type Account = { name: string; label: string; limits?: AccountLimits }

export type Accounts = { switchboard: string | undefined; newForks: string; accounts: Account[] }

export type StrayPull = { url: string; number: number; author: string; session?: string; detail: PullDetail }

export type ModelChoice = { model?: string; effort?: 'low' | 'medium' | 'high' | 'xhigh' | 'max'; at: number }

export type ModelSeen = { model: string; effort?: string; at: number }

export type RunState = { state: string; pulls?: string[] }

export type ActionKind = 'search' | 'read' | 'edit' | 'shell' | 'other'

export type Doing = { counts: Partial<Record<ActionKind, number>>; recent: string[] }

export type Lit = { writing?: string; writingUnder?: string[] }

export type Tone = 'info' | 'good' | 'warn' | 'bad'

export type Verdict = 'pass' | 'fail' | 'skip'

export type Check = { id: string; text: string; detail?: string }

export type PageBlock =
  | { kind: 'kv'; rows: { label: string; value: string; tone?: Tone }[] }
  | { kind: 'checklist'; items: Check[] }
  | { kind: 'steps'; items: { text: string; state: 'done' | 'now' | 'todo' }[] }
  | { kind: 'links'; items: { label: string; url: string }[] }
  | { kind: 'callout'; tone: Tone; text: string }
  | { kind: 'actions'; items: { id: string; label: string }[] }

export type Page = { id: string; owner: string; title: string; tab?: string; blocks: PageBlock[] }

export type PageAnswer = { item: string; verdict: Verdict; note?: string; at_ms: number }

export type LivePage = { page: Page; set_ms: number; updated_ms: number; answers: PageAnswer[] }

export type HeldFail = { owner: string; page: string; item: string; line: string }

declare module 'claude-code' {
  interface PluginState {
    'qol-switchboard': {
      board: Shaped<Entry[]>
      confirming: string
      pulls: Pull[]
      writingTo: string
      writingSaid: { isUser: boolean; text: string }[]
      hookSaid: { seq: number; place: string; lines: string[] }
      pullDetails: Record<string, PullDetail>
      strayPulls: Record<string, StrayPull[]>
      strayCapped: Record<string, boolean>
      modelChoices: Record<string, ModelChoice>
      modelsSeen: Record<string, ModelSeen>
      newestAnswered: Record<string, string>
      forkStates: Record<string, RunState>
      accounts: Accounts
      idleShown: boolean
      openPullsShown: boolean
      focusDoing: Doing
      litRows: Lit
      freshReply: string
      focusShown: { id: string; prevId: string; agentId: string; key: string; rows: { isUser: boolean; text: string }[] }
      rowsCapped: boolean
      starting: string
      current: string
      pages: LivePage[]
      pageShown: string
      pageCursor: string
      pageNoting: string
      testNoting: string
      heldFails: HeldFail[]
      detailTick: number
      boardRev: number
      typedKey: string
    }
  }
}
