// T12: the managed engine of OpenCode 2.6.7 on the standalone Node 24, built twice from this checkout, once as it asks its models
// today and once through the Rust AI SDK. Both run the same turns over the three routes against a model of this process.
//   bun scripts/native-sdk-probe/verify-t12.ts [receipt.json]
// packages/ext/dist must be built. Nothing leaves the machine.
import "./isolation"
import { cpSync, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { spawnSync } from "node:child_process"
import { arch, platform } from "node:os"
import { join } from "node:path"
import { isDeepStrictEqual } from "node:util"
import { AC03_PENDING, SWITCH_AXES, T12_ASKED, t12Inputs } from "../native-architecture/g9"
import { capabilityInventory } from "./capability-inventory"
import { buildEngine, EngineDidNotStart, hostFiles, managedEngine, repo, sandbox } from "./managed-engine"
import { modelEndpoint } from "./model-endpoint"
import { REVERSALS } from "./reversed-engine"
import { clientCertificate } from "./client-certificate"
import { compared, firstDifference } from "./compare-turns"
import { axisProblems, givenBack, stepProblems } from "./switch-axes"
import { goOn, recordedText, ROUTE_NAMES, runTurns, type Observed, type Turn } from "./turns"

type Json = Record<string, any>
const MODULE = "assets/codepuppy-engine-native.node"

const summary = ({ sent, hooks, asked, messages }: Turn) => {
  const last = messages.at(-1)
  return {
    answeredWith: sent.map((request) => request.answeredWith), keyed: sent.every((request) => request.keyed),
    hungUp: sent.map((request) => request.hungUp), hooks: hooks.length, asked, outcome: last?.outcome, error: last?.error?.type ?? null,
    tokens: messages.filter((message) => message.type === "assistant" && message.tokens).map(({ tokens }) => [tokens.input, tokens.output]),
  }
}

// ── the run ─────────────────────────────────────────────────────────────────────────────────

const box = sandbox()
const problems: string[] = []
const expect = (what: string, ok: boolean, more: unknown = "") => { if (!ok) problems.push(what + (more ? `: ${typeof more === "string" ? more : JSON.stringify(more)}` : "")) }
const at = (...path: string[]) => join(box.path, ...path)
const root = (name: string) => { const folder = at("roots", `${name}-${process.pid}`); rmSync(folder, { recursive: true, force: true }); return folder }

try {
  const plugins = { native267: undefined, native267RustAi: join(import.meta.dir, "rust-engine.ts"), reversed: join(import.meta.dir, "reversed-engine.ts") }
  const [ts, rust, reversed] = (await Promise.all(Object.entries(plugins).map(async ([name, plugin]) => {
    const built = buildEngine(at(name, "engine"), plugin)
    if (!built.ok) throw new Error(`${name} does not build:\n${built.output.slice(-3000)}`)
    return hostFiles(at(name, "engine"), at(name, "host"))
  }))) as [string, string, string]

  const roots = { native267: root("ts"), native267RustAi: root("rust") }
  const [official, other] = await Promise.all([runTurns({ host: ts, root: roots.native267 }), runTurns({ host: rust, root: roots.native267RustAi })])
  const observed: Record<"native267" | "native267RustAi", Observed> = { native267: official, native267RustAi: other }

  // Each turn, on both sides.
  const turns: Json = {}
  for (const [name, answers] of Object.entries(T12_ASKED)) {
    const { same, difference } = compared(name, official.turns[name]!, other.turns[name]!)
    turns[name] = { native267: summary(official.turns[name]!), native267RustAi: summary(other.turns[name]!), same }
    expect(`${name} is the same in both engines`, same, difference)
    for (const [build, { turns: ran }] of Object.entries(observed))
      expect(`${build}, ${name}: the requests and their answers`, isDeepStrictEqual(ran[name]!.sent.map(({ answeredWith }) => answeredWith), answers), ran[name]!.sent.map(({ answeredWith }) => answeredWith))
  }

  // Who asked.
  const builds = Object.fromEntries(Object.entries(observed).map(([build, { runtime, module, requests, strays, elsewhere, seenElsewhere, withoutKey }]) => {
    const steps = requests + ROUTE_NAMES.length // One step of each route is answered by a hook and not sent.
    expect(`${build}: nothing went anywhere else`, strays.length + elsewhere.length === 0, [...strays, ...elsewhere])
    expect(`${build}: a request that does go elsewhere is seen`, seenElsewhere.join() === "refused.invalid:443", seenElsewhere)
    if (build === "native267") expect("native267 has no part of the Rust AI SDK", module.file === undefined && !existsSync(join(ts, MODULE)))
    else {
      expect("the Rust AI SDK is the one of this build", module.file === join(rust, MODULE), module.file)
      expect("every step was asked through the Rust AI SDK, once", module.opened === steps, `${module.opened} of ${steps}`)
      expect("no step is held after its end", module.held === 0, module.held)
    }
    return [build, {
      sdkMode: module.file ? "rust" : "ts", runtime, module: module.file ? MODULE : null, stepsAsked: module.opened ?? null, stepsNotClosed: module.held ?? null,
      requests, requestsElsewhere: strays.length + elsewhere.length, seenElsewhere, withoutKey,
    }]
  }))

  // The axes and the way of each step, and the same checks when the adapter breaks them.
  const problemsOf = { native267: axisProblems(official), native267RustAi: axisProblems(other) }
  for (const [build, found] of Object.entries(problemsOf)) for (const [axis, wrong] of Object.entries(found)) expect(`${build}, ${axis}`, wrong.length === 0, wrong)
  const stepsOf = { native267: stepProblems(official), native267RustAi: stepProblems(other) }
  for (const [build, wrong] of Object.entries(stepsOf)) expect(`${build}, each step`, wrong.length === 0, wrong)
  const some = /: (text|tool and next step|a tool that has to be approved|a tool that is refused|a hook changes the request|after a new key)$/
  const broken = async (what: keyof typeof REVERSALS | "nothing") => {
    const ran = await runTurns({ host: reversed, root: root(`reversed-${what}`), only: (name) => some.test(name), env: { T12_REVERSED: what } })
    const asked = ran.module.opened === ran.requests && ran.module.held === 0
    return { sumIsRight: asked, found: { ...axisProblems(ran), steps: stepProblems(ran) } as Record<keyof typeof REVERSALS, string[]> }
  }
  const untouched = await broken("nothing")
  expect("the engine that can be reversed is right until it is", untouched.sumIsRight && Object.values(untouched.found).every((wrong) => wrong.length === 0), untouched)
  const reversals: Json = {}
  const names = Object.keys(REVERSALS) as (keyof typeof REVERSALS)[]
  const queue = [...names]
  await Promise.all([1, 2, 3].map(async () => {
    for (let what = queue.shift(); what; what = queue.shift()) {
      const { sumIsRight, found } = await broken(what)
      const routes = what === "steps" ? ["platform", "byok"] : ROUTE_NAMES
      expect(`the check of ${what} fails on ${routes.join(", ")} when it is broken`, routes.every((route) => found[what].some((wrong) => wrong.startsWith(route + ": "))), found[what])
      reversals[what] = { what: REVERSALS[what].what, fails: found[what], failsToo: names.filter((other) => other !== what && found[other].length), sumIsRight }
    }
  }))
  expect("the sum of the calls does not show it", reversals.steps.sumIsRight)

  // A conversation goes on after a restart, in the engine that began it and in the other one, and all four ask the same.
  const next = Object.fromEntries(await Promise.all(Object.entries(roots).map(async ([build, folder]) => {
    const { sessions } = observed[build as keyof typeof observed]
    const [own, foreign] = build === "native267" ? [ts, rust] : [rust, ts]
    const kept = await goOn({ host: own, root: folder, sessions, turn: "tool and next step" })
    const changed = await goOn({ host: foreign, root: folder, sessions, turn: "tool and next step, once more" })
    return [build, { kept: kept.sent, changed: changed.sent }]
  }))) as Record<keyof typeof roots, Record<"kept" | "changed", Awaited<ReturnType<typeof goOn>>["sent"]>>
  const crossing = Object.fromEntries(Object.entries(next).map(([build, { kept, changed }]) => {
    const same = ROUTE_NAMES.filter((route) => kept[route].length === 1 && isDeepStrictEqual(kept[route], changed[route]) && isDeepStrictEqual(kept[route], next.native267.kept[route]))
    expect(`a conversation of ${build} goes on the same in both engines, and as one that ${build === "native267" ? "the other" : "the official SDK"} began`, same.length === ROUTE_NAMES.length,
      ROUTE_NAMES.filter((route) => !same.includes(route)).map((route) => firstDifference(next.native267.kept[route], isDeepStrictEqual(kept[route], changed[route]) ? kept[route] : changed[route])))
    // Both answers of the turn before are in it, as their provider gave them.
    const whole = ROUTE_NAMES.filter((route) => [kept, changed].every((sent) => isDeepStrictEqual(givenBack(sent[route][0]?.body), { calls: [["<call>", "read", { path: "<root>/workspace/note.txt" }]], text: recordedText(route, 0) + recordedText(route, 1) })))
    expect(`a conversation of ${build} gives back what the provider said`, whole.length === ROUTE_NAMES.length, whole)
    return [build, { sameNextRequest: same, givesBackTheAnswers: whole }]
  }))

  // Without its module the engine is not there, and neither is a request.
  const model = await modelEndpoint(() => ({ status: 500 }))
  const bare = at("without-module")
  rmSync(bare, { recursive: true, force: true })
  cpSync(at("native267RustAi", "engine"), join(bare, "engine"), { recursive: true })
  rmSync(join(bare, "engine", MODULE))
  await hostFiles(join(bare, "engine"), join(bare, "host"))
  const gone = await managedEngine({ host: join(bare, "host"), root: root("without-module"), platform: `${model.origin}/v1` }).then(async (engine) => { await engine.stop(); return undefined }, (error) => error as Error)
  model.close()
  const noModule = { started: !(gone instanceof EngineDidNotStart), requests: model.requests.length, says: /Cannot find module '\.\/assets\/codepuppy-engine-native\.node'/.exec(gone?.message ?? "")?.[0] ?? null }
  expect("an engine without its module does not start and sends nothing", !noModule.started && noModule.requests === 0 && noModule.says !== null, gone?.message.slice(0, 500))
  const unbuilt = at(`without-cargo-${process.pid}`, "engine")
  const refused = buildEngine(unbuilt, plugins.native267RustAi, { PATH: "/usr/bin:/bin" })
  const noCargo = { built: refused.ok || existsSync(join(unbuilt, "engine.mjs")), says: /an engine with the Rust AI SDK needs its module, and cargo did not build it/.exec(refused.output)?.[0] ?? null }
  expect("an engine whose module cannot be built is not built", !noCargo.built && noCargo.says !== null, refused.output.slice(-500))

  // A provider that asks for a certificate, behind a proxy that asks for a name.
  const certificate = Object.fromEntries(await Promise.all(Object.entries({ native267: ts, native267RustAi: rust }).map(async ([build, host]) => [build, await clientCertificate({ host, root: root(`certificate-${build}`) })] as const)))

  // The two SDKs beside each other on every recording and on everything a request can hold.
  mkdirSync(at("roots"), { recursive: true })
  const beside = spawnSync(process.execPath, [join(import.meta.dir, "parity.ts"), at("parity.json")], { encoding: "utf8", maxBuffer: 1 << 28 })
  expect("the comparison of the two SDKs", beside.status === 0, beside.stdout.slice(-2000) + beside.stderr.slice(-2000))
  const { stepsAskedThroughTheModule, stepsNotClosed, comparisons, equal, differences, apis } = JSON.parse(readFileSync(at("parity.json"), "utf8"))

  const git = (...args: string[]) => spawnSync("git", args, { cwd: repo, encoding: "utf8" }).stdout.trim()
  const tree = JSON.parse(spawnSync("cargo", ["metadata", "--locked", "--offline", "--format-version", "1", "--manifest-path", join(repo, "packages/codepuppy-engine-native/Cargo.toml")], { encoding: "utf8", maxBuffer: 1 << 28 }).stdout)
  const lockOf = (file: string) => (Bun.TOML.parse(readFileSync(join(repo, file), "utf8")) as { package: Array<{ name: string; version: string }> }).package.map(({ name, version }) => `${name} ${version}`)
  const upstreamLock = new Set(lockOf("packages/ai-rs/Cargo.lock"))
  const outside = lockOf("packages/codepuppy-engine-native/Cargo.lock").filter((name) => !upstreamLock.has(name) && !name.startsWith("codepuppy-engine-native "))
  expect("the module adds no package to those of the upstream", outside.length === 0, outside)
  const pins = JSON.parse(readFileSync(join(repo, "scripts/native-architecture/baseline/architecture.json"), "utf8")).pins

  const receipt = {
    schema: 3, task: "T12", criteria: ["AC-03", "AC-12", "AC-17"], ac03Status: AC03_PENDING,
    codepuppyRevision: git("rev-parse", "HEAD"),
    upstream: { source: "anomalyco/opencode", revision: pins.opencode, crate: "opencode-ai", version: tree.packages.find((item: Json) => item.name === "opencode-ai").version, packagesOutsideUpstreamLock: outside.length },
    host: `${platform()} ${arch()}`, transport: { kind: "loopback-tcp", sendsToOtherHosts: Object.values(observed).reduce((sum, { elsewhere }) => sum + elsewhere.length, 0) },
    inputs: t12Inputs(),
    builds, turns,
    steps: { proof: Object.values(stepsOf).every((wrong) => wrong.length === 0) ? "passed" : "failed", reversal: reversals.steps },
    switchAxes: Object.fromEntries(SWITCH_AXES.map((axis) => [axis, { isolatedProof: problemsOf.native267RustAi[axis].length === 0 ? "passed" : "failed", reversal: reversals[axis] }])),
    crossing, withoutTheModule: { noModule, noCargo }, clientCertificate: certificate,
    sideBySide: { stepsAskedThroughTheModule, stepsNotClosed, comparisons, equal, differences, apis },
    capabilityInventory: capabilityInventory(repo),
    notVerified: [
      ...(Object.values(certificate).every(({ holds }) => holds) ? [] : ["A request with a client certificate goes past the proxy of the environment, with either SDK: `packages/core/src/effect/client-tls` has a connection of its own. `client-certificate.ts` is the case."]),
      "No provider and no gateway outside this machine has taken a request of the Rust AI SDK. `live/run.ts` is the command for that.",
      "Windows, and the packaged candidate. Its builder takes the module in and proves what runs (T23, T25).",
      "Production still asks its models through TypeScript (ADR-037#switch).",
    ],
  }
  if (process.argv[2]) {
    // A receipt names the revision it is of.
    const changed = git("status", "--porcelain", "--", "packages", "scripts")
    expect("a receipt is written of a committed tree", changed === "", changed)
    if (problems.length === 0) writeFileSync(process.argv[2], JSON.stringify(receipt, null, 2).replaceAll(box.path, "<sandbox>").replaceAll(repo, "<repo>") + "\n")
  }
  console.log(JSON.stringify({ builds, crossing, reversals, noModule, noCargo, certificate, sideBySide: { comparisons, equal } }, null, 1))
  console.log(problems.length ? `${problems.length} problems\n` + problems.map((line) => "FAIL " + line.slice(0, 1200)).join("\n") : "T12 holds")
  process.exitCode = problems.length ? 1 : 0
} finally {
  if (!process.env.KEEP) box.remove()
}
