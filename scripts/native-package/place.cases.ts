// The place a candidate is built to, over folders that stand for candidates. `scripts/native-architecture/gates.test.ts` runs it.
import { afterAll, expect, test } from "bun:test"
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { cargoTarget } from "./build-candidate"
import { CHANNELS } from "./candidate"
import { exchange, holding, strangers } from "./place"

const folder = realpathSync(mkdtempSync(join(tmpdir(), "candidate-place-")))
afterAll(() => rmSync(folder, { recursive: true, force: true }))
const PARTS = ["Code Puppy.app", "release", "candidate.json"]
const onMac = test.if(process.platform === "darwin")

/** A candidate each part of which says which build made it. */
function made(name: string, by: string) {
  for (const part of PARTS) {
    mkdirSync(join(folder, name, part), { recursive: true })
    writeFileSync(join(folder, name, part, "by"), by)
  }
  return join(folder, name)
}
const builders = (place: string) => readdirSync(place).toSorted().map((part) => readFileSync(join(place, part, "by"), "utf8"))

onMac("a candidate is exchanged as a whole, and whoever looks meanwhile finds one candidate and no parts of two", async () => {
  const place = join(folder, "native267")
  exchange(made("first", "one"), place)
  expect(builders(place)).toEqual(["one", "one", "one"])
  const looking = Bun.spawn([process.execPath, "-e", `
    const { readFileSync } = require("node:fs")
    const said = new Set()
    const by = (part) => readFileSync(${JSON.stringify(place)} + "/" + part + "/by", "utf8")
    console.log("looking")
    for (const end = Date.now() + 700; Date.now() < end; )
      for (const part of ${JSON.stringify(PARTS)}) try { by(part) } catch (error) { said.add(part + " was gone") }
    console.log(JSON.stringify([...said]))`], { stdout: "pipe" })
  const reader = looking.stdout.getReader()
  await reader.read()
  const end = Date.now() + 400
  while (Date.now() < end) {
    const next = made("next", "two")
    exchange(next, place)
    expect(builders(next)).toHaveLength(3)
  }
  expect(new TextDecoder().decode((await reader.read()).value).trim()).toBe("[]")
  expect(builders(place)).toEqual(["two", "two", "two"])
})

onMac("one build at a time fills a place: a second one is refused, and the end of the first gives the place back", async () => {
  const place = join(folder, "held")
  const build = (script: string) => Bun.spawn([process.execPath, "-e", `const { holding } = await import(${JSON.stringify(join(import.meta.dir, "place.ts"))}); ${script}`], { stdout: "pipe", stderr: "pipe" })
  const first = build(`await holding(${JSON.stringify(place)}, async () => { console.log("building"); await Bun.sleep(60_000) })`)
  await first.stdout.getReader().read()
  let ran = false
  await expect(holding(place, async () => void (ran = true))).rejects.toThrow(`another build is on its way to ${place}`)
  expect(ran).toBe(false)
  // Another place is free, and so is this one once the first is gone, however it went.
  expect(await holding(join(folder, "another"), async () => "built")).toBe("built")
  first.kill("SIGKILL")
  await first.exited
  expect(await holding(place, async () => "built")).toBe("built")
  await expect(holding(place, () => Promise.reject(new Error("no candidate")))).rejects.toThrow("no candidate")
  expect(await holding(place, async () => "built")).toBe("built")
})

test("what is not of a candidate is named before the place is taken", () => {
  const place = made("with notes", "one")
  expect(strangers(place, PARTS)).toEqual([])
  writeFileSync(join(place, "notes.txt"), "")
  expect(strangers(place, PARTS)).toEqual(["notes.txt"])
  expect(strangers(join(folder, "nothing there"), PARTS)).toEqual([])
})

test("cargo keeps the program of each build and channel by itself, in every folder it is told of", () => {
  const before = process.env.CARGO_TARGET_DIR
  try {
    for (const shared of [undefined, "/tmp/shared"]) {
      if (shared) process.env.CARGO_TARGET_DIR = shared
      else delete process.env.CARGO_TARGET_DIR
      const places = (["native267", "native267RustAi"] as const).flatMap((build) => CHANNELS.map((channel) => cargoTarget(build, channel, "/tmp/otherwise")))
      expect(new Set(places).size).toBe(6)
      for (const place of places) expect(place).toStartWith(`${shared ?? "/tmp/otherwise"}/`)
    }
  } finally {
    if (before === undefined) delete process.env.CARGO_TARGET_DIR
    else process.env.CARGO_TARGET_DIR = before
  }
})
