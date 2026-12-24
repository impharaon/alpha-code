// #2000 C1 (owner 2026-12-09: 「和 brew 一样，批准后在沙箱外装（推荐）」; review round 1): the installer main may run outside the fence
// for an approved global install, and how it runs — protected the way brew is.
//
// - A manager the fence serves (process-fence-profile.ts PACKAGE_MANAGERS: npm, pnpm, yarn, bun, pip, uv, go, cargo) stays fenced: its
//   global install, cache and configuration locations are writable inside the fence (that is how it installs there), so the code and
//   settings it would load outside the fence are not protected.
// - Any other installer (pipx, gem, port, mas …) is bound to what it is, not to the directory it is found in (review round 2: the
//   fence can relink /opt/homebrew/bin/pipx to /bin/bash or into another formula). PATH picks the first executable, as the shell
//   would, and main runs its real file only when that file carries the program's name and is either
//   · in the manager's own keg, `<prefix>/Cellar/<its formula>/…` of a recorded Homebrew installation (fence-denied, identity re-read
//     here), as brew binds its launcher; or
//   · a system install: found in a directory the user cannot write (every path component root-owned) and itself root-owned.
//   A script's interpreter is the absolute one its protected `#!` line names (never one looked up on PATH); it is resolved again
//   right before launch.
// - What it starts has the same protection: PATH keeps only protected directories, and the Python inputs the fence can write (user
//   site-packages, pip configuration files) are not read.
import { accessSync, closeSync, constants, lstatSync, openSync, readSync, readlinkSync, realpathSync, statSync } from "node:fs"
import { basename, dirname, isAbsolute, join, relative, resolve } from "node:path"
import { readHomebrewInstallations, type HomebrewInstallation } from "./homebrew-installation"
import { PACKAGE_MANAGERS } from "../../../ext/host/main/process-fence-profile"
import { globalInstallManager } from "../../../ext/host/shared/software-install-command"

const FENCE_SERVED: ReadonlySet<string> = new Set(PACKAGE_MANAGERS)
/** Each delegated manager's own Homebrew formula (gem is Ruby's; MacPorts' port is a system install). */
const OWN_FORMULA: Readonly<Record<string, RegExp>> = { pipx: /^pipx$/, mas: /^mas$/, gem: /^ruby(@[\d.]+)?$/ }

export type InstallerLaunch = { executable: string; args: string[]; env: Record<string, string> }

export function resolveInstallerLaunch(input: { program: string; argv: readonly string[]; cwd: string; env: Readonly<Record<string, string>>; installations: readonly HomebrewInstallation[] }): InstallerLaunch | undefined {
  const manager = globalInstallManager([basename(input.program), ...input.argv])
  if (!manager || manager === "brew" || FENCE_SERVED.has(manager)) return
  const { cellars, isProtected } = protectedLocations(input.installations)
  const candidate = firstExecutable(input.program, input.cwd, input.env.PATH)
  if (!candidate) return
  let target: string
  try {
    target = realpathSync.native(candidate)
    if (!statSync(target).isFile()) return
  } catch { return }
  const own = OWN_FORMULA[manager]
  const inOwnKeg = !!own && cellars.some((cellar) => {
    const inside = relative(cellar, target)
    return !inside.startsWith("..") && !isAbsolute(inside) && own.test(inside.split("/")[0]!)
  })
  if (basename(target) !== basename(input.program) || !(inOwnKeg || (systemDirectory(dirname(candidate)) && userCannotWrite(target)))) return
  const head = interpreterLine(target)
  let launch: { executable: string; args: string[] } = { executable: target, args: [...input.argv] }
  if (head) {
    const [path = "", ...rest] = head
    const interpreter = isAbsolute(path) && basename(path) !== "env" && rest.length <= 1 ? protectedHop(path, isProtected) : undefined
    if (!interpreter || interpreterLine(interpreter)) return
    launch = { executable: interpreter, args: [...rest, target, ...input.argv] }
  }
  const PATH = [...new Set((input.env.PATH ?? "").split(":"))].filter((dir) => {
    try { return isAbsolute(dir) && isProtected(realpathSync.native(dir)) } catch { return false }
  })
  return { ...launch, env: { ...input.env, PATH: PATH.join(":"), PIP_CONFIG_FILE: "/dev/null", PYTHONNOUSERSITE: "1" } }
}

