// The command that has the packaged application ask real providers, with a provider of this process and somebody who asks in place of the
// application: what it may send, what it writes down, and that neither the key nor a word is in that. Nothing leaves the computer.
// The one place that runs it is `scripts/native-architecture/gates.test.ts`.
import { afterEach, expect, test } from "bun:test"
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs"
import http from "node:http"
import type { AddressInfo } from "node:net"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { packaged, problemsOf, unprovenOf, type Play } from "./packaged"
import type { Round } from "./relay"

const KEY = "only-this-case-knows-it"
const WORDS = "lantern"
const ends: Array<() => void> = []
afterEach(() => { for (const end of ends.splice(0)) end() })

/** A provider that says some words and what they took. Asked to count it goes on until nobody listens. */
async function provider() {
  const asked: Array<{ key?: string; path?: string; model: string }> = []
  /** One for each answer nobody waited for the end of. */
  const left: Array<Promise<void>> = []
  const server = http.createServer(async (request, response) => {
    let text = ""
    for await (const chunk of request) text += chunk
    const body = JSON.parse(text)
    asked.push({ key: request.headers.authorization, path: request.url, model: body.model })
    response.writeHead(200, { "content-type": "text/event-stream" })
    const piece = (content: string, more = {}) => response.write(`data: ${JSON.stringify({ choices: [{ delta: { content } }], ...more })}\n\n`)
    if (body.messages.at(-1).content === "count") {
      const counting = setInterval(() => piece(WORDS), 5)
      left.push(new Promise((gone) => response.once("close", () => { clearInterval(counting); gone() })))
      piece(WORDS)
      return
    }
    piece(WORDS)
    piece(WORDS, { usage: { prompt_tokens: 7, completion_tokens: 2 } })
    response.end("data: [DONE]\n\n")
  })
  await new Promise<void>((ready) => server.listen(0, "127.0.0.1", ready))
  ends.push(() => { server.closeAllConnections(); server.close() })
  return { url: `http://127.0.0.1:${(server.address() as AddressInfo).port}/v1`, asked, left }
}
type Provider = Awaited<ReturnType<typeof provider>>

/** A computer whose ledger has `used` requests. */
function computer(used = 0) {
  const folder = mkdtempSync(join(tmpdir(), "live-packaged-"))
  ends.push(() => rmSync(folder, { recursive: true, force: true }))
  const [ledger, key, evidence, candidate] = ["ledger.jsonl", "key", "evidence", "candidate"].map((name) => join(folder, name)) as [string, string, string, string]
  writeFileSync(key, `${KEY}\n`)
  writeFileSync(ledger, Array.from({ length: used }, (_, at) => `{"round":${at + 1}}\n`).join(""))
  mkdirSync(candidate)
  writeFileSync(join(candidate, "candidate.json"), JSON.stringify({ buildId: "native267" }))
  const args = (url: string, ...more: string[]) =>
    ["--bundle", join(candidate, "Code Puppy.app"), "--evidence", evidence, "--ledger", ledger, "--credential-file", key, "--platform-url", url, ...more]
  return { args, evidence, lines: () => readFileSync(ledger, "utf8").split("\n").filter(Boolean) }
}

interface Told { placeholder: string; facts: string; routes: Record<string, { relay: string; pick: string; asks: string; asked?: string }> }
type Message = { role: string; content: string }
/** What the scene has the application ask on each route: an answer, a tool, what came of it, and what is stopped. */
const ASKED: Message[] = [{ role: "user", content: "days" }, { role: "user", content: "run" }, { role: "tool", content: "ran" }, { role: "user", content: "count" }]

/** The receipt of a scene that is red. */
const RED = { status: "failed" as const, problems: ["packaged_models exited with code 101 and signal none"] }

/** Asks `messages` over every route, each in a request of its own, as the scene does for the application. The counting is cut off. The
 *  scene writes `notes` down besides. */
