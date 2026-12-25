// The two engines a native candidate can carry, and what has to agree about the one it does carry (design §6.11). Whoever makes a
// candidate chooses the build once, by the argument of the builder; everything after that only says what it finds. No setting, no
// variable of an environment and no second attempt chooses again.
import { join } from "node:path"
import { ENGINE_FILES, RUST_SDK, RUST_SDK_MODULE, WATCHER_MODULE } from "./candidate"
import { NODE_VERSION } from "./node-runtime"
import type { RuntimeManifest } from "./sbom"

/** Who asks the model in each build. Only the build that is named for it uses the Rust SDK. */
export const BUILDS = { native267: "ts", native267RustAi: "rust" } as const
export type BuildId = keyof typeof BUILDS
export type SdkMode = (typeof BUILDS)[BuildId]
/** The build that is shipped (ADR-061#rust). What another one shows is no proof of it. */
export const SHIPPED: BuildId = "native267"
/** The official OpenCode both are made of. */
export const ENGINE_VERSION = "2.6.7"
/** Where the engine says which build it is, for whoever asks the process that runs it. */
export const BUILD_MARK = "codepuppy.engine.build"
/** Where `build-engine.ts` writes which files of the engine it repaired (`RepairedFile`), beside the engine. */
export const REPAIRED_FILES = "repaired.json"

export interface SourceTree {
  /** The version of `packages/core`. */
  engine: string
  /** Whether the module of the Rust SDK is registered. */
  rustSdk: boolean
}

/** The build of `tree` that `asked` names; without a name it is the one that asks models through TypeScript. */
export function chooseBuild(asked: string | undefined, tree: SourceTree): BuildId {
  const buildId = (Object.keys(BUILDS) as BuildId[]).find((name) => name === (asked ?? SHIPPED))
  if (!buildId) throw new Error(`--build is one of ${Object.keys(BUILDS).join(", ")}`)
  if (tree.engine !== ENGINE_VERSION) throw new Error(`${buildId} is made of OpenCode ${ENGINE_VERSION}, and this tree has ${tree.engine}`)
  if (BUILDS[buildId] === "rust" && !tree.rustSdk) throw new Error(`${buildId} needs the Rust AI SDK, and none is registered in this tree`)
  return buildId
}

/** What the loaded engine says of itself (`BUILD_MARK`). */
export interface EngineMark {
  buildId: string
  sdkMode: string
  engine: string
  /** The module that says so, as a file URL. */
  module: string
}

/** What a process that runs a packaged engine says of itself, its paths relative to the folder of that engine. */
export interface RunningEngine {
  program: string
  node: string
  electron: string | null
  entry: string
  mark: EngineMark | null
  /** Every native file it loaded; one of the operating system keeps its absolute path. */
  libraries: string[]
  /** How many requests the Rust AI SDK was asked for in it, by its own count; `null` where its module is not loaded. */
  asked: number | null
}

/** One request for an answer as the server of a model got it. */
export interface SeenRequest {
  request: string
  userAgent: string
}

/** What one request for an answer ends with: what the model is to react to. */
function endOf(body: string, told: Told) {
  const last = (JSON.parse(body) as { messages?: { role: string; content: unknown }[] }).messages?.at(-1)
  const holds = (text: string) => JSON.stringify(last?.content ?? "").includes(text)
  if (last?.role === "user") return holds(told.read) ? "the question that needs a file" : holds(told.plain) ? "the plain question" : "another question"
  if (last?.role === "tool") return holds(told.note) ? "the file" : "another result"
  return `a message of ${last?.role}`
}
/** The two prompts an engine got, and what is in the file it reads for the second. */
export interface Told { plain: string; read: string; note: string }

/**
 * Why `bodies`, every request the model got, in their order, are not one for the plain question, one for the question that needs a file
 * and one that brings the file. One that is sent twice costs twice, and the answer looks the same.
 */
export function turnProblems(bodies: readonly string[], told: Told): string[] {
  const expected = ["the plain question", "the question that needs a file", "the file"]
  const sent = bodies.map((body) => endOf(body, told))
  return Bun.deepEquals(sent, expected) ? [] : [`the model was asked with ${sent.join(", ") || "nothing"}, and not once each with ${expected.join(", ")}`]
}

