import type { Plugin } from "@opencode/plugin"
import { registerFenceDecider } from "../../../util/src/codepuppy-execution"
import { UNSANDBOXED_AGENT } from "../../host/shared/permission-tier"
import { heard, running } from "./running"

export type ExecutionBinding = {
  root: string
  tier: string
  drivingCallID: string
  drivingSessionID: string
  drivingMessageID: string
  /** When it was sent on, or its turn began or ended last. */
  since?: number
  isAtWork?: boolean
}

/** Bind subagents to the invoking step; a Session's mutable current agent is never consulted. */
export async function registerExecutionPolicy(context: Plugin.Context, bindings: Map<string, ExecutionBinding>) {
  await context.permission.hook("evaluate", (event) => {
    if (event.action === "subagent" && event.resources.includes(UNSANDBOXED_AGENT)) event.effect = "deny"
  })
  const { wakes } = running()
  /** It goes on under the step that started it as long as anything can wake it: its own turn, a job or message of its own, a subagent below it. */
  const letGo = (child: string) => {
    if (bindings.get(child)?.isAtWork || [...wakes.values()].includes(child)) return
    if (![...bindings.values()].some((below) => below.drivingSessionID === child)) bindings.delete(child)
  }
  // The engine's own list. What ended while no Location was open to hear of it is not in it.
  await context.session.hook("experimental.idle", ({ sessionID, background }) => {
    if (!background.some((job) => job.sessionID === sessionID)) for (const [id, woken] of wakes) if (woken === sessionID) wakes.delete(id)
  })
  const tierOf = async (call: { sessionID: string; agent: string }) => {
    const session = await context.session.get({ sessionID: call.sessionID }).catch(() => undefined)
    if (!session) return
    return session.parentID ? bindings.get(call.sessionID) : { root: call.sessionID, tier: call.agent }
  }
  const dispose = registerFenceDecider(context.location.directory, async (origin) => {
    const binding = await tierOf(origin)
    return binding?.tier === UNSANDBOXED_AGENT
      ? { candidate: true, rootSessionID: binding.root }
      : { candidate: false, reason: "tier" }
  })
  await context.tool.hook("execute.progress", async (event) => {
    const child = event.metadata.sessionID
    if (event.tool !== "subagent" || typeof child !== "string" || event.metadata.status !== "running") return
    const binding = await tierOf(event)
    if (!binding) return
    bindings.set(child, {
      root: binding.root,
      tier: binding.tier,
      since: Date.now(),
      isAtWork: bindings.get(child)?.isAtWork,
      drivingCallID: event.id,
      drivingSessionID: event.sessionID,
      drivingMessageID: event.messageID,
    })
  })
  await context.tool.hook("execute.after", async (event) => {
    if (event.tool !== "subagent" || (event.status !== "error" && event.result.metadata?.status === "running")) return
    await heard()
    for (const [child, binding] of bindings)
      if (
        binding.drivingCallID === event.id &&
        binding.drivingSessionID === event.sessionID &&
        binding.drivingMessageID === event.messageID
      )
        letGo(child)
  })
  const events = new AbortController()
  void (async () => {
    const turns = ["session.execution.started", "session.execution.succeeded", "session.execution.failed", "session.execution.interrupted"] as const
    const words = ["session.inbox.enqueued", "session.inbox.delivered", "session.inbox.cancelled", "experimental.job.updated"] as const
    for await (const event of context.event.subscribe({ types: [...turns, ...words], signal: events.signal })) {
      if (event.type === "experimental.job.updated") {
        const { id, sessionID, status } = event.data.info
        if (status === "running") wakes.set(id, sessionID)
        else wakes.delete(id)
      } else if (event.type === "session.inbox.enqueued") wakes.set(event.data.inboxID, event.data.sessionID)
      else if (event.type === "session.inbox.delivered" || event.type === "session.inbox.cancelled") wakes.delete(event.data.inboxID)
      else {
        const child = event.data.sessionID
        const binding = bindings.get(child)
        // What was said of an earlier turn says nothing about what the subagent does since.
        if (!binding || event.created < (binding.since ?? 0)) continue
        Object.assign(binding, { since: event.created, isAtWork: event.type === "session.execution.started" })
        letGo(child)
      }
    }
  })().catch(() => {
    if (!events.signal.aborted) console.warn("execution policy: Session lifecycle subscription ended")
  })
  return () => {
    events.abort()
    dispose()
  }
}
