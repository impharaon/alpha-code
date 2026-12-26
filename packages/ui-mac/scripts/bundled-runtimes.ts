// #1882 R-02:随包运行时声明(packages/ext/scripts/bundled-runtimes.manifest.ts)的 electron-builder 一侧 —— 把声明投影成它的映射
// (读真实目录补齐嵌套 node_modules 根),并补上只有 Electron 包才有的几项核对。配置装载只投影映射,不下载、不构建。
import fs from "node:fs"
import path from "node:path"
import {
  isRuntimeFileExcluded,
  runtimeFilterPatterns,
  selectBundledResources,
  type BundledRuntimeManifest,
  type DesktopTarget,
} from "../../ext/scripts/bundled-runtimes.manifest.ts"
import { verifyBundledRuntimes as verifyShared, type OwnChecks } from "../../ext/scripts/bundled-runtimes.ts"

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

/** What only the Electron package is built from. */
export const electronChecks: OwnChecks = {
  "engine-assets": async ({ resourcesDir, target }) => {
    const { assertPackagedEngineAssets } = await import("./target-arch")
    assertPackagedEngineAssets({ resourcesDir: resourcesDir!, packingArch: target.arch })
  },
  fence: async ({ root, stage }) => {
    const { PACKAGE_MANAGER_HELPER } = await import("../src/main/package-manager-helper")
    const { FENCE_ADDON_BASENAME } = await import("../../ext/scripts/build-fence-addon")
    for (const file of [FENCE_ADDON_BASENAME, PACKAGE_MANAGER_HELPER])
      if (!fs.existsSync(path.join(root, file))) throw new Error(`fence: ${file} missing at ${stage}`)
    if ((fs.statSync(path.join(root, PACKAGE_MANAGER_HELPER)).mode & 0o111) === 0)
      throw new Error(`fence: ${PACKAGE_MANAGER_HELPER} is not executable`)
  },
  "node-entry": async ({ item, root, stage }) => {
    // #1891: the bundled Node resolves nothing inside app.asar, so the unpacked entry may import Node builtins only.
    if (!fs.existsSync(root)) throw new Error(`${item.id}: missing at ${stage}: ${root}`)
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
    if (foreign.size) throw new Error(`${item.id}: imports outside Node builtins at ${stage}: ${[...foreign].join(", ")}`)
  },
}

export const verifyBundledRuntimes = (input: Parameters<typeof verifyShared>[0]) => verifyShared(input, electronChecks)
