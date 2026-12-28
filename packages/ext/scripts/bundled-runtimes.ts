// #1882 R-02:在打包各阶段按 ID 把 bundled-runtimes.manifest.ts 声明的核对分派到各资源原有的算法,Electron 包与原生包共用。
// 核对实现只在用到时导入;这里不下载、不构建。
import fs from "node:fs"
import path from "node:path"
import {
  isRuntimeFileExcluded,
  selectBundledResources,
  type BundledResource,
  type BundledRuntimeManifest,
  type DesktopTarget,
  type PackStage,
  type RuntimeCheck,
} from "./bundled-runtimes.manifest.ts"

/** The checks of what only one package is built from, by that package. */
export type OwnChecks = Partial<Record<RuntimeCheck, (input: { item: BundledResource; root: string; stage: PackStage; target: DesktopTarget; resourcesDir?: string }) => Promise<void>>>

const posix = (value: string) => value.split(path.sep).join("/")

function listFiles(root: string): string[] {
  const out: string[] = []
  const walk = (directory: string) => {
    for (const entry of fs.readdirSync(directory, { withFileTypes: true })) {
      const file = path.join(directory, entry.name)
      if (entry.isDirectory()) walk(file)
      else out.push(posix(path.relative(root, file)))
    }
  }
  if (fs.existsSync(root) && fs.statSync(root).isDirectory()) walk(root)
  return out
}

/** 一个阶段里每个资源的根:beforePack 看构建树,其后看包内 Resources。 */
function resourceRoot(item: BundledResource, stage: PackStage, packageDir: string, resourcesDir?: string) {
  if (stage === "beforePack") return path.resolve(packageDir, item.source)
  if (!resourcesDir) throw new Error(`${stage} needs the packaged resources directory`)
  return item.placement === "asarUnpack"
    ? path.join(resourcesDir, "app.asar.unpacked", item.destination)
    : path.join(resourcesDir, item.destination)
}

export async function verifyBundledRuntimes(input: {
  manifest: BundledRuntimeManifest
  target: DesktopTarget
  stage: PackStage
  packageDir: string
  resourcesDir?: string
}, own: OwnChecks = {}): Promise<void> {
  const resources = selectBundledResources(input)
  const launcherTarget = input.target.platform === "darwin" ? "darwin-arm64" : "win32-x64"
  const problems: string[] = []
  const merged = new Map<string, string>()
  const shared = new Set(resources.map((item) => item.destination).filter((destination, index, all) => all.indexOf(destination) !== index))
  for (const item of resources) {
    const root = resourceRoot(item, input.stage, input.packageDir, input.resourcesDir)
    for (const required of item.requiredFiles) {
      if (isRuntimeFileExcluded(item.runtimeFiles, required))
        problems.push(`runtime-filter-required-file: ${item.id} requires ${required}, which its runtime filter excludes`)
      const file = path.join(root, required)
      if (!fs.existsSync(file)) problems.push(`${item.id}: required file missing at ${input.stage}: ${file}`)
    }
    if (input.stage === "beforePack") {
      if (!fs.existsSync(root)) problems.push(`${item.id}: build output missing: ${root}`)
      for (const subpath of item.nodeModulesSubpaths)
        if (!fs.existsSync(path.join(root, subpath))) problems.push(`${item.id}: node_modules subtree missing: ${path.join(root, subpath)}`)
      // 合并到同一目标目录的资源只许互不覆盖的叶路径,后者不能盖住前者隐藏缺项。
      if (item.placement === "extraResources" && shared.has(item.destination)) {
        for (const file of listFiles(root)) {
          if (isRuntimeFileExcluded(item.runtimeFiles, file)) continue
          const key = `${item.destination}/${file}`
          const owner = merged.get(key)
          if (owner && owner !== item.id) problems.push(`${item.id} and ${owner} both ship ${key}`)
          merged.set(key, item.id)
        }
      }
    }
  }
  if (problems.length) throw new Error(`[bundled-runtimes] ${input.stage} rejected:\n  - ${problems.join("\n  - ")}`)

  for (const item of resources) {
    const root = resourceRoot(item, input.stage, input.packageDir, input.resourcesDir)
    for (const { check } of item.checks.filter((entry) => entry.stage === input.stage)) {
      if (check === "launcher") {
        const { checkLauncherBundle } = await import("../host/shared/connector-launchers-manifest")
        await checkLauncherBundle(root, launcherTarget)
      } else if (check === "document-assets") {
        const { readDocumentAssets } = await import("../host/shared/document-resources")
        readDocumentAssets(root)
      } else if (check === "office-runtime") {
        const { checkOfficeRuntime } = await import("./program-artifacts")
        const found = checkOfficeRuntime(root, input.target.arch, input.target.platform)
        if (found.length) throw new Error(found.join("\n"))
      } else if (check === "video-runtime") {
        const { checkVideoRuntime, retainPackagedVideoInventory } = await import("./video-runtime-artifacts")
        // 包内 inventory 只列真正装进来的文件:afterPack 按同一过滤规则去掉被剔除条目再核(其余缺项仍红)。
        if (input.stage === "afterPack") {
          const dropped = await retainPackagedVideoInventory(root, (file) => isRuntimeFileExcluded(item.runtimeFiles, file))
          console.log(`[bundled-runtimes] ${item.id}: runtime filter removed ${dropped.length} inventory entries`)
        }
        await checkVideoRuntime(root, launcherTarget)
      } else if (check === "cua-runtime") {
        const { checkCuaRuntime } = await import("./cua-runtime-artifacts")
        // 第一方声明的摘要只在包内核对(构建目录旁没有声明)。mac:afterPack 时还没签名,等于未签名字节;签名在 sign 回调里封口。
        // Windows:electron-builder 拷 extraResources 时就给每个 .exe 做了 Authenticode 签名(早于 afterPack,app-builder-lib
        // winPackager createTransformerForExtraFiles),声明要到 afterSign 才封口 —— 所以 win32 的 afterPack 只核文件集合、PE 目标
        // 与零扩展,摘要留给 afterSign(finalizeCuaSignatures 之后)。
        const sealed = input.stage === "afterSign" || (input.stage === "afterPack" && input.target.platform !== "win32")
        const declaration = sealed ? path.join(input.resourcesDir!, "office-mcp", "tools.json") : undefined
        const found = checkCuaRuntime(root, launcherTarget, declaration)
        if (found.length) throw new Error(found.join("\n"))
      } else if (check === "ripgrep") {
        const { checkBundledRipgrep } = await import("./program-artifacts")
        const found = checkBundledRipgrep(input.resourcesDir!, input.target.arch)
        if (found.length) throw new Error(found.join("\n"))
      } else if (own[check]) await own[check]({ item, root, stage: input.stage, target: input.target, resourcesDir: input.resourcesDir })
      else if (check !== "required-files") throw new Error(`unknown bundled runtime check: ${check}`)
    }
  }
}
