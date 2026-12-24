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
import { AC03_PENDING, SWITCH_AXES, T12_TURNS, t12Inputs } from "../native-architecture/g9"
import { capabilityInventory } from "./capability-inventory"
import { buildEngine, EngineDidNotStart, hostFiles, managedEngine, repo, sandbox } from "./managed-engine"
import { modelEndpoint } from "./model-endpoint"
import { REVERSALS } from "./reversed-engine"
import { axisProblems, type Axis } from "./switch-axes"
import { goOn, ROUTE_NAMES, runTurns, TURNS, type Observed, type Turn, type TurnName } from "./turns"

type Json = Record<string, any>
const MODULE = "assets/codepuppy-engine-native.node"

// ── what the two do differently ─────────────────────────────────────────────────────────────

/** Each with what makes the two equal again. One that is not here fails, and so does one that is here and was not seen. */
const DIFFERENCES: readonly { id: string; what: string; when: (turn: TurnName) => boolean; level: (turn: unknown) => unknown }[] = [
  {
    id: "words-for-a-broken-frame", what: "The same error (`provider.invalid-output`) with other words when a frame of the answer is no JSON.",
    when: (turn) => turn === "a frame that is no JSON", level: (turn) => JSON.parse(JSON.stringify(turn), (key, value) => (key === "message" && typeof value === "string" ? "<words>" : value)),
  },
]
/**
 * What is new in each run although no id says so: the name of a folder, the hash of one, and how a client's text is cut into events. A
 * tool runs beside the answer that called it, so its own events keep their order and not their place among the others.
 */
