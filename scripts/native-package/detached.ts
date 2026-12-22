// A candidate away from the repository: taken out of its archive into a folder of its own, driven by test programs that were built
// from the same source, with nothing of a developer's in the environment. `verify-t22-t25.ts` and `run-benchmarks.ts` share it.
import { dlopen, FFIType, ptr, suffix } from "bun:ffi"
import { execFileSync } from "node:child_process"
import { createHash } from "node:crypto"
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, statSync } from "node:fs"
import { cpus, homedir, loadavg, release, tmpdir, totalmem } from "node:os"
import { dirname, join, resolve } from "node:path"
import { bundleFiles, machineFolders } from "./build-candidate"
import { APP_BUNDLE, type Channel } from "./candidate"
import { repository } from "./engine-runtime"

const run = (command: string, args: string[], cwd = "/") => execFileSync(command, args, { cwd, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"], maxBuffer: 1 << 28 })

/** What the product is made of. The test programs lie beside it and may be newer. */
const PRODUCT = ["codepuppy-desktop", ":(exclude)codepuppy-desktop/tests", "packages"]

export interface Candidate {
  channel: Channel
  version: string
  sourceCommit: string
  modified: string[]
  node: string
  engine: string
}

export function openCandidate(path: string) {
  if (process.platform !== "darwin" || process.arch !== "arm64") throw new Error("a macOS arm64 candidate runs on one")
  const bundle = realpathSync(resolve(path))
  const candidate = JSON.parse(readFileSync(join(dirname(bundle), "candidate.json"), "utf8")) as Candidate
  const published = join(dirname(bundle), "release")
  const manifest = JSON.parse(readFileSync(join(published, "codepuppy-release-manifest.json"), "utf8"))
  const archive = join(published, manifest.artifacts.find((file: { kind: string }) => file.kind === "updater-archive").filename)
  return { bundle, candidate, archive }
}

/**
 * Why a test program built from this tree would not run the code the candidate was built from. The desktop side of a run is the
 * candidate's library linked into that program, so another source would prove nothing about the candidate.
 */
export function sourceProblems(candidate: Candidate) {
  const git = (...args: string[]) => run("git", args, repository).split("\n").filter(Boolean)
  const changed = [...git("diff", "--name-only", candidate.sourceCommit, "--", ...PRODUCT), ...git("ls-files", "--others", "--exclude-standard", "--", ...PRODUCT)]
  return [
    ...candidate.modified.map((file) => `the candidate was built with an uncommitted ${file}`),
    ...changed.map((file) => `${file} is not what the candidate was built from`),
  ]
}

/** The folders of whoever built this, as the file system names them. */
export const developerFolders = () =>
  [...new Set([repository, homedir(), ...machineFolders()].map((folder) => (existsSync(folder) ? realpathSync(folder) : folder)))]

/** An empty folder outside of every developer's folder. */
export function detachedFolder(name: string) {
  const folder = mkdtempSync(join(realpathSync(tmpdir()), `${name}-`))
  if (developerFolders().some((home) => folder.startsWith(`${home}/`))) throw new Error(`${folder} lies in a developer's folder; TMPDIR has to lead out of it`)
  return folder
}

/** Takes the application out of its archive into `folder`, and refuses it when it is not the bundle that was built. */
export function unpack(archive: string, bundle: string, folder: string) {
  mkdirSync(folder, { recursive: true })
  run("ditto", ["-x", "-k", archive, folder])
  const app = join(folder, APP_BUNDLE)
  if (!Bun.deepEquals(bundleFiles(app), bundleFiles(bundle))) throw new Error("the archive holds another application than the bundle")
  run("codesign", ["--verify", "--deep", "--strict", app])
  return app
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
  return { HOME: at("home"), PATH: "/usr/bin:/bin:/usr/sbin:/sbin", TMPDIR: at("tmp") }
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
