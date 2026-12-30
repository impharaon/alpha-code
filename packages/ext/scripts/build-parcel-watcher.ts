// The module that tells the engine which files change, built for macOS out of the sources of `@parcel/watcher` and a repair of ours
// (`parcel-watcher.patch`). The ready-made one of that package ends the whole process, and with it every turn that runs, when files
// change at one of two moments: while the watch of their folder begins, and while it ends. Its newest release, 2.6.0, does the same.
import { execFile } from "node:child_process"
import { createHash } from "node:crypto"
import { cpSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync } from "node:fs"
import { createRequire } from "node:module"
import { tmpdir } from "node:os"
import { dirname, join } from "node:path"
import { promisify } from "node:util"
import { placeNodeHeaders } from "../../../scripts/native-package/node-runtime"
import type { RepairedFile } from "../../../scripts/native-package/sbom"

const PACKAGE = "@parcel/watcher"
/** The release the repair is made for. With another one somebody has to look at it again. */
const VERSION = "2.5.1"
const PATCH = join(import.meta.dirname, "parcel-watcher.patch")
/** What the `binding.gyp` of the package makes of it on macOS. */
const SOURCES = [
  ...["binding", "Watcher", "Backend", "DirTree", "Glob", "Debounce"],
  ...["watchman/BSER", "watchman/WatchmanBackend", "shared/BruteForceBackend", "unix/fts", "macos/FSEventsBackend", "kqueue/KqueueBackend"],
]
const DEFINES = ["NAPI_DISABLE_CPP_EXCEPTIONS", "WATCHMAN", "BRUTE_FORCE", "FS_EVENTS", "KQUEUE"]

const sha256 = (file: string) => createHash("sha256").update(readFileSync(file)).digest("hex")
/** The package as the engine finds it: its real folder, because what it needs lies beside that one. */
const installed = () => dirname(realpathSync(createRequire(join(import.meta.dirname, "../../core/package.json")).resolve(`${PACKAGE}/package.json`)))

/** Where the C++ of the modules of Node lies, which goes into the module. */
const addonApi = (sources: string) => dirname(createRequire(join(sources, "package.json")).resolve("node-addon-api/package.json"))
/** A file of each package whose code is in the module: the ready-made one, which is not in what we ship, is of a package of its own. */
export const watcherSources = () => [installed(), addonApi(installed())].map((folder) => join(folder, "package.json"))

/** Runs a tool in `folder`. When it does not do its work, the build ends with what it said. */
async function run(tool: string, args: string[], folder: string) {
  await promisify(execFile)(tool, args, { cwd: folder }).catch(({ code, stdout, stderr }) => {
    if (code === "ENOENT") throw new Error(`${PACKAGE} is built here, and there is no ${tool}: the command line tools of Xcode have it (xcode-select --install)`)
    throw new Error(`${PACKAGE} is built here, and ${tool} ended with ${code}:\n${stdout}${stderr}`)
  })
}

/** Builds the module into `out` and says what it is made of. When that fails, nothing lies there, the ready-made one least of all. */
export async function buildParcelWatcher(out: string, { sources = installed(), compiler = "clang++" } = {}): Promise<Omit<RepairedFile, "path">> {
  rmSync(out, { force: true })
  const { version } = JSON.parse(readFileSync(join(sources, "package.json"), "utf8")) as { version: string }
  if (version !== VERSION) throw new Error(`${PACKAGE} ${version} is installed, and parcel-watcher.patch repairs ${VERSION}`)

  const work = mkdtempSync(join(tmpdir(), "parcel-watcher-"))
  try {
    cpSync(join(sources, "src"), join(work, "src"), { recursive: true })
    // Only the very lines it was made for: left alone, the tool also takes some that look alike.
    await run("patch", ["-p1", "-F0", "-N", "-t", "-i", PATCH], work)
    const headers = [await placeNodeHeaders(work), addonApi(sources)]
    const system = "-mmacosx-version-min=11.0"
    const flags = ["-std=c++17", "-O2", "-fvisibility=hidden", system, ...DEFINES.map((name) => `-D${name}`), ...headers.map((folder) => `-I${folder}`)]
    const objects = SOURCES.map((name) => `${name.replace("/", "-")}.o`)
    await Promise.all(SOURCES.map((name, at) => run(compiler, [...flags, "-c", `src/${name}.cc`, "-o", objects[at]!], work)))
    await run(compiler, ["-bundle", "-undefined", "dynamic_lookup", "-framework", "CoreServices", system, "-o", "watcher.node", ...objects], work)
    mkdirSync(dirname(out), { recursive: true })
    cpSync(join(work, "watcher.node"), out)
  } finally {
    rmSync(work, { recursive: true, force: true })
  }
  return { from: `${PACKAGE}@${version}`, patch: sha256(PATCH), sha256: sha256(out) }
}
