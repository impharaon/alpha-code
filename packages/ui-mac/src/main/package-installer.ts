// #2000 C1 (owner 2026-12-09: 「和 brew 一样，批准后在沙箱外装（推荐）」; review round 1): the installer main may run outside the fence
// for an approved global install, and how it runs — protected the way brew is.
//
// - A manager the fence serves (process-fence-profile.ts PACKAGE_MANAGERS: npm, pnpm, yarn, bun, pip, uv, go, cargo) stays fenced: its
//   global install, cache and configuration locations are writable inside the fence (that is how it installs there), so the code and
//   settings it would load outside the fence are not protected.
// - Any other installer (pipx, gem, port, mas …) runs only from a location the fenced shell cannot change: a tree the user cannot
//   write (root-owned, e.g. /usr/bin, /System) or a recorded Homebrew installation's Cellar / opt (fence-denied, identity re-read here).
//   PATH picks the first executable, as the shell would; a shadow elsewhere keeps the command fenced. Every symlink hop it is started
//   through, and its script interpreter, are held to the same rule; it is resolved again right before launch.
// - What it starts has the same protection: PATH keeps only protected directories, and the Python inputs the fence can write (user
//   site-packages, pip configuration files) are not read.
import { accessSync, closeSync, constants, lstatSync, openSync, readSync, readlinkSync, realpathSync, statSync } from "node:fs"
import { basename, dirname, isAbsolute, join, resolve } from "node:path"
import { readHomebrewInstallations, type HomebrewInstallation } from "./homebrew-installation"
import { PACKAGE_MANAGERS } from "./process-fence-profile"
import { globalInstallManager } from "../shared/software-install-command"

const FENCE_SERVED: ReadonlySet<string> = new Set(PACKAGE_MANAGERS)

export type InstallerLaunch = { executable: string; args: string[]; env: Record<string, string> }

export function resolveInstallerLaunch(input: { program: string; argv: readonly string[]; cwd: string; env: Readonly<Record<string, string>>; installations: readonly HomebrewInstallation[] }): InstallerLaunch | undefined {
  const manager = globalInstallManager([basename(input.program), ...input.argv])
  if (!manager || manager === "brew" || FENCE_SERVED.has(manager)) return
  const isProtected = protectedLocations(input.installations)
  const candidate = firstExecutable(input.program, input.cwd, input.env.PATH)
  const target = candidate && protectedHop(candidate, isProtected)
  if (!target) return
  const head = interpreterLine(target)
  let launch: { executable: string; args: string[] } = { executable: target, args: [...input.argv] }
  if (head) {
    const [path = "", ...rest] = head
    // `#!/usr/bin/env node` names its interpreter by PATH, as the shell would find it.
    const viaEnv = basename(path) === "env" && rest.length === 1 && /^[\w.+-]+$/.test(rest[0]!)
    const named = viaEnv ? firstExecutable(rest[0]!, input.cwd, input.env.PATH) : isAbsolute(path) && rest.length <= 1 ? path : undefined
    const interpreter = named && protectedHop(named, isProtected)
    if (!interpreter || interpreterLine(interpreter)) return
    launch = { executable: interpreter, args: [...(viaEnv ? [] : rest), target, ...input.argv] }
  }
  const PATH = [...new Set((input.env.PATH ?? "").split(":"))].filter((dir) => {
    try { return isAbsolute(dir) && isProtected(realpathSync.native(dir)) } catch { return false }
  })
  return { ...launch, env: { ...input.env, PATH: PATH.join(":"), PIP_CONFIG_FILE: "/dev/null", PYTHONNOUSERSITE: "1" } }
}

/** Real paths the fenced shell cannot change: a root-owned tree, or a recorded Homebrew Cellar / opt whose identity still holds. */
function protectedLocations(installations: readonly HomebrewInstallation[]): (realPath: string) => boolean {
  const same = (a: { realPath: string; dev: string; ino: string }, b: { realPath: string; dev: string; ino: string }) => a.realPath === b.realPath && a.dev === b.dev && a.ino === b.ino
  const roots = installations.flatMap((installation) => {
    const current = readHomebrewInstallations([installation.prefix], [])[0]
    if (!current || !same(current.prefixIdentity, installation.prefixIdentity)) return []
    return installation.kegs.filter((keg) => current.kegs.some((now) => now.path === keg.path && same(now, keg))).map((keg) => keg.realPath)
  })
  return (realPath) => roots.some((root) => realPath === root || realPath.startsWith(`${root}/`)) || userCannotWrite(realPath)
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
