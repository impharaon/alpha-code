// The one Rust module of the managed engine (ADR-061#rust, `classes.engineNative` of rust-workspaces.json): who owns its package, which
// file loads it and which build puts it into an engine. Its manifest is exempt from the list of the pinned upstream only while all of
// that holds, so G4 asks here before it lets the manifest pass and G9 reports each part by itself.
import assert from "node:assert/strict"
import { spawnSync } from "node:child_process"
import { existsSync, readFileSync } from "node:fs"
import { join } from "node:path"

export const PACKAGE = "codepuppy-engine-native"
export const MANIFEST = `packages/${PACKAGE}/Cargo.toml`
/** The loader `managed-engine`: the file that an engine built for the Rust AI SDK holds, and the only one that opens the module. */
export const LOADER = `packages/${PACKAGE}/engine/native.ts`
const OPENS = `createRequire(import.meta.url)("./assets/${PACKAGE}.node")`
/** The script that builds an engine. It may put the module into one, by this plugin. */
const ENGINE_BUILD = /^packages\/[^/]+\/scripts\/build-engine\.ts$/
const PLUGIN = `${PACKAGE}/engine/vite`
/** The name of the package, and of the library cargo makes of it. */
const NAMED = "codepuppy[-_]engine[-_]native"
const LOADS = /\bcreateRequire\b|\bdlopen\b|\brequire\s*\(|\bprocess\.getBuiltinModule\b/

export interface NativeModule {
  /** The packages scripts/north-star-guard.sh takes for ours; it compares each with the mirror of the upstream itself. */
  owned: readonly string[]
  /** What ships and names the module, by its path from the root. */
  sources: ReadonlyMap<string, string>
}

export function readNativeModule(root: string, workspace: string): NativeModule {
  const guard = readFileSync(join(root, "scripts/north-star-guard.sh"), "utf8")
  const found = spawnSync("git", ["grep", "-lzE", "--untracked", NAMED, "--", "packages", workspace, ":(exclude,glob)**/*.test.ts"], { cwd: root, encoding: "utf8" })
  // 1 is git's way to say that nothing matched.
  assert(found.status === 0 || found.status === 1, "cannot search for the engine-native module: " + found.stderr)
  return {
    owned: /^CODEPUPPY_OWNED_PACKAGES="([^"]+)"/m.exec(guard)?.[1]!.trim().split(/\s+/) ?? [],
    // A deleted file is listed until its deletion is staged.
    sources: new Map(found.stdout.split("\0").filter((file) => file && existsSync(join(root, file))).map((file) => [file, readFileSync(join(root, file), "utf8")])),
  }
}

export interface NativeProblem { check: "source-ownership" | "actual-loader"; message: string }

/** Why the module is not the registered one of the managed engine. */
export function nativeModuleProblems({ owned, sources }: NativeModule): NativeProblem[] {
  const problems: NativeProblem[] = []
  const report = (check: NativeProblem["check"], message: string) => void problems.push({ check, message })
  if (!owned.includes(PACKAGE)) report("source-ownership", `scripts/north-star-guard.sh does not list ${PACKAGE} as a package of ours`)
  if (sources.get(LOADER)?.split(OPENS).length !== 2) report("actual-loader", `${LOADER} does not open ${PACKAGE}.node exactly once, so the managed engine has no loader for it`)
  for (const [file, text] of sources) {
    if (file === LOADER) continue
    if (file.startsWith(`packages/${PACKAGE}/`)) {
      if (/\.[cm]?[jt]s$/.test(file) && LOADS.test(text)) report("actual-loader", `${file} loads modules by itself: only ${LOADER} does`)
    } else if (!ENGINE_BUILD.test(file)) {
      report("actual-loader", `${file} names ${PACKAGE}: only the build of the managed engine takes it in`)
    } else if (text.split(new RegExp(NAMED)).length !== text.split(PLUGIN).length) {
      report("actual-loader", `${file} takes in more of ${PACKAGE} than its plugin ${PLUGIN}`)
    }
  }
  return problems
}
