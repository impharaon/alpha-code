// The services a native candidate carries beside its engine: Office and document production, video understanding, the computer driver,
// what starts a connector, the search and the first copy of the catalogue. Which they are, how each is built, where it lies and what is
// checked of it stands once, in `packages/ext/scripts/bundled-runtimes.manifest.ts`, for this package and the one of the older client.
import { execFileSync } from "node:child_process"
import { createHash } from "node:crypto"
import { chmodSync, lstatSync, mkdirSync, readFileSync, readdirSync, symlinkSync } from "node:fs"
import { dirname, join, posix, relative, resolve } from "node:path"
import { finalizeLauncherSignatures, launcherEntries } from "../../packages/ext/host/shared/connector-launchers-manifest.ts"
import { readRipgrepPin } from "../../packages/ext/scripts/build-ripgrep.ts"
import { stageBundledResources } from "../../packages/ext/scripts/bundled-resources.ts"
import { selectBundledBuilds, servicesOnSharedNode } from "../../packages/ext/scripts/bundled-runtimes.manifest.ts"
import { verifyBundledRuntimes } from "../../packages/ext/scripts/bundled-runtimes.ts"
import { finalizeCuaSignatures } from "../../packages/ext/scripts/cua-runtime-artifacts.ts"
import { COMPONENTS_FILE, type PackedPackage } from "../../packages/ext/scripts/packed.ts"
import { finalizeVideoSignatures } from "../../packages/ext/scripts/video-runtime-artifacts.ts"
import { bundleFiles, programsOf } from "./bundle-files"
import { ENGINE_FILES, SERVICE_PROGRAMS, SERVICE_TARGET, type BundleFile } from "./candidate"
import type { Component, License, RepairedFile } from "./sbom"

const packageDir = resolve(import.meta.dirname, "../../packages/ext")
const services = { manifest: servicesOnSharedNode, target: SERVICE_TARGET, packageDir }

/** Builds what is not built yet, each after what it needs. Every step reads its own pins again and keeps what fits them. */
export async function buildServices() {
  for (const { id, command, cwd } of selectBundledBuilds(services)) {
    const child = Bun.spawn([...command], { cwd: resolve(packageDir, cwd), stdout: "pipe", stderr: "pipe" })
    const [out, error, code] = await Promise.all([new Response(child.stdout).text(), new Response(child.stderr).text(), child.exited])
    if (code !== 0) throw new Error(`${id} was not built: ${command.join(" ")} exited ${code}\n${out.slice(-4_000)}\n${error.slice(-4_000)}`)
  }
}

/** Fills the folder `engine` with them. What was there goes. */
export async function placeServices(engine: string) {
  await stageBundledResources({ ...services, readiness: "package", out: engine })
  // Made in a temporary folder of the builder, some are for him only.
  for (const entry of ["", ...readdirSync(engine, { recursive: true, encoding: "utf8" })]) {
    const { mode } = lstatSync(join(engine, entry))
    if ((mode & 0o170000) !== 0o120000) chmodSync(join(engine, entry), (mode & 0o777) | 0o044 | (mode & 0o111 ? 0o011 : 0))
  }
}

/**
 * One Node runs the engine, npm and the connectors. A connector finds `node`, `npm` and `npx` in the folder of the Node it was started
 * with, as in a Node of its publisher.
 */
export function linkPackageManager(engine: string) {
  const { npmCli, npxCli } = launcherEntries("darwin-arm64")
  const programs = dirname(ENGINE_FILES.node)
  mkdirSync(join(engine, programs), { recursive: true })
  for (const [name, file] of [["npm", npmCli], ["npx", npxCli]] as const) symlinkSync(relative(programs, join("connector-launchers", file)), join(engine, programs, name))
}

const entitlements = (name: string) => join(packageDir, "resources", `${name}-entitlements.plist`)
/** What a program is allowed beyond what everything is: Node to write the code it runs and to load modules others made, the driver to ask another application for something. */
const ALLOWED: Readonly<Record<string, string>> = { [ENGINE_FILES.node]: entitlements("connector-node"), [SERVICE_PROGRAMS.computerDriver]: entitlements("cua-driver") }

/**
 * Signs every program of the engine and of the services and then writes down what they became: the lists of the launchers and of the
 * video parts and the digests in the declarations of the servers are of the signed files. The application around them is signed last.
 * Returns the `repaired` files as they are then. That each is the one we built is seen before: signed, it is another file either way.
 */
