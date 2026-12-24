// north-star:codepuppy-owned — Code Puppy 自有文件,住在上游包目录里(ADR-043)。
//
// `engine.permission.v1` (native upgrade design §4.3 ⑥): how long this engine took to put together which tools the model may
// see and use, said once for every model step.
//
// It is the sum of two parts on one clock: the engine's own tool snapshot (core session/context.ts, tool.ts) and Code Puppy's
// policy in the request hook (ext policy/index.ts). What happens in between is not in it: other hooks, waiting for a person,
// the network, starting tools and running them. The engine and the extension are two bundles in one process, each with a copy
// of this module, so what they share hangs on globalThis.
//
// Only a host that reads the frame is sent one: its end of the pipe names the diagnostics it reads as
// `process.parentPort.diagnostics` (codepuppy-desktop crates/codepuppy-engine assets/pipe-parent-port.mjs). Nothing here
// can change or fail a request.

export const ENGINE_PERMISSION = "engine.permission.v1"

/**
 * `hit`: what was put together for an earlier step still held. `miss`: something it rests on had changed, and it was put
 * together again. `bypass`: the policy's rules were not in place, and the tools were judged for this request alone.
 */
export type PermissionCache = "hit" | "miss" | "bypass"
export type PermissionOutcome = "ok" | "cancelled" | "failed"

/** No session, content, path or policy: a step is known by the ID of the message it answers, which says nothing itself. */
export type EnginePermission = {
  readonly type: typeof ENGINE_PERMISSION
  /** Numbers the model steps this engine has told of; the pipe makes it the envelope's request ID. */
  readonly id: number
  readonly stepId: string
  readonly durationUs: number
  readonly cacheResult: PermissionCache
  readonly outcome: PermissionOutcome
}

type Step = {
  ms: number
  cache: PermissionCache
  /** The policy's part: not reached, running since then, or over. */
  policy: "waiting" | { readonly since: number } | "done" | "failed"
}
type Shared = { readonly open: Map<string, Step>; readonly told: Map<string, string>; count: number }
type Host = { readonly diagnostics?: readonly string[]; postMessage(message: EnginePermission): void }

/** Sessions whose last step is remembered, so that a retry of it is not told again. */
const REMEMBERED = 512
const KEY = Symbol.for("codepuppy.permission-timing")
const WEIGHT: Record<PermissionCache, number> = { hit: 0, miss: 1, bypass: 2 }

const shared = () => ((globalThis as { [KEY]?: Shared })[KEY] ??= { open: new Map(), told: new Map(), count: 0 })
const reader = () => {
  const port = (process as { parentPort?: Host }).parentPort
  return port?.diagnostics?.includes(ENGINE_PERMISSION) ? port : undefined
}
const add = (step: Step, since: number, cache: PermissionCache) => {
  step.ms += performance.now() - since
  if (WEIGHT[cache] > WEIGHT[step.cache]) step.cache = cache
}

/** The engine's part of each tool snapshot, for as long as the snapshot lives. */
const snapshots = new WeakMap<object, Pick<Step, "ms" | "cache">>()

/** The engine put `tools` together, which took since `since` (`performance.now()`). */
export function toolsAssembled(tools: object, since: number, cache: PermissionCache): void {
  if (reader()) snapshots.set(tools, { ms: performance.now() - since, cache })
}

/**
 * The engine begins to put together the request of the model step that answers `stepId`, with `tools`. The result is called
 * when the request hooks have ended, and tells the host of the step. A step whose policy part never began is not told of: its
 * tools were not put together. Neither is a retry of the step told of last.
 */
export function permissionStep(sessionID: string, stepId: string | undefined, tools: object | undefined) {
  const host = reader()
  const snapshot = tools && snapshots.get(tools)
  if (!host || !snapshot || stepId === undefined) return
  const { open, told } = shared()
  const step: Step = { ...snapshot, policy: "waiting" }
  open.set(sessionID, step)
  return (interrupted: boolean): void => {
    if (open.get(sessionID) === step) open.delete(sessionID)
    if (step.policy === "waiting" || told.get(sessionID) === stepId) return
    const running = typeof step.policy === "object" ? step.policy : undefined
    if (running) add(step, running.since, step.cache)
    const outcome = step.policy === "done" ? "ok" : running && interrupted ? "cancelled" : "failed"
    told.delete(sessionID)
    told.set(sessionID, stepId)
    if (told.size > REMEMBERED) told.delete(told.keys().next().value!)
    try {
      host.postMessage({ type: ENGINE_PERMISSION, id: ++shared().count, stepId, durationUs: Math.round(step.ms * 1_000), cacheResult: step.cache, outcome })
    } catch (error) {
      console.error(`[codepuppy] a diagnostic was not sent: ${error instanceof Error ? error.message : String(error)}`)
    }
  }
}

/** The extension's part of the step `sessionID` is in: `work` applies the policy to the request's tools. */
export async function permissionPolicy(sessionID: string, work: () => Promise<PermissionCache>): Promise<void> {
  const step = shared().open.get(sessionID)
  const since = performance.now()
  if (step) step.policy = { since }
  let ended: Step["policy"] = "failed"
  let cache: PermissionCache = "hit"
  try {
    cache = await work()
    ended = "done"
  } finally {
    if (step) {
      add(step, since, cache)
      step.policy = ended
    }
  }
}
