import type { Plugin } from "@opencode/plugin"
import { registerFenceDecider } from "../../../util/src/codepuppy-execution"
import { UNSANDBOXED_AGENT } from "../../host/shared/permission-tier"

export type ExecutionBinding = {
  directory: string
  workspaceID?: string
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
  // A subagent's turn ends while its own subagents and commands still run, and each of them wakes it again (OpenCode 2.6.7):
  // it goes on under the step that started it until it goes idle with nothing left.
  const working = new Set<string>()
  const bound = new Map<string, number>()
  const forget = (child: string) => {
    working.delete(child)
    bound.delete(child)
    bindings.delete(child)
  }
  await context.session.hook("experimental.idle", (event) => {
    if (event.background.length && bindings.has(event.sessionID)) working.add(event.sessionID)
    else working.delete(event.sessionID)
  })
  const tierOf = async (call: { sessionID: string; agent: string }) => {
    const session = await context.session.get({ sessionID: call.sessionID }).catch(() => undefined)
    if (!session) return
    if (!session.parentID)
      return {
        directory: context.location.directory,
        ...(context.location.workspaceID !== undefined ? { workspaceID: context.location.workspaceID } : {}),
        root: call.sessionID,
        tier: call.agent,
      }
    return bindings.get(call.sessionID)
  }
  const dispose = registerFenceDecider(context.location.directory, async (origin) => {
    const binding = await tierOf(origin)
    return binding?.tier === UNSANDBOXED_AGENT
      ? { candidate: true, rootSessionID: binding.root }
      : { candidate: false, reason: "tier" }
  })
  await context.tool.hook("execute.progress", async (event) => {
    if (
      event.tool !== "subagent" ||
      typeof event.metadata.sessionID !== "string" ||
      event.metadata.status !== "running"
    )
      return
    const binding = await tierOf(event)
    if (!binding) return
    bound.set(event.metadata.sessionID, Date.now())
    bindings.set(event.metadata.sessionID, {
      ...binding,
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
        binding.directory === context.location.directory &&
        binding.workspaceID === context.location.workspaceID &&
        (event.status === "error" || !working.has(child))
      )
        forget(child)
  })
  const events = new AbortController()
  void (async () => {
    for await (const event of context.event.subscribe({
      types: ["session.execution.succeeded", "session.execution.failed", "session.execution.interrupted"],
      signal: events.signal,
    })) {
      const child = event.data.sessionID
      const binding = bindings.get(child)
      if (
        !binding ||
        binding.directory !== context.location.directory ||
        binding.workspaceID !== context.location.workspaceID
      )
        continue
      // The end of an earlier turn says nothing about the call that continues the subagent since.
      if (event.created < (bound.get(child) ?? 0)) continue
      const nested = [...bindings.values()].some((binding) => binding.drivingSessionID === child)
      if (event.type === "session.execution.interrupted" || (!working.has(child) && !nested)) forget(child)
    }
  })().catch(() => {
    if (!events.signal.aborted) console.warn("execution policy: Session lifecycle subscription ended")
  })
  return () => {
    events.abort()
    dispose()
  }
}
