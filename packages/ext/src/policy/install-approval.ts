// #2000 C1 review round 1: main runs a global install or an installed connector's declared add-on command outside the fence only
// when this call's approval covers it word for word. The policy records, per shell call, the install / add-on commands of a request
// the user is asked about (the call runs only after they approve it) or that a saved 「始终允许」 answered (policy/index.ts); the
// prepared-shell delegate takes it once when it asks main to authorize the call (hub-bridge.ts). A call with no record — an
// unattended run, a tier that never asks — gives main nothing, and the command keeps the fence. In memory only, bounded.
//
// What came of it is kept here too: main says where the programs are once the command has ended, and an install that failed keeps
// its approval, so that the same command in the same chat is tried again without another card.
import type { PackageInstallOutcome } from "@opencode/plugin/codepuppy-package-manager"

const LIMIT = 256
type Call = { sessionID: string; messageID: string; callID: string }
/** `requests` is what its card stands for: the whole line, and each of its installs. */
type Approval = { commands: readonly (readonly string[])[]; requests: readonly (readonly string[])[] }
const approvals = new Map<string, Approval>()
/** The approved calls whose command was started: only one that the user let run has a result. */
const started = new Map<string, Approval["requests"]>()
const outcomes = new Map<string, readonly PackageInstallOutcome[]>()
/** By chat, the approved requests that failed. */
const failed = new Map<string, Set<string>>()
/** The folders of programs that main found on no PATH of the user. */
const folders = new Set<string>()

const keyOf = (call: Call) => JSON.stringify([call.sessionID, call.messageID, call.callID])

function keep<Value>(all: Map<string, Value>, key: string, value: Value) {
  all.delete(key)
  all.set(key, value)
  for (const oldest of all.keys()) {
    if (all.size <= LIMIT) break
    all.delete(oldest)
  }
}

/** `line` is every command of the request, `installs` those of them whose words are `commands`. */
export function recordInstallApproval(call: Call, commands: readonly (readonly string[])[], line: readonly string[] = [], installs: readonly string[] = []) {
  if (commands.length) keep(approvals, keyOf(call), { commands, requests: [line, ...installs.map((install) => [install])] })
  else approvals.delete(keyOf(call))
}

export function takeInstallApproval(call: Call): readonly (readonly string[])[] {
  const key = keyOf(call)
  const approval = approvals.get(key)
  approvals.delete(key)
  if (!approval) return []
  keep(started, key, approval.requests)
  return approval.commands
}

export function recordInstallOutcome(call: Call, installs: readonly PackageInstallOutcome[]) {
  if (!installs.length) return
  keep(outcomes, keyOf(call), installs)
  for (const install of installs) if (install.hidden.length) folders.add(install.folder)
}

/**
 * The call has ended. `succeeded` is undefined for a command that goes on in the background. A command the user stopped never gets
 * here, so stopping it takes the approval back. An install that stayed in the fence did not work, whatever the shell says of the rest
 * of the line. Returns what main found where its installs go.
 */
export function settleInstall(call: Call, succeeded: boolean | undefined): readonly PackageInstallOutcome[] {
  const key = keyOf(call)
  const requests = (started.get(key) ?? []).map((request) => JSON.stringify(request))
  const installs = outcomes.get(key) ?? []
  started.delete(key)
  outcomes.delete(key)
  const worked = succeeded && !installs.some((install) => install.fenced)
  if (worked === false && requests.length) keep(failed, call.sessionID, new Set([...(failed.get(call.sessionID) ?? []), ...requests]))
  if (worked) for (const request of requests) failed.get(call.sessionID)?.delete(request)
  return installs
}

/** Whether the user allowed this very request in this chat, or each install in it, and it failed and has not worked since. */
export function approvedBefore(sessionID: string, request: readonly string[]): boolean {
  const known = failed.get(sessionID)
  if (known === undefined || !request.length) return false
  return known.has(JSON.stringify(request)) || request.every((resource) => known.has(JSON.stringify([resource])))
}

/** Where shell commands find what was installed in a folder that is not on the PATH of the user. */
export function installedProgramFolders(): readonly string[] {
  return [...folders]
}
