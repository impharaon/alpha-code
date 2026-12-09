// #2000 C1 review round 1: main runs a global install or an installed connector's declared add-on command outside the fence only
// when this call's approval covers it word for word. The policy records, per shell call, the install / add-on commands of a request
// the user is asked about (the call runs only after they approve it) or that a saved 「始终允许」 answered (policy/index.ts); the
// prepared-shell delegate takes it once when it asks main to authorize the call (hub-bridge.ts). A call with no record — an
// unattended run, a tier that never asks — gives main nothing, and the command keeps the fence. In memory only, bounded.
const LIMIT = 256
const approvals = new Map<string, readonly (readonly string[])[]>()

const keyOf = (call: { sessionID: string; messageID: string; callID: string }) => JSON.stringify([call.sessionID, call.messageID, call.callID])

export function recordInstallApproval(call: { sessionID: string; messageID: string; callID: string }, commands: readonly (readonly string[])[]) {
  const key = keyOf(call)
  approvals.delete(key)
  if (!commands.length) return
  approvals.set(key, commands)
  for (const oldest of approvals.keys()) {
    if (approvals.size <= LIMIT) break
    approvals.delete(oldest)
  }
}

export function takeInstallApproval(call: { sessionID: string; messageID: string; callID: string }): readonly (readonly string[])[] {
  const key = keyOf(call)
  const commands = approvals.get(key) ?? []
  approvals.delete(key)
  return commands
}
