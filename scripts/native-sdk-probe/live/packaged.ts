// Has the packaged application ask real providers over its three ways to a model, once, and writes down what became of each request:
//   bun scripts/native-sdk-probe/live/packaged.ts --bundle "<…/Code Puppy.app>" --evidence <folder outside of the home>
//     --ledger <file> --credential-file <file> --platform-url <url>
//     [--byok-url <url>] [--byok-credential-file <file>]       DeepSeek, which the application knows; its own is https://api.deepseek.com/v1
//     [--custom-url <url>] [--custom-credential-file <file>]   an endpoint only the user knows
//     [--model deepseek-v4-flash]                              what they are asked for, a model of the platform
//     [--routes platform,byok,custom] [--max-output 393216] [--total 100]
//
// Where a route has no address or key of its own, the platform stands in for it, and the record says so. Each route takes four requests:
// an answer, one with a tool, which is two, and one that is stopped long before it is whole. They go from the package to the scene of
// `codepuppy-desktop/tests/scenarios/packaged_models.rs`, from there to a relay of this process and once to the provider. None is made
// again. All runs share the ledger of `./run.ts`; this one says how many requests it may be and does not begin when fewer are left.
//
// The home of the run is made in the evidence folder (`inAHomeOfItsOwn`), and its path is in what the model is told. So that folder is
// not in the home of the user, and it is no temporary one either: every fence leaves those open.
//
// Ends with 0 when all of that holds, and with 1 when something does not. A provider that had said all before the stop shows nothing about
// it: that is neither, the record calls it "not proven" and says why, and the command ends with 2.
//
// The package never gets the key, and the scene only a placeholder. The record has the numbers, the times and what was seen. What was
// asked and answered goes away with the home of the run.
import { existsSync, mkdirSync, readFileSync, readdirSync, realpathSync, writeFileSync } from "node:fs"
import { homedir } from "node:os"
import { basename, dirname, join, resolve } from "node:path"
import { parseArgs } from "node:util"
import { repository } from "../../native-package/engine-runtime"
import { OUTSIDE, SUMMARY_FILE, type ScenesSummaryIndex, type SuiteReceipt } from "../../native-package/verify-scenes"
import { Ledger, TOTAL } from "./ledger"
import { startRelay, type Relay, type Round } from "./relay"

const ROUTES = ["platform", "byok", "custom"] as const
type Route = (typeof ROUTES)[number]
const [[SCENE, VARIABLE]] = Object.entries(OUTSIDE) as [[string, string]]
/** What the scene asks for on each route, and how many requests that takes. The last one is stopped. */
const TURNS = { answer: 1, tool: 2, stopped: 1 }
const EACH = Object.values(TURNS).reduce((sum, requests) => sum + requests, 0)
/** The provider the scene brings a key for, and its model in the list of the application (`ROUTES` in packaged_models.rs). */
const DEEPSEEK = { host: "api.deepseek.com", pick: "deepseek-flash" }
const PLATFORM_MODELS = "packages/codepuppy-contracts-consumer/vendor/alpha-platform/contracts/v4/fixtures/producer/model-catalog.json"
/** As much as the application lets a model of these write. It is not told to ask for less: the package is what is looked at. */
const MOST_OUTPUT = 393_216
const PLACEHOLDER = "not-a-secret-live"

/** A route: who is asked, what the user picks in the application, and what that is called there. */
interface Way {
  route: Route
  url: URL
  key: () => string
  pick: string
  model: string
  /** Somebody answers in the place of whoever it is meant to be. */
  standsIn: boolean
}

/** What the scene writes down (`Talks` in packaged_models.rs). */
interface Facts {
  routes: Array<{ route: Route; picked: string; turns: object[]; again?: object }>
  named: number
  wrong: string[]
  /** What it could not show, and why. */
  unproven: string[]
  /** It came to its end, and nothing was wrong. */
  holds?: boolean
}

/** What a run says of the application, and what the command ends with. */
const OUTCOMES = { proven: 0, failed: 1, "not proven": 2 }
/** How `verify-scenes.ts` says that a test did not hold, whatever that was. */
const ENDED_RED = / exited with code 101 and signal none$/

export type Play = (bundle: string, evidence: string, told: string) => Promise<Pick<SuiteReceipt, "status" | "candidate" | "problems"> | undefined>

/** Where a path leads once what is there of it is followed. */
const real = (path: string): string => {
  try {
    return realpathSync(path)
  } catch {
    return dirname(path) === path ? path : join(real(dirname(path)), basename(path))
  }
}

