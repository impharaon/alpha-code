// The two parts that stand between the engine and a real provider: what counts a round, and what sends it.
import { afterEach, expect, test } from "bun:test"
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import http from "node:http"
import type { AddressInfo } from "node:net"
import { homedir, tmpdir } from "node:os"
import { join } from "node:path"
import { Ledger, TOTAL } from "../../../scripts/native-sdk-probe/live/ledger"
import { MARK, startRelay, type Relay } from "../../../scripts/native-sdk-probe/live/relay"

const KEY = "the-real-key"
const PLACEHOLDER = "a-placeholder"
const closing: Array<() => void> = []
afterEach(() => { for (const close of closing.splice(0).reverse()) close() })

const folder = () => {
  const path = mkdtempSync(join(tmpdir(), "live-rounds-"))
  closing.push(() => rmSync(path, { recursive: true, force: true }))
  return path
}
type Seen = { path: string; headers: http.IncomingHttpHeaders; body: string }
async function provider(answer: (response: http.ServerResponse, seen: Seen) => void = (response) => void response.end("data: {}\n\n")) {
  const seen: Seen[] = []
  const server = http.createServer((request, response) => {
    let body = ""
    request.on("data", (part) => (body += part)).on("end", () => { seen.push({ path: request.url!, headers: request.headers, body }); answer(response, seen.at(-1)!) })
  })
  await new Promise<void>((ready) => server.listen(0, "127.0.0.1", ready))
  closing.push(() => { server.closeAllConnections(); server.close() })
  return { seen, target: new URL(`http://127.0.0.1:${(server.address() as AddressInfo).port}`) }
}
async function relayTo(target: URL, ledger: Ledger, more: { route?: string; limit?: number } = {}) {
  const relay = await startRelay({ target, credential: () => KEY, placeholder: PLACEHOLDER, limit: more.limit ?? 50, maxOutput: 256, ledger, entry: { run: "test", route: more.route ?? "platform", build: "native267RustAi", model: "m" } })
  closing.push(relay.close)
  return relay
}
const ask = (relay: Relay, { body = { max_tokens: 100 } as object, headers = { authorization: `Bearer ${PLACEHOLDER}` } as Record<string, string> } = {}) =>
  fetch(`${relay.origin}/v1/chat/completions?beta=true`, { method: "POST", headers, body: JSON.stringify(body), redirect: "manual" })
const whyNot = async (response: Response) => {
  expect(response.status).toBe(400)
  return ((await response.json()) as { error: { message: string } }).error.message
}

test("a round is counted, sent once with the real key, and leaves neither key nor content behind", async () => {
  const usage = { prompt_tokens: 7, completion_tokens: 3, detail: { cached: 2, tier: "gold" } }
  const { seen, target } = await provider((response) => response.end(`data: {"choices":[{"delta":{"content":"the answer"}}]}\n\ndata: ${JSON.stringify({ usage })}\n\n`))
  const ledger = new Ledger(join(folder(), "deep", "rounds.jsonl"))
  const relay = await relayTo(target, ledger)
  const response = await ask(relay, { body: { max_tokens: 100, messages: [{ role: "tool", content: "the question" }] }, headers: { authorization: `Bearer ${PLACEHOLDER}`, [MARK]: "1" } })
  expect(await response.text()).toContain("the answer")
  expect(seen).toHaveLength(1)
  expect(seen[0]).toMatchObject({ path: "/v1/chat/completions?beta=true", headers: { authorization: `Bearer ${KEY}` } })
  expect(Object.keys(seen[0]!.headers)).not.toContain(MARK)
  expect(ledger.used()).toBe(1)
  expect(relay.rounds).toMatchObject([{ round: 1, hook: "1", status: 200, toolContinuation: true, outputLimit: 100, hungUp: false, usage: { prompt_tokens: 7, completion_tokens: 3, detail: { cached: 2 } } }])
  for (const kept of [JSON.stringify(relay.rounds), readFileSync(ledger.file, "utf8")]) for (const word of [KEY, "the question", "the answer", "gold"]) expect(kept).not.toContain(word)
})

