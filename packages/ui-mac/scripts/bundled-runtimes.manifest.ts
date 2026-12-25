// #1882 R-02(DESIGN desktop-build-and-delivery-tiers §4.2):随包运行时的唯一声明 —— prebuild 的构建节点、
// electron-builder 的资源映射与打包各阶段的核对都从这里派生。纯数据 + 纯路径投影:只导入 Node 内建与纯声明叶
// (不导入 core / util 运行链 / src/main / builder / Electron / Bun),`node` 可直接装载。执行与核对实现在
// scripts/bundled-runtimes.ts 按 ID 分派;本文件不带可执行闭包。
import { join } from "node:path"
import { CONNECTOR_LAUNCHER_BUILD_DIR } from "../src/shared/connector-launchers-manifest.ts"
import { DOCUMENT_ASSET_BUILD_DIR, OFFICE_RUNTIME_BUILD_DIR } from "../../ext/host/shared/document-build-paths.ts"
import { CUA_DRIVER_RESOURCE_DIR, CUA_MCP_RESOURCE_DIR, CUA_MCP_SERVER_FILE, CUA_MCP_TOOLS_FILE, cuaDriverRuntimeFiles } from "../../ext/host/shared/computer-use-service.ts"
import type { DesktopTarget } from "../src/shared/desktop-target.ts"

/** 本期出包的两个目标(§4.1),定义在纯类型叶 src/shared/desktop-target.ts;构建契约与资源解析都向下 type import 它。 */
export type { DesktopTarget }
export type DesktopTargetKey = `${DesktopTarget["platform"]}-${DesktopTarget["arch"]}`
export type PackStage = "beforePack" | "afterPack" | "afterSign"
export type RuntimeCheck =
  | "launcher"
  | "document-assets"
  | "office-runtime"
  | "video-runtime"
  | "cua-runtime"
  | "engine-assets"
  | "ripgrep"
  | "fence"
  | "node-entry"
  | "required-files"

export interface BundledBuild {
  id: string
  targets: readonly DesktopTargetKey[]
  dependsOn: readonly string[]
  /** 无 shell 拼接;cwd 相对 packageDir。 */
  command: readonly [string, ...string[]]
  cwd: string
}
export interface RuntimeFileFilter {
  /** 相对资源根的 POSIX glob;include 固定 `**\/*`。 */
  exclude: readonly string[]
}
export interface BundledResource {
  id: string
  tier: "L1" | "L3"
  targets: readonly DesktopTargetKey[]
  build: readonly string[]
  /** 相对 packageDir,已按 target 派生。 */
  source: string
  destination: string
  placement: "extraResources" | "asarUnpack"
  /** 相对 source,各自生成独立映射(electron-builder 默认丢 node_modules)。 */
  nodeModulesSubpaths: readonly string[]
  /** 相对 source / destination。 */
  requiredFiles: readonly string[]
  runtimeFiles: RuntimeFileFilter
  checks: readonly { stage: PackStage; check: RuntimeCheck }[]
}
export interface BundledRuntimeManifest {
  builds: readonly BundledBuild[]
  resources: readonly BundledResource[]
}

export const RIPGREP_BUILD_DIR = join("native", "ripgrep", "build")
export const VIDEO_RUNTIME_BUILD_DIR = join("native", "video-runtime", "build")
/** DESIGN-computer-use §6:随包桌面操控原生运行时(cua-driver + 两份许可),按目标分子目录。 */
export const CUA_DRIVER_BUILD_DIR = join("native", "cua-driver", "build")
/** 引擎原生资源(node-pty / parcel watcher / FFI .node …),electron.vite.config.ts 拷来,整棵 asar 解包。 */
export const ENGINE_ASSETS_DIR = "out/main/chunks/assets"
/** The sidecar's sandboxed file worker (electron.vite.config.ts nodeEntrypoints); sidecar.ts finds it next to itself. */
export const EXECUTION_FILE_WORKER = "out/main/execution-file-worker.js"

export function desktopTargetKey(target: DesktopTarget): DesktopTargetKey {
  return `${target.platform}-${target.arch}` as DesktopTargetKey
}

const MAC: DesktopTargetKey = "darwin-arm64"
const WIN: DesktopTargetKey = "win32-x64"
const BOTH = [MAC, WIN] as const
const none: RuntimeFileFilter = { exclude: [] }

