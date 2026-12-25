// #1882 R-02:bundled-runtimes.manifest.ts 的 Node 包装适配 —— 把声明投影成 electron-builder 的映射(读真实目录补齐嵌套
// node_modules 根),并在 beforePack / afterPack / afterSign 按 ID 分派到各资源原有的核对算法。核对实现只在 hook 里延迟导入,
// 配置装载只投影映射,不下载、不构建。
import fs from "node:fs"
import path from "node:path"
import {
  isRuntimeFileExcluded,
  runtimeFilterPatterns,
  selectBundledResources,
  type BundledResource,
  type BundledRuntimeManifest,
  type DesktopTarget,
  type PackStage,
} from "./bundled-runtimes.manifest.ts"

export type BundledResourceMapping = { from: string; to: string; filter?: readonly string[] }

const posix = (value: string) => value.split(path.sep).join("/")

/** 资源树内(不跟随软链目录)所有 `node_modules` 目录,相对 root,排序。 */
function nestedNodeModules(root: string): string[] {
  const found: string[] = []
  const walk = (directory: string) => {
    let entries: fs.Dirent[]
    try {
      entries = fs.readdirSync(directory, { withFileTypes: true })
    } catch {
      return
    }
    for (const entry of entries) {
      if (!entry.isDirectory()) continue
      const child = path.join(directory, entry.name)
      if (entry.name === "node_modules") found.push(posix(path.relative(root, child)))
      walk(child)
    }
  }
  walk(root)
  return found.sort()
}

export function bundledResourceMappings(input: {
  manifest: BundledRuntimeManifest
  target: DesktopTarget
  packageDir: string
}): { extraResources: readonly BundledResourceMapping[]; asarUnpack: readonly string[] } {
  const extraResources: BundledResourceMapping[] = []
  const asarUnpack: string[] = []
  for (const item of selectBundledResources(input)) {
    const sourceRoot = path.resolve(input.packageDir, item.source)
    const directory = fs.existsSync(sourceRoot) ? fs.statSync(sourceRoot).isDirectory() : !path.extname(item.source)
    if (item.placement === "asarUnpack") {
      asarUnpack.push(directory ? `${posix(item.source)}/**` : posix(item.source))
      continue
    }
    const map = (subpath: string): BundledResourceMapping => {
      const filter = runtimeFilterPatterns(item.runtimeFiles, subpath)
      const from = posix(path.join(item.source, subpath))
      const to = posix(path.join(item.destination, subpath))
      return { from: directory ? `${from}/` : from, to: directory ? `${to}/` : to, ...(filter ? { filter } : {}) }
    }
    extraResources.push(map(""))
    if (!directory) continue
    // 声明的子树是遍历起点:声明项即使源缺席也生成映射(存在性由 beforePack 核),真实目录里更深的 node_modules 一并补齐。
    const subpaths = new Set(item.nodeModulesSubpaths.map(posix))
    for (const declared of item.nodeModulesSubpaths)
      for (const nested of nestedNodeModules(path.join(sourceRoot, declared))) subpaths.add(`${posix(declared)}/${nested}`)
    for (const subpath of [...subpaths].sort())
      if (!isRuntimeFileExcluded(item.runtimeFiles, `${subpath}/x`)) extraResources.push(map(subpath))
  }
  return { extraResources, asarUnpack }
}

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
}): Promise<void> {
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
        const { checkLauncherBundle } = await import("../src/shared/connector-launchers-manifest")
        await checkLauncherBundle(root, launcherTarget)
      } else if (check === "document-assets") {
        const { readDocumentAssets } = await import("../../ext/host/shared/document-resources")
        readDocumentAssets(root)
      } else if (check === "office-runtime") {
        const { checkOfficeRuntime } = await import("./target-arch")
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
        const { checkCuaRuntime } = await import("./build-cua-runtime")
        // 第一方声明的摘要只在包内核对(构建目录旁没有声明)。mac:afterPack 时还没签名,等于未签名字节;签名在 sign 回调里封口。
        // Windows:electron-builder 拷 extraResources 时就给每个 .exe 做了 Authenticode 签名(早于 afterPack,app-builder-lib
        // winPackager createTransformerForExtraFiles),声明要到 afterSign 才封口 —— 所以 win32 的 afterPack 只核文件集合、PE 目标
        // 与零扩展,摘要留给 afterSign(finalizeCuaSignatures 之后)。
        const sealed = input.stage === "afterSign" || (input.stage === "afterPack" && input.target.platform !== "win32")
        const declaration = sealed ? path.join(input.resourcesDir!, "office-mcp", "tools.json") : undefined
        const found = checkCuaRuntime(root, launcherTarget, declaration)
        if (found.length) throw new Error(found.join("\n"))
      } else if (check === "engine-assets") {
        const { assertPackagedEngineAssets } = await import("./target-arch")
        assertPackagedEngineAssets({ resourcesDir: input.resourcesDir!, packingArch: input.target.arch })
      } else if (check === "fence") {
        const { PACKAGE_MANAGER_HELPER } = await import("../src/main/package-manager-helper")
        const { FENCE_ADDON_BASENAME } = await import("../../ext/scripts/build-fence-addon")
        for (const file of [FENCE_ADDON_BASENAME, PACKAGE_MANAGER_HELPER])
          if (!fs.existsSync(path.join(root, file))) throw new Error(`fence: ${file} missing at ${input.stage}`)
        if ((fs.statSync(path.join(root, PACKAGE_MANAGER_HELPER)).mode & 0o111) === 0)
          throw new Error(`fence: ${PACKAGE_MANAGER_HELPER} is not executable`)
      } else if (check === "node-entry") {
        // #1891: the bundled Node resolves nothing inside app.asar, so the unpacked entry may import Node builtins only.
        if (!fs.existsSync(root)) throw new Error(`${item.id}: missing at ${input.stage}: ${root}`)
        // Read as a program: a bundle also carries source code in strings (effect's Schema: `import * as DateTime from "effect/DateTime"`).
        const { builtinModules } = await import("node:module")
        const { default: ts } = await import("typescript")
        const foreign = new Set<string>()
        const visit = (node: import("typescript").Node): void => {
          const declared = ts.isImportDeclaration(node) || ts.isExportDeclaration(node) ? node.moduleSpecifier : undefined
          const from = declared ?? (ts.isCallExpression(node) && node.expression.kind === ts.SyntaxKind.ImportKeyword ? node.arguments[0] : undefined)
          if (from && ts.isStringLiteralLike(from) && !builtinModules.includes(from.text.replace(/^node:/, ""))) foreign.add(from.text)
          ts.forEachChild(node, visit)
        }
        visit(ts.createSourceFile(root, fs.readFileSync(root, "utf8"), ts.ScriptTarget.Latest))
        if (foreign.size) throw new Error(`${item.id}: imports outside Node builtins at ${input.stage}: ${[...foreign].join(", ")}`)
      } else if (check !== "required-files") throw new Error(`unknown bundled runtime check: ${check}`)
    }
  }
}
