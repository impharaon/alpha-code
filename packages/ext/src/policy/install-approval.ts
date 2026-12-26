// #2000 C1 review round 1: main runs a global install or an installed connector's declared add-on command outside the fence only
// when this call's approval covers it word for word. The policy records, per shell call, the install / add-on commands of a request
// the user is asked about (the call runs only after they approve it) or that a saved 「始终允许」 answered (policy/index.ts); the
// prepared-shell delegate takes it once when it asks main to authorize the call (hub-bridge.ts). A call with no record — an
// unattended run, a tier that never asks — gives main nothing, and the command keeps the fence. In memory only, bounded.
//
// What came of it is kept here too: main says where the programs are once the command has ended, and an install that failed keeps
// the approval of its card, so that the same command in the same chat and folder is tried again without another one. What a saved
// 「始终允许」 or 启用 let run keeps nothing: it is taken back there, and then the next try is asked about (row 2 of the invariants).
import type { PackageInstallOutcome } from "@opencode/plugin/codepuppy-package-manager"

const LIMIT = 256
/** How a command ended: `stopped` by the user, or by itself. */
export type CommandEnd = "worked" | "failed" | "stopped"
type Call = { sessionID: string; messageID: string; callID: string }
type ApprovalSource = "card" | "saved"
/** `requests` is what its card stands for, in `cwd`: the whole line, and each of its installs. None where nobody saw one. */
type Approval = {
  commands: readonly (readonly string[])[]
  cwd: string
  requests: readonly (readonly string[])[]
  source: ApprovalSource
  isSaved: () => boolean
}
const approvals = new Map<string, Approval>()
/** The approved calls whose command was started: only one that the user let run has a result. */
const started = new Map<string, Approval>()
const outcomes = new Map<string, readonly PackageInstallOutcome[]>()
/** By chat and folder, the approved requests that failed, and the call that did last. */
const failed = new Map<string, Map<string, Call>>()
/** The folders of programs that main found on no PATH of the user. */
const folders = new Set<string>()

const keyOf = (call: Call) => JSON.stringify([call.sessionID, call.messageID, call.callID])
const placeOf = (sessionID: string, cwd: string) => JSON.stringify([sessionID, cwd])

function clearFailedRequests(sessionID: string, cwd: string, requests: readonly (readonly string[])[]) {
  const known = failed.get(placeOf(sessionID, cwd))
  if (!known) return
  for (const request of requests) known.delete(JSON.stringify(request))
}

function keep<Value>(all: Map<string, Value>, key: string, value: Value) {
  all.delete(key)
  all.set(key, value)
  for (const oldest of all.keys()) {
    if (all.size <= LIMIT) break
    all.delete(oldest)
  }
}

/**
 * The user is asked about `call`, or allowed what it does before. `card` is what the card of it stands for in `cwd`: `line` is every
 * command of the request, `installs` those of them whose words are `commands`; `isSaved` says whether the user allowed it for good.
 */
export function recordInstallApproval(
  call: Call,
  commands: readonly (readonly string[])[],
  card?: { cwd: string; line: readonly string[]; installs: readonly string[]; isSaved: () => boolean; saved?: boolean },
) {
  if (commands.length) {
    const requests = card ? [card.line, ...card.installs.map((install) => [install])] : []
    const source: ApprovalSource = !card || card.saved ? "saved" : "card"
    if (source === "saved" && card) clearFailedRequests(call.sessionID, card.cwd, requests)
    keep(approvals, keyOf(call), { commands, cwd: card?.cwd ?? "", requests, source, isSaved: card?.isSaved ?? (() => true) })
  } else approvals.delete(keyOf(call))
}

export function takeInstallApproval(call: Call): readonly (readonly string[])[] {
  const key = keyOf(call)
  const approval = approvals.get(key)
  approvals.delete(key)
  if (!approval) return []
  // When the user answered the card with "always allow", the rule is already saved when execution starts:
  // record `source: "saved"` now so revoking that rule mid-install never turns a failure into an "allow once" retry.
  const source: ApprovalSource = approval.source === "saved" || approval.isSaved() ? "saved" : "card"
  if (source === "saved") clearFailedRequests(call.sessionID, approval.cwd, approval.requests)
  keep(started, key, { ...approval, source })
  return approval.commands
}

export function recordInstallOutcome(call: Call, installs: readonly PackageInstallOutcome[]) {
  if (!installs.length) return
  keep(outcomes, keyOf(call), installs)
  for (const install of installs) if (install.hidden.length) folders.add(install.folder)
}

/**
 * The call has ended. `end` is undefined for a command that goes on in the background: that one is settled once its result is there. One
 * that worked needs no approval any more, and stopping one takes it back. An install that stayed in the fence did not work, whatever the shell says of the rest of the line.
 * Returns what main found where its installs go.
 */
export function settleInstall(call: Call, end: CommandEnd | undefined): readonly PackageInstallOutcome[] {
  if (end === undefined) return []
  const key = keyOf(call)
  const approval = started.get(key)
  const [place, requests] = [placeOf(call.sessionID, approval?.cwd ?? ""), (approval?.requests ?? []).map((request) => JSON.stringify(request))]
  const installs = outcomes.get(key) ?? []
  started.delete(key)
  outcomes.delete(key)
  if (end === "failed" || (end === "worked" && installs.some((install) => install.fenced))) {
    // Only a one-time card approval (`source === "card"`) establishes retry eligibility; a saved rule answers only while it stands.
    if (requests.length && approval?.source === "card" && !approval.isSaved())
      keep(failed, place, new Map([...(failed.get(place) ?? []), ...requests.map((request) => [request, call] as const)]))
  } else for (const request of requests) failed.get(place)?.delete(request)
  return installs
}

/**
 * The calls whose card allowed this very request in this chat and folder, or each install in it, when they failed and it has not
 * worked since. None when the user has to be asked.
 */
export function approvedBefore(sessionID: string, cwd: string, request: readonly string[]): readonly Call[] {
  const known = failed.get(placeOf(sessionID, cwd))
  if (known === undefined || !request.length) return []
  const whole = known.get(JSON.stringify(request))
  if (whole) return [whole]
  const parts = request.map((resource) => known.get(JSON.stringify([resource])))
  return parts.every((call) => call !== undefined) ? [...new Set(parts)] : []
}

/** Where shell commands find what was installed in a folder that is not on the PATH of the user. */
export function installedProgramFolders(): readonly string[] {
  return [...folders]
}