function options(args: string[]) {
  const text = { type: "string" } as const
  // A key may stand where another argument belongs, so no error says what one was.
  const quietly = <T>(why: string, read: () => T) => { try { return read() } catch { throw new Error(why) } }
  const { values } = quietly("an argument is none of this command, or stands without its option", () => parseArgs({ args, options: {
    bundle: text, evidence: text, ledger: text, "credential-file": text, "platform-url": text, "byok-url": text, "byok-credential-file": text,
    "custom-url": text, "custom-credential-file": text, model: text, routes: text, "max-output": text, total: text,
  } }))
  type Name = keyof typeof values
  const need = (name: Name) => { const value = values[name]; if (!value) throw new Error(`--${name} is needed`); return value }
  const whole = (name: Name, standard: number) => {
    const value = values[name] ?? String(standard)
    if (!/^[1-9]\d*$/.test(value)) throw new Error(`--${name} is a whole number`)
    return Number(value)
  }
  const address = (name: Name) => quietly(`--${name} is an address`, () => new URL(need(name)))
  const keyIn = (name: Name) => {
    const file = resolve(need(name))
    const value = quietly(`--${name} names a file that cannot be read`, () => readFileSync(file, "utf8").trim())
    if (!value) throw new Error(`--${name} names a file that holds no key`)
    return () => value
  }

  const evidence = resolve(need("evidence"))
  if (`${real(evidence)}/`.startsWith(`${realpathSync(homedir())}/`)) throw new Error("--evidence is outside of the home folder, for the path of the project is in each request")
  const model = values.model ?? "deepseek-v4-flash"
  const known: Array<{ id: string; display: { name: string } }> = JSON.parse(readFileSync(join(repository, PLATFORM_MODELS), "utf8")).value.data
  const name = known.find(({ id }) => id === model)?.display.name
  if (!name) throw new Error(`--model is one of ${known.map(({ id }) => id).join(", ")}`)
  const chosen = (values.routes ?? ROUTES.join()).split(",")
  if (new Set(chosen).size !== chosen.length || chosen.some((route) => !ROUTES.includes(route as Route))) throw new Error(`--routes is some of ${ROUTES.join()}`)

  const platform = { url: address("platform-url"), key: keyIn("credential-file") }
  const [byok, custom] = (["byok", "custom"] as const).map((route) => ({
    url: values[`${route}-url`] ? address(`${route}-url`) : platform.url,
    key: values[`${route}-credential-file`] ? keyIn(`${route}-credential-file`) : platform.key,
  })) as [typeof platform, typeof platform]
  const standsIn = byok.url.host !== DEEPSEEK.host
  const all: Record<Route, Way> = {
    platform: { route: "platform", ...platform, pick: name, model, standsIn: false },
    byok: { route: "byok", ...byok, pick: DEEPSEEK.pick, model: standsIn ? model : DEEPSEEK.pick, standsIn },
    custom: { route: "custom", ...custom, pick: model, model, standsIn: custom.url.host === platform.url.host },
  }
  return {
    bundle: resolve(need("bundle")), evidence, ledger: resolve(need("ledger")), total: whole("total", TOTAL), maxOutput: whole("max-output", MOST_OUTPUT),
    ways: ROUTES.filter((route) => chosen.includes(route)).map((route) => all[route]),
  }
}

/** Plays the scene on the application and returns what `verify-scenes.ts` found, or nothing when it did not get that far. */
const scene: Play = async (bundle, evidence, told) => {
  const index = join(evidence, SUMMARY_FILE)
  const runs = (): ScenesSummaryIndex["runs"] => (existsSync(index) ? JSON.parse(readFileSync(index, "utf8")).runs : [])
  const before = runs().length
  const command = [process.execPath, join(repository, "scripts/native-package/verify-scenes.ts"), "--bundle", bundle, "--evidence", evidence, "--only", "models", "--test", SCENE]
  await Bun.spawn(command, { cwd: repository, env: { ...process.env, [VARIABLE]: told }, stdin: "ignore", stdout: "inherit", stderr: "inherit" }).exited
  const made = runs()[before]
  return made && JSON.parse(readFileSync(join(evidence, made.receipts[0]!.receipt), "utf8"))
}

/** Whoever hangs up once the provider said what it took has cut nothing off. */
const isCut = ({ hungUp, usage }: Round) => hungUp && !usage

/** What the requests over one route do not show, by what the relay saw of them. */
export function unprovenOf(route: string, rounds: readonly Round[]) {
  const sent = rounds.filter(({ round }) => round !== undefined)
  return sent.length === EACH && !isCut(sent[EACH - 1]!) ? [`${route}: the relay saw no request that was cut off`] : []
}

/** What does not hold of the requests over one route, by what the relay saw of them. */
export function problemsOf(route: string, rounds: readonly Round[]) {
  const sent = rounds.filter(({ round }) => round !== undefined)
  // The model gets the result of the tool in the third, and only the fourth may be cut off.
  const inOrder = sent.every((one, at) => one.toolContinuation === (at === 2) && (at === 3 || !isCut(one)))
  return [
    ...(sent.length === EACH ? [] : [`${route}: ${sent.length} requests were sent and not ${EACH}`]),
    ...rounds.flatMap(({ refused }) => (refused ? [`${route}: a request was not sent: ${refused}`] : [])),
    ...sent.flatMap(({ round, status, failed }) => (status === 200 && !failed ? [] : [`${route}: round ${round} ended with ${failed ?? status ?? "no answer"}`])),
    ...(sent.length !== EACH || inOrder ? [] : [`${route}: not an answer, a tool with what came of it, and one more after that`]),
  ]
}

