import { afterEach, expect, setSystemTime, test } from "bun:test"
import { UNSANDBOXED_AGENT } from "../../host/shared/permission-tier"
import { running } from "./running"
import { engineProcess, type Opening } from "./running.harness"

type Engine = ReturnType<typeof engineProcess>
afterEach(() => void setSystemTime())
type Step = { can?: () => boolean; run: () => unknown }

/** Every order of `steps` up to `depth`, each in an engine of its own; `holds` says after every step what is wrong. */
async function everyOrder(depth: number, scene: (engine: Engine) => Promise<{ steps: Record<string, Step>; holds: () => Promise<string | undefined> }>) {
  const wrong: string[] = []
  let orders = 0
  const from = async (before: string[]): Promise<void> => {
    const engine = engineProcess()
    const { steps, holds } = await scene(engine)
    for (const name of before) {
      await steps[name]!.run()
      await engine.settled()
    }
    orders++
    const problem = await holds()
    if (problem) return void wrong.push(`${before.join(", ")}: ${problem}`)
    if (before.length === depth) return
    for (const name of Object.keys(steps).filter((name) => steps[name]!.can?.() ?? true)) await from([...before, name])
  }
  await from([])
  return { orders, wrong }
}

/**
 * What both scenes share: two Locations that are opened again, a move of the chats and a Location that hears late. A step at work keeps its
 * own Location (`worksIn`) while the new one of that folder is open already.
 */
async function twoLocations(engine: Engine, chats: string[], worksIn: (there: Opening) => Opening | undefined) {
  await engine.open("/a")
  await engine.open("/b")
  const at = () => engine.sessions.get(chats[0]!)!.directory
  const openAt = (directory: string) => [...engine.openings].filter((opening) => opening.directory === directory)
  const old = () => [...engine.openings].find((opening) => openAt(opening.directory)[0] === opening && openAt(opening.directory).length > 1)
  const reload = (directory: string, isNewOneFirst = false): Step => ({
    can: () => openAt(directory).length < 3,
    run: async () => {
      const opening = openAt(directory).at(-1)
      const isAtWork = worksIn(openAt(at()).at(-1)!) === opening
      if (isNewOneFirst) await engine.open(directory)
      if (isAtWork) engine.evict(opening!)
      else await engine.close(opening!)
      if (!isNewOneFirst) await engine.open(directory)
    },
  })
  const steps: Record<string, Step> = {
    "reload /a": reload("/a"),
    "reload /a, the new one is there first": reload("/a", true),
    "reload /b": reload("/b"),
    "load the extension of /a again": { run: async () => { for (const opening of openAt("/a")) await engine.loadAgain(opening) } },
    // The chats are elsewhere before anybody hears of it.
    move: { can: () => at() === "/a", run: () => chats.forEach((chat) => (engine.sessions.get(chat)!.directory = "/b")) },
    "the move is heard": { can: () => at() === "/b", run: () => chats.forEach((chat) => engine.move(chat, "/b")) },
    late: { run: () => engine.catchUp(engine.late === "/a" ? "/b" : engine.late === "/b" ? undefined : "/a") },
  }
  return { at, steps, old, closeOld: () => engine.close(old()!) }
}

test("two Locations, in every order: a connection passes when, and only when, nothing runs of the chat that asks", async () => {
  const { orders, wrong } = await everyOrder(5, async (engine) => {
    await engine.chat("ses_ask", "/a", "ask")
    await engine.chat("ses_auto", "/c", "allow")
    await engine.open("/c")
    let call: ReturnType<typeof engine.call> | undefined
    const { at, steps, old, closeOld } = await twoLocations(engine, ["ses_ask"], () => call?.home)
    engine.call("/c", "ses_auto", "call_1")
    const once = new Set<string>()
    /** The Locations that were open when a command began of which nobody said where it runs, until its end is heard. */
    let candidates: Opening[] = []
    const first = (name: string, run: () => unknown, can = () => true): Step => ({ can: () => !once.has(name) && can(), run: () => { once.add(name); return run() } })
    const calls = (isHeard: boolean) => first("call", () => {
      call = engine.call(at(), "ses_ask", "call_1")
      engine.start("sh_call", call.home, "ses_ask", { callID: "call_1", isHeard, saidBy: isHeard ? "Location" : "event" })
    })
    const own = (saidBy: "Location" | "nobody", moves = false) => first("own", () => {
      if (saidBy === "nobody") candidates = [...engine.openings]
      engine.start("sh_own", at(), "ses_ask", { saidBy })
      if (moves) engine.sessions.get("ses_ask")!.directory = "/b"
    }, () => !moves || at() === "/a")
    await engine.settled()
    return {
      steps: {
        call: calls(true),
        "call nobody hears": calls(false),
        own: own("Location"),
        "own, nobody says where": own("nobody"),
        "own, nobody says where, and its chat is elsewhere before anybody looks": own("nobody", true),
        "end of call": { can: () => engine.shells.has("sh_call"), run: () => engine.end("sh_call") },
        "end of own": { can: () => engine.shells.has("sh_own"), run: () => { candidates = []; engine.end("sh_own") } },
        "a thousand others end": first("others", () => { for (let other = 0; other < 1_030; other++) engine.publish("shell.exited", { id: `sh_${other}` }) }, () => call !== undefined && !engine.shells.has("sh_call")),
        result: {
          can: () => call !== undefined,
          run: async () => {
            const { home, done } = call!
            await done({ status: "running", shellID: "sh_call" })
            call = undefined
            if (old() === home) await closeOld()
          },
        },
        ...steps,
      },
      holds: async () => {
        // Nobody can say that this one went with its Location, as long as another one is open that may have it.
        const isUnowned = candidates.some((opening) => engine.openings.has(opening))
        const { shells } = engine
        const said = new Set(running().commands().map((command) => command.shellID))
        // A call says what it started when it returns.
        if ([...shells.keys()].some((shellID) => !said.has(shellID) && !(call && shellID === "sh_call"))) return "it does not say what runs"
        if (isUnowned && !said.has("sh_own")) return "it takes for over what nobody saw end"
        if ([...said].some((shellID) => !shells.has(shellID) && !(isUnowned && shellID === "sh_own"))) return "it says that something runs that is over"
        const asks = call !== undefined || said.size > 0
        if (await engine.passes()) return asks ? "nobody is asked" : undefined
        // The next report says all.
        await engine.call("/c", "ses_auto", "call_2").done()
        await engine.settled()
        if (asks) return (await engine.passes()) ? "nobody is asked" : undefined
        return (await engine.passes()) ? undefined : "it asks for what is over"
      },
    }
  })
  expect(wrong).toEqual([])
  expect(orders).toBeGreaterThan(10_000)
}, 120_000)

