import { setSystemTime } from "bun:test"
import type { Plugin } from "@opencode/plugin"
import { createNetworkEgressActivity } from "../../host/main/network-egress-activity"
import { UNSANDBOXED_AGENT } from "../../host/shared/permission-tier"
import { activitySession, type NetworkActivityReply, type NetworkOutbound, type RuntimeTier } from "../../host/shared/network-egress-wire"
import { createNetworkEgress } from "../network-egress"
import { registerExecutionPolicy, type ExecutionBinding } from "./execution"
import { running } from "./running"

type Place = { directory: string }
type Event = { type: string; data: Record<string, unknown>; location?: Place; created: number }
type Hook = (event: Record<string, unknown>) => unknown
/** A Location from its opening to its closing: an old and a new one of the same folder are two. */
export type Opening = { readonly directory: string; readonly context: Plugin.Context; readonly hooks: Map<string, Hook>; unload: () => Promise<void> }

/**
 * One engine process as the extension sees it, with the older macOS host beside it. Every Location hears the events of all of them. What a
 * Location runs is gone with it, after it was closed and its plugins were unloaded, and of a command no event says so. Who waits for it is
 * told and woken. (OpenCode 2.6.7; the case "the engine's own order" of execution.test.ts has the same from the engine itself.)
 */