export function signPrograms(engine: string, repaired: readonly RepairedFile[]): RepairedFile[] {
  const digest = ({ path }: RepairedFile) => createHash("sha256").update(readFileSync(join(engine, path))).digest("hex")
  const others = repaired.filter((file) => digest(file) !== file.sha256)
  if (others.length > 0) throw new Error(`the engine holds another file than the one we built: ${others.map((file) => file.path).join(", ")}`)
  for (const { path } of programsOf(bundleFiles(engine))) {
    // The host answers it by the signature it was built with (`buildPackageManagerHelper`), and by no other.
    if (path === ENGINE_FILES.packages) continue
    const allowed = ALLOWED[path]
    execFileSync("codesign", ["--force", "--sign", "-", ...(allowed ? ["--options", "runtime", "--entitlements", allowed] : []), join(engine, path)], { stdio: ["ignore", "ignore", "pipe"] })
  }
  finalizeLauncherSignatures(engine)
  finalizeVideoSignatures(engine)
  finalizeCuaSignatures(engine, "darwin")
  return repaired.map((file) => ({ ...file, sha256: digest(file) }))
}

/** Refuses an engine whose services are not what they say of themselves. */
export const checkServices = (engine: string) => verifyBundledRuntimes({ ...services, stage: "afterSign", resourcesDir: engine })

const token = /^[A-Za-z0-9.+-]+$/
/** A licence in the words of a package that is asked to name it as SPDX does. */
const spdx = (text: string): License[] => [token.test(text) ? { license: { id: text } } : /^see licen[cs]e/i.test(text) ? inWords(text) : { expression: text }]
const inWords = (name: string, url?: string): License => ({ license: { name, ...(url ? { url } : {}) } })

const npmComponent = ({ name, version, license }: PackedPackage): Component => {
  const purl = `pkg:npm/${name.replace(/^@/, "%40")}@${version}`
  return { type: "library", "bom-ref": purl, name, version, purl, licenses: license ? spdx(license) : [] }
}

/** A package of npm out of its `package.json`. */
function npmPackage(file: BundleFile): Component | undefined {
  const { name, version, license, licenses } = JSON.parse(file.bytes.toString("utf8")) as { name?: string; version?: string; license?: string; licenses?: { type: string }[] }
  // Also a folder of a package may have such a file, which says how its modules are read and names nothing.
  if (!name || !version) return
  const component = npmComponent({ name, version, license })
  return license ? component : { ...component, licenses: (licenses ?? []).map(({ type }) => inWords(type)) }
}

/** A package of Python out of the `METADATA` it was installed with. */
function pythonPackage(file: BundleFile): Component {
  const head = file.bytes.toString("utf8").split(/\r?\n\r?\n/)[0]!
  const said = (key: string) => [...head.matchAll(new RegExp(`^${key}: ?(.+)$`, "gm"))].map((found) => found[1]!.trim())
  const [[name], [version], [expression]] = [said("Name"), said("Version"), said("License-Expression")]
  if (!name || !version) throw new Error(`${file.path} names no package`)
  const words = said("Classifier").flatMap((line) => line.match(/^License :: (?:OSI Approved :: )?(.+)$/)?.[1] ?? [])
  const purl = `pkg:pypi/${name.toLowerCase().replaceAll("_", "-")}@${version}`
  return { type: "library", "bom-ref": purl, name, version, purl, licenses: expression ? spdx(expression) : (words.length > 0 ? words : said("License")).map((word) => inWords(word)) }
}

/** A part of the engine or of a service, and where in the engine the text of its licence lies. One without a place became a part of a file. */
export interface Part {
  component: Component
  at?: string | readonly string[]
}

/** What the parts for video need and the application does not hold: it fetches them when they are first asked for (`packages/ext/resources/video-mcp/asset-recipes.ts`). */
const FETCHED = /^(3dspeaker|OpenH264|SenseVoiceSmall|dav1d|ffmpeg|leptonica|libjpeg|openai-whisper|pyannote|silero|tessdata|tesseract)/

const LAUNCHERS = "packages/ext/resources/connector-launchers/lock.json"
const PYTHON = "packages/ext/resources/office-runtime/office-runtime.lock"
const FONTS = "packages/ext/resources/document-assets/fonts.lock.json"
const DRIVER = "packages/ext/scripts/build-cua-runtime.ts"
const SEARCH = "packages/core/src/ripgrep/release.ts"