/** 签名前瘦身(§4.2 补 4-②,R1 Major 3):只给 office-runtime 与 video-mcp。Office 生产者预编译的 `__pycache__/*.pyc`
 *  与 `.py` 不在规则内 —— 保留(运行命令已带 `-B`,不注入 PYTHONDONTWRITEBYTECODE);测试树里的 pyc 随整树去掉。 */
export const runtimeOnlyFiles = {
  exclude: [
    "**/test/**", "**/tests/**", "**/__tests__/**",
    "**/*.ts", "**/*.d.ts", "**/*.map",
    "**/*.c", "**/*.cc", "**/*.cpp", "**/*.cxx",
    "**/*.h", "**/*.hh", "**/*.hpp", "**/*.hxx",
  ],
} satisfies RuntimeFileFilter

const build = (id: string, command: readonly [string, ...string[]], dependsOn: readonly string[] = [], cwd = "."): BundledBuild => ({
  id, targets: BOTH, dependsOn, command, cwd,
})

const resource = (
  value: Pick<BundledResource, "id" | "source" | "destination"> & Partial<Omit<BundledResource, "id" | "source" | "destination">>,
): BundledResource => ({
  tier: "L1", targets: BOTH, build: [], placement: "extraResources", nodeModulesSubpaths: [], requiredFiles: [],
  runtimeFiles: none, checks: [], ...value,
})

const launcherDir = (key: DesktopTargetKey) => key === MAC ? "mac-arm64" : "win-x64"

