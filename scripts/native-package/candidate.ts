// What a native candidate is: its names, its layout and what may never be in it. The builder, the detached check and the
// G10 gate read this one description (ADR-059#runtime, ADR-060#boundaries).
import { createHash } from "node:crypto"
import { join } from "node:path"

export const APP_NAME = "CodePuppyNative"
export const APP_BUNDLE = `${APP_NAME}.app`
export const EXECUTABLE = "codepuppy-desktop"
export const URL_SCHEME = "codepuppy"
export const ENGINE_DIRECTORY = "Contents/Resources/runtimes/engine"
export const SBOM_FILE = "sbom.cdx.json"
/** Names every file of the packaged engine by its digest. */
export const RUNTIME_MANIFEST = "runtime-manifest.json"

export type Channel = "dev" | "beta" | "prod"
export const CHANNELS: readonly Channel[] = ["dev", "beta", "prod"]
/** Also the name of the channel's data root (`native_data_dir` in `codepuppy-platform/src/data_root.rs`). */
export const BUNDLE_IDS: Readonly<Record<Channel, string>> = {
  dev: "com.tide.codepuppy.native.dev",
  beta: "com.tide.codepuppy.native.beta",
  prod: "com.tide.codepuppy.native",
}

/** The files of the packaged engine, under the names `EngineInstall` looks for (`composition/managed_engine.rs`). */
export const ENGINE_FILES = {
  node: "node/bin/node",
  entry: "sidecar.js",
  engine: "engine.mjs",
  fileWorker: "execution-file-worker.js",
  fence: "codepuppy-fence/codepuppy_fence.node",
  ext: "codepuppy-ext/server.js",
  extManifest: "codepuppy-ext/bundled-tools.json",
  office: "office-mcp/tools.json",
} as const

export const engineDirectory = (bundle: string) => join(bundle, ENGINE_DIRECTORY)
export const executable = (bundle: string) => join(bundle, "Contents/MacOS", EXECUTABLE)

export interface BundleFile {
  /** Relative to the bundle, with `/`. */
  path: string
  bytes: Buffer
}

/** One digest for all of `files`: of the path and the digest of each, in the order of the paths. */
export function bundleDigest(files: readonly BundleFile[]) {
  const digest = (bytes: string | Buffer) => createHash("sha256").update(bytes).digest("hex")
  return digest(files.map((file) => `${file.path}\0${digest(file.bytes)}\n`).sort().join(""))
}

/** Everything a candidate may contain. A file outside of these places is refused, whatever it is. */
const PLACES: readonly RegExp[] = [
  /^Contents\/(Info\.plist|PkgInfo)$/,
  /^Contents\/_CodeSignature\/CodeResources$/,
  new RegExp(`^Contents/MacOS/${EXECUTABLE}$`),
  /^Contents\/Resources\/(sbom\.cdx\.json|[\w-]+\.icns)$/,
  new RegExp(`^${ENGINE_DIRECTORY}/(${[...Object.values(ENGINE_FILES), RUNTIME_MANIFEST].join("|").replaceAll(".", "\\.")})$`),
  new RegExp(`^${ENGINE_DIRECTORY}/node/LICENSE$`),
  new RegExp(`^${ENGINE_DIRECTORY}/codepuppy-ext/[\\w-]+\\.wasm$`),
  new RegExp(`^${ENGINE_DIRECTORY}/assets/.+`),
]

