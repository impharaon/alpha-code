import type { Plugin } from "@opencode/plugin"
import { registerFenceDecider } from "../../../util/src/codepuppy-execution"
import { UNSANDBOXED_AGENT } from "../../../ui-mac/src/shared/permission-tier"

export type ExecutionBinding = {
  directory: string
  root: string
  tier: string
  drivingCallID: string
  drivingSessionID: string
  drivingMessageID: string
}

/** Bind subagents to the invoking step; a Session's mutable current agent is never consulted. */
export async function registerExecutionPolicy(context: Plugin.Context, bindings: Map<string, ExecutionBinding>) {
  await context.permission.hook("evaluate", (event) => {
    if (event.action === "subagent" && event.resources.includes(UNSANDBOXED_AGENT)) event.effect = "deny"
  })
  const tierOf = async (call: { sessionID: string; agent: string }) => {
    const session = await context.session.get({ sessionID: call.sessionID }).catch(() => undefined)
    if (!session) return
    if (!session.parentID) return { directory: context.location.directory, root: call.sessionID, tier: call.agent }
    return bindings.get(call.sessionID)
  }
  const dispose = registerFenceDecider(context.location.directory, async (origin) => {
    const bound = await tierOf(origin)
    return bound?.tier === UNSANDBOXED_AGENT
      ? { candidate: true, rootSessionID: bound.root }
      : { candidate: false, reason: "tier" }
  })
  await context.tool.hook("execute.progress", async (event) => {
    if (
      event.tool !== "subagent" ||
      typeof event.metadata.sessionID !== "string" ||
      event.metadata.status !== "running"
    )
      return
    const bound = await tierOf(event)
    if (bound)
      bindings.set(event.metadata.sessionID, {
        ...bound,
        drivingCallID: event.id,
        drivingSessionID: event.sessionID,
        drivingMessageID: event.messageID,
      })
  })
  await context.tool.hook("execute.after", async (event) => {
    if (event.tool !== "subagent" || (event.status !== "error" && event.result.metadata?.status === "running")) return
    for (const [child, binding] of bindings)
      if (
        binding.drivingCallID === event.id &&
        binding.drivingSessionID === event.sessionID &&
        binding.drivingMessageID === event.messageID &&
        binding.directory === context.location.directory
      )
        bindings.delete(child)
  })
  const events = new AbortController()
  void (async () => {
    for await (const event of context.event.subscribe({
      types: ["session.execution.succeeded", "session.execution.failed", "session.execution.interrupted"],
      signal: events.signal,
    }))
      bindings.delete(event.data.sessionID)
  })().catch(() => {
    if (!events.signal.aborted) console.warn("execution policy: Session lifecycle subscription ended")
  })
  return () => {
    events.abort()
    dispose()
  }
}
