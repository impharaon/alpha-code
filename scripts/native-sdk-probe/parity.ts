// T12, the two implementations beside each other: builds `parity-cases.ts` the way an engine with the Rust AI SDK is built, runs it
// on Node 24 and compares what both sent and said. A difference that is not in the list below fails, and so does one that is in it
// and was not seen.   bun scripts/native-sdk-probe/parity.ts [out.json] [part of a name]
import "./isolation"
import { spawnSync } from "node:child_process"
import { mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs"
import { createRequire } from "node:module"
import { homedir, tmpdir } from "node:os"
import { join, resolve } from "node:path"
import { isDeepStrictEqual } from "node:util"
import { rustAiSdk } from "../../packages/codepuppy-engine-native/engine/vite"

type Json = Record<string, any>
export interface Said { sends: Json[]; events: Json[]; error?: Json; usages: boolean }
export interface Result { name: string; ts: Said; rust: Said }

const repo = resolve(import.meta.dirname, "../..")
export const NODE = process.env.NODE24 ?? join(homedir(), ".cache/cp-native-u30/node24/bin/node")

const events = (said: Said, change: (event: Json) => Json | undefined): Said => ({ ...said, events: said.events.flatMap((event) => change(event) ?? []) })
const error = (said: Said, ...fields: string[]): Said => ({ ...said, error: said.error && Object.fromEntries(Object.entries(said.error).filter(([name]) => !fields.includes(name))) })

/** The notes of an event without those that say nothing. */
const noted = (native: unknown): unknown => {
  if (native === null || typeof native !== "object" || Array.isArray(native)) return native ?? undefined
  const said = Object.entries(native).map(([key, value]) => [key, noted(value)]).filter(([, value]) => value !== undefined)
  return said.length === 0 ? undefined : Object.fromEntries(said)
}

/** What the two do differently, each with what makes them equal again. */
export const DIFFERENCES: readonly { id: string; what: string; when?: (result: Result) => boolean; level: (said: Said) => Said }[] = [
  {
    id: "partial-tool-input", what: "The official SDK adds to each piece of the arguments of a tool what it has parsed so far (`input`). The Rust SDK gives the piece only. The engine reads the piece.",
    level: (said) => events(said, ({ input, ...event }) => (event.type === "tool-input-delta" ? event : { ...event, ...(input === undefined ? {} : { input }) })),
  },
  {
    id: "empty-marks", what: "Where a provider said nothing, the official SDK leaves an empty mark in the notes of an event (`{}`, `serviceTier: null`). The Rust SDK leaves none.",
    level: (said) => events(said, ({ native, ...event }) => ({ ...event, ...(noted(native) === undefined ? {} : { native: noted(native) }) })),
  },
  {
    id: "ids-made-up", what: "Both SDKs make up an id for an item of an answer that came without one, each its own.",
    when: ({ name }) => /^shape responses: .* item\.id is (missing|null)$/.test(name),
    level: (said) => JSON.parse(JSON.stringify(said).replace(/\b(rs|msg|fc)_[0-9a-f]{32,40}\b/g, "$1_<made up>")),
  },
  {
    id: "details-of-a-wrong-shape", what: "A detail of a thought with a field of a wrong shape. The official SDK drops the detail, the Rust SDK gives the provider back what it wrote.",
    when: ({ name }) => /^shape platform: .*\.reasoning_details\.0\.(index|id|signature|format) is /.test(name),
    level: (said) => events(said, ({ native, ...event }) => (event.type === "reasoning-end" ? event : { ...event, native })),
  },
  {
    id: "counts-that-are-none", what: "A number of tokens below zero or with a fraction. The Rust SDK has no such count and leaves it out of the sum, the official SDK adds it up.",
    when: ({ name }) => /^shape .*usage.*_tokens is (-1|1\.5)$/.test(name), level: (said) => events(said, ({ usage, ...event }) => ({ ...event, ...(usage ? { usage: usage.native } : {}) })),
  },
  {
    id: "places-that-are-none", what: "A place in a list (`index`, `summary_index`) below zero or with a fraction. For the Rust SDK there is none, the official SDK takes it for one more.",
    when: ({ name }) => /^shape .*index is (-1|1\.5)$/.test(name), level: ({ sends, usages }) => ({ sends, usages, events: [] }),
  },
  {
    id: "empty-in-place-of-an-object", what: "An empty list or `null` where the Messages API has an object. The official SDK refuses it, the Rust SDK reads it as an object without fields.",
    when: ({ name }) => /^shape anthropic: .*(delta|stop_details) is \[\]$|content_block\.input is null$/.test(name), level: ({ sends, usages }) => ({ sends, usages, events: [] }),
  },
  {
    id: "words-for-a-malformed-option", what: "Both refuse an option of a wrong type before anything is sent, as an invalid request that is not asked again. The Rust SDK says what is wrong in its own words.",
    when: ({ name }) => /^request .*: a malformed /.test(name), level: (said) => ({ ...said, ...(said.error?._tag === "InvalidRequest" ? { error: { ...said.error, message: "" } } : {}) }),
  },
  {
    id: "words-for-a-local-file", what: "The same refusal with other words for a picture given as a file of this machine.",
    when: ({ name }) => name.endsWith("a file of this machine"), level: (said) => error(said, "message"),
  },
  {
    id: "base-url-with-a-query", what: "With a query in the base URL the official SDK writes the path into the query. The Rust SDK writes it into the path.",
    when: ({ name }) => name.endsWith("a base URL with a query"), level: (said) => ({ ...said, sends: said.sends.map(({ url: _, ...send }) => send) }),
  },
  {
    id: "other-apis", what: "APIs that no model of the product uses are not in the module. Such a step fails before anything is sent.",
    when: ({ name, rust }) => name.startsWith("unsupported: ") && rust.sends.length === 0 && rust.error?._tag === "Unsupported", level: () => ({ sends: [], events: [], usages: true }),
  },
]

export function compare(results: readonly Result[], known = DIFFERENCES) {
  const seen = new Map<string, string[]>()
  const unknown: Result[] = []
  for (const result of results) {
    let [ts, rust] = [result.ts, result.rust]
    for (const difference of known) {
      if (isDeepStrictEqual(ts, rust)) break
      if (difference.when?.(result) === false) continue
      const next = [difference.level(ts), difference.level(rust)] as const
      if (isDeepStrictEqual(next[0], ts) && isDeepStrictEqual(next[1], rust)) continue
      ;[ts, rust] = next
      seen.set(difference.id, [...(seen.get(difference.id) ?? []), result.name])
    }
    if (!isDeepStrictEqual(ts, rust)) unknown.push({ name: result.name, ts, rust })
  }
  return { seen, unknown, unseen: known.filter(({ id }) => !seen.has(id)).map(({ id }) => id) }
}

/** What the two say differently, and of the events only the first ones that are not the same. */
const firstDifference = (ts: Said, rust: Said) =>
  (Object.keys(ts) as (keyof Said)[]).filter((key) => !isDeepStrictEqual(ts[key], rust[key])).map((key) => {
    const [a, b] = [ts[key], rust[key]]
    const at = key === "events" ? (a as Json[]).findIndex((event, index) => !isDeepStrictEqual(event, (b as Json[])[index])) : 0
    const show = (value: unknown) => JSON.stringify(key === "events" ? (value as Json[]).slice(at < 0 ? -1 : at, at < 0 ? undefined : at + 3) : value)?.slice(0, 1500)
    return `\n    ${key} ts   ${show(a)}\n    ${key} rust ${show(b)}`
  }).join("")

if (import.meta.main) {
  const [out, only = ""] = process.argv.slice(2)
  const { build } = await import(createRequire(join(repo, "packages/cli/package.json")).resolve("vite"))
  const work = mkdtempSync(join(realpathSync(tmpdir()), "sdk-parity-"))
  try {
    await build({
      configFile: false, logLevel: "error", root: repo,
      plugins: [rustAiSdk(), {
        name: "probe", enforce: "pre",
        // This folder has no packages of its own.
        resolveId(this: { resolve(id: string, from: string, options: object): unknown }, id: string, importer?: string) {
          if (importer?.startsWith(import.meta.dirname) && /^[a-z]/.test(id) && !id.startsWith("node:")) return this.resolve(id, join(repo, "packages/ai/src/ai.ts"), { skipSelf: true })
        },
        transform: (code: string, id: string) => (id.endsWith("/packages/core/src/aisdk-native.ts") ? `${code}\nexport { HOSTS }\n` : undefined),
      }],
      ssr: { noExternal: true, target: "node" }, resolve: { conditions: ["node"] },
      build: { ssr: join(import.meta.dirname, "parity-cases.ts"), outDir: work, emptyOutDir: false, reportCompressedSize: false, target: "node24", minify: false, rollupOptions: { output: { entryFileNames: "parity.mjs", banner: "const __dirname = import.meta.dirname, __filename = import.meta.filename", chunkFileNames: "[name].mjs", manualChunks: (id: string) => (id.includes("/packages/ai/src/") ? "ai" : undefined) } } },
    })
    const run = spawnSync(NODE, [join(work, "parity.mjs"), join(repo, "packages/ai/test/fixtures/recordings"), only], { encoding: "utf8", maxBuffer: 1 << 30, timeout: 120_000 })
    if (run.status !== 0) throw new Error(run.error ? `the cases did not end: ${run.error.message}` : run.stderr.slice(-4000))
    const { spoken, refused, node, opened, held, results, released } = JSON.parse(run.stdout) as { spoken: Record<string, string>; refused: Record<string, string>; node: string; opened: number; held: number; results: Result[]; released: Record<string, Json> }
    const { seen, unknown, unseen } = compare(results)
    const problems = [
      ...unknown.map(({ name, ts, rust }) => `${name}${firstDifference(ts, rust)}`),
      ...(only ? [] : unseen.map((id) => `${id} is in the list of differences and was not seen`)),
      ...results.filter(({ ts, rust }) => !ts.usages || !rust.usages || rust.sends.length > 1).map(({ name }) => `${name}: more than one request, or a usage that is none`),
      ...Object.entries(released).filter(([, { asked, cancelled }]) => asked !== 1 || !cancelled).map(([name]) => `given up ${name}: the connection stays`),
      ...Object.entries(refused).filter(([, said]) => said !== "This is not a call of codepuppy-engine-native").map(([name, said]) => `${name} with a pointer of another module: ${said}`),
      ...(held === 0 ? [] : [`${held} of ${opened} steps were never closed`]),
    ]
    const evidence = {
      schema: 1, node, stepsAskedThroughTheModule: opened, stepsNotClosed: held, comparisons: results.length,
      equal: results.length - new Set([...seen.values()].flat()).size - unknown.length,
      differences: DIFFERENCES.filter(({ id }) => seen.has(id)).map(({ id, what }) => ({ id, what, comparisons: seen.get(id)!.length, example: seen.get(id)![0] })),
      // What the engine made of each node and model name of the three routes: an API, or no model at all.
      apis: Object.fromEntries(Object.entries(Object.groupBy(Object.entries(spoken), ([, api]) => api)).map(([api, nodes]) => [api, nodes!.map(([name]) => name)])),
      givenUp: released, problems,
    }
    if (out) writeFileSync(out, JSON.stringify(evidence, null, 2) + "\n")
    console.log(JSON.stringify(evidence, null, 1).slice(0, 12_000))
    if (problems.length > 0) process.exitCode = 1
  } finally {
    rmSync(work, { recursive: true, force: true })
  }
}
