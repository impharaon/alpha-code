import { randomUUID } from "node:crypto"
// Use the host constructor: local plugin reloads must not invalidate the shared tool schema.
import { Error } from "@opencode/plugin/promise/tool"
import type { Tool } from "../../schema/src/tool"
import { networkEgressNote } from "./context-injection"
import type { Plugin } from "@opencode/plugin"
import { createRunning, type Location, type RunningCommand } from "./policy/running"
import { activitySession, networkActivityKey, parseNetworkActivity, sessionRefKey, type EgressNotice, type SessionRef, type NetworkActivity, type NetworkActivityReply, type NetworkInbound, type NetworkOutbound } from "../host/shared/network-egress-wire"

// Core shallow-copies results before execute.after. An invocation-local marker survives that
// boundary and metadata spreads, without a serializable field or a shared-callID collision.
const RESULT_NOTICE = Symbol("network.egress.result")
type ResultNotice = { session: SessionRef; requests: string[]; hadMetadata: boolean }
// A failure reaches execute.after as the engine's own Tool.Error, rebuilt from the thrown one's message and metadata when
// the ext carries its own copy of the class (the shipped bundle, ADR-006); a symbol key does not survive that copy. The
// failure marker is a plain metadata entry, removed by `attachResult` before the engine records the failure.
const FAILURE_NOTICE = "codepuppyNetworkEgressNotice"
const failureNotice = (value: unknown): ResultNotice | undefined => {
  if (typeof value !== "object" || value === null) return undefined
  const notice = value as Partial<ResultNotice>
  const session = notice.session as Partial<SessionRef> | undefined
  if (typeof session?.generation !== "number" || typeof session.directory !== "string" || typeof session.sessionID !== "string") return undefined
  if (!Array.isArray(notice.requests) || !notice.requests.every((id) => typeof id === "string") || typeof notice.hadMetadata !== "boolean") return undefined
  return { session: { generation: session.generation, directory: session.directory, sessionID: session.sessionID }, requests: notice.requests, hadMetadata: notice.hadMetadata }
}
type Terminal =
  | { status: "completed"; result: { content?: unknown; metadata?: Record<string, unknown> } & Record<string, unknown> }
  | { status: "error"; error: Tool.Error }

