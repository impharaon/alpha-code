import { setSystemTime } from "bun:test"
import type { Plugin } from "@opencode/plugin"
import { createNetworkEgressActivity } from "../../host/main/network-egress-activity"
import { UNSANDBOXED_AGENT } from "../../host/shared/permission-tier"
import { activitySession, type NetworkActivityReply, type NetworkOutbound, type RuntimeTier } from "../../host/shared/network-egress-wire"
import { createNetworkEgress } from "../network-egress"
import { registerExecutionPolicy, type ExecutionBinding } from "./execution"

type Place = { directory: string }
type Event = { type: string; data: Record<string, unknown>; location?: Place; created: number }
type Hook = (event: Record<string, unknown>) => unknown

/**
 * One engine process as the extension sees it, with the older macOS host beside it. Every Location hears the events of all of them. What a
 * Location runs is gone with it and nobody is told, except that it closes (`LocationLifecycle.shutdown`, before its plugins are unloaded).
 */
export function engineProcess() {
  const listeners = new Set<{ hear(event?: Event): void }>()
  const sessions = new Map<string, { directory: string; parentID?: string }>()
  const shells = new Map<string, { directory: string; sessionID: string }>()
  const bindings = new Map<string, ExecutionBinding>()
  const opened = new Map<string, Map<string, Hook>>()
  const engine = {
    bindings,
    sessions,
    /** What runs, by shell id. */
    shells,
    /** `session.get` answers nothing. */
    isLookUpBroken: false,
    /** The Location that is behind: it hears of nothing until another one is. */
    late: undefined as string | undefined,
    catchUp(late?: string) {
      engine.late = late
      for (const listener of listeners) listener.hear()
    },
    publish(type: string, data: Record<string, unknown>, location?: Place) {
      setSystemTime(new Date(Date.now() + 1))
      const event = { type, data, created: Date.now(), ...(location ? { location } : {}) }
      for (const listener of [...listeners]) listener.hear(event)
    },
    /** A command begins in `directory`. Of one that no call started the event does not say where: it need not name a Location. */
    start(shellID: string, directory: string, sessionID: string, { callID, isHeard = true }: { callID?: string; isHeard?: boolean } = {}) {
      shells.set(shellID, { directory, sessionID })
      if (isHeard) engine.publish("shell.created", { info: { id: shellID, metadata: { sessionID, ...(callID ? { callID } : {}) } } }, callID ? { directory } : undefined)
    },
    end(shellID: string) {
      shells.delete(shellID)
      engine.publish("shell.exited", { id: shellID, status: "exited" })
      engine.publish("shell.deleted", { id: shellID })
    },
    move(sessionID: string, directory: string) {
      engine.sessions.get(sessionID)!.directory = directory
      engine.publish("session.moved", { sessionID, location: { directory } }, { directory })
    },
    async settled() {
      for (let turn = 0; turn < 6; turn++) await new Promise((resolve) => setImmediate(resolve))
    },
    /** As `pass` of `network-egress-approval.ts`: whether a connection goes through without a question. */
    async passes() {
      const { complete, activities } = host.snapshot()
      if (!complete || !activities.length) return false
      const tiers = await Promise.all(activities.map((activity) => host.tier(activitySession(activity))))
      return tiers.every((tier) => tier === "allow" || tier === "unsandboxed")
    },
    shellsAtHost: () => host.snapshot().activities.flatMap((activity) => activity.kind === "shell" ? [`${activity.session.directory} ${activity.shellID}`] : []),
    async chat(sessionID: string, directory: string, tier: RuntimeTier) {
      sessions.set(sessionID, { directory })
      await host.setTier({ generation: 1, directory, sessionID }, tier)
    },
    async open(directory: string) {
      const context = contextOf(directory)
      opened.set(directory, hooksOf.get(context)!)
      return { directory, context, hooks: hooksOf.get(context)!, unload: await load(context) }
    },
    /** The hooks of the Location that is open there now. */
    hooksAt: (directory: string) => opened.get(directory)!,
    /** The Location goes with all it runs. */
    async close(location: Awaited<ReturnType<typeof engine.open>>) {
      engine.publish("location.shutdown", {}, { directory: location.directory })
      await location.unload()
      for (const [shellID, shell] of shells) if (shell.directory === location.directory) shells.delete(shellID)
    },
    /** The extension alone is loaded again; what the Location runs goes on. */
    async loadAgain(location: Awaited<ReturnType<typeof engine.open>>) {
      await location.unload()
      location.unload = await load(location.context)
    },
    /** A call of a tool that runs until `done` says what it returned. */
    call(directory: string, sessionID: string, callID: string, { location }: { location?: Place } = {}) {
      const result = Promise.withResolvers<unknown>()
      const ended = egress.run(directory, "shell", { sessionID, messageID: `msg_${callID}`, id: callID }, () => result.promise, location)
      return { done: async (metadata: Record<string, unknown> = {}) => { result.resolve({ metadata }); await ended } }
    },
  }
  const host = createNetworkEgressActivity()
  const waiting = new Map<number, (reply: NetworkActivityReply) => void>()
  let requests = 0
  const post = (message: NetworkOutbound) => {
    if (message.type === "codepuppy.network.activity.reply") waiting.get(message.id)?.(message)
    else egress.receive(message)
  }
  const egress = createNetworkEgress({
    log: () => {},
    send: (build) => new Promise((resolve) => {
      const id = ++requests
      waiting.set(id, resolve)
      host.receive(build(id), post)
    }),
  })
  host.attach(1, post, {
    session: async (ref) => {
      const session = sessions.get(ref.sessionID)
      return session?.directory === ref.directory ? { parentID: session.parentID } : undefined
    },
    // 404 for one that another Location runs or that is gone.
    shell: async (ref, id) => {
      const shell = shells.get(id)
      if (shell?.directory !== ref.directory) throw new Error("ShellNotFoundError")
      return shell.sessionID === ref.sessionID
    },
  })

  const hooksOf = new Map<Plugin.Context, Map<string, Hook>>()
  const contextOf = (directory: string) => {
    const hooks = new Map<string, Hook>()
    const hook = async (name: string, run: Hook) => { hooks.set(name, run) }
    const context = {
      location: { directory },
      event: { subscribe: (options: { types: string[]; signal: AbortSignal }) => subscribe(directory, options) },
      session: {
        hook,
        get: async ({ sessionID }: { sessionID: string }) => {
          const session = engine.isLookUpBroken ? undefined : sessions.get(sessionID)
          if (!session) throw new Error("Session.NotFoundError")
          return { id: sessionID, parentID: session.parentID, location: { directory: session.directory } }
        },
      },
      tool: { hook },
      permission: { hook },
    } as unknown as Plugin.Context
    hooksOf.set(context, hooks)
    return context
  }
  const load = async (context: Plugin.Context) => {
    const cleanups = [egress.watch(context), await registerExecutionPolicy(context, bindings)]
    return async () => { for (const cleanup of cleanups.reverse()) await cleanup() }
  }
  async function* subscribe(directory: string, { types, signal }: { types: string[]; signal: AbortSignal }) {
    const events: Event[] = []
    let wake = () => {}
    const listener = { hear(event?: Event) { if (event && types.includes(event.type)) events.push(event); wake() } }
    listeners.add(listener)
    signal.addEventListener("abort", () => { listeners.delete(listener); wake() })
    while (!signal.aborted) {
      const next = engine.late === directory ? undefined : events.shift()
      if (next) yield next
      else await new Promise<void>((resolve) => { wake = resolve })
    }
  }
  return engine
}

export const driving = (child: string, sessionID: string, agent: string = UNSANDBOXED_AGENT) => ({
  tool: "subagent", sessionID, agent, id: "call_1", messageID: "msg_driving", metadata: { sessionID: child, status: "running" },
})
