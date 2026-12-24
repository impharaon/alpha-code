// Asks a real provider a few times through the managed engine and writes down what each request was. One command for the three routes:
//   bun scripts/native-sdk-probe/live/run.ts --route platform|byok|custom --model <id> --rounds <n> --profile <new folder outside of the home>
//     --ledger <file> --report <folder> (--credential-file <file> | --credential-env <NAME>)
//     [--base-url <url>]              where the platform or the user's own server answers; byok has the address of the app
//     [--provider deepseek]           byok: whose key it is (packages/ui-mac/src/main/byok-adapters.ts)
//     [--wire chat|messages]          custom: the API its server speaks
//     [--turns text,tool,cancel]      1, 2 and 1 rounds, if the provider answers at once
//     [--build native267RustAi]       or native267, the engine that ships
//     [--max-output 256] [--total 100]
//
// A round is one request that leaves this machine, a retry of the engine as well. It is in the ledger before it leaves. All runs share
// one ledger, and at the total nothing is sent any more (`./ledger.ts`, `./relay.ts`). Run it with `--rounds 1` first.
//
// It needs OPENCODE_TEST_HOME and the four XDG folders in it (`../isolation.ts`). The engine never gets the key, only a placeholder. The profile is made for the run and removed after it, because the conversation is
// in there. A report has neither the question nor the answer nor the key.
import "../isolation"
import { existsSync, mkdirSync, readdirSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs"
import { createHash } from "node:crypto"
import { spawnSync } from "node:child_process"
import { homedir } from "node:os"
import { basename, dirname, join, resolve } from "node:path"
import { parseArgs } from "node:util"
import { BYOK_ADAPTERS, byokAdapter } from "../../../packages/ui-mac/src/main/byok-adapters"
import { buildEngine, hostFiles, managedEngine, PLATFORM_KEY, repo, sandbox, type ManagedEngine, type Options } from "../managed-engine"
import { Ledger, TOTAL } from "./ledger"
import { MARK, startRelay, type Round } from "./relay"

const BUILDS = { native267RustAi: join(import.meta.dir, "../rust-engine.ts"), native267: undefined } as const
const TURNS = {
  text: { needs: 1, prompt: () => "Reply with the single word: ready" },
  tool: { needs: 2, prompt: (note: string) => `Read the file ${note} with the read tool. Then reply with the one word that is in it.` },
  cancel: { needs: 1, prompt: () => "Count from 1 to 200, one number on each line, and nothing else." },
} as const
type TurnName = keyof typeof TURNS
/** The one lifetime of a turn: longer than the engine tries by itself. A turn that is not over by then is cancelled. */
const PATIENCE = 180_000
/** What a cancelled turn has to end in. */
const GRACE = 20_000

/** Marks each request with a number and says when a hook ran. It sees no more of it than its status. */
const PLUGIN = `let count = 0
const say = (value) => console.log("HOOK " + JSON.stringify(value))
export default { id: "probe.user-plugin", setup: async (ctx) => {
  await ctx.session.hook("http.request", async (event) => {
    const mark = String(++count), headers = new Headers(event.request.headers)
    headers.set("${MARK}", mark)
    event.request = new Request(event.request, { headers })
    say({ mark, hook: "http.request", kind: event.kind })
  })
  await ctx.session.hook("http.response", async (event) => say({ mark: event.request.headers.get("${MARK}"), hook: "http.response", status: event.response.status }))
} }
`

function options(args: string[]) {
  const text = { type: "string" } as const
  // A key may stand where another argument belongs, so no error says what one was.
  const quietly = <T>(why: string, read: () => T) => { try { return read() } catch { throw new Error(why) } }
  const { values } = quietly("an argument is none of this command, or stands without its option", () => parseArgs({ args, options: {
    route: text, model: text, rounds: text, profile: text, ledger: text, report: text, "credential-file": text, "credential-env": text,
    "base-url": text, provider: text, wire: text, turns: text, build: text, "max-output": text, total: text,
  } }))
  const need = (name: keyof typeof values) => { const value = values[name]; if (!value) throw new Error(`--${name} is needed`); return value }
  const oneOf = <T extends string>(name: keyof typeof values, value: string, known: readonly T[]) => {
    if (!known.includes(value as T)) throw new Error(`--${name} is one of ${known.join(", ")}`)
    return value as T
  }
  const whole = (name: keyof typeof values, value: string, most = Number.MAX_SAFE_INTEGER) => {
    const number = Number(value)
    if (!/^[1-9]\d*$/.test(value) || number > most) throw new Error(`--${name} is a whole number from 1 to ${most}`)
    return number
  }
  const [profile, ledger, report] = [resolve(need("profile")), resolve(need("ledger")), resolve(need("report"))]
  // The profile is removed after the run, and nothing that has to stay with it.
  for (const [name, path] of Object.entries({ ledger, report })) if (inside(path, profile)) throw new Error(`--${name} is outside of --profile, for the profile goes away after the run`)
  const route = oneOf("route", need("route"), ["platform", "byok", "custom"])
  const adapter = route === "byok" ? byokAdapter(oneOf("provider", need("provider"), BYOK_ADAPTERS.map(({ id }) => id))) : undefined
  return {
    route, adapter, model: need("model"), rounds: whole("rounds", need("rounds"), TOTAL), total: whole("total", values.total ?? String(TOTAL), TOTAL),
    target: quietly("--base-url is an address", () => new URL(adapter && !values["base-url"] ? adapter.baseURL : need("base-url"))),
    wire: oneOf("wire", values.wire ?? "chat", ["chat", "messages"]),
    turns: (values.turns ?? "text,tool,cancel").split(",").map((name) => oneOf("turns", name, Object.keys(TURNS) as TurnName[])),
    build: oneOf("build", values.build ?? "native267RustAi", ["native267RustAi", "native267"]), maxOutput: whole("max-output", values["max-output"] ?? "256", 4096),
    profile, ledger, report, credential: credentialOf(values["credential-file"], values["credential-env"]),
  }
}

/** Where a path leads once what is there of it is followed: a link into the profile is in the profile. */
const real = (path: string): string => { try { return realpathSync(path) } catch { return dirname(path) === path ? path : join(real(dirname(path)), basename(path)) } }
const inside = (path: string, folder: string) => (real(path) + "/").toLowerCase().startsWith(real(folder).toLowerCase() + "/")

function credentialOf(file: string | undefined, name: string | undefined) {
  if ((file === undefined) === (name === undefined)) throw new Error("the key comes from --credential-file or from --credential-env")
  let value: string | undefined
  try { value = (file === undefined ? process.env[name!] : readFileSync(resolve(file), "utf8"))?.trim() } catch {}
  // Nothing this command starts is to find it in its environment.
  if (name !== undefined) delete process.env[name]
  if (!value) throw new Error(file === undefined ? "--credential-env names a variable that holds no key" : "--credential-file names a file that cannot be read or holds no key")
  return () => value
}

type Asked = ReturnType<typeof options>

/** The route as main sets it up, with this machine in front of the provider and a small limit for the answer. */
function routeOf({ route, adapter, model, wire, maxOutput, target }: Asked, origin: string) {
  const baseURL = origin + target.pathname.replace(/\/$/, "")
  const limited = { [model]: { name: model, limit: { context: 128_000, output: maxOutput } } }
  const setup = (providerID: string, more: Partial<Options>) => ({ providerID, setup: { platform: `${origin}/not-asked`, models: { [providerID]: limited }, ...more } })
  if (route === "platform") return setup("codepuppy", { platform: baseURL })
  if (adapter) return setup(`${adapter.id}-byok`, { keys: { [adapter.keyEnv]: { key: PLATFORM_KEY, provider: `${adapter.id}-byok`, baseURL } } })
  return setup("live-custom", { custom: [{ id: "live-custom", name: "Custom", compat: wire === "messages" ? "anthropic" : "openai", baseURL, models: [model], key: PLATFORM_KEY }] })
}

async function turn(engine: ManagedEngine, name: TurnName, model: { providerID: string; id: string }, patient: number) {
  const id = await engine.session(model, "live")
  await engine.prompt(id, TURNS[name].prompt(join(engine.workspace, "note.txt")))
  const over = engine.settled(id, "reject", patient + GRACE)
  let cancelled: "asked" | "too late" | undefined
  const interrupt = () => engine.call("POST", `/api/session/${id}/interrupt`)
  const patience = setTimeout(() => { cancelled = "too late"; interrupt().catch(() => {}) }, patient)
  over.catch(() => {}).finally(() => clearTimeout(patience))
  if (name === "cancel") {
    let resting = false
    over.then(() => (resting = true), () => (resting = true))
    const answering = () => engine.events.some((event) => /\.delta$/.test(event.type) && event.data?.sessionID === id)
    while (!resting && !answering()) await Bun.sleep(10)
    if (!resting) { cancelled = "asked"; await interrupt() }
  }
  await over
  await Bun.sleep(200)
  const messages = await engine.messages(id)
  const steps = messages.filter((message) => message.type === "assistant")
  const last = messages.at(-1)
  return { cancelled, tokens: steps.map((step) => step.tokens), tools: steps.flatMap((step) => step.content ?? []).filter((part) => part.type === "tool").map((part) => ({ name: part.name, status: part.state.status })), outcome: last?.outcome ?? null, error: last?.error?.type ?? null }
}

const files = (folder: string): string[] => readdirSync(folder, { recursive: true, withFileTypes: true }).filter((entry) => entry.isFile()).map((entry) => join(entry.parentPath, entry.name))

export async function live(args: string[], { patience = PATIENCE } = {}) {
  const asked = options(args)
  const { profile, report, credential } = asked
  if (existsSync(profile)) throw new Error("--profile is there already, and a run has a profile of its own")
  const run = `${asked.route}-${new Date().toISOString().replace(/[:.]/g, "-")}`
  const ledger = new Ledger(asked.ledger, asked.total)
  ledger.used()
  mkdirSync(profile, { recursive: true })
  const root = realpathSync(profile)
  const box = sandbox()
  try {
    // A provider is not told where the user of this machine keeps things.
    if (root.startsWith(realpathSync(homedir()) + "/")) throw new Error("the profile is outside of the home folder, for its path is in each request")
    const built = join(box.path, asked.build)
    const engineBuild = buildEngine(join(built, "engine"), BUILDS[asked.build])
    if (!engineBuild.ok) throw new Error(`${asked.build} does not build:\n${engineBuild.output.slice(-3000)}`)
    const host = await hostFiles(join(built, "engine"), join(built, "host"))
    const relay = await startRelay({ target: asked.target, credential, placeholder: PLATFORM_KEY, limit: asked.rounds, maxOutput: asked.maxOutput, ledger, entry: { run, route: asked.route, build: asked.build, model: asked.model } })
    const { providerID, setup } = routeOf(asked, relay.origin)
    const engine = await managedEngine({ host, root, plugin: PLUGIN, ...setup })
    const turns: Array<{ name: TurnName; from: number; to: number } & Awaited<ReturnType<typeof turn>>> = []
    const skipped: TurnName[] = []
    // A turn that breaks ends the run, and so does a ledger that is not what it was. The rounds are counted, so they are reported too.
    let broken: string | undefined
    const used = () => { try { return ledger.used() } catch (error) { broken ??= (error as Error).message; return null } }
    let sdk: Partial<Awaited<ReturnType<ManagedEngine["sdk"]>>> = {}
    try {
      writeFileSync(join(engine.workspace, "note.txt"), "lantern\n")
      for (const name of asked.turns) {
        const left = Math.min(asked.rounds - relay.rounds.filter(({ round }) => round !== undefined).length, asked.total - (used() ?? asked.total))
        if (broken) break
        if (left < TURNS[name].needs) { skipped.push(name); continue }
        const from = relay.rounds.length
        const result = await turn(engine, name, { providerID, id: asked.model }, patience).catch((error: Error) => {
          broken = `the turn ${name} broke: ${error.name}`
          return { cancelled: undefined, tokens: [], tools: [], outcome: null, error: broken }
        })
        turns.push({ name, from, to: relay.rounds.length, ...result })
        if (broken) break
      }
      sdk = (await engine.sdk()) ?? {}
    } finally {
      await engine.stop()
      relay.close()
    }

    const hooks = engine.log.flatMap((text) => text.split("\n")).filter((text) => text.startsWith("HOOK ")).map((text) => JSON.parse(text.slice(5)) as { mark: string; hook: string; status?: number })
    const revision = spawnSync("git", ["rev-parse", "HEAD"], { cwd: repo, encoding: "utf8" }).stdout.trim()
    const common = {
      run, route: asked.route, provider: asked.adapter?.id ?? null, build: asked.build, sdkMode: sdk.file ? "rust" : "ts",
      module: sdk.file ? createHash("sha256").update(readFileSync(sdk.file)).digest("hex") : null, revision, host: asked.target.host, model: asked.model,
    }
    const reports = turns.flatMap(({ name, from, to, tokens, tools, cancelled, outcome, error }) => {
      const rounds = relay.rounds.slice(from, to)
      // The engine keeps the usage of the steps that were answered, in their order.
      const answered = rounds.filter((round) => round.status === 200 && !round.failed)
      return rounds.map((round: Round, index) => {
        const { hook, usage, ...said } = round
        return {
          ...common, turn: name, attempt: index + 1, sent: round.round !== undefined, ...said, hooks: hooks.filter(({ mark }) => mark === hook).map(({ mark: _, ...ran }) => ran),
          cancel: cancelled ?? null, usage: { provider: usage ?? null, engine: tokens[answered.indexOf(round)] ?? null },
          finalState: { outcome, error, tools },
        }
      })
    })
    const written = reports.map((item, index) => [join(report, `${run}-${String(index + 1).padStart(2, "0")}.json`), JSON.stringify(item, null, 2) + "\n"] as const)
    // Looked at before anything is written, and what the run left behind too.
    const leaks = [...files(root), ...[asked.ledger].filter(existsSync)].filter((file) => readFileSync(file).includes(credential()))
    if (written.some(([, text]) => text.includes(credential()))) leaks.push("a report, which was not written")
    if (engine.log.some((line) => line.includes(credential()))) leaks.push("the log of the engine")
    if (leaks.length) throw new Error(`the key is in ${leaks.join(", ")}`)
    mkdirSync(report, { recursive: true })
    for (const [file, text] of written) writeFileSync(file, text)
    const total = { used: used(), total: asked.total, ...(broken ? { broken } : {}) }
    return { run, sdkMode: common.sdkMode, stepsAskedThroughTheModule: sdk.opened ?? null, sent: reports.filter(({ sent }) => sent).length, refused: reports.filter(({ sent }) => !sent).length, skipped, elsewhere: engine.elsewhere, ...total, reports: written.map(([file]) => file), rounds: reports }
  } finally {
    if (!process.env.PROBE_BOX) box.remove()
    rmSync(root, { recursive: true, force: true })
  }
}

if (import.meta.main) {
  try {
    const { rounds, ...result } = await live(process.argv.slice(2))
    for (const { round, turn: name, status, failed, refused, hungUp, finalState } of rounds) console.log([round === undefined ? "not sent" : `round ${round}`, name, refused ?? failed ?? status, hungUp ? "hung up" : "", finalState.outcome ?? finalState.error].filter(Boolean).join(", "))
    console.log(JSON.stringify(result, null, 1))
    if ("broken" in result) process.exitCode = 1
  } catch (error) {
    console.error((error as Error).message)
    process.exitCode = 1
  }
}
