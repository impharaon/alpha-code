import { afterEach, expect, setSystemTime, test } from "bun:test"
import { driving, engineProcess } from "./running.harness"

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

/** What both scenes share: two Locations that close, a move of the chats, a look-up that fails and a Location that hears late. */
async function twoLocations(engine: Engine, chats: string[], worksAt: () => string | undefined) {
  const places = { "/a": await engine.open("/a"), "/b": await engine.open("/b") }
  const at = () => engine.sessions.get(chats[0]!)!.directory
  const place = () => places[at() as keyof typeof places]
  const reload = (directory: keyof typeof places): Step => ({
    // A step at work keeps its Location open.
    can: () => engine.late !== directory && worksAt() !== directory,
    run: async () => {
      await engine.close(places[directory])
      places[directory] = await engine.open(directory)
    },
  })
  const steps: Record<string, Step> = {
    "reload /a": reload("/a"),
    "reload /b": reload("/b"),
    move: { can: () => at() === "/a", run: () => chats.forEach((chat) => engine.move(chat, "/b")) },
    "look-up": { run: () => (engine.isLookUpBroken = !engine.isLookUpBroken) },
    late: { run: () => engine.catchUp(engine.late === "/a" ? "/b" : engine.late === "/b" ? undefined : "/a") },
  }
  return { at, place, steps, hooks: () => engine.hooksAt(at()) }
}

test("two Locations, in every order: a connection passes when, and only when, nothing runs of the chat that asks", async () => {
  const { orders, wrong } = await everyOrder(5, async (engine) => {
    await engine.chat("ses_ask", "/a", "ask")
    await engine.chat("ses_auto", "/c", "allow")
    await engine.open("/c")
    let call: (ReturnType<typeof engine.call> & { directory: string }) | undefined
    const { at, place, steps } = await twoLocations(engine, ["ses_ask"], () => call?.directory)
    engine.call("/c", "ses_auto", "call_1")
    const once = new Set<string>()
    /** The user's own command began while the look-up failed; the Location opening its chat was in then. */
    let unknown: ReturnType<typeof place> | undefined
    const resolvedIfFound = () => {
      if (unknown && !engine.isLookUpBroken && unknown === place()) unknown = undefined
    }
    const start = (shellID: string, options: { callID?: string; isHeard?: boolean }): Step => ({
      can: () => !once.has(shellID),
      run: () => {
        once.add(shellID)
        if (!options.callID && engine.isLookUpBroken) unknown = place()
        if (options.callID) {
          resolvedIfFound()
          call = { ...engine.call(at(), "ses_ask", options.callID), directory: at() }
        }
        engine.start(shellID, at(), "ses_ask", options)
      },
    })
    await engine.settled()
    return {
      steps: {
        call: start("sh_call", { callID: "call_1" }),
        "call nobody hears": start("sh_call", { callID: "call_1", isHeard: false }),
        own: start("sh_own", {}),
        "end of call": { can: () => engine.shells.has("sh_call"), run: () => engine.end("sh_call") },
        "end of own": {
          can: () => engine.shells.has("sh_own"),
          run: () => {
            unknown = undefined
            engine.end("sh_own")
          },
        },
        result: {
          can: () => call !== undefined,
          run: async () => {
            resolvedIfFound()
            await call!.done({ status: "running", shellID: "sh_call" })
            call = undefined
          },
        },
        ...steps,
        "reload /a": {
          ...steps["reload /a"]!,
          run: async () => {
            await steps["reload /a"]!.run()
            resolvedIfFound()
          },
        },
        "reload /b": {
          ...steps["reload /b"]!,
          run: async () => {
            await steps["reload /b"]!.run()
            resolvedIfFound()
          },
        },
      },
      holds: async () => {
        const asks = call !== undefined || [...engine.shells.values()].some((shell) => shell.sessionID === "ses_ask")
        if (await engine.passes()) return asks ? "nobody is asked" : undefined
        // Nobody can say that this one went with its Location: its session is not found, or by now in another one.
        const unowned = unknown !== undefined && (engine.isLookUpBroken || unknown !== place())
        // The next report says all.
        await engine.call("/c", "ses_auto", "call_2").done()
        await engine.settled()
        if (asks || unowned) return (await engine.passes()) ? "nobody is asked" : undefined
        return (await engine.passes()) ? undefined : "it asks for what is over"
      },
    }
  })
  expect(wrong).toEqual([])
  expect(orders).toBeGreaterThan(10_000)
}, 120_000)