test("all routes and runs share the total, and nothing is sent past it", async () => {
  const file = join(folder(), "rounds.jsonl")
  const { seen, target } = await provider()
  const relays = await Promise.all(["platform", "byok", "custom"].map((route) => relayTo(target, new Ledger(file, 4), { route })))
  for (let round = 0; round < 4; round++) expect((await ask(relays[round % 3]!)).status).toBe(200)
  for (const relay of relays) expect(await whyNot(await ask(relay))).toContain("all 4 rounds are used")
  expect(seen).toHaveLength(4)
  expect(readFileSync(file, "utf8").trim().split("\n").map((line) => JSON.parse(line)).map(({ round, route }) => [round, route])).toEqual([[1, "platform"], [2, "byok"], [3, "custom"], [4, "platform"]])
  expect(TOTAL).toBe(100)
  for (const total of [101, -1, 1.5, Number.NaN]) expect(() => new Ledger(file, total)).toThrow("up to 100")
})

test("a ledger says how many rounds were used, and one that was cut or edited gives none back", async () => {
  const file = join(folder(), "rounds.jsonl")
  const entry = { run: "test", route: "platform", build: "native267RustAi", model: "m" }
  // The last line break is not a round. The next entry gets a line of its own.
  writeFileSync(file, '{"round":1}')
  expect([new Ledger(file, 2).take(entry), new Ledger(file, 2).take(entry)]).toEqual([2, undefined])
  expect(readFileSync(file, "utf8").split("\n").map((line) => line && JSON.parse(line).round)).toEqual([1, 2, ""])
  const { seen, target } = await provider()
  for (const text of ['{"round":2}\n', '{"round":1}\n{"round":3}\n', '{"round":1}\n{"round":1}\n', '{"round":1}\n\n{"round":2}\n', '{"round":1}\n{"rou', "{broken\n", "{}\n", '{"round":"1"}\n']) {
    writeFileSync(file, text)
    expect(() => new Ledger(file).used(), text).toThrow("was cut or edited")
    expect(await whyNot(await ask(await relayTo(target, new Ledger(file)))), text).toContain("was cut or edited")
    expect(readFileSync(file, "utf8")).toBe(text)
  }
  // It went away, or got shorter, while a run used it.
  writeFileSync(file, '{"round":1}\n')
  const ledger = new Ledger(file)
  expect(ledger.take(entry)).toBe(2)
  writeFileSync(file, '{"round":1}\n')
  expect(() => ledger.take(entry)).toThrow("was cut or edited")
  rmSync(file)
  expect(() => ledger.take(entry)).toThrow("was cut or edited")
  expect(seen).toHaveLength(0)
})

test("a request that fails, breaks off or is sent again is a round each time", async () => {
  let asked = 0
  const { seen, target } = await provider((response) => (asked++ % 2 ? void response.destroy() : void response.writeHead(503, { "retry-after": "1" }).end("busy")))
  const ledger = new Ledger(join(folder(), "rounds.jsonl"))
  const relay = await relayTo(target, ledger, { limit: 4 })
  for (let round = 0; round < 6; round++) await ask(relay).then((response) => response.text()).catch(() => {})
  expect(seen).toHaveLength(4)
  expect(ledger.used()).toBe(4)
  expect(relay.rounds.map(({ round, status, failed, refused }) => [round, failed ? "broke off" : status, refused])).toEqual([
    [1, 503, undefined], [2, "broke off", undefined], [3, 503, undefined], [4, "broke off", undefined], [undefined, 400, "this run may use 4 rounds"], [undefined, 400, "this run may use 4 rounds"],
  ])
})