export async function packaged(args: string[], { play = scene, say = console.log }: { play?: Play; say?: (line: string) => void } = {}) {
  const { bundle, evidence, ledger: file, total, maxOutput, ways } = options(args)
  const ledger = new Ledger(file, total)
  const [before, most] = [ledger.used(), ways.length * EACH]
  say(`At most ${most} requests, ${EACH} over each of: ${ways.map(({ route }) => route).join(", ")}. ${before} of ${total} are used.`)
  if (total - before < most) throw new Error(`${total - before} of ${total} requests are left, and this may be ${most}. Nothing was sent.`)

  const at = new Date().toISOString()
  const run = `packaged-${at.replace(/[:.]/g, "-")}`
  const { buildId } = JSON.parse(readFileSync(join(dirname(real(bundle)), "candidate.json"), "utf8")) as { buildId: string }
  mkdirSync(evidence, { recursive: true })
  const written = join(evidence, `${run}-facts.json`)
  const relays: Relay[] = []
  let receipt: Awaited<ReturnType<Play>>
  try {
    const routes: Record<string, object> = {}
    for (const { route, url, key, pick, model } of ways) {
      const relay = await startRelay({ target: url, credential: key, placeholder: PLACEHOLDER, limit: EACH, maxOutput, ledger, entry: { run, route, build: `${buildId} package`, model } })
      relays.push(relay)
      // The application asks for the model by the name DeepSeek has for it. Whoever stands in is asked by its own.
      const asks = route === "byok" ? pick : model
      routes[route] = { relay: `${relay.origin}${url.pathname.replace(/\/$/, "")}/chat/completions`, pick, asks, ...(asks === model ? {} : { asked: model }) }
    }
    receipt = await play(bundle, evidence, JSON.stringify({ placeholder: PLACEHOLDER, facts: written, routes }))
  } finally {
    for (const relay of relays) relay.close()
  }

  const facts: Facts | undefined = existsSync(written) ? JSON.parse(readFileSync(written, "utf8")) : undefined
  // A test program knows nothing between green and red. So the scene ends red for what it could not show, and says when it was only that.
  const isOnlyUnproven = receipt?.status === "failed" && facts?.holds === true && facts.unproven.length > 0
  const problems = [
    ...(receipt?.status === "passed" || isOnlyUnproven ? [] : [`the scene is ${receipt?.status ?? "not played"}`]),
    ...(receipt?.problems ?? []).filter((problem) => !(isOnlyUnproven && ENDED_RED.test(problem))),
    ...(facts ? facts.wrong : ["the scene wrote nothing down"]),
    ...ways.flatMap(({ route }, index) => problemsOf(route, relays[index]!.rounds)),
  ]
  const unproven = [...(facts?.unproven ?? []), ...ways.flatMap(({ route }, index) => unprovenOf(route, relays[index]!.rounds))]
  const outcome: keyof typeof OUTCOMES = problems.length > 0 ? "failed" : unproven.length > 0 ? "not proven" : "proven"
  const record = {
    schemaVersion: 2, run, at, scene: SCENE, outcome, status: receipt?.status ?? null, candidate: receipt?.candidate ?? null,
    requests: { atMost: most, usedBefore: before, usedAfter: ledger.used(), total },
    routes: ways.map(({ route, url, pick, model, standsIn }, index) => {
      const seen = facts?.routes.find((one) => one.route === route)
      return { route, provider: url.host, standsIn, picked: pick, model, sent: relays[index]!.rounds, turns: seen?.turns ?? null, again: seen?.again ?? null }
    }),
    // The application has each chat named by a request of its own, which the scene answers itself.
    namedByTheScene: facts?.named ?? null,
    problems,
    unproven,
  }
  const text = `${JSON.stringify(record, null, 2)}\n`
  // Looked at before it is written, and what the run left behind too.
  const holdsKey = (said: string) => ways.some(({ key }) => said.includes(key()))
  const left = readdirSync(evidence, { recursive: true, withFileTypes: true }).filter((one) => one.isFile()).map((one) => join(one.parentPath, one.name))
  const leaks = [...left, file].filter((path) => existsSync(path) && holdsKey(readFileSync(path, "utf8")))
  if (holdsKey(text) || holdsKey(JSON.stringify(receipt ?? null))) leaks.push("what is said of the run, which was not written")
  if (leaks.length > 0) throw new Error(`the key is in ${leaks.join(", ")}`)
  const path = join(evidence, `${run}.json`)
  writeFileSync(path, text)
  return { path, record, problems }
}

if (import.meta.main) {
  try {
    const { path, record, problems } = await packaged(process.argv.slice(2))
    for (const { route, sent } of record.routes) for (const { round, refused, failed, status, hungUp } of sent) {
      console.log([route, round === undefined ? "not sent" : `round ${round}`, refused ?? failed ?? status, hungUp ? "hung up" : ""].filter(Boolean).join(", "))
    }
    for (const problem of problems) console.log(`does not hold: ${problem}`)
    for (const why of record.unproven) console.log(`not proven: ${why}`)
    console.log(record.outcome)
    console.log(path)
    process.exitCode = OUTCOMES[record.outcome]
  } catch (error) {
    console.error((error as Error).message)
    process.exitCode = 1
  }
}