/** Why `manifest` is none that says which build an engine is. */
export function manifestProblems(manifest: Partial<RuntimeManifest> | null | undefined): string[] {
  if (manifest?.schemaVersion !== 2) return [`the runtime manifest has the version ${manifest?.schemaVersion}, and only version 2 names its build`]
  const { buildId, sdkMode, version, node, engine, files, repaired, components } = manifest
  if (!buildId || !(buildId in BUILDS)) return [`the runtime manifest names the build ${buildId}`]
  return [
    ...(sdkMode === BUILDS[buildId] ? [] : [`the runtime manifest says that ${buildId} asks models through ${sdkMode}`]),
    ...(engine === ENGINE_VERSION ? [] : [`the runtime manifest says that ${buildId} is made of OpenCode ${engine}`]),
    ...(node === NODE_VERSION ? [] : [`the runtime manifest says that ${buildId} runs on Node ${node}, and Node ${NODE_VERSION} is the one of the product`]),
    ...(version ? [] : ["the runtime manifest names no version of the application"]),
    ...(components?.length ? [] : ["the runtime manifest does not say what the services beside the engine are made of"]),
    // Said by the files too, so a build without its module is known before it runs.
    ...((files ?? []).filter((file) => RUST_SDK.test(file.path)).map((file) => file.path).join() === (BUILDS[buildId] === "rust" ? RUST_SDK_MODULE : "") ? [] : [`the files of ${buildId} ${BUILDS[buildId] === "rust" ? "lack" : "hold"} the module of the Rust AI SDK`]),
    ...((files ?? []).some((file) => file.path === WATCHER_MODULE && !repaired?.some((own) => own.path === file.path && "sha256" in file && own.sha256 === file.sha256)) ? [`the file watcher of ${buildId} is not the one we built, and another ends the engine when files change`] : []),
  ]
}

/**
 * Why what the program of an application printed for `--engine-smoke` is not one start and end of the engine `manifest` names, out of
 * the folder `engine` of that application. The engine says from the inside what it runs in, so another one that was found first shows.
 */
export function smokeProblems(manifest: RuntimeManifest, engine: string, printed: string): string[] {
  const said = printed.match(/^engine-smoke version=(\S+) build=(\S+) sdk=(\S+) node=(\S+) pid=\d+ stopped=true program=(.*) entry=(.*)$/)
  if (!said) return [`the engine of the application did not start: ${printed}`]
  const { engine: version, buildId, sdkMode, node } = manifest
  const own = { version, build: buildId, sdk: sdkMode, node, program: join(engine, ENGINE_FILES.node), entry: join(engine, ENGINE_FILES.entry) }
  return Object.entries(own).flatMap(([name, expected], at) => (said[at + 1] === expected ? [] : [`the application ran an engine with the ${name} ${said[at + 1]}, and its own has ${expected}`]))
}

/** Why the engine that ran, and what the model got from it, are not what `manifest` says. */
export function runningProblems(manifest: RuntimeManifest, running: RunningEngine | undefined, requests: readonly SeenRequest[]): string[] {
  const { buildId, sdkMode } = manifest
  const problems = manifestProblems(manifest)
  if (!running?.mark) problems.push("the engine that ran does not say which build it is")
  else {
    const { mark, libraries } = running
    if (mark.buildId !== buildId || mark.sdkMode !== sdkMode) problems.push(`the manifest is of ${buildId} (${sdkMode}), and ${mark.buildId} (${mark.sdkMode}) was loaded`)
    if (mark.engine !== manifest.engine) problems.push(`the manifest is of OpenCode ${manifest.engine}, and ${mark.engine} was loaded`)
    if (running.electron !== null || running.node !== manifest.node) problems.push(`it ran on Node ${running.node}, Electron ${running.electron}, and not on Node ${manifest.node}`)
    const own = new Set(manifest.files.map((file) => file.path))
    for (const file of [running.program, running.entry, mark.module, ...libraries.filter((name) => !/^\/(usr\/lib|System\/Library)\//.test(name))])
      if (!own.has(file)) problems.push(`${file} was loaded, and the manifest names no such file`)
    const rust = libraries.find((name) => RUST_SDK.test(name))
    if ((rust !== undefined) !== (sdkMode === "rust")) problems.push(rust ? `${rust} was loaded into a build that asks models through ${sdkMode}` : "the Rust AI SDK was not loaded")
    // Both send through the `fetch` of the engine, so a request does not show who made it. The module counts its own.
    else if (rust && running.asked !== requests.length) problems.push(`the Rust AI SDK was asked for ${running.asked} requests, and the model got ${requests.length}`)
  }
  if (requests.length === 0) problems.push("no request reached the model")
  for (const { request, userAgent } of requests)
    if (!userAgent.split("/").includes(manifest.engine)) problems.push(`${request} came from ${userAgent}, and not from OpenCode ${manifest.engine}`)
  return problems
}
