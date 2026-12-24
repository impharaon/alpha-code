#!/usr/bin/env bun
// #1882 R-04(DESIGN desktop-build-and-delivery-tiers §4.4):把 bundled-runtimes.manifest.ts 声明的 extraResources 按包内相对
// 布局组装进忽略目录 out/generated-resources/。与 electron-builder 用同一份 destination 关系(selectBundledResources),
// 不另立映射;只读各生产者已完成的输出,不触发任何构建;先写 staging,核验后整树替换,失败不发布半棵树。
//   package     —— 完整 prebuild 之后:每个资源的源与 requiredFiles 必须齐全,否则失败。
//   development —— predev / native-prepare:有就组装,缺的重资源明确缺席(沿用运行时「未构建」诊断),不隐式编译 Office/video。
// 复制用 APFS clone(COPYFILE_FICLONE,不支持时退回普通复制):不移动、不改写任何缓存或受控资源。
import fs from "node:fs"
import path from "node:path"
import { VIDEO_DECLARATION_ID } from "../../ext/host/shared/video-service.ts"
import { GENERATED_RESOURCES_DIR, resolveDesktopResources, type DesktopResources } from "../src/shared/desktop-resources.ts"
import {
  bundledRuntimes,
  isRuntimeFileExcluded,
  selectBundledResources,
  type BundledRuntimeManifest,
  type DesktopTarget,
} from "./bundled-runtimes.manifest.ts"

export type DesktopResourcesReadiness = "development" | "package"
export interface DesktopResourcesAssembly extends DesktopResources {
  staged: readonly string[]
  /** development 下缺席的资源(id + 期望源);package 下恒为空(缺席即失败)。 */
  absent: readonly { id: string; source: string }[]
}

export class DesktopResourcesError extends Error {
  constructor(readonly problems: readonly string[]) {
    super(`desktop-resources-incomplete: package resources are not ready:\n  - ${problems.join("\n  - ")}`)
  }
}

const posix = (value: string) => value.split(path.sep).join("/")

/** Excluded by the runtime filter. A directory is tested as a parent (`dir/x`) so `**\/tests/**` drops the directory itself,
 *  not only its files — otherwise an empty excluded directory would still be staged. */
function runtimeExcluded(filter: Parameters<typeof isRuntimeFileExcluded>[0], source: string, from: string) {
  const relative = posix(path.relative(source, from))
  if (isRuntimeFileExcluded(filter, relative)) return true
  return fs.lstatSync(from).isDirectory() && isRuntimeFileExcluded(filter, `${relative}/x`)
}

export async function materializeDesktopResources(input: {
  manifest: BundledRuntimeManifest
  target: DesktopTarget
  packageDir: string
  readiness: DesktopResourcesReadiness
}): Promise<DesktopResourcesAssembly> {
  const root = path.join(input.packageDir, GENERATED_RESOURCES_DIR)
  const staging = `${root}.staging`
  fs.rmSync(staging, { recursive: true, force: true })
  fs.mkdirSync(staging, { recursive: true })
  const staged: string[] = []
  const absent: { id: string; source: string }[] = []
  const problems: string[] = []
  try {
    // engine-assets 等 asarUnpack 资源在 app.asar 里,不属于 Resources 布局。
    for (const item of selectBundledResources(input).filter((entry) => entry.placement === "extraResources")) {
      const source = path.resolve(input.packageDir, item.source)
      const destination = path.join(staging, item.destination)
      if (!fs.existsSync(source)) {
        if (input.readiness === "package") problems.push(`${item.id}: source missing: ${source}`)
        else absent.push({ id: item.id, source: item.source })
        continue
      }
      // A required file the runtime filter would drop can never be shipped: always a problem, in either readiness.
      const filtered = item.requiredFiles.filter((file) => isRuntimeFileExcluded(item.runtimeFiles, posix(file)))
      if (filtered.length) {
        problems.push(`runtime-filter-required-file: ${item.id} requires ${filtered.join(", ")}, which its runtime filter excludes`)
        continue
      }
      const missing = item.requiredFiles.filter((file) => !fs.existsSync(path.join(source, file)))
      if (missing.length) {
        if (input.readiness === "package") problems.push(`${item.id}: required file(s) missing: ${missing.join(", ")}`)
        else absent.push({ id: item.id, source: item.source })
        continue
      }
      fs.mkdirSync(path.dirname(destination), { recursive: true })
      fs.cpSync(source, destination, {
        recursive: true,
        force: true,
        verbatimSymlinks: true,
        mode: fs.constants.COPYFILE_FICLONE,
        filter: (from) => from === source || !runtimeExcluded(item.runtimeFiles, source, from),
      })
      staged.push(item.id)
    }
    if (problems.length) throw new DesktopResourcesError(problems)
    await refreshStagedInventories({ ...input, staging, staged })
    fs.rmSync(root, { recursive: true, force: true })
    fs.renameSync(staging, root)
  } catch (error) {
    fs.rmSync(staging, { recursive: true, force: true })
    throw error
  }
  const resolved = resolveDesktopResources({ source: { kind: "development-build", packageDir: input.packageDir }, target: input.target })
  return { ...resolved, staged, absent }
}

