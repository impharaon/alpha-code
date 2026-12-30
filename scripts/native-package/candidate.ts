// What a native candidate is: its names, its layout and what may never be in it. The builder, the detached check and the
// G10 gate read this one description (ADR-059#runtime, ADR-060#boundaries).
import { createHash } from "node:crypto"
import { basename, dirname, join, posix } from "node:path"
import { selectBundledResources, servicesOnSharedNode, type DesktopTarget } from "../../packages/ext/scripts/bundled-runtimes.manifest.ts"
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
  packages: "codepuppy-fence/codepuppy-package-manager",
  ext: "codepuppy-ext/server.js",
  extManifest: "codepuppy-ext/bundled-tools.json",
  office: "office-mcp/tools.json",
  // The page that lays out Office documents (`composition/production.rs`), which `packages/ext/scripts/build-office-page.ts` builds.
  officePage: "office-page/host.html",
  officePageScript: "office-page/app.js",
  officePageSlides: "office-page/pptx.worker.js",
  officePageSheets: "office-page/sheet.worker.js",
  // The libraries that draw the formulas and diagrams of answers (`composition/production.rs`), which `build-drawing-page.ts` there makes ready.
  drawingFormulas: "drawing-page/katex.js",
  drawingFormulaStyle: "drawing-page/katex.css",
  drawingDiagrams: "drawing-page/mermaid.js",
  drawingComponents: "drawing-page/components.json",
  drawingLicenses: "drawing-page/licenses.txt",
  /** Which migrations it runs on the chats: the host copies them before, and tells those of a newer application. */
  migrations: "migrations.json",
} as const

export const SERVICE_TARGET: DesktopTarget = { platform: "darwin", arch: "arm64" }
/** The services beside the engine, by their folder or file (`packages/ext/scripts/bundled-runtimes.manifest.ts`). */
export const SERVICES = selectBundledResources({ manifest: servicesOnSharedNode, target: SERVICE_TARGET })
/** The programs of the services by what they are for, each of them started by its name. */
export const SERVICE_PROGRAMS = {
  packages: "connector-launchers/uv/uv",
  packageRunner: "connector-launchers/uv/uvx",
  office: "office-runtime/bin/python3.11",
  search: "ripgrep/rg",
  computerDriver: "cua-driver/cua-driver",
  vision: "video-mcp/helpers/vision",
} as const
/** The text that names whose work is carried, where an application shows it. */
export const NOTICE_FILE = "NOTICE.txt"
/** The heading of the part of it about the desktop program, which `notices.ts` adds to what this repository says of the rest. */
export const PROGRAM_NOTICES = "The desktop program and the Rust crates it is made of"

/** The one native module the Rust AI SDK comes in, by its place in a packaged engine: its loader opens it beside `engine.mjs`. */
export const RUST_SDK_MODULE = `assets/${classes.engineNative.candidatePackage}.node`
/** Any file that calls itself so, wherever it lies and however cargo or npm spelled it. */
export const RUST_SDK = new RegExp(`(^|/)${classes.engineNative.candidatePackage.replaceAll("-", "[-_]")}[^/]*\\.node$`)

/** The file watcher of the engine, which `packages/ext/scripts/build-parcel-watcher.ts` builds: the ready-made one ends the engine. */
export const WATCHER_MODULE = "assets/@parcel/watcher-darwin-arm64/watcher.node"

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
  /** Of a link: what it leads to, as it is written in it. Its bytes are the same words. */
  link?: string
}

/** Why a link among `files` does not lead to a file of the same application, wherever that is put. */
export function linkProblems(files: readonly BundleFile[]) {
  const own = new Set(files.filter((file) => file.link === undefined).map((file) => file.path))
  return files.flatMap(({ path, link }) =>
    link === undefined || (!posix.isAbsolute(link) && own.has(posix.join(dirname(path), link))) ? [] : [`${path}: is a link, and leads to no file of the application: ${link}`])
}

