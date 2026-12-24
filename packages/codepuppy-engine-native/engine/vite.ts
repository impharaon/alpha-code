// Builds the Rust AI SDK into an engine: put this in front of the plugins of an engine build and that engine asks its models through
// `../src`. An engine built without it is untouched and holds nothing of this package.
import { spawnSync } from "node:child_process"
import { copyFileSync, mkdirSync } from "node:fs"
import { join, resolve } from "node:path"

const own = import.meta.dirname
const ai = resolve(own, "../../ai/src/ai.ts")
const operations = resolve(own, "text-operations.ts")

/** The one line of the engine that this replaces (`docs/verification/2026-12-24-t07-engine-model-seam`). */
const SEAM = { importer: ai, specifier: "./route/client.js" }

/** Builds the module and returns its file. It is the crate of this checkout or nothing. */
export function nativeModule(manifest = resolve(own, "../Cargo.toml")): string {
  const cargo = spawnSync("cargo", ["build", "--release", "--locked", "--message-format", "json-render-diagnostics", "--manifest-path", manifest], {
    cwd: resolve(manifest, ".."), encoding: "utf8", maxBuffer: 256 * 1024 * 1024, stdio: ["ignore", "pipe", "inherit"],
  })
  if (cargo.error || cargo.status !== 0) throw new Error(`an engine with the Rust AI SDK needs its module, and cargo did not build it (${cargo.error?.message ?? cargo.status})`)
  const file = cargo.stdout.split("\n").filter(Boolean).map((line) => JSON.parse(line))
    .filter((message) => message.reason === "compiler-artifact" && message.target.name === "codepuppy_engine_native")
    .flatMap((message) => message.filenames as string[]).find((name) => /\.(dylib|so|dll)$/.test(name))
  if (!file) throw new Error("cargo built no module of codepuppy-engine-native")
  return file
}

export function rustAiSdk() {
  let taken = 0
  let file = ""
  return {
    name: "codepuppy:rust-ai-sdk",
    enforce: "pre" as const,
    // First of all, so a build that cannot have the module stops before it has written an engine.
    buildStart() {
      file = nativeModule()
    },
    resolveId(this: { resolve(id: string, importer: string, options: { skipSelf: boolean }): unknown }, id: string, importer?: string) {
      if (importer === undefined) return
      const from = resolve(importer)
      // This package has no dependencies installed. Its files find them where the AI package does.
      if (from.startsWith(own) && /^[^./]/.test(id) && !id.startsWith("node:")) return this.resolve(id, ai, { skipSelf: true })
      if (from !== SEAM.importer || id !== SEAM.specifier) return
      taken++
      return operations
    },
    buildEnd(error?: Error) {
      if (error === undefined && taken !== 1) throw new Error(`${SEAM.importer} imports ${SEAM.specifier} ${taken} times, and the Rust AI SDK takes the place of exactly one`)
    },
    // Beside the other native files of the engine, where `./native.ts` loads it from. Vite leaves emitted assets out of a build for Node.
    writeBundle({ dir }: { dir?: string }) {
      if (!dir) throw new Error("the Rust AI SDK is built into a folder")
      mkdirSync(join(dir, "assets"), { recursive: true })
      copyFileSync(file, join(dir, "assets/codepuppy-engine-native.node"))
    },
  }
}