const FORBIDDEN_NAMES: readonly { name: RegExp; why: string }[] = [
  { name: /\.asar(\/|$)/i, why: "an Electron archive" },
  { name: /(^|\/)(Electron|Squirrel|Mantle|ReactiveObjC)[^/]*\.(framework|app|dylib)(\/|$)/i, why: "an Electron runtime" },
  { name: /(^|\/)(chrome_\w+\.pak|icudtl\.dat|v8_context_snapshot[^/]*|libEGL[^/]*|libGLESv2[^/]*)$/i, why: "a Chromium runtime" },
  { name: /(^|\/)preload[^/]*\.[cm]?js$/i, why: "a preload script" },
  { name: /(^|\/)out\/(main|preload|renderer)\//i, why: "a build of the Electron desktop" },
  { name: /(^|\/)node_modules\/electron(\/|$)/i, why: "the Electron package" },
  { name: /\.map$/i, why: "a source map" },
]

/** Files taken as their publisher built them. The folders of that publisher's own machine are in some of them. */
const PUBLISHED = new RegExp(`^${ENGINE_DIRECTORY}/(node/|assets/|codepuppy-ext/[\\w-]+\\.wasm$)`)

const FORBIDDEN_CONTENTS: readonly { text: RegExp; why: string; only?: RegExp }[] = [
  { text: /@rpath\/Electron Framework|Electron Framework\.framework/, why: "a link to Electron" },
  // Taking the variable out of an environment is how the engine makes sure that nothing inherits it.
  { text: /ELECTRON_RUN_AS_NODE["'\]]?\s*(=(?!=)|:\s*["'1])|<key>ELECTRON_RUN_AS_NODE/, why: "Electron run as Node" },
  { text: /(from|import|require\()\s*\(?["']electron(\/\w+)?["']/, why: "an import of Electron", only: /\.[cm]?js$/ },
]
const ANY_HOME = /\/Users\/(?!Shared\b)[A-Za-z0-9._-]+\/|\/home\/runner\/|[A-Z]:\\Users\\[\w.-]+\\/

/**
 * Why `files` are no candidate. `machine` are the folders of the machine it was built on (the checkout, the home, the caches):
 * no file may name one of them. What this repository builds itself names nobody's home at all.
 */
export function forbiddenContents(files: Iterable<BundleFile>, machine: readonly string[]): string[] {
  const problems: string[] = []
  for (const file of files) {
    const named = FORBIDDEN_NAMES.find((rule) => rule.name.test(file.path))
    if (named) problems.push(`${file.path}: ${named.why}`)
    else if (!PLACES.some((place) => place.test(file.path))) problems.push(`${file.path}: has no place in a candidate`)
    const text = file.bytes.toString("latin1")
    const own = machine.find((folder) => text.includes(folder)) ?? (PUBLISHED.test(file.path) ? undefined : text.match(ANY_HOME)?.[0])
    if (own) problems.push(`${file.path}: names a folder of a build machine, ${own}`)
    for (const rule of FORBIDDEN_CONTENTS) {
      if (rule.only && !rule.only.test(file.path)) continue
      if (rule.text.test(text)) problems.push(`${file.path}: ${rule.why}`)
    }
  }
  return problems
}

/** The version as an `Info.plist` gives it, which takes numbers only. */
export const bundleVersion = (version: string) => version.split("-")[0]!

/** Everything that says which version a candidate is. */
export interface SaidVersions {
  /** What the program printed for `--headless-smoke`; left out where nothing of the candidate may run yet. */
  program?: string
  /** The text of `Info.plist`. */
  plist: string
  runtimeManifest: string
  bill: string
  releaseManifest?: string
  candidate?: string
}

/** Why what `said` holds is not all of `version`, the one the workspace gives the client. */
export function versionProblems(version: string, said: SaidVersions): string[] {
  const { program, plist, ...others } = said
  const inPlist = (key: string) => plist.match(new RegExp(`<key>${key}</key>\\s*<string>([^<]*)</string>`))?.[1]
  const found: [string, string | undefined, string][] = [
    ["CFBundleShortVersionString", inPlist("CFBundleShortVersionString"), bundleVersion(version)],
    ["CFBundleVersion", inPlist("CFBundleVersion"), bundleVersion(version)],
    ...("program" in said ? [["the program", program?.match(/^headless-smoke .*\bversion=(\S+)/)?.[1], version] as [string, string | undefined, string]] : []),
    ...Object.entries(others).map(([name, value]): [string, string | undefined, string] => [name, value, version]),
  ]
  return found.filter(([, value, expected]) => value !== expected).map(([name, value, expected]) => `${name} says version ${value}, and the client is ${expected}`)
}

/** What a macOS candidate must contain. */
export function missingContents(paths: ReadonlySet<string>): string[] {
  const engine = [...Object.values(ENGINE_FILES), RUNTIME_MANIFEST].map((file) => `${ENGINE_DIRECTORY}/${file}`)
  return ["Contents/Info.plist", `Contents/MacOS/${EXECUTABLE}`, `Contents/Resources/${SBOM_FILE}`, ...engine]
    .filter((path) => !paths.has(path))
    .map((path) => `${path}: missing`)
}
