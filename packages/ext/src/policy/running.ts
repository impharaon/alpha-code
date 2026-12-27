import type { Plugin } from "@opencode/plugin"
import { parseNetworkActivity, type NetworkActivity } from "../../host/shared/network-egress-wire"
import type { ExecutionBinding } from "./execution"

export type Location = { readonly directory: string; readonly workspaceID?: string }
export type RunningCall = { readonly activity: Extract<NetworkActivity, { kind: "tool" }>; readonly location: Location }
export type RunningCommand = {
  readonly shellID: string
  readonly sessionID: string
  /** The call that started it; the user's own commands have none. */
  readonly callID?: string
  /** The Location that runs it. Without a known owner all that were open when it began. */
  locations: readonly Location[]
  /** In which Location its session was then. `lost`: the session moved before anybody could say. */
  owner: "known" | "unknown" | "lost"
}

/** Ends kept against a start or a "still running" that comes after them. A forgotten one costs a question, no more. */
const ENDS_KEPT = 1_000
const RUNNING_KEY = Symbol.for("codepuppy.ext.policy.running")
const isSame = (a: Location | undefined, b: Location) => a?.directory === b.directory && a.workspaceID === b.workspaceID

/**
 * What runs in this engine process: calls of tools, commands and subagents. Every Location evaluates the extension for itself and hears the
 * events of all, so they tell and ask one registry; `report` gets each change of the commands.
 */
export function createRunning(report: (op: "enter" | "leave", command: RunningCommand) => void = () => {}) {
  const calls = new Map<string, RunningCall>()
  const commands = new Map<string, RunningCommand>()
  const ended = new Set<string>()
  /** `context.location` of each open Location, one object for as long as it is open, with the context; without while the extension is loaded again. */
  const open = new Map<Location, Plugin.Context | undefined>()
  /** The openings of one Location, oldest first: a step keeps the old one while a new one is there already. */
  const openAt = (location: Location | undefined) => [...open.keys()].filter((own) => isSame(location, own))
  const unowned = () => [...commands.values()].filter((command) => command.owner !== "known")
  const waitsFor = (sessionID: string) => [...commands.values()].find((command) => command.sessionID === sessionID && command.callID)?.locations[0]

  const began = (command: RunningCommand) => {
    const { shellID, sessionID, locations: [location] } = command
    if (ended.has(shellID) || commands.has(shellID)) return
    if (!parseNetworkActivity({ kind: "shell", session: { generation: 0, directory: location?.directory, sessionID }, shellID })) return
    commands.set(shellID, command)
    report("enter", command)
  }
  const over = (shellID: string) => {
    ended.add(shellID)
    if (ended.size > ENDS_KEPT) ended.delete(ended.values().next().value!)
    const command = commands.get(shellID)
    if (command && commands.delete(shellID)) report("leave", command)
  }
  /** The engine clears what a Location runs without an event, and nothing wakes the subagents that wait for it. */
  const close = (closed: Location) => {
    open.delete(closed)
    const isLeft = (location: Location) => !isSame(location, closed) || open.has(location)
    for (const command of commands.values()) {
      const left = command.locations.filter(isLeft)
      if (left.length) command.locations = left
      else over(command.shellID)
    }
    for (const [child, binding] of running.subagents)
      if (binding.waitsIn && !isLeft(binding.waitsIn) && !(binding.waitsIn = waitsFor(child))) running.subagents.delete(child)
  }

  const running = {
    calls,
    commands,
    subagents: new Map<string, ExecutionBinding>(),
    /** Where a command runs that a call of this session started: its end wakes the session. */
    waitsFor,
    began,
    /** The commands of which nobody could say yet in which Location their session is. */
    unowned,
    async findOwners() {
      for (const context of open.values())
        for (const command of unowned()) {
          const session = await context?.session.get({ sessionID: command.sessionID as never }).catch(() => undefined)
          if (!session || command.owner !== "unknown") continue
          const own = command.locations.find((location) => isSame(location, session.location))
          if (own) Object.assign(command, { locations: [own], owner: "known" })
          // Its Location closed since, or the session moved to one opened later before `session.moved` was heard.
          else command.owner = "lost"
        }
    },
    /** Hears what happens for the Location of `context` until it is stopped. */
    watch(context: Plugin.Context) {
      const { location } = context
      if (open.get(location) === context) return async () => {}
      for (const [other, loaded] of open) if (!loaded && other !== location && isSame(other, location)) close(other)
      open.set(location, context)
      const controller = new AbortController()
      let isClosed = false
      void (async () => {
        for await (const event of context.event.subscribe({ types: ["shell.created", "shell.exited", "shell.deleted", "session.moved", "location.shutdown"], signal: controller.signal })) {
          if (event.type === "location.shutdown") isClosed ||= openAt(event.location)[0] === location
          else if (event.type === "session.moved") {
            for (const command of unowned()) if (command.sessionID === event.data.sessionID) command.owner = "lost"
          } else if (event.type !== "shell.created") over(event.data.id)
          else {
            const { id, metadata: { sessionID, callID } } = event.data.info
            if (typeof sessionID !== "string") continue
            const call = [...calls.values()].find(({ activity: { ref } }) => ref.sessionID === sessionID && ref.callID === callID)
            const own = call?.location ?? openAt(event.location).at(-1) ?? event.location
            began({ shellID: id, sessionID, ...(typeof callID === "string" ? { callID } : {}), locations: own ? [own] : [...open.keys()], owner: own ? "known" : "unknown" })
          }
        }
      })().catch(() => { if (!controller.signal.aborted) console.warn("policy: the stream of command events ended") })
      return async () => {
        // The engine announces that it closes a Location before it unloads this; the word may still be on its way.
        await new Promise((resolve) => setImmediate(resolve))
        controller.abort()
        if (isClosed || openAt(location).at(-1) !== location) close(location)
        else if (open.get(location) === context) open.set(location, undefined)
      }
    },
  }
  ;(globalThis as { [RUNNING_KEY]?: unknown })[RUNNING_KEY] = running
  return running
}

/** The registry of this process. The bridge to the host creates it; without a host it is created here. */
export const running = () => (globalThis as { [RUNNING_KEY]?: ReturnType<typeof createRunning> })[RUNNING_KEY] ?? createRunning()