const BESIDE = /^(session\.tool\.(progress|success|failed)|session\.metadata\.updated|session\.renamed|permission\.|shell\.|experimental\.job\.)/
function comparable(turn: Turn): Json {
  const events: Json[] = []
  // The usage of a session adds up over its requests. Its last word is the same whichever of two came first.
  const usage = turn.events.findLast(({ type }) => type === "session.usage.updated")
  for (const event of turn.events.filter(({ type }) => !BESIDE.test(type) && type !== "session.usage.updated")) {
    const last = events.at(-1)
    if (/\.delta$/.test(event.type) && last?.type === event.type && last?.data.ordinal === event.data.ordinal) events[events.length - 1] = { ...event, data: { ...event.data, delta: last!.data.delta + event.data.delta } }
    else events.push(event)
  }
  const beside = [...turn.events.filter(({ type }) => BESIDE.test(type)), usage]
  // Two requests at once have their hooks in either order.
  const hooks = turn.hooks.toSorted((a, b) => (a.kind < b.kind ? -1 : a.kind > b.kind ? 1 : 0))
  return JSON.parse(JSON.stringify({ ...turn, hooks, events, beside }), (key, value) => {
    if (["slug", "projectID", "core/instructions", "core/environment", "firstToken", "streamed", "ran", "snapshot"].includes(key)) return undefined
    return typeof value === "string" ? value.replace(/\/shell\/[0-9a-f]{40}\//g, "/shell/<folder>/") : value
  })
}
function compared(name: string, ts: Turn, rust: Turn) {
  let [a, b]: unknown[] = [comparable(ts), comparable(rust)]
  const seen: string[] = []
  for (const { id, when, level } of DIFFERENCES) {
    if (isDeepStrictEqual(a, b)) break
    if (!when(name.split(": ")[1] as TurnName)) continue
    ;[a, b] = [level(a), level(b)]
    seen.push(id)
  }
  return { seen, same: isDeepStrictEqual(a, b), a, b }
}
/** The first line in which two things differ, for whoever has to find out why. */
const firstDifference = (a: unknown, b: unknown) => {
  const sorted = (_: string, value: unknown) => (value && typeof value === "object" && !Array.isArray(value) ? Object.fromEntries(Object.entries(value).sort(([x], [y]) => (x < y ? -1 : 1))) : value)
  const [x, y] = [a, b].map((value) => JSON.stringify(value, sorted, 1).split("\n"))
  const at = x!.findIndex((line, index) => line !== y![index])
  return `${x!.slice(Math.max(0, at - 2), at + 2).join(" ")} <> ${y!.slice(Math.max(0, at - 2), at + 2).join(" ")}`
}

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
  const seen = new Map<string, string[]>()
  for (const route of ROUTE_NAMES) for (const turn of TURNS) {
    const name = `${route}: ${turn}`
    const { seen: known, same, a, b } = compared(name, official.turns[name]!, other.turns[name]!)
    for (const id of known) seen.set(id, [...(seen.get(id) ?? []), name])
    turns[name] = { native267: summary(official.turns[name]!), native267RustAi: summary(other.turns[name]!), same, differences: known }
    expect(`${name} is the same in both engines`, same, same ? "" : firstDifference(a, b))
    for (const [build, { turns: ran }] of Object.entries(observed))
      expect(`${build}, ${name}: the requests and their answers`, isDeepStrictEqual(ran[name]!.sent.map(({ answeredWith }) => answeredWith), T12_TURNS[turn]), ran[name]!.sent.map(({ answeredWith }) => answeredWith))
  }
  for (const { id } of DIFFERENCES) expect(`the difference ${id} was seen`, seen.has(id))

  // Who asked.
  const builds = Object.fromEntries(Object.entries(observed).map(([build, { runtime, module, requests, strays, elsewhere, withoutKey }]) => {
    const steps = requests + ROUTE_NAMES.length // One step of each route is answered by a hook and not sent.
    expect(`${build}: nothing went anywhere else`, strays.length + elsewhere.length === 0, [...strays, ...elsewhere])
    if (build === "native267") expect("native267 has no part of the Rust AI SDK", module.file === undefined && !existsSync(join(ts, MODULE)))
    else {
      expect("the Rust AI SDK is the one of this build", module.file === join(rust, MODULE), module.file)
      expect("every step was asked through the Rust AI SDK, once", module.opened === steps, `${module.opened} of ${steps}`)
      expect("no step is held after its end", module.held === 0, module.held)
    }
    return [build, { sdkMode: module.file ? "rust" : "ts", runtime, module: module.file ? MODULE : null, stepsAsked: module.opened ?? null, stepsNotClosed: module.held ?? null, requests, requestsElsewhere: strays.length + elsewhere.length, withoutKey }]
  }))

  // The axes, and the same axes when the adapter breaks them.
  const problemsOf = { native267: axisProblems(official), native267RustAi: axisProblems(other) }
  for (const [build, found] of Object.entries(problemsOf)) for (const [axis, wrong] of Object.entries(found)) expect(`${build}, ${axis}`, wrong.length === 0, wrong)
  const some: TurnName[] = ["tool and next step", "a tool that has to be approved", "a hook changes the request"]
  const broken = async (axis: Axis | "nothing") => axisProblems(await runTurns({ host: reversed, root: root(`reversed-${axis}`), only: (_, turn) => some.includes(turn), env: { T12_REVERSED: axis } }))
  const untouched = await broken("nothing")
  expect("the engine that can be reversed is right until it is", Object.values(untouched).every((wrong) => wrong.length === 0), untouched)
  const axes: Json = {}
  const queue = [...SWITCH_AXES]
  await Promise.all([1, 2, 3].map(async () => {
    for (let axis = queue.shift(); axis; axis = queue.shift()) {
      const found = await broken(axis)
      const wrong = found[axis]
      expect(`the check of ${axis} fails when it is broken`, wrong.length > 0)
      axes[axis] = { isolatedProof: problemsOf.native267RustAi[axis].length === 0 ? "passed" : "failed", reversal: { what: REVERSALS[axis].what, fails: wrong, failsToo: SWITCH_AXES.filter((other) => other !== axis && found[other].length) } }
    }
  }))

  // A conversation goes on after a restart, in the engine that began it and in the other one.
  const crossing = Object.fromEntries(await Promise.all(Object.entries(roots).map(async ([build, folder]) => {
    const sessions = observed[build as keyof typeof observed].sessions
    const [own, foreign] = build === "native267" ? [ts, rust] : [rust, ts]
    const kept = await goOn({ host: own, root: folder, sessions, turn: "tool and next step" })
    const changed = await goOn({ host: foreign, root: folder, sessions, turn: "tool and next step, once more" })
    const same = ROUTE_NAMES.filter((route) => kept.sent[route].length === 1 && isDeepStrictEqual(kept.sent[route], changed.sent[route]))
    expect(`a conversation of ${build} goes on the same in both engines`, same.length === ROUTE_NAMES.length, ROUTE_NAMES.filter((route) => !same.includes(route)).map((route) => firstDifference(kept.sent[route], changed.sent[route])))
    return [build, { sameNextRequest: same }]
  })))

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

  // The two SDKs beside each other on every recording and on everything a request can hold.
  mkdirSync(at("roots"), { recursive: true })
  const beside = spawnSync(process.execPath, [join(import.meta.dir, "parity.ts"), at("parity.json")], { encoding: "utf8", maxBuffer: 1 << 28 })
  expect("the comparison of the two SDKs", beside.status === 0, beside.stdout.slice(-2000) + beside.stderr.slice(-2000))
  const { stepsAskedThroughTheModule, stepsNotClosed, comparisons, equal, differences } = JSON.parse(readFileSync(at("parity.json"), "utf8"))

  const git = (...args: string[]) => spawnSync("git", args, { cwd: repo, encoding: "utf8" }).stdout.trim()
  const tree = JSON.parse(spawnSync("cargo", ["metadata", "--locked", "--offline", "--format-version", "1", "--manifest-path", join(repo, "packages/codepuppy-engine-native/Cargo.toml")], { encoding: "utf8", maxBuffer: 1 << 28 }).stdout)
  const lockOf = (file: string) => (Bun.TOML.parse(readFileSync(join(repo, file), "utf8")) as { package: Array<{ name: string; version: string }> }).package.map(({ name, version }) => `${name} ${version}`)
  const upstreamLock = new Set(lockOf("packages/ai-rs/Cargo.lock"))
  const outside = lockOf("packages/codepuppy-engine-native/Cargo.lock").filter((name) => !upstreamLock.has(name) && !name.startsWith("codepuppy-engine-native "))
  expect("the module adds no package to those of the upstream", outside.length === 0, outside)
  const pins = JSON.parse(readFileSync(join(repo, "scripts/native-architecture/baseline/architecture.json"), "utf8")).pins

  const receipt = {
    schema: 2, task: "T12", criteria: ["AC-03", "AC-12", "AC-17"], ac03Status: AC03_PENDING,
    codepuppyRevision: git("rev-parse", "HEAD"),
    upstream: { source: "anomalyco/opencode", revision: pins.opencode, crate: "opencode-ai", version: tree.packages.find((item: Json) => item.name === "opencode-ai").version, packagesOutsideUpstreamLock: outside.length },
    host: `${platform()} ${arch()}`, transport: { kind: "loopback-tcp", sendsToOtherHosts: Object.values(observed).reduce((sum, { elsewhere }) => sum + elsewhere.length, 0) },
    inputs: t12Inputs(),
    builds, turns,
    differences: DIFFERENCES.map(({ id, what }) => ({ id, what, turns: seen.get(id)?.length ?? 0 })),
    switchAxes: Object.fromEntries(SWITCH_AXES.map((axis) => [axis, axes[axis]])),
    crossing, withoutTheModule: { noModule, noCargo },
    sideBySide: { stepsAskedThroughTheModule, stepsNotClosed, comparisons, equal, differences },
    capabilityInventory: capabilityInventory(repo),
    notVerified: [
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
  console.log(JSON.stringify({ builds, crossing, axes, noModule, noCargo, sideBySide: { comparisons, equal } }, null, 1))
  console.log(problems.length ? `${problems.length} problems\n` + problems.map((line) => "FAIL " + line.slice(0, 1200)).join("\n") : "T12 holds")
  process.exitCode = problems.length ? 1 : 0
} finally {
  if (!process.env.KEEP) box.remove()
}