export function createNetworkEgress(deps: {
  send(build: (id: number) => NetworkInbound): Promise<NetworkActivityReply | undefined>
  log(line: string): void
}) {
  const notices = new Map<string, Map<string, EgressNotice>>()
  let generation: number | undefined
  let seq = 0
  let queue = Promise.resolve()

  const wireActivity = (activity: NetworkActivity): NetworkActivity => activity.kind === "tool"
    ? { ...activity, ref: { ...activity.ref, generation: generation ?? 0 } }
    : { ...activity, session: { ...activity.session, generation: generation ?? 0 } }
  const wireCommand = ({ shellID, sessionID, locations }: RunningCommand): NetworkActivity =>
    ({ kind: "shell", session: { generation: generation ?? 0, directory: locations[0]!.directory, sessionID }, shellID })
  // While the owner of a command is unknown there is no whole report: the host goes on knowing that it does not know.
  const synchronize = async () => {
    if (running.unowned().length) await running.findOwners()
    queue = queue.then(async () => {
      if (generation === undefined || running.unowned().length) return
      const current = generation
      const activities = [...[...running.calls.values()].map((call) => wireActivity(call.activity)), ...[...running.commands.values()].map(wireCommand)]
      const reply = await deps.send((id) => ({ type: "codepuppy.network.snapshot", id, seq: ++seq, generation: current, activities }))
      if (!reply?.ok) deps.log("network egress: full activity snapshot unavailable")
    }).catch(() => { deps.log("network egress: full activity snapshot failed") })
    return queue
  }
  const update = (op: "enter" | "leave", activity: NetworkActivity, isComplete = true) => {
    queue = queue.then(async () => {
      if (generation === undefined) return
      // A number left out tells the host that something is missing: it takes nothing as complete until the next whole report.
      if (!isComplete) seq++
      const reply = await deps.send((id) => ({ type: "codepuppy.network.activity", id, seq: ++seq, op, activity: wireActivity(activity) }))
      if (!reply?.ok) {
        deps.log("network egress: activity delivery unavailable")
        void synchronize()
      }
    }).catch(() => { deps.log("network egress: activity delivery failed"); void synchronize() })
    return queue
  }
  const running = createRunning((op, command) => void update(op, wireCommand(command), command.owner === "known"))
  // `#1757`:每个请求按它最后一次通知的态与原因取已登记的那一句;同一句只说一次。
  const notesFor = (session: SessionRef, requests: string[]) => {
    const current = notices.get(sessionRefKey(session))
    const sentences = requests.flatMap((id) => {
      const notice = current?.get(id)
      if (!notice || notice.state === "allowed") return []
      return [notice.state === "denied" ? networkEgressNote("denied", notice.detail) : networkEgressNote(notice.state)]
    })
    return [...new Set(sentences)]
  }
  const consume = (session: SessionRef, requests: string[]) => {
    const current = notices.get(sessionRefKey(session))
    requests.forEach((id) => { if (current?.get(id)?.state !== "waiting") current?.delete(id) })
    if (!current?.size) notices.delete(sessionRefKey(session))
  }
  const stamp = (activity: NetworkActivity, value: unknown, failed: boolean) => {
    const session = activitySession(wireActivity(activity))
    const requests = [...(notices.get(sessionRefKey(session))?.values() ?? [])]
      .filter((notice) => notice.activities.some((item) => networkActivityKey(item) === networkActivityKey(wireActivity(activity))))
      .map((notice) => notice.requestID)
    if (!requests.length) return value
    if (failed) {
      const error = value instanceof Error ? value : new Error({ message: value instanceof globalThis.Error ? value.message : String(value), error: value })
      const marker: ResultNotice = { session, requests, hadMetadata: error.metadata !== undefined }
      return new Error({ message: error.message, ...(error.error === undefined ? {} : { error: error.error }), metadata: { ...error.metadata, [FAILURE_NOTICE]: marker } })
    }
    if (!value || typeof value !== "object") return value
    const original = "metadata" in value ? value.metadata as Record<string, unknown> | undefined : undefined
    const metadata = { ...original, [RESULT_NOTICE]: { session, requests, hadMetadata: original !== undefined } }
    return { ...value, metadata }
  }
  return {
    receive(message: NetworkOutbound) {
      if (message.type === "codepuppy.network.attached") {
        if (generation !== message.generation) notices.clear()
        generation = message.generation
        void synchronize()
        return true
      }
      if (message.type === "codepuppy.network.snapshot.request") {
        if (message.generation === generation) void synchronize()
        return true
      }
      if (message.type === "codepuppy.network.notice") {
        if (message.state === "allowed") {
          notices.forEach((current) => { current.delete(message.requestID) })
          return true
        }
        message.sessions.filter((session) => session.generation === generation).forEach((session) => {
          const key = sessionRefKey(session)
          const current = notices.get(key) ?? new Map<string, EgressNotice>()
          current.set(message.requestID, message)
          notices.set(key, current)
        })
        return true
      }
      return false
    },
    attachResult(event: Terminal) {
      if (event.status === "error") {
        const { [FAILURE_NOTICE]: carried, ...rest } = event.error.metadata ?? {}
        const marker = failureNotice(carried)
        if (!marker) return false
        const requests = marker.requests.filter((id) => notices.get(sessionRefKey(marker.session))?.has(id))
        // The incoming class: Core recognises its errors by class (as policy/display.ts and secret-mask.ts rebuild them).
        const Constructor = event.error.constructor as typeof Error
        const cause = event.error.error
        // Core derives the model-visible failure from a cause with a message, and from this error's message otherwise
        // (to-session-error.ts), so the notice travels in that cause's message too; the original stays its `cause`.
        const causeMessage = cause instanceof globalThis.Error ? cause.message : cause === undefined ? "" : String(cause)
        const note = notesFor(marker.session, requests).join("\n\n")
        const noted = (message: string) => `${message}\n\n${note}`
        event.error = new Constructor({
          message: requests.length ? noted(event.error.message) : event.error.message,
          ...(cause === undefined ? {} : { error: requests.length && causeMessage ? new globalThis.Error(noted(causeMessage), { cause }) : cause }),
          ...(marker.hadMetadata || Object.keys(rest).length ? { metadata: rest } : {}),
        })
        if (!requests.length) return false
        consume(marker.session, requests)
        return true
      }
      const metadata = event.result.metadata as (Record<string, unknown> & { [RESULT_NOTICE]?: ResultNotice }) | undefined
      const marker = metadata?.[RESULT_NOTICE]
      if (!marker) return false
      delete metadata![RESULT_NOTICE]
      if (!marker.hadMetadata && !Object.keys(metadata!).length) delete event.result.metadata
      const requests = marker.requests.filter((id) => notices.get(sessionRefKey(marker.session))?.has(id))
      if (!requests.length) return false
      const content = event.result.content
      const notes = notesFor(marker.session, requests)
      const parts = notes.map((text) => ({ type: "text" as const, text }))
      event.result = { ...event.result, content: Array.isArray(content) ? [...content, ...parts] : typeof content === "string" ? `${content}\n\n${notes.join("\n\n")}` : parts }
      consume(marker.session, requests)
      return true
    },
    context(directory: string, event: { sessionID: string; system: Array<{ type: "text"; text: string }> }) {
      if (generation === undefined) return
      const session = { generation, directory, sessionID: event.sessionID }
      const current = notices.get(sessionRefKey(session))
      if (!current?.size) return
      for (const text of notesFor(session, [...current.keys()])) event.system.push({ type: "text", text })
      consume(session, [...current.keys()])
    },
    async run(directory: string, tool: string, context: Record<string, unknown>, execute: () => Promise<unknown>, location: Location = { directory }) {
      const activity = parseNetworkActivity({ kind: "tool", invocationID: randomUUID(), ref: { generation: generation ?? 0, directory, sessionID: context.sessionID, messageID: context.messageID, callID: context.id }, tool })
      if (activity?.kind !== "tool") return execute()
      running.calls.set(activity.invocationID, { activity, location })
      await update("enter", activity)
      const outcome = await Promise.resolve().then(execute).then((value) => ({ ok: true as const, value }), (error: unknown) => ({ ok: false as const, error }))
      const metadata = outcome.ok ? (outcome.value as { metadata?: { status?: unknown; shellID?: unknown } } | undefined)?.metadata : undefined
      if (metadata?.status === "running" && typeof metadata.shellID === "string")
        running.began({ shellID: metadata.shellID, sessionID: activity.ref.sessionID, callID: activity.ref.callID, locations: [location], owner: "known" })
      running.calls.delete(activity.invocationID)
      await update("leave", activity)
      if (!outcome.ok) throw stamp(activity, outcome.error, true)
      return stamp(activity, outcome.value, false)
    },
    watch(context: Plugin.Context) {
      void synchronize()
      return running.watch(context)
    },
    settled: () => queue,
  }
}
