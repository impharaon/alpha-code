import { installedPackages } from "./packages-store/queries"


import { execFile } from "node:child_process"
import { readFileSync, realpathSync, statSync } from "node:fs"
import path from "node:path"
import { connectorPackageRunner } from "@opencode/util/codepuppy-command-head"
import type { LaunchIdentity, PackageRunner, RuntimeDependencyFacts } from "../../../util/src/codepuppy-connector-launch"



import { toolProbe } from "./platform"

/** What the two runner roles supply from the bundled launchers; the user's own copies never matter (BR-05). */
const RUNNER_PROGRAMS = {
  "uv-tool": ["uv", "uvx", "python", "python3"],
  "npm-exec": ["node", "npm", "npx"],
} satisfies Record<PackageRunner, readonly string[]>
const XCRUN_SHIM = Buffer.from("__xcrun_shim")

type HostSystem = {
  platform: NodeJS.Platform
  /** The active developer directory when one is installed (darwin); see xcodeDeveloperDirectory. */
  developerDirectory: () => Promise<string | undefined>
}
const HOST: HostSystem = { platform: process.platform, developerDirectory: () => xcodeDeveloperDirectory() }

/**
 * R5 (design §4.5): the one dependency predicate for the install precheck and the pre-spawn read. It only reads files and
 * `/usr/bin/xcode-select -p`; it never runs a program it is judging, so a developer-tools shim cannot open the install dialog.
 * Programs a runner role supplies are neither missing nor listed: their entries belong to the launcher's resolveAssets.
 */
export async function checkConnectorRuntimeDependencies(
  input: { runtimeDep: readonly string[]; runner?: PackageRunner; environment: Record<string, string> },
  system: HostSystem = HOST,
): Promise<RuntimeDependencyFacts> {
  const runtimeDep = [...new Set(input.runtimeDep)]
  const executables: Record<string, string> = {}
  const missing: string[] = []
  let developer: Promise<string | undefined> | undefined
  for (const program of runtimeDep) {
    if (input.runner && (RUNNER_PROGRAMS[input.runner] as readonly string[]).includes(program)) continue
    const found = await locateProgram(program, input.environment, system.platform, () => (developer ??= system.developerDirectory()))
    if (found) executables[program] = found
    else missing.push(program)
  }
  return { runtimeDep, executables, missing }
}

/** The host's runtime predicate reads the installed V2 declaration. */
export function connectorRuntimeDependencyReader(
  source: {
    installed: (identity: LaunchIdentity) => Promise<{ runtimeDep: readonly string[]; command: readonly unknown[] } | undefined>
    environment: () => Record<string, string>
  },
  system: HostSystem = HOST,
) {
  return async function readConnectorRuntimeDependencies(identity: LaunchIdentity): Promise<RuntimeDependencyFacts> {
    const declaration = await source.installed(identity)
    if (!declaration) return { runtimeDep: [], executables: {}, missing: [] }
    return checkConnectorRuntimeDependencies(
      { runtimeDep: declaration.runtimeDep, runner: connectorPackageRunner(declaration.command, system.platform), environment: source.environment() },
      system,
    )
  }
}

/** Catalog refreshes cannot replace the installed package's runtime declaration. */
export function installedConnectorDeclaration(input: {
  identity: LaunchIdentity
}) {
  const candidates = installedPackages().filter(pkg => (pkg.scope === "global" || pkg.scope.project === input.identity.directory) && pkg.entries.some(item => item.entry.kind === "mcp" && item.hostName === input.identity.server))
  const pkg = candidates.find(pkg => pkg.scope !== "global") ?? candidates[0]
  const component = pkg?.entries.find(item => item.entry.kind === "mcp" && item.hostName === input.identity.server)
  if (!pkg || !component) return
  if (component.entry.kind !== "mcp" || component.entry.transport !== "stdio") return
  return { runtimeDep: pkg.manifest.presentation?.runtimeDep?.split(/[,\s]+/).filter(Boolean) ?? [], command: component.entry.command.map(text => text.every(part => typeof part === "string") ? text.join("") : undefined) }

}

/** The host PATH the install precheck already uses (REQ-076 T2: posix adds the package-manager directories GUI launches lack). */
export function hostProgramEnvironment(): Record<string, string> {
  return Object.fromEntries(Object.entries({ ...process.env, PATH: toolProbe().probePath }).filter((entry): entry is [string, string] => entry[1] !== undefined))
}

/** `xcode-select -p` prints the active developer directory and never prompts; a missing directory counts as absent. */
export function xcodeDeveloperDirectory(): Promise<string | undefined> {
  return new Promise((resolve) => {
    execFile("/usr/bin/xcode-select", ["-p"], { timeout: 10_000 }, (error, stdout) => {
      const directory = String(stdout).trim()
      resolve(!error && path.isAbsolute(directory) && isDirectory(directory) ? directory : undefined)
    })
  })
}

async function locateProgram(
  program: string,
  environment: Record<string, string>,
  platform: NodeJS.Platform,
  developerDirectory: () => Promise<string | undefined>,
) {
  if (path.isAbsolute(program)) return executableFile(program, platform === "win32") ? realpathSync(program) : undefined
  if (!/^[A-Za-z0-9._-]+$/.test(program)) return undefined
  const windows = platform === "win32"
  const search = Object.entries(environment).find(([key]) => (windows ? key.toUpperCase() === "PATH" : key === "PATH"))?.[1] ?? ""
  // Windows accepts only the real git.exe; other programs keep the platform's executable suffixes.
  const names = !windows ? [program] : program === "git" ? ["git.exe"] : [program, ...[".exe", ".cmd", ".bat"].map((suffix) => program + suffix)]
  for (const directory of search.split(windows ? ";" : ":").filter((value) => path.isAbsolute(value))) {
    for (const name of names) {
      const candidate = path.join(directory, name)
      if (!executableFile(candidate, windows)) continue
      const real = realpathSync(candidate)
      if (platform !== "darwin" || !readFileSync(real).includes(XCRUN_SHIM)) return real
      // A developer-tools shim works only when the tools are installed; then the real tool lives in the developer directory.
      const developer = await developerDirectory()
      if (!developer) continue
      const tool = path.join(developer, "usr", "bin", program)
      return executableFile(tool, false) ? realpathSync(tool) : real
    }
  }
  return undefined
}

function executableFile(file: string, windows: boolean) {
  try {
    const info = statSync(file)
    return info.isFile() && (windows || (info.mode & 0o111) !== 0)
  } catch {
    return false
  }
}

function isDirectory(directory: string) {
  try {
    return statSync(directory).isDirectory()
  } catch {
    return false
  }
}
