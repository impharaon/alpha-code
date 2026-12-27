import type { Plugin } from "@opencode/plugin"
import { registerFenceDecider } from "../../../util/src/codepuppy-execution"
import { UNSANDBOXED_AGENT } from "../../host/shared/permission-tier"
import { running, type Location } from "./running"

export type ExecutionBinding = {
  root: string
  tier: string
  drivingCallID: string
  drivingSessionID: string
  drivingMessageID: string
  /** When it was sent on, went to work or went idle last. */
  since?: number
  /**
   * Its turn ends while its own subagents, commands and jobs still run in this Location, and each of them wakes it again (OpenCode 2.6.7): it
   * goes on under the step that started it until it goes idle with nothing left.
   */
  waitsIn?: Location
}

/** Bind subagents to the invoking step; a Session's mutable current agent is never consulted. */
export async function registerExecutionPolicy(context: Plugin.Context, bindings: Map<string, ExecutionBinding>) {
  await context.permission.hook("evaluate", (event) => {
    if (event.action === "subagent" && event.resources.includes(UNSANDBOXED_AGENT)) event.effect = "deny"
  })
  const registry = running()
  registry.subagents = bindings
  const unwatch = registry.watch(context)
  await context.session.hook("experimental.idle", (event) => {
    const binding = bindings.get(event.sessionID)
    if (binding) Object.assign(binding, { since: Date.now(), waitsIn: event.background.length ? context.location : undefined })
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
        (event.status === "error" || !binding.waitsIn)
      )
        bindings.delete(child)
  })
  const events = new AbortController()
  void (async () => {
    for await (const event of context.event.subscribe({
      types: ["session.execution.started", "session.execution.succeeded", "session.execution.failed", "session.execution.interrupted"],
      signal: events.signal,
    })) {
      const child = event.data.sessionID
      const binding = bindings.get(child)
      // What was said of an earlier turn says nothing about what the subagent does since.
      if (!binding || event.created < (binding.since ?? 0)) continue
      if (event.type === "session.execution.started") {
        Object.assign(binding, { since: event.created, waitsIn: undefined })
        continue
      }
      // A turn that failed did not go idle, and one that moved names nothing of what runs in the other Location.
      binding.waitsIn ??= registry.waitsFor(child)
      const nested = [...bindings.values()].some((binding) => binding.drivingSessionID === child)
      if (event.type === "session.execution.interrupted" || (!binding.waitsIn && !nested)) bindings.delete(child)
    }
  })().catch(() => {
    if (!events.signal.aborted) console.warn("execution policy: Session lifecycle subscription ended")
  })
  return async () => {
    events.abort()
    dispose()
    await unwatch()
  }
}