/** One digest for all of `files`: of the path, the kind and the digest of each, in the order of the paths. */
export function bundleDigest(files: readonly BundleFile[]) {
  const digest = (bytes: string | Buffer) => createHash("sha256").update(bytes).digest("hex")
  return digest(files.map((file) => `${file.path}\0${file.link === undefined ? "" : "link\0"}${digest(file.bytes)}\n`).sort().join(""))
}

const PROGRAM = new RegExp(`^Contents/MacOS/(${Object.values(PRODUCT_NAMES).join("|")})$`)
/** What macOS has to run or load of a candidate. The rest is read by these. */
const RUNS = [PROGRAM, new RegExp(`^${ENGINE_DIRECTORY}/(${[ENGINE_FILES.node, ENGINE_FILES.fence, ENGINE_FILES.packages, RUST_SDK_MODULE, ...Object.values(SERVICE_PROGRAMS)].join("|").replaceAll(".", "\\.")})$`)]

const ARM64 = 0x0100000c
const PROCESSORS: Readonly<Record<number, string>> = { [ARM64]: "arm64", 0x01000007: "x86_64", 7: "i386" }
/** The processors a Mach-O file is for (`mach-o/loader.h`, `mach-o/fat.h`). None for a file that is no such one. */
export function processors(bytes: Buffer): string[] {
  if (bytes.length < 8) return []
  const name = (type: number) => PROCESSORS[type] ?? `processor ${type}`
  if ([0xfeedface, 0xfeedfacf].includes(bytes.readUInt32LE(0))) return [name(bytes.readUInt32LE(4))]
  // A file for several begins with a table that is written in the other byte order. A Java class begins with the same word, and its
  // version, 45 or more, stands where the length of the table does.
  const entry = { 0xcafebabe: 20, 0xcafebabf: 32 }[bytes.readUInt32BE(0)]
  const count = bytes.readUInt32BE(4)
  if (!entry || count > 40 || bytes.length < 8 + count * entry) return []
  return Array.from({ length: count }, (_, at) => name(bytes.readUInt32BE(8 + at * entry)))
}

/** Why the programs among `files` do not run on a Mac with Apple silicon. */
export const processorProblems = (files: Iterable<BundleFile>) =>
  [...files].flatMap(({ path, bytes, link }) => {
    if (link !== undefined) return []
    const built = processors(bytes)
    if (built.length === 0) return RUNS.some((name) => name.test(path)) ? [`${path}: is no program`] : []
    return built.includes("arm64") ? [] : [`${path}: is for ${built.join(" and ")}, and not for arm64`]
  })

/** Where `stapler` puts the ticket of a notarized application, after that was signed. What is sealed is listed under the same name in `_CodeSignature`. */
export const TICKET_FILE = "Contents/CodeResources"

/** Everything a candidate may contain. A file outside of these places is refused, whatever it is. */
const PLACES: readonly RegExp[] = [
  /^Contents\/(Info\.plist|PkgInfo)$/,
  /^Contents\/_CodeSignature\/CodeResources$/,
  new RegExp(`^${TICKET_FILE}$`),
  PROGRAM,
  new RegExp(`^Contents/Resources/(sbom\\.cdx\\.json|${NOTICE_FILE.replace(".", "\\.")}|[\\w-]+\\.icns)$`),
  new RegExp(`^${ENGINE_DIRECTORY}/(${[...Object.values(ENGINE_FILES), RUNTIME_MANIFEST].join("|").replaceAll(".", "\\.")})$`),
  new RegExp(`^${ENGINE_DIRECTORY}/node/(LICENSE|bin/np[mx])$`),
  new RegExp(`^${ENGINE_DIRECTORY}/(${[...new Set(SERVICES.map((service) => service.destination))].filter((name) => name !== NOTICE_FILE).join("|").replaceAll(".", "\\.")})(/.+)?$`),
  new RegExp(`^${ENGINE_DIRECTORY}/codepuppy-ext/[\\w-]+\\.wasm$`),
  new RegExp(`^${ENGINE_DIRECTORY}/assets/.+`),
]