/**
 * What the engine, the services and the pages are made of, with the licence of each. The packages in them say it themselves, in the
 * `files` of the engine, or in the list that was made when they became one file. The programs do not: their versions and digests are
 * those of the pins in the sources, which `read` reads as they were for this candidate.
 */
export function engineParts(files: readonly BundleFile[], read: (path: string) => string): Part[] {
  const [launchers, python, fonts] = [LAUNCHERS, PYTHON, FONTS].map((path) => JSON.parse(read(path))) as [any, any, any]
  const driver = read(DRIVER).match(/CUA_DRIVER_VERSION = "([^"]+)"/)?.[1]
  const driverArchive = read(DRIVER).match(/darwin-arm64\.tar\.gz`, sha256: "([0-9a-f]{64})"/)?.[1]
  if (!driver || !driverArchive) throw new Error(`${DRIVER} names no version of the driver`)
  const search = readRipgrepPin("arm64", read(SEARCH))
  const program = (name: string, purl: string, version: string, sha256: string | undefined, licenses: License[], ...at: string[]): Part =>
    ({ component: { type: "application", "bom-ref": `service:${name}`, name, version, purl, ...(sha256 ? { hashes: [{ alg: "SHA-256", content: sha256 }] } : {}), licenses }, at })
  const programs = [
    program("uv", `pkg:github/astral-sh/uv@${launchers.uv.version}`, launchers.uv.version, launchers.uv.targets["darwin-arm64"].sha256, [{ expression: "Apache-2.0 OR MIT" }], "connector-launchers/licenses/uv/LICENSE-APACHE", "connector-launchers/licenses/uv/LICENSE-MIT"),
    program("cpython", `pkg:generic/cpython@${python.python.version}`, python.python.version, python.python.arm64.sha256, spdx("PSF-2.0"), "office-runtime/lib/python3.11/LICENSE.txt"),
    program("cua-driver", `pkg:github/trycua/cua@cua-driver-rs-v${driver}`, driver, driverArchive, spdx("MIT"), "cua-driver/LICENSE", "cua-driver/THIRD_PARTY_NOTICES.md"),
    program("ripgrep", `pkg:github/BurntSushi/ripgrep@${search.version}`, search.version, search.sha256, [{ expression: "MIT OR Unlicense" }], "ripgrep/COPYING", "ripgrep/LICENSE-MIT", "ripgrep/UNLICENSE"),
    program("noto-cjk", `pkg:github/notofonts/noto-cjk@${fonts.commit}`, fonts.commit, undefined, spdx("OFL-1.1"), ...["OFL-NotoSansSC", "OFL-NotoSerifSC", "FONT-MODIFICATIONS"].map((name) => `document-assets/licenses/${name}.txt`)),
  ]
  // The video parts are built from sources that say nothing in a common form. The full texts are carried, and one list names them.
  const list = files.find((file) => file.path === "video-mcp/licenses.json")
  const parts = list ? (JSON.parse(list.bytes.toString("utf8")).licences as { name: string; file: string; provenanceUrl: string }[]) : []
  const video = parts.map(({ name, file, provenanceUrl }): Part => {
    const at = `video-mcp/licenses/${file}`
    return { component: { type: "library", "bom-ref": `service:video:${file}`, name, ...(FETCHED.test(file) ? { scope: "optional" } : {}), licenses: [inWords(at, provenanceUrl)] }, at: [at] }
  })
  const packages = files.flatMap((file): Part[] => {
    const component = /(^|\/)node_modules\/(.*\/)?package\.json$/.test(file.path) ? npmPackage(file) : /\.dist-info\/METADATA$/.test(file.path) ? pythonPackage(file) : undefined
    return component ? [{ component, at: posix.dirname(file.path) }] : []
  })
  const packed = files.filter((file) => /^([\w-]+\/)?[^/]+$/.test(file.path) && posix.basename(file.path) === COMPONENTS_FILE)
    .flatMap((list) => (JSON.parse(list.bytes.toString("utf8")) as PackedPackage[]).map((one): Part => ({ component: npmComponent(one) })))
  return [...programs, ...video, ...packages, ...packed]
}

/** The same for the bill, which names each of them once. */
export const serviceComponents = (files: readonly BundleFile[], read: (path: string) => string): Component[] =>
  [...new Map(engineParts(files, read).map(({ component }) => [component["bom-ref"], component])).values()]
