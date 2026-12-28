// How the archives of uv and Node become the launchers a package carries, and the inventory of what is there. The build runs it, and so
// does an application that carries the archives themselves (Windows).
import { execFile, spawn } from "node:child_process"
import { cp, lstat, mkdir, mkdtemp, readdir, realpath, rm, stat } from "node:fs/promises"
import { dirname, join, relative, sep } from "node:path"
import { promisify } from "node:util"
import lock from "../../resources/connector-launchers/lock.json" with { type: "json" }
import type { LauncherPlatform, PinnedEntryRecipe } from "../../../util/src/codepuppy-connector-launch"
import { checkLauncherBundle, launcherFileDigest, launcherPinSet, safe, type LauncherBundle } from "../shared/connector-launchers-manifest"
import { writeLayerFile } from "./layer-file"

const execute = promisify(execFile)

/** System archive tools retain internal links and executable bits; no package code is run. */
export async function extractLauncherArchive(archive: string, destination: string, kind: Exclude<PinnedEntryRecipe["archive"], "file">) {
  const tar = process.platform === "win32" ? join(process.env.SystemRoot!, "System32", "tar.exe") : "/usr/bin/tar"
  const listing = await new Promise<string>((resolve, reject) => {
    const child = spawn(tar, ["-tf", archive])
    let output = ""
    let error = ""
    child.stdout.on("data", (chunk) => { output += chunk })
    child.stderr.on("data", (chunk) => { error += chunk })
    child.on("error", reject)
    child.on("close", (code) => code === 0 ? resolve(output) : reject(Error(error)))
  })
  for (const member of listing.split(/\r?\n/).filter(Boolean)) {
    if (member === "." || member === "./") continue
    safe(destination, member.replace(/\/$/, ""))
  }
  if (process.platform === "win32" && kind === "zip") {
    const scratch = await mkdtemp(join(dirname(destination), "launcher-zip-"))
    try {
      const zip = join(scratch, "source.zip")
      await cp(archive, zip)
      const quote = (value: string) => `'${value.replaceAll("'", "''")}'`
      await execute(join(process.env.SystemRoot!, "System32/WindowsPowerShell/v1.0/powershell.exe"), ["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", `Expand-Archive -LiteralPath ${quote(zip)} -DestinationPath ${quote(destination)} -Force`], { windowsHide: true })
    } finally { await rm(scratch, { recursive: true, force: true }) }
  }
  if (process.platform !== "win32" || kind !== "zip") await execute(tar, ["-xf", archive, "-C", destination])
  await launcherFiles(destination) // Verify link targets as well as lexical members.
}

/** Every file below `root`, the ones behind its links too; a link that leads out of it is refused. */
export async function launcherFiles(root: string) {
  const canonical = await realpath(root)
  const visit = async (directory: string): Promise<string[]> => (await Promise.all((await readdir(directory, { withFileTypes: true })).map(async (entry) => {
    const file = join(directory, entry.name)
    if (entry.isDirectory()) return visit(file)
    const target = await realpath(file)
    if (target !== canonical && !target.startsWith(canonical + sep)) throw Error("launcher link escapes root")
    if ((await stat(target)).isDirectory()) return [] // Internal directory links retain their original shape.
    if (!(await stat(target)).isFile()) throw Error("launcher member is not a file")
    return [relative(root, file).split(sep).join("/")]
  }))).flat()
  return visit(root)
}

/** Both launcher archives must be the bytes the lock pins for this platform. */
export async function assertLauncherArchives(archives: { uv: string; node: string }, platform: LauncherPlatform) {
  for (const kind of ["uv", "node"] as const) {
    const pin = lock[kind].targets[platform]
    if ((await stat(archives[kind])).size !== pin.bytes || await launcherFileDigest(archives[kind]) !== pin.sha256) throw Error(`launcher archive integrity mismatch: ${kind}`)
  }
}

export async function populateLauncherTree(destination: string, archives: { uv: string; node: string }, platform: LauncherPlatform) {
  await assertLauncherArchives(archives, platform)
  const scratch = await mkdtemp(join(dirname(destination), "launcher-unpack-"))
  try {
    await Promise.all(["uv", "node"].map(async (kind) => {
      const name = kind as keyof typeof archives
      const pin = lock[name].targets[platform]
      const directory = join(scratch, kind)
      await mkdir(directory)
      await extractLauncherArchive(archives[name], directory, platform === "win32-x64" ? "zip" : name === "uv" ? "tar.gz" : "tar.xz")
      const source = join(directory, pin.root)
      await mkdir(join(destination, kind), { recursive: true })
      if (kind === "uv") {
        for (const binary of ["uv", "uvx"]) {
          const file = binary + (platform === "win32-x64" ? ".exe" : "")
          await cp(join(source, file), join(destination, kind, file), { preserveTimestamps: true })
        }
        return
      }
      for (const member of platform === "win32-x64" ? ["node.exe", "node_modules", "LICENSE"] : ["bin", "lib", "LICENSE"]) {
        await cp(join(source, member), join(destination, kind, member), { recursive: true, dereference: false, verbatimSymlinks: true, preserveTimestamps: true })
      }
      const npm = platform === "win32-x64" ? "node/node_modules/npm" : "node/lib/node_modules/npm"
      await rm(join(destination, npm, "docs"), { recursive: true, force: true })
    }))
  } finally { await rm(scratch, { recursive: true, force: true }) }
}

export async function writeLauncherInventory(directory: string, platform: LauncherPlatform, form: LauncherBundle["form"], preparedFiles?: Record<string, string>) {
  const files = (await launcherFiles(directory)).filter((file) => file !== "runtime.json")
  const manifest: LauncherBundle = { schemaVersion: 1, platform, pinSet: launcherPinSet, form, files: Object.fromEntries(await Promise.all(files.map(async (file) => [file, await launcherFileDigest(join(directory, file))]))), ...(form === "archives" ? { preparedFiles } : {}) }
  writeLayerFile(join(directory, "runtime.json"), JSON.stringify(manifest, null, 2) + "\n")
  await checkLauncherBundle(directory, platform)
  return manifest
}