export const bundledRuntimes: BundledRuntimeManifest = {
  builds: [
    build("pinned-files", ["bun", "./scripts/check-pinned-files.ts"]),
    build("connector-launchers", ["bun", "./scripts/build-connector-launchers.ts"]),
    build("video-runtime", ["bun", "./scripts/build-video-runtime.ts"]),
    build("video-mcp", ["bun", "./scripts/build-video-mcp.ts"]),
    build("cua-runtime", ["bun", "./scripts/build-cua-runtime.ts"]),
    build("cua-mcp", ["bun", "./scripts/build-cua-mcp.ts"], ["cua-runtime"]),
    build("icons", ["bun", "./scripts/copy-icons.ts"]),
    build("metainfo", ["bun", "./scripts/copy-metainfo.ts"]),
    build("db-expected", ["bun", "./scripts/gen-db-expected.ts"]),
    build("office-preview", ["bun", "../ext/scripts/build-office-page.ts", "--out", "out/office-preview"]),
    build("fence-addon", ["bun", "../ext/scripts/build-fence-addon.ts", "--out", "native/codepuppy-fence/build/codepuppy_fence.node"]),
    build("package-manager-helper", ["bun", "./scripts/build-package-manager-helper.ts"], ["fence-addon"]),
    build("office-runtime", ["bun", "./scripts/build-office-runtime.ts"]),
    build("document-assets", ["bun", "./scripts/build-document-assets.ts"], ["office-runtime"]),
    build("office-mcp-tools", ["bun", "./scripts/gen-office-mcp-tools.ts"], ["office-runtime", "video-mcp", "video-runtime", "cua-runtime", "cua-mcp"]),
    build("ripgrep", ["bun", "./scripts/build-ripgrep.ts"]),
    build("ext", ["bun", "run", "build"], [], "../ext"),
    build("engine", ["bun", "../ext/scripts/build-engine.ts", "--out", "dist-engine"]),
  ],
  resources: [
    ...BOTH.map((key) => resource({
      id: `connector-launchers-${key}`, targets: [key], build: ["connector-launchers"],
      source: join(CONNECTOR_LAUNCHER_BUILD_DIR, launcherDir(key)), destination: "connector-launchers",
      nodeModulesSubpaths: [key === MAC ? "node/lib/node_modules/npm" : "node/node_modules/npm"],
      checks: [{ stage: "beforePack", check: "launcher" }, { stage: "afterPack", check: "launcher" }, { stage: "afterSign", check: "launcher" }],
    })),
    resource({
      id: "document-assets", build: ["document-assets"], source: DOCUMENT_ASSET_BUILD_DIR, destination: "document-assets",
      nodeModulesSubpaths: ["node_modules"], requiredFiles: ["assets.json"],
      checks: [{ stage: "beforePack", check: "document-assets" }, { stage: "afterPack", check: "document-assets" }],
    }),
    resource({
      id: "office-runtime-darwin-arm64", targets: [MAC], build: ["office-runtime"],
      source: join(OFFICE_RUNTIME_BUILD_DIR, "arm64"), destination: "office-runtime",
      requiredFiles: ["bin/python3"], runtimeFiles: runtimeOnlyFiles,
    }),
    resource({
      id: "office-runtime-win32-x64", targets: [WIN], build: ["office-runtime"],
      source: join(OFFICE_RUNTIME_BUILD_DIR, "win32-x64"), destination: "office-runtime",
      requiredFiles: ["python.exe"], runtimeFiles: runtimeOnlyFiles,
      checks: [{ stage: "beforePack", check: "office-runtime" }],
    }),
    resource({
      id: "video-mcp", build: ["video-mcp"], source: "dist-video", destination: "video-mcp",
      requiredFiles: ["server.js", "speech-worker.js"], runtimeFiles: runtimeOnlyFiles,
    }),
    ...BOTH.map((key) => resource({
      id: `video-runtime-${key}`, targets: [key], build: ["video-runtime"],
      source: join(VIDEO_RUNTIME_BUILD_DIR, launcherDir(key)), destination: "video-mcp",
      nodeModulesSubpaths: ["node_modules"], requiredFiles: ["runtime.json"], runtimeFiles: runtimeOnlyFiles,
      checks: [{ stage: "beforePack", check: "video-runtime" }, { stage: "afterPack", check: "video-runtime" }, { stage: "afterSign", check: "video-runtime" }],
    })),
    resource({
      id: "cua-mcp", build: ["cua-mcp"], source: "dist-cua-mcp", destination: CUA_MCP_RESOURCE_DIR,
      requiredFiles: [CUA_MCP_SERVER_FILE, CUA_MCP_TOOLS_FILE],
    }),
    ...BOTH.map((key) => resource({
      id: `cua-driver-${key}`, targets: [key], build: ["cua-runtime"],
      source: join(CUA_DRIVER_BUILD_DIR, launcherDir(key)), destination: CUA_DRIVER_RESOURCE_DIR,
      requiredFiles: cuaDriverRuntimeFiles(key === MAC ? "darwin" : "win32"),
      checks: [{ stage: "beforePack", check: "cua-runtime" }, { stage: "afterPack", check: "cua-runtime" }, { stage: "afterSign", check: "cua-runtime" }],
    })),
    resource({ id: "pinned-files", source: "resources/pinned-files.json", destination: "pinned-files.json" }),
    resource({ id: "office-mcp", source: "resources/office-mcp", destination: "office-mcp", requiredFiles: ["server.py"] }),
    // #1882 R-04:声明是生成物,只存在于忽略输出;进包位置不变(office-mcp/tools.json)。
    resource({
      id: "office-mcp-tools", build: ["office-mcp-tools"], source: "out/generated-inputs/office-mcp/tools.json",
      destination: "office-mcp/tools.json",
    }),
    resource({ id: "document-runtime", source: "resources/document-runtime", destination: "document-runtime" }),
    resource({ id: "notice", source: "resources/NOTICE.txt", destination: "NOTICE.txt" }),
    resource({ id: "catalog-v2", source: "resources/catalog-v2", destination: "catalog-v2" }),
    resource({
      id: "codepuppy-ext", build: ["ext"], source: "../ext/dist", destination: "codepuppy-ext",
      requiredFiles: ["server.js", "bundled-tools.json"], runtimeFiles: { exclude: ["**/*.map"] },
    }),
    resource({ id: "db-expected", build: ["db-expected"], source: "out/generated-inputs/db-expected-migrations.json", destination: "db-expected-migrations.json" }),
    resource({
      id: "fence", targets: [MAC], build: ["fence-addon", "package-manager-helper"],
      source: "native/codepuppy-fence/build", destination: "codepuppy-fence", checks: [{ stage: "afterPack", check: "fence" }],
    }),
    resource({
      // ripgrep/rg presence, exec bit and slice stay with checkBundledRipgrep (engine-assets check).
      id: "ripgrep", targets: [MAC], build: ["ripgrep"], source: join(RIPGREP_BUILD_DIR, "arm64"), destination: "ripgrep",
    }),
    resource({
      id: "engine-assets", targets: [MAC], build: ["engine"], source: ENGINE_ASSETS_DIR, destination: ENGINE_ASSETS_DIR,
      placement: "asarUnpack", checks: [{ stage: "afterPack", check: "engine-assets" }],
    }),
    resource({
      // #1891: the fence's file worker runs on the bundled Node launcher, which cannot read app.asar: one self-contained file, unpacked.
      id: "execution-file-worker", targets: [MAC], source: EXECUTION_FILE_WORKER, destination: EXECUTION_FILE_WORKER,
      placement: "asarUnpack", checks: [{ stage: "afterPack", check: "node-entry" }],
    }),
  ],
}