test("two Locations, in every order: a subagent and the one below it keep the tier of their step as long as anything can wake them, and no longer", async () => {
  const { orders, wrong } = await everyOrder(5, async (engine) => {
    engine.sessions.set("ses_chat", { directory: "/a" })
    engine.sessions.set("ses_child", { directory: "/a", parentID: "ses_chat" })
    engine.sessions.set("ses_below", { directory: "/a", parentID: "ses_child" })
    engine.atWork.add("ses_chat")
    const { steps, old, closeOld } = await twoLocations(engine, [...engine.sessions.keys()], (there) => (engine.atWork.has("ses_child") || engine.atWork.has("ses_below") ? there : undefined))
    await engine.sends("ses_child", "ses_chat")
    await engine.settled()
    let commands = 0
    const jobOf = (child: string) => [...engine.jobs].find(([id, owner]) => owner === child && engine.shells.has(id))?.[0]
    const hasWord = (child: string) => [...engine.inbox.values()].includes(child)
    const isAtWork = (child: string) => () => engine.atWork.has(child)
    const canWake = (child: string): boolean => engine.atWork.has(child) || jobOf(child) !== undefined || hasWord(child) || (child === "ses_child" && canWake("ses_below"))
    const of = (child: string, name = ""): Record<string, Step> => ({
      [`${name}command`]: { can: () => engine.atWork.has(child) && jobOf(child) === undefined, run: () => engine.start(`sh_${++commands}`, engine.sessions.get(child)!.directory, child, { callID: "call_1", isJob: true }) },
      [`${name}end of command`]: { can: () => jobOf(child) !== undefined, run: () => engine.end(jobOf(child)!) },
      [`${name}succeeds`]: { can: () => engine.atWork.has(child) && !hasWord(child), run: () => engine.ends(child, "succeeded") },
      [`${name}fails`]: { can: isAtWork(child), run: () => engine.ends(child, "failed") },
    })
    return {
      steps: {
        ...of("ses_child"),
        ...of("ses_below", "below: "),
        "is stopped": { can: isAtWork("ses_child"), run: () => engine.ends("ses_child", "interrupted") },
        "succeeds while its command ends": { can: () => engine.atWork.has("ses_child") && !hasWord("ses_child") && jobOf("ses_child") !== undefined, run: () => engine.ends("ses_child", "succeeded", () => engine.end(jobOf("ses_child")!)) },
        "reads what came": { can: () => engine.atWork.has("ses_child") && hasWord("ses_child"), run: () => engine.deliver("ses_child") },
        "sends one below": { can: () => engine.atWork.has("ses_child") && !engine.atWork.has("ses_below"), run: () => engine.sends("ses_below", "ses_child", "general") },
        ...steps,
        "the old one closes": { can: () => old() !== undefined, run: closeOld },
      },
      holds: async () => {
        const wrong = ["ses_child", "ses_below"].flatMap((child) => {
          const binding = engine.bindings.get(child)
          if (!canWake(child)) return binding ? [`${child} is bound to a step that is over`] : []
          return binding?.tier === UNSANDBOXED_AGENT && binding.root === "ses_chat" ? [] : [`${child} lost its step`]
        })
        return wrong.length ? wrong.join(", ") : undefined
      },
    }
  })
  expect(wrong).toEqual([])
  expect(orders).toBeGreaterThan(10_000)
}, 120_000)
