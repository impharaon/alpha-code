// A candidate away from the repository: checked against its signed release first, then taken out of its archive into a folder of its
// own, and driven by test programs that were built from the same source, with nothing of a developer's in the environment.
// `verify-candidate.ts`, `verify-services.ts`, `verify-t22-t25.ts` and `run-benchmarks.ts` share it: nothing else here unpacks a candidate.
import { dlopen, FFIType, ptr, suffix } from "bun:ffi"
import { execFileSync } from "node:child_process"
import { createHash } from "node:crypto"
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, renameSync, rmSync, statSync } from "node:fs"
import { cpus, loadavg, release, tmpdir, totalmem } from "node:os"
import { dirname, join, resolve } from "node:path"
import { homeVariables } from "../test-isolation/home"
import { machineFolders, ownFolders, runtimeManifest } from "./build-candidate"
import { bundleFiles } from "./bundle-files"
import { manifestProblems, type BuildId, type SdkMode } from "./builds"
import { BILL_NAME, NOTICE_FILE, RUNTIME_MANIFEST, SBOM_FILE, TICKET_FILE, appBundle, bundleDigest, engineDirectory, forbiddenContents, identityProblems, missingContents, processorProblems, tellingProblems, versionProblems, type Channel } from "./candidate"
import { repository } from "./engine-runtime"
import { changedInputs, inputsAt } from "./inputs"
import { noticeProblems } from "./notices"
import { MANIFEST_FILE, TRUST_FILE, publishedTrust, releaseProblems } from "./release"
import { billedCrates, billedLocks, checkSbom, type RuntimeManifest } from "./sbom"