const plays = ({ left }: Provider, messages: Message[], receipt: { status: "passed" | "failed"; problems: string[] } = { status: "passed", problems: [] }, notes = {}): Play => async (_bundle, _evidence, text) => {
  const { placeholder, facts, routes }: Told = JSON.parse(text)
  for (const { relay, asks, asked } of Object.values(routes)) {
    for (const message of messages) {
      const cut = new AbortController()
      const body = JSON.stringify({ model: asked ?? asks, max_tokens: 393_216, messages: [message] })
      const answer = await fetch(relay, { method: "POST", headers: { authorization: `Bearer ${placeholder}` }, body, signal: cut.signal })
      if (message.content !== "count") {
        await answer.text()
        continue
      }
      await answer.body!.getReader().read()
      cut.abort()
      await left.at(-1)
    }
  }
  const turns = [{ turn: "answer", requests: [], page: { used: "9 tokens", kept: null }, seen: "seen" }]
  writeFileSync(facts, JSON.stringify({ routes: Object.entries(routes).map(([route, { pick }]) => ({ route, picked: pick, turns })), named: 3, wrong: [], unproven: [], ...notes }))
  return { ...receipt, candidate: { buildId: "native267" } }
}

test("four requests go over each route, with the key put in on the way, and the record has neither that nor a word", async () => {
  const [far, { args, lines }] = [await provider(), computer(35)]
  const said: string[] = []
  const { path, record, problems } = await packaged(args(far.url), { play: plays(far, ASKED), say: (line) => said.push(line) })
  expect(said).toEqual(["At most 12 requests, 4 over each of: platform, byok, custom. 35 of 100 are used."])
  expect([problems, record.unproven, record.outcome]).toEqual([[], [], "proven"])
  expect(far.asked.map(({ key, path }) => `${key} ${path}`)).toEqual(Array(12).fill(`Bearer ${KEY} /v1/chat/completions`))
  expect(far.asked.map(({ model }) => model)).toEqual(Array(12).fill("deepseek-v4-flash"))
  expect(record.requests).toEqual({ atMost: 12, usedBefore: 35, usedAfter: 47, total: 100 })
  expect(record.routes.map(({ route, picked, model, standsIn, sent }) => [route, picked, model, standsIn, sent.map(({ round }) => round)])).toEqual([
    ["platform", "DeepSeek V4 Flash", "deepseek-v4-flash", false, [36, 37, 38, 39]],
    ["byok", "deepseek-flash", "deepseek-v4-flash", true, [40, 41, 42, 43]],
    ["custom", "deepseek-v4-flash", "deepseek-v4-flash", true, [44, 45, 46, 47]],
  ])
  expect(record.routes[0]!.sent[0]).toMatchObject({ status: 200, hungUp: false, usage: { prompt_tokens: 7, completion_tokens: 2 } })
  expect(record.routes[0]!.turns).toMatchObject([{ turn: "answer", page: { used: "9 tokens" }, seen: "seen" }])
  const text = readFileSync(path, "utf8")
  for (const secret of [KEY, WORDS, "days"]) expect(text).not.toContain(secret)
  expect(lines().slice(35).map((line) => JSON.parse(line).build)).toEqual(Array(12).fill("native267 package"))
})

test("nothing is played when the ledger has fewer left than it may be, and one route needs only its own", async () => {
  const [far, { args, evidence, lines }] = [await provider(), computer(89)]
  let played = 0
  const play: Play = (...told) => (played++, plays(far, ASKED)(...told))
  await expect(packaged(args(far.url), { play, say: () => {} })).rejects.toThrow("11 of 100 requests are left, and this may be 12")
  expect([played, far.asked.length, lines().length, existsSync(evidence)]).toEqual([0, 0, 89, false])
  const { problems } = await packaged(args(far.url, "--routes", "byok"), { play, say: () => {} })
  expect([problems, played, far.asked.length, lines().length]).toEqual([[], 1, 4, 93])
})

test("a request too many is not sent, and that, one that is missing and a scene that failed or never ran are named", async () => {
  const [far, { args }] = [await provider(), computer()]
  const problems = async (play: Play) => (await packaged(args(far.url, "--routes", "platform"), { play, say: () => {} })).problems
  expect(await problems(plays(far, [...ASKED, ASKED[0]!]))).toEqual(["platform: a request was not sent: this run may use 4 rounds"])
  expect(far.asked).toHaveLength(4)
  expect(await problems(plays(far, ASKED.slice(0, 3), RED))).toEqual(["the scene is failed", ...RED.problems, "platform: 3 requests were sent and not 4"])
  expect(await problems(async () => undefined)).toEqual(["the scene is not played", "the scene wrote nothing down", "platform: 0 requests were sent and not 4"])
})

