#!/usr/bin/env bun
import { copyFile, cp, mkdir, readFile, rm, stat } from "node:fs/promises"
import { dirname, join, resolve } from "node:path"
import { fileURLToPath } from "node:url"
import type { LauncherPlatform } from "../../util/src/codepuppy-connector-launch"
import lock from "../resources/connector-launchers/lock.json"
import { assertLauncherArchives, populateLauncherTree, writeLauncherInventory } from "../host/main/connector-launcher-tree"
import { CONNECTOR_LAUNCHER_BUILD_DIR, checkLauncherBundle, launcherFileDigest, type LauncherBundle } from "../host/shared/connector-launchers-manifest"
import type { DesktopTarget } from "../host/shared/desktop-target.ts"
import { buildInputDigest, downloadBuildAsset, materializeBuildArtifact } from "./build-download"

const packageDir = resolve(dirname(fileURLToPath(import.meta.url)), "..")

/** #1882 R-03 cache key: only the lock, this assembly script, the pure launcher declaration, target, form and tar. */
async function launcherArtifactInputs(platform: LauncherPlatform, form: LauncherBundle["form"]) {
  const target: DesktopTarget = platform === "darwin-arm64" ? { platform: "darwin", arch: "arm64" } : { platform: "win32", arch: "x64" }
  const tar = Bun.which("tar")
  return {
    component: "connector-launchers" as const,
    target,
    inputs: await Promise.all([
      ["resources/connector-launchers/lock.json", join(packageDir, "resources/connector-launchers/lock.json")],
      ["scripts/build-connector-launchers.ts", fileURLToPath(import.meta.url)],
      ["ext/host/shared/connector-launchers-manifest.ts", join(packageDir, "host/shared/connector-launchers-manifest.ts")],
    ].map(async ([name, file]) => ({ name: name!, sha256: await buildInputDigest(file!) }))),
    toolchain: [{ name: "tar", identity: tar ? await buildInputDigest(tar) : "" }],
    options: [`form=${form}`],
  }
}

/** Build-time only. Runtime never fetches uv or Node. */
export async function buildConnectorLaunchers(input: { platform: LauncherPlatform; destination: string; form: LauncherBundle["form"]; archives?: { uv: string; node: string }; licenses?: string }) {
  const component = "connector-launchers"
  const get = async (pin: { url: string; sha256: string; bytes: number }) => (await downloadBuildAsset({ component, pin })).path
  // Caller-supplied archives are not part of the cache key: check them against the lock before a cache hit can skip the build.
  if (input.archives) await assertLauncherArchives(input.archives, input.platform)
  await materializeBuildArtifact({
    artifact: await launcherArtifactInputs(input.platform, input.form),
    destination: input.destination,
    verify: async (directory) => void (await checkLauncherBundle(directory, input.platform)),
    build: async (staging) => {
      // populateLauncherTree checks supplied archives against the same lock pins.
      const archives = input.archives ?? { uv: await get(lock.uv.targets[input.platform]), node: await get(lock.node.targets[input.platform]) }
      await populateLauncherTree(staging, archives, input.platform)
      await mkdir(join(staging, "licenses/uv"), { recursive: true })
      await mkdir(join(staging, "licenses/node"), { recursive: true })
      for (const license of lock.licenses) {
        const source = input.licenses ? join(input.licenses, license.name) : await get(license)
        if ((await stat(source)).size !== license.bytes || await launcherFileDigest(source) !== license.sha256) throw Error("uv licence differs from lock")
        await copyFile(source, join(staging, "licenses/uv", license.name))
      }
      await copyFile(join(staging, "node/LICENSE"), join(staging, "licenses/node/LICENSE"))
      const prepared = await writeLauncherInventory(staging, input.platform, "expanded")
      if (input.form === "archives") {
        await mkdir(join(staging, "archives"))
        await cp(archives.uv, join(staging, "archives/uv"))
        await cp(archives.node, join(staging, "archives/node"))
        await rm(join(staging, "uv"), { recursive: true })
        await rm(join(staging, "node"), { recursive: true })
        await writeLauncherInventory(staging, input.platform, "archives", prepared.files)
      }
    },
  })
  return JSON.parse(await readFile(join(input.destination, "runtime.json"), "utf8")) as LauncherBundle
}

if (import.meta.main) {
  const platform = process.platform === "darwin" && process.arch === "arm64" ? "darwin-arm64" : process.platform === "win32" && process.arch === "x64" ? "win32-x64" : undefined
  if (!platform) throw Error("connector launchers target darwin-arm64 or win32-x64")
  await buildConnectorLaunchers({ platform, destination: join(packageDir, CONNECTOR_LAUNCHER_BUILD_DIR, platform === "darwin-arm64" ? "mac-arm64" : "win-x64"), form: "expanded" })
}