/**
 * #1882 R-04 (DESIGN §4.2): the staged tree must describe itself. Package readiness first checks the source build outputs with the
 * same beforePack checks the packager runs; then, for either readiness, the video inventory drops the entries its runtime filter
 * stripped and the video declaration's codeSha256 is recomputed against the staged bytes (the same finalize the packager runs);
 * package readiness finally runs the afterPack checks on the staged tree. Only then is the staging tree published.
 */
async function refreshStagedInventories(input: {
  manifest: BundledRuntimeManifest
  target: DesktopTarget
  packageDir: string
  readiness: DesktopResourcesReadiness
  staging: string
  staged: readonly string[]
}) {
  const extraResources = { builds: input.manifest.builds, resources: selectBundledResources(input).filter((item) => item.placement === "extraResources") }
  const { verifyBundledRuntimes } = await import("./bundled-runtimes.ts")
  if (input.readiness === "package") await verifyBundledRuntimes({ manifest: extraResources, target: input.target, stage: "beforePack", packageDir: input.packageDir })
  const video = extraResources.resources.filter((item) => input.staged.includes(item.id) && item.checks.some((entry) => entry.check === "video-runtime"))
  const { finalizeVideoSignatures, retainPackagedVideoInventory } = await import("./video-runtime-artifacts.ts")
  for (const item of video) {
    const inventory = path.join(input.staging, item.destination, "runtime.json")
    if (fs.existsSync(inventory)) await retainPackagedVideoInventory(path.dirname(inventory), (file) => isRuntimeFileExcluded(item.runtimeFiles, file))
  }
  const declaration = path.join(input.staging, "office-mcp", "tools.json")
  const declaresVideo = () => Boolean((JSON.parse(fs.readFileSync(declaration, "utf8")) as { formats?: Record<string, unknown> }).formats?.[VIDEO_DECLARATION_ID])
  // Development may lack dist-video (server.js / speech-worker.js): only finalize when the video-mcp sources were staged too.
  if (video.length && input.staged.includes("video-mcp") && fs.existsSync(path.join(input.staging, "video-mcp", "runtime.json")) && fs.existsSync(declaration) && declaresVideo())
    finalizeVideoSignatures(input.staging)
  if (input.readiness === "package") await verifyBundledRuntimes({ manifest: extraResources, target: input.target, stage: "afterPack", packageDir: input.packageDir, resourcesDir: input.staging })
}

export function currentDesktopTarget(): DesktopTarget {
  return process.platform === "win32" ? { platform: "win32", arch: "x64" } : { platform: "darwin", arch: "arm64" }
}

if (import.meta.main) {
  const readiness = process.argv[2]
  if (readiness !== "development" && readiness !== "package")
    throw new Error(`usage: bun ./scripts/desktop-resources.ts <development|package> (got ${readiness ?? "nothing"})`)
  const packageDir = path.resolve(import.meta.dir, "..")
  if (readiness === "development") {
    // 快速生成 DB 声明(只读 core 迁移表);其余生成物沿用已有输出,不在开发组装里编译。
    const { spawnSync } = await import("node:child_process")
    const result = spawnSync("bun", ["./scripts/gen-db-expected.ts"], { cwd: packageDir, stdio: "inherit" })
    if (result.status !== 0) throw new Error(`desktop-resources: gen-db-expected failed (exit ${result.status ?? result.signal})`)
  }
  const assembly = await materializeDesktopResources({ manifest: bundledRuntimes, target: currentDesktopTarget(), packageDir, readiness })
  console.log(`desktop-resources (${readiness}): ${assembly.staged.length} staged → ${assembly.resourcesRoot}`)
  for (const item of assembly.absent) console.log(`  · ${item.id} not built yet (${item.source}) — absent from this assembly`)
}
