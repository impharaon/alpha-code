import type { Plugin } from "@opencode/plugin"
import { parseNetworkActivity, type NetworkActivity } from "../../host/shared/network-egress-wire"
import type { RefusedWriteCall, WriteDecision } from "./display"

export type Location = { readonly directory: string; readonly workspaceID?: string }
export type RunningCall = {
  readonly activity: Extract<NetworkActivity, { kind: "tool" }>
  readonly location: Location
  /** What it started and is over already: its result may say later that it runs. */
  readonly ended: Set<string>
}
export type RunningCommand = {
  readonly shellID: string
  readonly sessionID: string
  /** The call that started it; the user's own commands have none. */
  readonly callID?: string
  /** The Location that runs it. While nobody said which, all that were open when it began. */
  readonly locations: readonly Location[]
  readonly isKnown: boolean
}
/** A command in the background, by the call that started it. With its result comes what is said of its installs and what the user decided on the folder it was refused at. */
export type BackgroundCommand = RefusedWriteCall & { readonly command: unknown; installs?: readonly string[]; decision?: Promise<WriteDecision | "refused" | "not-offered"> }

/** Ends kept against a start or a "still running" that comes after them. A forgotten one costs a question, no more. */
const ENDS_KEPT = 1_000
const RUNNING_KEY = Symbol.for("codepuppy.ext.policy.running")
const isSame = (a: Location | undefined, b: Location) => a?.directory === b.directory && a.workspaceID === b.workspaceID
const isOf = (command: { sessionID: string; callID?: unknown }, { activity: { ref } }: RunningCall) => ref.sessionID === command.sessionID && ref.callID === command.callID

/** What the engine said until now may still be on its way to us: it is here after this. */
export const heard = () => new Promise((resolve) => setImmediate(resolve))

/**
 * What runs in this engine process: calls of tools and commands, and what wakes a session. Every Location evaluates the extension for itself
 * and hears the events of all, so they tell and ask one registry; `report` gets each change of the commands.
 */
export function createRunning(report: (op: "enter" | "leave", command: RunningCommand) => void = () => {}) {
  const calls = new Map<string, RunningCall>()
  /** What began and whose end nobody heard. */
  const begun = new Map<string, RunningCommand>()
  const ended = new Set<string>()
  /** The Location of a command as that one said it, before the command began. */
  const homes = new Map<string, Location>()
  /** `context.location` of each Location, one object from its opening to its closing, with the context while the extension is loaded in it. */
  const open = new Map<Location, Plugin.Context | undefined>()
  /** The engine gave them up. */
  const givenUp = new WeakSet<Location>()
  /** A step keeps its Location until it is done, also one that was given up, and the extension can be loaded again in it meanwhile. */
  const isClosed = (location: Location) => givenUp.has(location) && !open.get(location) && ![...calls.values()].some((call) => call.location === location)

  /** What a Location runs is over when it closes, and no event says so. */
  const commands = () => [...begun.values()].filter(({ locations }) => !locations.every(isClosed))
  /** The one place that finds what began and what is over by a change, whichever it was. */
  const change = (apply: () => void) => {
    const before = commands()
    apply()
    const after = commands()
    for (const command of before) if (!after.includes(command)) report("leave", command)
    for (const command of after) if (!before.includes(command)) report("enter", command)
  }
  const began = (command: RunningCommand) => {
    const { shellID, sessionID, locations: [location] } = command
    if (ended.has(shellID) || begun.has(shellID) || [...calls.values()].some((call) => call.ended.has(shellID))) return
    if (!parseNetworkActivity({ kind: "shell", session: { generation: 0, directory: location?.directory, sessionID }, shellID })) return
    homes.delete(shellID)
    change(() => begun.set(shellID, command))
  }
  const over = (shellID: string) => {
    if (ended.has(shellID)) return
    const command = begun.get(shellID)
    for (const call of calls.values()) if (!command || isOf(command, call)) call.ended.add(shellID)
    ended.add(shellID)
    if (ended.size > ENDS_KEPT) ended.delete(ended.values().next().value!)
    homes.delete(shellID)
    change(() => begun.delete(shellID))
  }

  const running = {
    calls,
    returned: (invocationID: string) => change(() => calls.delete(invocationID)),
    commands,
    /** A Location says of a command that it is the one that runs it, before the command begins. */
    claims(shellID: string, location: Location) { if (open.has(location)) homes.set(shellID, location) },
    /** What wakes a session (OpenCode 2.6.7), by its id: a job it left running and a message that waits for it. */
    wakes: new Map<string, string>(),
    /** By session and shell id. A result stays in its chat, so what is said with it does too. */
    background: new Map<string, BackgroundCommand>(),
    began,
    /** The commands of which nobody said in which Location they run. */
    unowned: () => commands().filter((command) => !command.isKnown),
    /** Hears what happens for the Location of `context` until it is stopped. */
    watch(context: Plugin.Context) {
      const { location } = context
      if (open.get(location) === context) return async () => {}
      change(() => {
        // The engine opens a folder again only after it gave up the opening before (`packages/core/src/location-services.ts`).
        if (!open.has(location)) for (const before of open.keys()) if (isSame(before, location)) givenUp.add(before)
        open.set(location, context)
      })
      const controller = new AbortController()
      void (async () => {
        for await (const event of context.event.subscribe({ types: ["shell.created", "shell.exited", "shell.deleted", "location.shutdown"], signal: controller.signal })) {
          if (event.type === "location.shutdown") {
            if (isSame(event.location, location)) givenUp.add(location)
          } else if (event.type !== "shell.created") over(event.data.id)
          else {
            const { id, metadata: { sessionID, callID } } = event.data.info
            if (typeof sessionID !== "string") continue
            const all = [...open.keys()].filter((own) => !isClosed(own))
            const named = all.filter((own) => isSame(event.location, own))
            const home = homes.get(id) ?? [...calls.values()].find((call) => isOf({ sessionID, callID }, call))?.location ?? (named.length === 1 ? named[0] : undefined)
            began({ shellID: id, sessionID, ...(typeof callID === "string" ? { callID } : {}), locations: home ? [home] : all, isKnown: home !== undefined })
          }
        }
      })().catch(() => { if (!controller.signal.aborted) console.warn("policy: the stream of command events ended") })
      return async () => {
        // The engine says that it gives a Location up before it unloads this.
        await heard()
        controller.abort()
        if (open.get(location) === context) change(() => open.set(location, undefined))
      }
    },
  }
  ;(globalThis as { [RUNNING_KEY]?: unknown })[RUNNING_KEY] = running
  return running
}

/** The registry of this process. The bridge to the host creates it; without a host it is created here. */
export const running = () => (globalThis as { [RUNNING_KEY]?: ReturnType<typeof createRunning> })[RUNNING_KEY] ?? createRunning()