test("two Locations, in every order: a subagent has the tier of its step as long as it works or waits, and no longer", async () => {
  const { orders, wrong } = await everyOrder(5, async (engine) => {
    engine.sessions.set("ses_chat", { directory: "/a" })
    engine.sessions.set("ses_child", { directory: "/a", parentID: "ses_chat" })
    let isAtWork = false
    const { at, steps, hooks } = await twoLocations(engine, ["ses_chat", "ses_child"], () => (isAtWork ? at() : undefined))
    const wakes = () => {
      isAtWork = true
      engine.publish("session.execution.started", { sessionID: "ses_child" }, { directory: at() })
    }
    await hooks().get("execute.progress")!(driving("ses_child", "ses_chat"))
    wakes()
    await engine.settled()
    const runs = (directory?: string) => [...engine.shells].filter(([, shell]) => shell.directory === (directory ?? shell.directory))
    const ends = (type: string): Step => ({
      can: () => isAtWork,
      run: async () => {
        // It names what its own Location runs for it.
        const background = runs(at()).map(([shellID]) => ({ kind: "shell", sessionID: "ses_child", shellID, command: "" }))
        if (type === "succeeded") await hooks().get("experimental.idle")!({ sessionID: "ses_child", background })
        engine.publish(`session.execution.${type}`, { sessionID: "ses_child" }, { directory: at() })
        isAtWork = false
      },
    })
    let commands = 0
    return {
      steps: {
        command: { can: () => isAtWork && commands < 2, run: () => engine.start(`sh_${++commands}`, at(), "ses_child", { callID: `call_${commands}` }) },
        // Its end wakes the subagent.
        "end of command": {
          can: () => runs().length > 0,
          run: () => {
            engine.end(runs()[0]![0])
            if (!isAtWork) wakes()
          },
        },
        succeeds: ends("succeeded"),
        fails: ends("failed"),
        ...steps,
      },
      holds: async () => {
        const isBound = engine.bindings.has("ses_child")
        return isBound === (isAtWork || runs().length > 0) ? undefined : isBound ? "it is bound to a step that is over" : "it lost its step"
      },
    }
  })
  expect(wrong).toEqual([])
  expect(orders).toBeGreaterThan(1_000)
}, 120_000)

test("a command whose chat moved to a Location opened later before session.moved is heard becomes lost until it or its Locations end", async () => {
  for (const endBy of ["command", "locations"] as const) {
    const engine = engineProcess()
    const a = await engine.open("/a")
    const other = await engine.open("/other")
    await engine.chat("ses_ask", "/a", "ask")
    engine.isLookUpBroken = true
    engine.start("sh_own", "/a", "ses_ask")
    await engine.settled()

    // The chat moves to /b (opened after sh_own began), and look-up answers there before session.moved is heard.
    engine.isLookUpBroken = false
    engine.sessions.get("ses_ask")!.directory = "/b"
    await engine.open("/b")
    await engine.chat("ses_auto", "/b", "allow")
    engine.call("/b", "ses_auto", "call_1")
    await engine.settled()
    engine.publish("session.moved", { sessionID: "ses_ask", location: { directory: "/b" } }, { directory: "/b" })
    await engine.call("/b", "ses_auto", "call_2").done()
    await engine.settled()

    expect(await engine.passes()).toBe(false)

    if (endBy === "command") {
      engine.end("sh_own")
    } else {
      await engine.close(a)
      await engine.call("/b", "ses_auto", "call_3").done()
      await engine.settled()
      expect(await engine.passes()).toBe(false)
      await engine.close(other)
    }
    await engine.call("/b", "ses_auto", "call_4").done()
    await engine.settled()
    expect(await engine.passes()).toBe(true)
  }
})