test("what cannot be counted, has no key, may write too much or names a folder of the user is not sent", async () => {
  const { seen, target } = await provider()
  const ledger = new Ledger(join(folder(), "rounds.jsonl"))
  const relay = await relayTo(target, ledger)
  writeFileSync(`${ledger.file}.lock`, "")
  expect(await whyNot(await ask(relay))).toContain("another run counts at this moment")
  rmSync(`${ledger.file}.lock`)
  expect(await whyNot(await ask(relay, { headers: { authorization: "Bearer something-else" } }))).toContain("no key")
  expect(await whyNot(await ask(relay, { body: { max_tokens: 257 } }))).toContain("257")
  expect(await whyNot(await ask(relay, { body: {} }))).toContain("without a limit")
  expect(await whyNot(await ask(relay, { body: { max_tokens: 1, messages: [{ role: "user", content: `${homedir()}/notes` }] } }))).toContain("a folder of the user")
  expect(seen).toHaveLength(0)
  expect(ledger.used()).toBe(0)
})

test("the key stays at the address it was given for", async () => {
  const elsewhere = await provider()
  const { seen, target } = await provider((response) => response.writeHead(307, { location: elsewhere.target.href }).end())
  const ledger = new Ledger(join(folder(), "rounds.jsonl"))
  expect((await ask(await relayTo(target, ledger))).status).toBe(307)
  expect([seen.length, elsewhere.seen.length, ledger.used()]).toEqual([1, 0, 1])
  await expect(relayTo(new URL("http://provider.example/v1"), ledger)).rejects.toThrow("https only")
  await expect(relayTo(new URL("https://user:secret@provider.example/v1"), ledger)).rejects.toThrow("holds no key")
})

test("when the engine hangs up, so does the relay", async () => {
  let gone = false
  const { target } = await provider((response) => { response.write("data: {}\n\n"); response.once("close", () => (gone = true)) })
  const relay = await relayTo(target, new Ledger(join(folder(), "rounds.jsonl")))
  const hangUp = new AbortController()
  const response = await fetch(`${relay.origin}/v1/chat/completions`, { method: "POST", headers: { authorization: `Bearer ${PLACEHOLDER}` }, body: '{"max_tokens":1}', signal: hangUp.signal })
  await response.body!.getReader().read()
  hangUp.abort()
  for (let tries = 0; tries < 3000 && !(gone && relay.rounds[0]!.totalMs !== undefined); tries++) await Bun.sleep(10)
  expect(gone).toBe(true)
  expect(relay.rounds).toMatchObject([{ round: 1, status: 200, hungUp: true }])
})

test("the relay reads no faster than the engine, and a hang-up ends its wait", async () => {
  const MB = Buffer.alloc(1 << 20, "x")
  let given = 0
  let gone = 0
  const { target } = await provider((response) => {
    response.once("close", () => gone++)
    const more = (left: number): void => { if (left && !response.destroyed) response.write(MB, () => { given++; more(left - 1) }); else response.end() }
    more(64)
  })
  const relay = await relayTo(target, new Ledger(join(folder(), "rounds.jsonl")))
  const { port } = new URL(relay.origin)
  const open = () => new Promise<http.IncomingMessage>((ready, failed) => {
    http.request({ port, method: "POST", path: "/v1/chat/completions", headers: { authorization: `Bearer ${PLACEHOLDER}` } }, (response) => ready(response.pause())).once("error", failed).end('{"max_tokens":1}')
  })
  const slow = await open()
  await Bun.sleep(500)
  // What the sockets hold is on its way. The rest stays with the provider until somebody reads.
  expect(given).toBeLessThan(32)
  let read = 0
  for await (const chunk of slow) read += (chunk as Buffer).length
  expect([read, relay.rounds[0]!.hungUp]).toEqual([64 << 20, false])
  const left = await open()
  await Bun.sleep(200)
  left.destroy()
  for (let tries = 0; tries < 3000 && !(gone === 2 && relay.rounds[1]!.totalMs !== undefined); tries++) await Bun.sleep(10)
  expect([gone, relay.rounds[1]!.hungUp, relay.rounds[1]!.totalMs !== undefined]).toEqual([2, true, true])
})