test("an answer that was over before the stop is neither green nor a fault, unless something else is wrong", async () => {
  const [far, { args }] = [await provider(), computer()]
  const over = [...ASKED.slice(0, 3), ASKED[0]!]
  const [unproven, uncut] = [["byok: the provider had ended before the stop"], "byok: the relay saw no request that was cut off"]
  const says = async (play: Play) => {
    const { record } = await packaged(args(far.url, "--routes", "byok"), { play, say: () => {} })
    return [record.outcome, record.problems, record.unproven]
  }
  expect(await says(plays(far, over, RED, { unproven, holds: true }))).toEqual(["not proven", [], [...unproven, uncut]])
  // So it is where the scene took it for a stop, and the relay saw that nobody left.
  expect(await says(plays(far, over))).toEqual(["not proven", [], [uncut]])
  // A scene that is red for more than that says so, and one that did not come to its end says nothing.
  expect(await says(plays(far, over, RED, { unproven, wrong: ["byok: what had come is still there"] }))).toEqual(
    ["failed", ["the scene is failed", ...RED.problems, "byok: what had come is still there"], [...unproven, uncut]])
  expect(await says(plays(far, ASKED, RED, { unproven }))).toEqual(["failed", ["the scene is failed", ...RED.problems], unproven])
})

test("the scene hears what the application has to ask for on each route, and what whoever stands in calls it", async () => {
  const [far, { args }] = [await provider(), computer()]
  let routes: Told["routes"] = {}
  const play: Play = async (_bundle, _evidence, text) => void ({ routes } = JSON.parse(text) as Told)
  await packaged(args(far.url, "--model", "glm-5.3"), { play, say: () => {} })
  expect(Object.entries(routes).map(([route, { pick, asks, asked }]) => [route, pick, asks, asked])).toEqual([
    ["platform", "GLM-5.3", "glm-5.3", undefined],
    ["byok", "deepseek-flash", "deepseek-flash", "glm-5.3"],
    ["custom", "glm-5.3", "glm-5.3", undefined],
  ])
})

test("a key in any file the run left behind is told, and then there is no record", async () => {
  const [far, { args, evidence }] = [await provider(), computer()]
  const kept = join(evidence, "deep", "kept.txt")
  const play: Play = async () => {
    mkdirSync(join(evidence, "deep"))
    writeFileSync(kept, `Bearer ${KEY}`)
    return undefined
  }
  await expect(packaged(args(far.url, "--routes", "byok"), { play, say: () => {} })).rejects.toThrow(`the key is in ${kept}`)
  expect(readdirSync(evidence)).toEqual(["deep"])
})

test("what the relay saw has to be an answer, a tool with what came of it, and one that was cut off, which alone may be missing", () => {
  const rounds: Round[] = [0, 1, 2, 3].map((at) => ({ round: at + 1, request: "POST /v1/chat/completions", toolContinuation: at === 2, outputLimit: 1, status: 200, hungUp: at === 3 }))
  const both = (rounds: Round[]) => [problemsOf("byok", rounds).length, unprovenOf("byok", rounds).length]
  expect(both(rounds)).toEqual([0, 0])
  // As round 35 of the ledger: all of it had come, and what it took was said.
  const usage = { prompt_tokens: 11991, completion_tokens: 3 }
  expect(both(rounds.with(0, { ...rounds[0]!, hungUp: true, usage }))).toEqual([0, 0])
  expect(both(rounds.with(0, { ...rounds[0]!, hungUp: true }))).toEqual([1, 0])
  expect(both(rounds.with(3, { ...rounds[3]!, usage }))).toEqual([0, 1])
  expect(both(rounds.map((one) => ({ ...one, hungUp: false })))).toEqual([0, 1])
  expect(both(rounds.map((one) => ({ ...one, toolContinuation: false })))).toEqual([1, 0])
  expect(problemsOf("byok", rounds.with(1, { ...rounds[1]!, status: 503 }))).toEqual(["byok: round 2 ended with 503"])
})