const run = (command: string, args: string[], cwd = "/") => execFileSync(command, args, { cwd, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"], maxBuffer: 1 << 28 })

/** What the product is made of. The test programs lie beside it and may be newer, which the record of a run says (`changedInputs`). */
const PRODUCT = ["codepuppy-desktop", ":(exclude)codepuppy-desktop/tests", "packages"]

export interface Candidate {
  platform: string
  channel: Channel
  /** What the application calls itself: `release`, or `local` when nobody meant to sign it. */
  origin: "release" | "local"
  version: string
  /** The build that was asked for, and how it asks models. */
  buildId: BuildId
  sdkMode: SdkMode
  sourceCommit: string
  modified: string[]
  node: string
  engine: string
  /** Of every file of the application (`bundleDigest`). */
  bundleSha256: string
  macSigning: { signed: boolean; notarized: boolean }
}

/**
 * The candidate at `path`, once all that can be known without running it holds: the release beside it is signed, under a key its
 * trust still accepts and the published trust does not know; every file of the release is the one the signed manifest names; the
 * bill is that of the commit, the lock file and the engine it speaks of; and the application is, file by file, the one that was
 * built. Throws every reason otherwise. It only reads: no file is unpacked and no program of the candidate is started.
 */
export function openCandidate(path: string) {
  if (process.platform !== "darwin" || process.arch !== "arm64") throw new Error("a macOS arm64 candidate runs on one")
  const bundle = realpathSync(resolve(path))
  const published = join(dirname(bundle), "release")
  const read = (file: string) => JSON.parse(readFileSync(file, "utf8"))
  const refuse = (problems: string[]) => {
    if (problems.length > 0) throw new Error(`the candidate is not opened:\n${problems.join("\n")}`)
  }
  // Nothing below may be believed before this: what the manifest says counts because it is signed.
  refuse(releaseProblems(published, read(join(published, TRUST_FILE))))
  const byPublishedTrust = releaseProblems(published, publishedTrust())
  refuse(byPublishedTrust.length > 0 ? [] : ["a test key is trusted like the published one"])

  const manifest = read(join(published, MANIFEST_FILE))
  /** The small documents of the release, as they were when it was opened. */
  const documents = Object.fromEntries([MANIFEST_FILE, `${MANIFEST_FILE}.sig`, TRUST_FILE, ...manifest.updater.feeds.map((feed: { filename: string }) => feed.filename)]
    .map((name: string) => [name, readFileSync(join(published, name))])) as Record<string, Buffer>
  const noted = readFileSync(join(dirname(bundle), "candidate.json"), "utf8")
  const candidate = JSON.parse(noted) as Candidate
  const files = bundleFiles(bundle)
  const folders = machineFolders(dirname(bundle))
  // First whether it is all there and nothing else: what is read below may be missing.
  refuse([
    ...missingContents(new Set(files.map((file) => file.path)), manifest.channel),
    ...forbiddenContents(files, folders),
    ...processorProblems(files),
    ...tellingProblems("candidate.json", noted, folders),
    ...tellingProblems(MANIFEST_FILE, documents[MANIFEST_FILE]!.toString("utf8"), folders),
    ...(candidate.platform === "macOS-arm64" ? [] : [`candidate.json speaks of a package for ${candidate.platform}`]),
  ])
  const runtime = read(join(engineDirectory(bundle), RUNTIME_MANIFEST)) as RuntimeManifest
  const sbom = readFileSync(join(bundle, "Contents/Resources", SBOM_FILE), "utf8")
  // Before anything is read by it: an engine that does not say which build it is belongs to no candidate.
  refuse(manifestProblems(runtime))
  const { version }: { version: string } = manifest
  const said = {
    plist: readFileSync(join(bundle, "Contents/Info.plist"), "utf8"),
    runtimeManifest: runtime.version,
    bill: JSON.parse(readFileSync(join(published, SBOM_FILE), "utf8")).metadata.component.version as string,
    candidate: candidate.version,
  }
  const source = (path: string) => run("git", ["show", `${runtime.sourceCommit}:${path}`], repository)
  const locks = billedLocks(runtime, source)
  const { cargoLock } = locks
  const archive = manifest.artifacts.find((file: { kind: string; platform: string; arch: string }) => file.kind === "updater-archive" && file.platform === "darwin" && file.arch === "arm64")
  refuse([
    ...(archive ? [] : ["the release has no archive for macOS arm64"]),
    ...(readFileSync(join(published, SBOM_FILE), "utf8") === sbom ? [] : ["the release and the application carry different bills"]),
    ...checkSbom(readFileSync(join(published, SBOM_FILE), "utf8"), { name: BILL_NAME, version, channel: manifest.channel, timestamp: manifest.publishedAt, ...locks, runtime }),
    ...(Bun.deepEquals(runtime, runtimeManifest(engineDirectory(bundle), runtime, source)) ? [] : ["the runtime manifest does not name the files that are there"]),
    ...(bundleDigest(files) === candidate.bundleSha256 ? [] : ["the bundle is not the one that was built"]),
    // It is put in after the application was signed, so no seal is of it. The release says whether macOS took it for one.
    ...((archive?.signing.stapled === true) === files.some((file) => file.path === TICKET_FILE) ? [] : ["the release and the application do not agree on the ticket of Apple"]),
    ...identityProblems(manifest.channel, bundle, said.plist),
    ...noticeProblems(readFileSync(join(bundle, "Contents/Resources", NOTICE_FILE), "utf8"), runtime, new Set(files.map((file) => file.path)), billedCrates(locks)),
    ...versionProblems(version, said),
    ...(candidate.buildId === runtime.buildId && candidate.sdkMode === runtime.sdkMode
      ? [] : [`${candidate.buildId} (${candidate.sdkMode}) was asked for, and the engine is that of ${runtime.buildId} (${runtime.sdkMode})`]),
    ...(candidate.node === runtime.node && candidate.engine === runtime.engine
      ? [] : [`candidate.json speaks of Node ${candidate.node} and OpenCode ${candidate.engine}, and the engine is of Node ${runtime.node} and OpenCode ${runtime.engine}`]),
    ...(candidate.channel === manifest.channel && candidate.sourceCommit === runtime.sourceCommit
      ? [] : ["candidate.json speaks of another channel or commit than the release"]),
  ])
  return {
    bundle, candidate, files, runtime, manifest, documents,
    archive: join(published, archive.filename),
    cargoLock,
    cargoLockSha256: createHash("sha256").update(cargoLock).digest("hex"),
    /** Whose trust accepts the release. It would not be here without the first. */
    trusted: { acceptedByTestTrust: true, acceptedByPublishedTrust: false },
  }
}

export type Opened = ReturnType<typeof openCandidate>

/**
 * Why a test program built from this tree would not run the code the candidate was built from. The desktop side of a run is the
 * candidate's library linked into that program, so another source would prove nothing about the candidate.
 */
export function sourceProblems(candidate: Candidate) {
  return [
    ...candidate.modified.map((file) => `the candidate was built with changes in no commit: ${file}`),
    ...changedInputs(repository, candidate.sourceCommit, PRODUCT).map((file) => `${file} is not what the candidate was built from`),
  ]
}

/** What the record of a run names beside the package: the content of all it was made from, and what of it was another when it ran. */
export const madeFrom = ({ sourceCommit }: Pick<Candidate, "sourceCommit">) =>
  ({ productTrees: inputsAt(repository, sourceCommit), changedInputs: changedInputs(repository, sourceCommit) })

/** The folders of whoever built this, as the file system names them. */
export const developerFolders = () =>
  [...new Set(ownFolders().map((folder) => (existsSync(folder) ? realpathSync(folder) : folder)))]

/** An empty folder outside of every developer's folder. */
export function detachedFolder(name: string) {
  const folder = mkdtempSync(join(realpathSync(tmpdir()), `${name}-`))
  if (developerFolders().some((home) => folder.startsWith(`${home}/`))) throw new Error(`${folder} lies in a developer's folder; TMPDIR has to lead out of it`)
  return folder
}

/**
 * Takes the application of the `opened` candidate out of its archive into `folder`. The candidate is opened again right before,
 * because an archive is only as good as its last check, and has to be the one it was: what a run says is said of one package. The
 * archive is refused when it holds another application than the bundle or anything beside it.
 */
export function unpack(opened: Opened, folder: string) {
  const { archive, files, candidate, documents } = openCandidate(opened.bundle)
  if (!Bun.deepEquals([candidate, documents], [opened.candidate, opened.documents])) throw new Error("another candidate was put in the place of the one that was opened")
  const name = appBundle(candidate.channel)
  mkdirSync(folder, { recursive: true })
  const aside = mkdtempSync(join(folder, ".unpacking-"))
  try {
    run("ditto", ["-x", "-k", archive, aside])
    const others = readdirSync(aside).filter((entry) => entry !== name)
    if (others.length > 0) throw new Error(`the archive holds ${others.join(", ")} beside the application`)
    if (!Bun.deepEquals(bundleFiles(join(aside, name)), files)) throw new Error("the archive holds another application than the bundle")
    run("codesign", ["--verify", "--deep", "--strict", join(aside, name)])
    renameSync(join(aside, name), join(folder, name))
  } finally {
    rmSync(aside, { recursive: true, force: true })
  }
  return join(folder, name)
}

/** Copies a test program to `path`, so it runs from there. */
export function place(program: string, path: string) {
  mkdirSync(dirname(path), { recursive: true })
  cpSync(program, path)
  return { path, sha256: createHash("sha256").update(readFileSync(path)).digest("hex") }
}

/** Everything a program of a detached run is told: no variable of the repository, of a tool chain or of a shell. */
export function detachedEnvironment(folder: string) {
  const at = (name: string) => {
    mkdirSync(join(folder, name), { recursive: true })
    return join(folder, name)
  }
  return { ...homeVariables(at("home")), PATH: "/usr/bin:/bin:/usr/sbin:/sbin", TMPDIR: at("tmp") }
}

/** The computer of a run. Its name and its user are nobody's business. */
export function machineFacts() {
  const sysctl = (name: string) => run("sysctl", ["-n", name]).trim()
  return {
    platform: "macOS-arm64",
    model: sysctl("hw.model"),
    chip: sysctl("machdep.cpu.brand_string"),
    cores: cpus().length,
    memoryBytes: totalmem(),
    macOS: run("sw_vers", ["-productVersion"]).trim(),
    kernel: release(),
    power: run("pmset", ["-g", "batt"]).match(/drawing from '([^']+)'/)?.[1] ?? "unknown",
    loadAverage: loadavg().map((value) => Math.round(value * 100) / 100),
  }
}

const { symbols: libc } = dlopen(`/usr/lib/libSystem.B.${suffix}`, {
  open: { args: [FFIType.cstring, FFIType.i32], returns: FFIType.i32 },
  close: { args: [FFIType.i32], returns: FFIType.i32 },
  mmap: { args: [FFIType.ptr, FFIType.u64, FFIType.i32, FFIType.i32, FFIType.i32, FFIType.i64], returns: FFIType.ptr },
  munmap: { args: [FFIType.ptr, FFIType.u64], returns: FFIType.i32 },
  msync: { args: [FFIType.ptr, FFIType.u64, FFIType.i32], returns: FFIType.i32 },
  mincore: { args: [FFIType.ptr, FFIType.u64, FFIType.ptr], returns: FFIType.i32 },
})
const [PROT_READ, MAP_SHARED, MS_SYNC_INVALIDATE, MINCORE_INCORE, PAGE] = [0x1, 0x1, 0x10 | 0x2, 0x1, 16_384]

/**
 * Writes every file below `folder` out and drops it from the memory of the operating system, so the next reader takes it from the
 * disk. Returns how many bytes there are and how many of them stayed in memory. What macOS itself shares between programs stays
 * warm: that only changes with a restart of the computer.
 */
export function dropFromMemory(folder: string) {
  let [bytes, resident] = [0, 0]
  for (const name of new Bun.Glob("**/*").scanSync({ cwd: folder, dot: true, onlyFiles: true, followSymlinks: false })) {
    const file = join(folder, name)
    const size = statSync(file).size
    if (size === 0) continue
    const descriptor = libc.open(ptr(Buffer.from(`${file}\0`)), 0)
    if (descriptor < 0) throw new Error(`${name} cannot be opened`)
    const mapped = libc.mmap(null, size, PROT_READ, MAP_SHARED, descriptor, 0)
    libc.close(descriptor)
    if (mapped === null || Number(mapped) === -1) throw new Error(`${name} cannot be mapped`)
    if (libc.msync(mapped, size, MS_SYNC_INVALIDATE) !== 0) throw new Error(`${name} stays in memory`)
    const pages = new Uint8Array(Math.ceil(size / PAGE))
    if (libc.mincore(mapped, size, ptr(pages)) !== 0) throw new Error(`${name}: it is not known what is in memory`)
    bytes += size
    resident += pages.filter((page) => page & MINCORE_INCORE).length * PAGE
    libc.munmap(mapped, size)
  }
  return { bytes, residentBytes: resident }
}
