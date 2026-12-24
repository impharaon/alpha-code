// What a native candidate is: its names, its layout and what may never be in it. The builder, the detached check and the
// G10 gate read this one description (ADR-059#runtime, ADR-060#boundaries).
import { createHash } from "node:crypto"
import { basename, join } from "node:path"
import { classes } from "../native-architecture/baseline/rust-workspaces.json"
import { APP_IDS, PRODUCT_NAMES, RELEASE_FILE, URL_SCHEMES, type Channel } from "./identity"

export { APP_IDS, CHANNELS, PRODUCT_NAMES, URL_SCHEMES, type Channel } from "./identity"

/** The application folder of a candidate, which takes the place of the released one of its channel. */
export const appBundle = (channel: Channel) => `${PRODUCT_NAMES[channel]}.app`
/** The name of a released file: that of the released client, so what is offered under it goes on being found. */
export const releaseFile = (extension: "zip" | "dmg") => `${RELEASE_FILE}-mac-arm64.${extension}`
/** What a bill calls the client. The product has one name; a bill tells which of the two clients it is of. */
export const BILL_NAME = "CodePuppyNative"
/** The crate of the desktop, and what cargo calls the program it makes of it. */
export const DESKTOP_CRATE = "codepuppy-desktop"
export const ENGINE_DIRECTORY = "Contents/Resources/runtimes/engine"
export const SBOM_FILE = "sbom.cdx.json"
/** Names every file of the packaged engine by its digest. */
export const RUNTIME_MANIFEST = "runtime-manifest.json"

/**
 * The data root of a channel (`native_data_dir` in `codepuppy-platform/src/data_root.rs`). It is not the identifier: the data of the
 * client that was replaced lies there, and stays as it is.
 */
export const DATA_ROOTS: Readonly<Record<Channel, string>> = {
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

/** The one native module the Rust AI SDK comes in, by its place in a packaged engine: its loader opens it beside `engine.mjs`. */
export const RUST_SDK_MODULE = `assets/${classes.engineNative.candidatePackage}.node`
/** Any file that calls itself so, wherever it lies and however cargo or npm spelled it. */
export const RUST_SDK = new RegExp(`(^|/)${classes.engineNative.candidatePackage.replaceAll("-", "[-_]")}[^/]*\\.node$`)

export const engineDirectory = (bundle: string) => join(bundle, ENGINE_DIRECTORY)
/**
 * The program of an application, which has the name of the application. When the two of an installed one are alike, as they are in the
 * released client, its updater names the application after the program of the update: another name would move it to another place.
 */
export const executable = (bundle: string) => join(bundle, "Contents/MacOS", basename(bundle, ".app"))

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

const PROGRAM = new RegExp(`^Contents/MacOS/(${Object.values(PRODUCT_NAMES).join("|")})$`)

/** Everything a candidate may contain. A file outside of these places is refused, whatever it is. */
const PLACES: readonly RegExp[] = [
  /^Contents\/(Info\.plist|PkgInfo)$/,
  /^Contents\/_CodeSignature\/CodeResources$/,
  PROGRAM,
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
    else if (RUST_SDK.test(file.path) && file.path !== `${ENGINE_DIRECTORY}/${RUST_SDK_MODULE}`) problems.push(`${file.path}: the Rust AI SDK has its place at ${RUST_SDK_MODULE}`)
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

/** What the text of an `Info.plist` says under `key`: a word, or the words of a list. */
const inPlist = (plist: string, key: string) => {
  const value = plist.match(new RegExp(`<key>${key}</key>\\s*(<string>[^<]*</string>|<array>(?:\\s*<string>[^<]*</string>)*\\s*</array>)`))?.[1] ?? ""
  return [...value.matchAll(/<string>([^<]*)<\/string>/g)].map((found) => found[1]!)
}

/**
 * Why the application at `bundle`, whose `Info.plist` reads `plist`, does not take the place of the released one of `channel`. The
 * updater of an installed one refuses another identifier. Under another name it would be a second application beside the first.
 */
export function identityProblems(channel: Channel, bundle: string, plist: string): string[] {
  const said: [string, string, string][] = [
    ["the application folder", basename(bundle), appBundle(channel)],
    ["CFBundleIdentifier", inPlist(plist, "CFBundleIdentifier").join(), APP_IDS[channel]],
    ["CFBundleExecutable", inPlist(plist, "CFBundleExecutable").join(), PRODUCT_NAMES[channel]],
    ["CFBundleName", inPlist(plist, "CFBundleName").join(), PRODUCT_NAMES[channel]],
    ["CFBundleDisplayName", inPlist(plist, "CFBundleDisplayName").join(), PRODUCT_NAMES[channel]],
    ["CFBundleURLSchemes", inPlist(plist, "CFBundleURLSchemes").join(), Object.values(URL_SCHEMES).join()],
  ]
  return said.filter(([, value, released]) => value !== released).map(([name, value, released]) => `${name} is ${value || "missing"}, and the released client has ${released}`)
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
  const found: [string, string | undefined, string][] = [
    ["CFBundleShortVersionString", inPlist(plist, "CFBundleShortVersionString")[0], bundleVersion(version)],
    ["CFBundleVersion", inPlist(plist, "CFBundleVersion")[0], bundleVersion(version)],
    ...("program" in said ? [["the program", program?.match(/^headless-smoke .*\bversion=(\S+)/)?.[1], version] as [string, string | undefined, string]] : []),
    ...Object.entries(others).map(([name, value]): [string, string | undefined, string] => [name, value, version]),
  ]
  return found.filter(([, value, expected]) => value !== expected).map(([name, value, expected]) => `${name} says version ${value}, and the client is ${expected}`)
}

/** What a macOS candidate must contain. */
export function missingContents(paths: ReadonlySet<string>): string[] {
  const engine = [...Object.values(ENGINE_FILES), RUNTIME_MANIFEST].map((file) => `${ENGINE_DIRECTORY}/${file}`)
  const missing = ["Contents/Info.plist", `Contents/Resources/${SBOM_FILE}`, "Contents/Resources/icon.icns", ...engine].filter((path) => !paths.has(path))
  if (![...paths].some((path) => PROGRAM.test(path))) missing.push("Contents/MacOS")
  return missing.map((path) => `${path}: missing`)
}
