// Puts what `bundled-runtimes.manifest.ts` declares into one folder, laid out as in an application, for the package of either desktop
// (#1882 R-04, DESIGN desktop-build-and-delivery-tiers §4.4). It reads finished outputs only and builds nothing. The folder is written
// beside its place, checked, and exchanged as a whole, so a failure publishes no half of it.
//   package     —— 每个资源的源与 requiredFiles 必须齐全,否则失败。
//   development —— 有就组装,缺的重资源明确缺席(沿用运行时「未构建」诊断),不隐式编译 Office/video。
// 复制用 APFS clone(COPYFILE_FICLONE,不支持时退回普通复制):不移动、不改写任何缓存或受控资源。
import fs from "node:fs"
import path from "node:path"
import { retainPackagedLaunchers } from "../host/shared/connector-launchers-manifest.ts"
import { VIDEO_DECLARATION_ID } from "../host/shared/video-service.ts"
import {
  isRuntimeFileExcluded,
  selectBundledResources,
  type BundledRuntimeManifest,
  type DesktopTarget,
} from "./bundled-runtimes.manifest.ts"
import { verifyBundledRuntimes, type OwnChecks } from "./bundled-runtimes.ts"

export type DesktopResourcesReadiness = "development" | "package"
export interface StagedResources {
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

export interface StagingInput {
  manifest: BundledRuntimeManifest
  target: DesktopTarget
  packageDir: string
  readiness: DesktopResourcesReadiness
  /** The folder that becomes them. What was there goes. */
  out: string
  /** The checks of what only that package is built from. */
  own?: OwnChecks
}

export async function stageBundledResources(input: StagingInput): Promise<StagedResources> {
  const root = input.out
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
  return { staged, absent }
}

/**
 * #1882 R-04 (DESIGN §4.2): the staged tree must describe itself. Package readiness first checks the source build outputs with the
 * same beforePack checks the packager runs; then, for either readiness, the video inventory drops the entries its runtime filter
 * stripped and the video declaration's codeSha256 is recomputed against the staged bytes (the same finalize the packager runs);
 * package readiness finally runs the afterPack checks on the staged tree. Only then is the staging tree published.
 */
async function refreshStagedInventories(input: StagingInput & { staging: string; staged: readonly string[] }) {
  const extraResources = { builds: input.manifest.builds, resources: selectBundledResources(input).filter((item) => item.placement === "extraResources") }
  const verify = (stage: "beforePack" | "afterPack") =>
    verifyBundledRuntimes({ manifest: extraResources, target: input.target, stage, packageDir: input.packageDir, resourcesDir: input.staging }, input.own)
  if (input.readiness === "package") await verify("beforePack")
  for (const item of extraResources.resources.filter((entry) => input.staged.includes(entry.id) && entry.checks.some(({ check }) => check === "launcher")))
    retainPackagedLaunchers(path.join(input.staging, item.destination), (file) => isRuntimeFileExcluded(item.runtimeFiles, file))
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
  if (input.readiness === "package") await verify("afterPack")
}