export function engineProcess() {
  const listeners = new Set<{ hear(event?: Event): void }>()
  const sessions = new Map<string, { directory: string; parentID?: string }>()
  const shells = new Map<string, { home: Opening; sessionID: string }>()
  const bindings = new Map<string, ExecutionBinding>()
  const openings = new Set<Opening>()
  const evicted = new Set<Opening>()
  /** What runs in the background, by its id, and whom its end wakes. */
  const jobs = new Map<string, string>()
  const atWork = new Set<string>()
  const inbox = new Map<string, string>()
  let messages = 0

  const newest = (directory: string) => [...openings].filter((opening) => opening.directory === directory).at(-1)!
  const isBelow = (sessionID: string, ancestor: string): boolean => sessionID === ancestor || (sessions.get(sessionID)?.parentID !== undefined && isBelow(sessions.get(sessionID)!.parentID!, ancestor))
  const job = (id: string, sessionID: string, status: "running" | "completed" | "cancelled") => {
    if (status === "running") jobs.set(id, sessionID)
    else if (!jobs.delete(id)) return
    engine.publish("experimental.job.updated", { info: { id, sessionID, status } })
  }
  const enqueue = (sessionID: string) => {
    const inboxID = `msg_${++messages}`
    inbox.set(inboxID, sessionID)
    engine.publish("session.inbox.enqueued", { sessionID, inboxID })
  }
  const deliver = (sessionID: string) => {
    for (const [inboxID, reader] of inbox)
      if (reader === sessionID && inbox.delete(inboxID)) engine.publish("session.inbox.delivered", { sessionID, inboxID })
  }
  const wake = (sessionID: string) => {
    if (atWork.has(sessionID)) return
    atWork.add(sessionID)
    engine.publish("session.execution.started", { sessionID })
    deliver(sessionID)
  }
  /** The word of it comes first, then its end, then the turn that reads the word. */
  const settle = (shellID: string, status: "completed" | "cancelled") => {
    const sessionID = jobs.get(shellID)
    if (!sessionID) return
    enqueue(sessionID)
    job(shellID, sessionID, status)
    wake(sessionID)
  }

  const engine = {
    bindings,
    sessions,
    /** What runs, by shell id. */
    shells,
    jobs,
    atWork,
    inbox,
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
    /**
     * A command begins in `place`. That one says so itself before, and the event names its folder; `saidBy` leaves the first or both out.
     * One in the background wakes its session when it ends.
     */
    start(shellID: string, place: string | Opening, sessionID: string, { callID, isHeard = true, saidBy = "Location", isJob = false }: { callID?: string; isHeard?: boolean; saidBy?: "Location" | "event" | "nobody"; isJob?: boolean } = {}) {
      const home = typeof place === "string" ? newest(place) : place
      shells.set(shellID, { home, sessionID })
      if (saidBy === "Location") running().claims(shellID, home.context.location)
      if (isHeard) engine.publish("shell.created", { info: { id: shellID, metadata: { sessionID, ...(callID ? { callID } : {}) } } }, saidBy === "nobody" ? undefined : { directory: home.directory })
      if (isJob) job(shellID, sessionID, "running")
    },
    end(shellID: string) {
      shells.delete(shellID)
      engine.publish("shell.exited", { id: shellID, status: "exited" })
      settle(shellID, "completed")
      engine.publish("shell.deleted", { id: shellID })
    },
    move(sessionID: string, directory: string) {
      engine.sessions.get(sessionID)!.directory = directory
      engine.publish("session.moved", { sessionID, location: { directory } }, { directory })
    },
    /** A step of `parent` calls a subagent. */
    async sends(child: string, parent: string, agent?: string) {
      await engine.hooksAt(sessions.get(parent)!.directory).get("execute.progress")!(driving(child, parent, agent))
      enqueue(child)
      job(child, parent, "running")
      wake(child)
    },
    /** The turn of a subagent ends. Whom it works for is told and woken, and it goes on by itself when a word came for it by then. */
    async ends(sessionID: string, how: "succeeded" | "failed" | "interrupted", meanwhile = () => {}) {
      if (how === "succeeded") {
        const background = [...jobs].filter(([, owner]) => isBelow(owner, sessionID)).map(([id, owner]) => ({ kind: "shell", sessionID: owner, shellID: id, command: "" }))
        await engine.hooksAt(sessions.get(sessionID)!.directory).get("experimental.idle")!({ sessionID, background })
      }
      meanwhile()
      engine.publish(`session.execution.${how}`, { sessionID })
      atWork.delete(sessionID)
      const { parentID } = sessions.get(sessionID)!
      if (parentID) {
        enqueue(parentID)
        job(sessionID, parentID, how === "succeeded" ? "completed" : "cancelled")
        if (atWork.has(parentID)) deliver(parentID)
        else wake(parentID)
      }
      if (how !== "interrupted" && [...inbox.values()].includes(sessionID)) wake(sessionID)
    },
    deliver,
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
      const opening: Opening = { directory, context, hooks: hooksOf.get(context)!, unload: await load(context) }
      openings.add(opening)
      return opening
    },
    openings,
    /** The hooks of the Location that is open there now. */
    hooksAt: (directory: string) => newest(directory).hooks,
    /** The Location is over for all but the step that still works in it. */
    evict(opening: Opening) {
      if (evicted.has(opening)) return
      evicted.add(opening)
      engine.publish("location.shutdown", {}, { directory: opening.directory })
    },
    /** The Location goes with all it runs. */
    async close(opening: Opening) {
      engine.evict(opening)
      await opening.unload()
      openings.delete(opening)
      for (const [shellID, shell] of shells)
        if (shell.home === opening) {
          shells.delete(shellID)
          settle(shellID, "cancelled")
        }
    },
    /** The extension alone is loaded again; what the Location runs goes on. */
    async loadAgain(opening: Opening) {
      await opening.unload()
      opening.unload = await load(opening.context)
    },
    /** A call of a tool that runs until `done` says what it returned. */
    call(place: string | Opening, sessionID: string, callID: string) {
      const home = typeof place === "string" ? newest(place) : place
      const result = Promise.withResolvers<unknown>()
      const ended = egress.run(home.directory, "shell", { sessionID, messageID: `msg_${callID}`, id: callID }, () => result.promise, home.context.location)
      return { home, done: async (metadata: Record<string, unknown> = {}) => { result.resolve({ metadata }); await ended } }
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
      if (shell?.home.directory !== ref.directory) throw new Error("ShellNotFoundError")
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
          const session = sessions.get(sessionID)
          if (!session) throw new Error("Session.NotFoundError")
          return { id: sessionID, parentID: session.parentID, location: { directory: session.directory } }
        },
      },
      tool: { hook },
      permission: { hook },
      // Its own one, which the engine closes when it gives the Location up.
      rpc: Object.assign(() => ({ isOpen: async () => { if ([...evicted].some((opening) => opening.context === context)) throw { type: "rpc.unavailable" }; return true } }), { register: async () => {} }),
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
  tool: "subagent", sessionID, agent, id: `call_${child}`, messageID: "msg_driving", metadata: { sessionID: child, status: "running" },
})