/**
 * Real paths the fenced shell cannot change — a root-owned tree, or a recorded Homebrew Cellar / opt whose identity still holds —
 * and the Cellars among them.
 */
function protectedLocations(installations: readonly HomebrewInstallation[]) {
  const same = (a: { realPath: string; dev: string; ino: string }, b: { realPath: string; dev: string; ino: string }) => a.realPath === b.realPath && a.dev === b.dev && a.ino === b.ino
  const kegs = installations.flatMap((installation) => {
    const current = readHomebrewInstallations([installation.prefix], [])[0]
    if (!current || !same(current.prefixIdentity, installation.prefixIdentity)) return []
    return installation.kegs.filter((keg) => current.kegs.some((now) => now.path === keg.path && same(now, keg))).map((keg) => ({ keg, cellar: keg.path === join(installation.prefix, "Cellar") }))
  })
  const roots = kegs.map(({ keg }) => keg.realPath)
  return {
    cellars: kegs.filter(({ cellar }) => cellar).map(({ keg }) => keg.realPath),
    isProtected: (realPath: string) => roots.some((root) => realPath === root || realPath.startsWith(`${root}/`)) || userCannotWrite(realPath),
  }
}

/** A directory the user cannot change on the way to it: every component of the path as written is root-owned, and so is where it leads. */
function systemDirectory(directory: string): boolean {
  for (let node = resolve(directory); ; node = dirname(node)) {
    try {
      const meta = lstatSync(node)
      if (meta.uid !== 0 || (!meta.isSymbolicLink() && (meta.mode & 0o022) !== 0)) return false
    } catch { return false }
    if (node === dirname(node)) break
  }
  try { return userCannotWrite(realpathSync.native(directory)) } catch { return false }
}

function userCannotWrite(realPath: string): boolean {
  for (let node = realPath; ; node = dirname(node)) {
    try {
      const meta = statSync(node)
      if (meta.uid !== 0 || (meta.mode & 0o022) !== 0) return false
    } catch { return false }
    if (node === dirname(node)) return true
  }
}

function firstExecutable(program: string, cwd: string, path: string | undefined): string | undefined {
  const candidates = program.includes("/") ? [resolve(cwd, program)] : (path ?? "").split(":").map((entry) => resolve(cwd, entry, program))
  return candidates.find((candidate) => {
    try { accessSync(candidate, constants.X_OK); return statSync(candidate).isFile() } catch { return false }
  })
}

/**
 * The path to start through: from the first symlink hop after which every hop lies in a protected directory (a venv's `bin/python`
 * keeps its own path, so Python still finds the venv), when the file finally reached is itself protected.
 */
function protectedHop(path: string, isProtected: (realPath: string) => boolean): string | undefined {
  try {
    const hops = [resolve(path)]
    while (lstatSync(hops.at(-1)!).isSymbolicLink()) {
      if (hops.length > 32) return
      const hop = hops.at(-1)!
      hops.push(resolve(realpathSync.native(dirname(hop)), readlinkSync(hop)))
    }
    const real = realpathSync.native(hops.at(-1)!)
    if (!isProtected(real) || !statSync(real).isFile()) return
    let from = hops.length - 1
    while (from > 0 && isProtected(realpathSync.native(dirname(hops[from - 1]!)))) from -= 1
    return join(realpathSync.native(dirname(hops[from]!)), basename(hops[from]!))
  } catch { return }
}

/** A script's `#!` line split into words, or undefined for a binary. */
function interpreterLine(file: string): string[] | undefined {
  const fd = openSync(file, "r")
  try {
    const head = Buffer.alloc(256)
    const text = head.subarray(0, readSync(fd, head, 0, head.length, 0)).toString("utf8")
    return text.startsWith("#!") ? text.slice(2).split("\n")[0]!.trim().split(/[ \t]+/) : undefined
  } finally { closeSync(fd) }
}