const FORBIDDEN_NAMES: readonly { name: RegExp; why: string; ours?: true }[] = [
  { name: /\.asar(\/|$)/i, why: "an Electron archive" },
  { name: /(^|\/)(Electron|Squirrel|Mantle|ReactiveObjC)[^/]*\.(framework|app|dylib)(\/|$)/i, why: "an Electron runtime" },
  { name: /(^|\/)(chrome_\w+\.pak|icudtl\.dat|v8_context_snapshot[^/]*|libEGL[^/]*|libGLESv2[^/]*)$/i, why: "a Chromium runtime" },
  { name: /(^|\/)preload[^/]*\.[cm]?js$/i, why: "a preload script", ours: true },
  { name: /(^|\/)out\/(main|preload|renderer)\//i, why: "a build of the Electron desktop" },
  { name: /(^|\/)node_modules\/electron(\/|$)/i, why: "the Electron package" },
  { name: /\.map$/i, why: "a source map", ours: true },
]

/** The parts of the services that are taken by their digest as their publishers released them. The module of whisper is built here. */
const PINNED = `(connector-launchers|cua-driver|office-runtime|ripgrep)/|(document-assets|video-mcp)/(node_modules/(?!@fugood/node-whisper-)|wheels/)`
const RELEASED = new RegExp(`^${ENGINE_DIRECTORY}/(${PINNED})`)
/** Files taken as their publisher built them. The folders of that publisher's own machine are in some of them. */
const PUBLISHED = new RegExp(`^${ENGINE_DIRECTORY}/(node/|assets/|codepuppy-ext/[\\w-]+\\.wasm$|${PINNED})`)

const FORBIDDEN_CONTENTS: readonly { text: RegExp; why: string; only?: RegExp; unless?: RegExp }[] = [
  // The computer driver looks for it in the applications it is asked to use.
  { text: /@rpath\/Electron Framework|Electron Framework\.framework/, why: "a link to Electron", unless: new RegExp(`^${ENGINE_DIRECTORY}/${SERVICE_PROGRAMS.computerDriver}$`) },
  // Taking the variable out of an environment is how the engine makes sure that nothing inherits it.
  { text: /ELECTRON_RUN_AS_NODE["'\]]?\s*(=(?!=)|:\s*["'1])|<key>ELECTRON_RUN_AS_NODE/, why: "Electron run as Node" },
  { text: /(from|import|require\()\s*\(?["']electron(\/\w+)?["']/, why: "an import of Electron", only: /\.[cm]?js$/ },
  // Every ticket of Apple begins with this word.
  { text: /^(?!s8ch)/, why: "is no ticket of Apple", only: new RegExp(`^${TICKET_FILE}$`) },
]
const ANY_HOME = /\/Users\/(?!Shared\b)[A-Za-z0-9._-]+\/|\/home\/runner\/|\/var\/folders\/\w\w\/\w{20,}\/|[A-Z]:\\Users\\[\w.-]+\\/

/** What lets whoever finds it in, by the form its issuer gave it. Only its kind is ever said. */
const SECRETS: readonly { text: RegExp; why: string; unless?: RegExp }[] = [
  { text: /-----BEGIN (?:[A-Z]+ )*PRIVATE KEY-----(?:\\r|\\n|\s)+[A-Za-z0-9+/=]{40}/, why: "a private key" },
  { text: /\b(?:gh[pousr]_[A-Za-z0-9]{36}|github_pat_[A-Za-z0-9]{22}_[A-Za-z0-9]{59})\b/, why: "a token of GitHub" },
  { text: /\bsk-(?:ant-|or-v1-|proj-)?[A-Za-z0-9_-]{40,}/, why: "a key of a model provider" },
  { text: /\bAIza[0-9A-Za-z_-]{35}\b/, why: "a key of Google" },
  { text: /\bAKIA[0-9A-Z]{16}\b/, why: "a key of Amazon" },
  { text: /\bnpm_[A-Za-z0-9]{36}\b/, why: "a token of npm" },
  { text: /\bxox[abeprs]-\d{8,}-[A-Za-z0-9-]{16,}/, why: "a token of Slack" },
  { text: /[a-z][a-z0-9+.-]*:\/\/[^\s/:@"'`<>{}$\\()]+:[^\s/@"'`<>{}$\\()]+@[a-z0-9]/i, why: "an address with a password", unless: RELEASED },
]

/** What the text of `path` tells of the machines and accounts it comes from, which is nobody's business who gets it. */
export function tellingProblems(path: string, text: string, machine: readonly string[]): string[] {
  const own = machine.find((folder) => text.includes(folder)) ?? (PUBLISHED.test(path) ? undefined : text.match(ANY_HOME)?.[0])
  return [
    ...(own ? [`${path}: names a folder of a build machine, ${own}`] : []),
    // The manuals in a released package show such an address, and name everybody's.
    ...SECRETS.filter((secret) => !secret.unless?.test(path) && secret.text.test(text)).map((secret) => `${path}: holds ${secret.why}`),
  ]
}

/**
 * Why `files` are no candidate. `machine` are the folders of the machine it was built on (the checkout, the home, the caches):
 * no file may name one of them. What this repository builds itself names nobody's home at all.
 */
export function forbiddenContents(files: Iterable<BundleFile>, machine: readonly string[]): string[] {
  const problems: string[] = []
  for (const file of files) {
    const named = FORBIDDEN_NAMES.find((rule) => rule.name.test(file.path) && !(rule.ours && PUBLISHED.test(file.path)))
    if (named) problems.push(`${file.path}: ${named.why}`)
    else if (RUST_SDK.test(file.path) && file.path !== `${ENGINE_DIRECTORY}/${RUST_SDK_MODULE}`) problems.push(`${file.path}: the Rust AI SDK has its place at ${RUST_SDK_MODULE}`)
    else if (!PLACES.some((place) => place.test(file.path))) problems.push(`${file.path}: has no place in a candidate`)
    const text = file.bytes.toString("latin1")
    problems.push(...tellingProblems(file.path, text, machine))
    for (const rule of FORBIDDEN_CONTENTS) {
      if ((rule.only && !rule.only.test(file.path)) || rule.unless?.test(file.path)) continue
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

/** Why the text `notice` of an application does not say what its program is made of. */
export const noticeProblems = (notice: string) =>
  notice.includes(`\n${PROGRAM_NOTICES}\n`) ? [] : [`Contents/Resources/${NOTICE_FILE}: names no crate of the program`]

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

/** What a macOS candidate of `channel` must contain and `paths` does not name. */
export function missingContents(paths: ReadonlySet<string>, channel: Channel): string[] {
  const own = ["Info.plist", "PkgInfo", "_CodeSignature/CodeResources", `MacOS/${PRODUCT_NAMES[channel]}`, `Resources/${SBOM_FILE}`, `Resources/${NOTICE_FILE}`, "Resources/icon.icns"].map((file) => `Contents/${file}`)
  const services = SERVICES.flatMap((service) => service.requiredFiles.map((file) => posix.join(service.destination, file)))
  const engine = [...Object.values(ENGINE_FILES), RUNTIME_MANIFEST, "node/LICENSE", ...Object.values(SERVICE_PROGRAMS), ...services].map((file) => `${ENGINE_DIRECTORY}/${file}`)
  const missing = [...own, ...engine].filter((path) => !paths.has(path))
  // Of the others only the place is known: they are one file, or a folder that says itself what is in it.
  for (const { destination } of SERVICES.filter((service) => service.requiredFiles.length === 0 && service.destination !== NOTICE_FILE))
    if (![...paths].some((path) => `${path}/`.startsWith(`${ENGINE_DIRECTORY}/${destination}/`))) missing.push(`${ENGINE_DIRECTORY}/${destination}`)
  // What the packages of the engine load beside its code: the terminal, the search, the grammars.
  if (![...paths].some((path) => path.startsWith(`${ENGINE_DIRECTORY}/assets/`))) missing.push(`${ENGINE_DIRECTORY}/assets`)
  return [...new Set(missing)].map((path) => `${path}: missing`)
}