/** 过滤 target 后拒绝缺失依赖 / 重复 ID / 环;稳定拓扑序(同层按声明先后),每个节点一次。 */
export function selectBundledBuilds(input: { manifest: BundledRuntimeManifest; target: DesktopTarget }): readonly BundledBuild[] {
  const key = desktopTargetKey(input.target)
  const selected = input.manifest.builds.filter((node) => node.targets.includes(key))
  const byId = new Map<string, BundledBuild>()
  for (const node of selected) {
    if (byId.has(node.id)) throw new Error(`bundled build duplicate id: ${node.id}`)
    byId.set(node.id, node)
  }
  for (const node of selected)
    for (const dep of node.dependsOn)
      if (!byId.has(dep)) throw new Error(`bundled build ${node.id} depends on missing ${dep} for ${key}`)
  const order: BundledBuild[] = []
  const done = new Set<string>()
  while (order.length < selected.length) {
    const next = selected.find((node) => !done.has(node.id) && node.dependsOn.every((dep) => done.has(dep)))
    if (!next) {
      const left = selected.filter((node) => !done.has(node.id)).map((node) => node.id)
      throw new Error(`bundled build cycle: ${left.join(", ")}`)
    }
    done.add(next.id)
    order.push(next)
  }
  return order
}

export function selectBundledResources(input: { manifest: BundledRuntimeManifest; target: DesktopTarget }): readonly BundledResource[] {
  const key = desktopTargetKey(input.target)
  const resources = input.manifest.resources.filter((item) => item.targets.includes(key))
  const ids = new Set<string>()
  for (const item of resources) {
    if (ids.has(item.id)) throw new Error(`bundled resource duplicate id: ${item.id}`)
    ids.add(item.id)
    for (const value of [item.source, item.destination, ...item.nodeModulesSubpaths, ...item.requiredFiles])
      if (value.startsWith("/") || /^[A-Za-z]:/.test(value)) throw new Error(`bundled resource ${item.id} path must be relative: ${value}`)
    for (const value of [item.destination, ...item.nodeModulesSubpaths, ...item.requiredFiles])
      if (value.split(/[\\/]/).includes("..")) throw new Error(`bundled resource ${item.id} path escapes its root: ${value}`)
  }
  return resources
}

const globCache = new Map<string, RegExp>()
function globRegExp(pattern: string): RegExp {
  let cached = globCache.get(pattern)
  if (cached) return cached
  let source = ""
  for (let index = 0; index < pattern.length; index++) {
    const char = pattern[index]!
    if (pattern.startsWith("**/", index)) { source += "(?:.*/)?"; index += 2 }
    else if (pattern.startsWith("**", index)) { source += ".*"; index += 1 }
    else if (char === "*") source += "[^/]*"
    else if (char === "?") source += "[^/]"
    else source += char.replace(/[.+^${}()|[\]\\]/g, "\\$&")
  }
  cached = new RegExp(`^${source}$`)
  globCache.set(pattern, cached)
  return cached
}

/** 相对资源根的 POSIX 路径是否被该资源的运行时过滤剔除。 */
export function isRuntimeFileExcluded(filter: RuntimeFileFilter, relative: string): boolean {
  const normalized = relative.split("\\").join("/")
  return filter.exclude.some((pattern) => globRegExp(pattern).test(normalized))
}

/** 资源根的过滤规则 → 映射在 `subpath`(相对资源根)处的 electron-builder filter;子映射不能把父层已剔除的字节装回。 */
export function runtimeFilterPatterns(filter: RuntimeFileFilter, subpath = ""): readonly string[] | undefined {
  const prefix = subpath ? `${subpath.split("\\").join("/").replace(/\/$/, "")}/` : ""
  const excludes = filter.exclude.flatMap((pattern) => {
    if (!prefix || pattern.startsWith("**/")) return [pattern]
    return pattern.startsWith(prefix) ? [pattern.slice(prefix.length)] : []
  })
  return excludes.length ? ["**/*", ...excludes.map((pattern) => `!${pattern}`)] : undefined
}
