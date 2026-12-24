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

const ends = (said: Said): Said => {
  const isEnd = (event: Json) => event.type === "text-end" || event.type === "reasoning-end"
  return { ...said, events: [...said.events.filter((event) => !isEnd(event)), ...said.events.filter(isEnd)] }
}
const events = (said: Said, change: (event: Json) => Json | undefined): Said => ({ ...said, events: said.events.flatMap((event) => change(event) ?? []) })
const error = (said: Said, ...fields: string[]): Said => ({ ...said, error: said.error && Object.fromEntries(Object.entries(said.error).filter(([name]) => !fields.includes(name))) })

/** What the two do differently, each with what makes them equal again. */
export const DIFFERENCES: readonly { id: string; what: string; when?: (result: Result) => boolean; level: (said: Said) => Said }[] = [
  {
    id: "partial-tool-input", what: "The official SDK adds to each piece of the arguments of a tool what it has parsed so far (`input`). The Rust SDK gives the piece only. The engine reads the piece.",
    level: (said) => events(said, ({ input, ...event }) => (event.type === "tool-input-delta" ? event : { ...event, ...(input === undefined ? {} : { input }) })),
  },
  {
    id: "end-of-text-before-tool", what: "Text and thinking end before the call of a tool that follows them, and not after it.",
    level: ends,
  },
  {
    id: "done-frame", what: "Asked for every frame, the Rust SDK leaves out the last one of a chat, `[DONE]`. The engine does not ask for frames.",
    when: ({ name }) => name.endsWith("every frame as it came"), level: (said) => events(said, (event) => (event.type === "raw" && event.data === "[DONE]" ? undefined : event)),
  },
  {
    id: "message-of-a-broken-frame", what: "The same error with other words for a frame that is no JSON.",
    when: ({ ts, rust }) => ts.error?._tag === "InvalidOutput" && rust.error?._tag === "InvalidOutput", level: (said) => error(said, "message"),
  },
  {
    id: "chat-frame-of-another-shape", what: "A chat frame that is JSON and has another shape ends the answer at once in the official SDK (`InvalidOutput`, not sent again). The Rust SDK passes over it, and the answer fails only if it has no end (`incomplete-stream`, which the engine may send again).",
    when: ({ name }) => /^error (platform|minimax|moonshot): a frame of another shape$/.test(name), level: (said) => ({ ...said, error: { failed: said.error !== undefined } }),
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
      }],
      ssr: { noExternal: true, target: "node" }, resolve: { conditions: ["node"] },
      build: { ssr: join(import.meta.dirname, "parity-cases.ts"), outDir: work, emptyOutDir: false, reportCompressedSize: false, target: "node24", minify: false, rollupOptions: { output: { entryFileNames: "parity.mjs" } } },
    })
    const run = spawnSync(NODE, [join(work, "parity.mjs"), join(repo, "packages/ai/test/fixtures/recordings"), only], { encoding: "utf8", maxBuffer: 1 << 30, timeout: 120_000 })
    if (run.status !== 0) throw new Error(run.error ? `the cases did not end: ${run.error.message}` : run.stderr.slice(-4000))
    const { node, opened, held, results, released } = JSON.parse(run.stdout) as { node: string; opened: number; held: number; results: Result[]; released: Record<string, Json> }
    const { seen, unknown, unseen } = compare(results)
    const problems = [
      ...unknown.map(({ name, ts, rust }) => `${name}\n    ts   ${JSON.stringify(ts).slice(0, 1500)}\n    rust ${JSON.stringify(rust).slice(0, 1500)}`),
      ...(only ? [] : unseen.map((id) => `${id} is in the list of differences and was not seen`)),
      ...results.filter(({ ts, rust }) => !ts.usages || !rust.usages || rust.sends.length > 1).map(({ name }) => `${name}: more than one request, or a usage that is none`),
      ...Object.entries(released).filter(([, { asked, cancelled }]) => asked !== 1 || !cancelled).map(([name]) => `given up ${name}: the connection stays`),
      ...(held === 0 ? [] : [`${held} of ${opened} steps were never closed`]),
    ]
    const evidence = {
      schema: 1, node, stepsAskedThroughTheModule: opened, stepsNotClosed: held, comparisons: results.length,
      equal: results.length - new Set([...seen.values()].flat()).size,
      differences: DIFFERENCES.filter(({ id }) => seen.has(id)).map(({ id, what }) => ({ id, what, comparisons: seen.get(id)!.length, example: seen.get(id)![0] })),
      givenUp: released, problems,
    }
    if (out) writeFileSync(out, JSON.stringify(evidence, null, 2) + "\n")
    console.log(JSON.stringify(evidence, null, 1).slice(0, 12_000))
    if (problems.length > 0) process.exitCode = 1
  } finally {
    rmSync(work, { recursive: true, force: true })
  }
}
