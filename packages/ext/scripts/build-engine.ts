#!/usr/bin/env bun
// `#1667`(#1662 L5,清点表 H2 / H9,基线 §2.4、§2.8 第 2 条):构建嵌进 sidecar 的 OpenCode 2 引擎包。
//
// 用上游**自己的** Node 构建配置(`packages/cli/vite.node.config.ts` 的 `mainConfig`:同一套插件、`node` 解析条件、
// node 前导代码与原生资源清单),只改 L1a 实测过的那几处(`docs/verification/2026-11-09-1662-l1/build-embed.ts`):
//   · 入口换成 Code Puppy 的 `engine/engine-embed.ts`(`start()` + `Transform`,不传 lifecycle);
//   · `target: node24`(Electron 42.3.3 自带 Node 24.15;L1a 实测不带 `--experimental-ffi` 也能跑);
//   · 不压缩;去掉只对 CLI 成立的 simulation 图检查;前导代码去掉 shebang 与 CommonJS 四句(这份包被 electron-vite 再打进 out/main 的 chunk,
//     那四个名字由 main 的 banner 提供,见下方 CJS_SHIM);
//   · `#v1-migration` 指到上游的 bun 实现,外加两处 Node 薄适配(裁决书 R14):`bun:sqlite` → 基于 `node:sqlite` 的 shim,
//     `new Bun.CryptoHasher("sha256")` → `node:crypto` 的 `createHash`。上游原版 Node 构建这里是空实现,旧对话**一条都看不到**
//     而状态接口照样报 `completed`(L1a e3noop);找不到原调用或又出现别的 `Bun.` 调用时构建直接失败,不静默产出空实现。
//     同一处改写还把 v1 工具 part 的显示快照 `display` 搬进 2.x 的 `state.metadata.codepuppyDisplay`(ADR-041;
//     改写本体与理由在 engine/v1-migration-transform.ts)。
// 原生资源(node-pty、parcel watcher、fff、photon wasm …)按上游清单拷到产物旁的 `assets/`(前导代码按 `import.meta.url`
// 找它们);electron.vite.config.ts 再把它们拷到 out/main/chunks/assets。只有 macOS 的 parcel watcher 不用包里的成品:成品会在文件变化
// 恰好撞上开始或结束监听的时刻让整个引擎进程退出,由 build-parcel-watcher.ts 用同一个包的源码加我们的修补现编,编不出就不出引擎包。
// 用不到又不能随包给出去的(Claude Agent SDK、终端界面 OpenTUI)不进包,清单与理由在 engine/left-out.ts。
import { copyFile, mkdir, readFile, rm, writeFile } from "node:fs/promises"
import { createRequire } from "node:module"
import path from "node:path"
import { parseArgs } from "node:util"
import { mainConfig } from "../../cli/vite.node.config"
import { nodeTarget } from "../../cli/src/node/target"
import { collectNodeAssets, hashNodeAssets } from "../../cli/script/node-assets"
import { projectDirectoryAccessSource } from "../engine/file-access-transform"
import { notLeftOut, withoutClaudeSdk, withoutTerminal, withoutTerminalFiles } from "../engine/left-out"
import { certificateThroughProxy, keepHostDispatcher } from "../engine/undici-dispatcher-transform"
import { transformV1MigrationSource } from "../engine/v1-migration-transform"
import { BUILD_MARK, BUILDS, REPAIRED_FILES, type BuildId } from "../../../scripts/native-package/builds"
import type { RepairedFile } from "../../../scripts/native-package/sbom"
import { rustAiSdk } from "../../codepuppy-engine-native/engine/vite"
import { packageManagerScannerPlugin } from "./package-manager-build"
import { buildParcelWatcher, watcherSources } from "./build-parcel-watcher"
import { packagesOf, packedByRollup, writeComponents, type PackedPackage } from "./packed"
import { packageManagerShellSource } from "../engine/package-manager-shell-transform"

const ext = path.resolve(import.meta.dirname, "..")
// 用上游构建配置自己的那一份 Vite。
const { build } = await import(createRequire(path.resolve(ext, "../cli/package.json")).resolve("vite"))
/**
 * `--out`:产物目录,由取用的一方给(旧端的 dist-engine/,原生候选包每个构建自己的目录),互不覆盖。`--build`
 * (`scripts/native-package/builds.ts` 的构建名)只有原生候选包给:引擎包据此记下自己是哪一个构建,进程起来后问得到;
 * 谁向模型发请求也只由它定,Rust 的模块编不出来就不打包,不拿 TypeScript 顶替。
 */
const { values } = parseArgs({ options: { out: { type: "string" }, build: { type: "string" } } })
if (!values.out) throw new Error("--out names the folder to build into")
if (values.build !== undefined && !Object.hasOwn(BUILDS, values.build)) throw new Error(`--build is one of ${Object.keys(BUILDS).join(", ")}`)
const buildId = values.build as BuildId | undefined
export const ENGINE_OUT_DIR = path.resolve(values.out)
export const ENGINE_BUNDLE = "engine.mjs"
const entry = path.join(ext, "engine", "engine-embed.ts")
const v1Migration = path.resolve(ext, "..", "core", "src", "database", "v1-migration.bun.ts")
const bunSqliteShim = path.join(ext, "engine", "bun-sqlite-shim.ts")
const packageManagerAdapters = [
  { specifier: "@opencode/util/fs-util", original: path.resolve(ext, "../util/src/fs-util.ts"), adapter: path.join(ext, "engine/fenced-fs-util.ts") },
  { specifier: "@opencode/core/pty", original: path.resolve(ext, "../core/src/pty.ts"), adapter: path.join(ext, "engine/package-manager-pty-service.ts") },
  { specifier: "@opencode/util/cross-spawn-spawner", original: path.resolve(ext, "../util/src/cross-spawn-spawner.ts"), adapter: path.join(ext, "engine/package-manager-spawner.ts") },
  { specifier: "@opencode/util/npm-config", original: path.resolve(ext, "../util/src/npm-config.ts"), adapter: path.join(ext, "engine/package-manager-npm-config.ts") },
]

const target = nodeTarget(process.platform, process.arch)
const assets = withoutTerminal(await collectNodeAssets(target))
const version = JSON.parse(await readFile(path.resolve(ext, "..", "core", "package.json"), "utf8")).version as string

await rm(ENGINE_OUT_DIR, { recursive: true, force: true })
const placed = assets.map((asset) => ({ key: asset.key, source: path.join(ENGINE_OUT_DIR, "assets", asset.key) }))
const repaired: RepairedFile[] = []
await Promise.all(
  assets.map(async (asset, at) => {
    const file = placed[at]!.source
    await mkdir(path.dirname(file), { recursive: true })
    if (target.platform !== "darwin" || asset.key !== target.parcelWatcherAsset) return copyFile(asset.source, file)
    repaired.push({ path: `assets/${asset.key}`, ...(await buildParcelWatcher(file)) })
  }),
)
await writeFile(path.join(ENGINE_OUT_DIR, REPAIRED_FILES), `${JSON.stringify(repaired, null, 2)}\n`)

const config = mainConfig({
  version,
  channel: "latest",
  // I-46(INT-upstream-upgrade-readiness,owner U-21):不随包带 models.dev 目录(上游默认带 6,132 条)。空目录要显式给 ——
  // 不给或给空串,上游的 raw-text 插件就读仓库里那份完整快照(cli/vite.node.config.ts 的 rawTextPlugin)。2.6.7 起它是
  // `core/src/models-dev/bundled.ts` 的模块源码:导出原始目录文本,`"{}"` 解码为零条(对象形态是压缩目录,`{}` 解码即崩)。
  // 引擎里读它的插件 opencode.models.dev 也已由注入的移除指令关掉(codepuppy-config-injection.ts 的 UPSTREAM_ONLY_PLUGINS)。
  modelsSnapshot: 'export const bundled = "{}"\n',
  assetHash: await hashNodeAssets(placed),
  target,
})
let undiciCopies = 0
let certificateSenders = 0
/** The packages in the engine and in the native files beside it. */
const packed: PackedPackage[] = packagesOf(assets.flatMap((asset) => (target.platform === "darwin" && asset.key === target.parcelWatcherAsset ? watcherSources() : [asset.source])))
config.plugins = [
  // Its package has no Vite of its own, so what its resolver gives back is typed as unknown there.
  ...(buildId && BUILDS[buildId] === "rust" ? [rustAiSdk() as NonNullable<typeof config.plugins>[number]] : []),
  packageManagerScannerPlugin(),
  {
    name: "codepuppy:v1-migration-on-node",
    enforce: "pre" as const,
    resolveId(id: string, importer?: string) {
      if (id === "#pty") return path.join(ext, "engine/package-manager-pty.ts")
      for (const entry of packageManagerAdapters) {
        if (importer && [entry.original, entry.adapter].includes(path.resolve(importer))) continue
        const relative = importer && id.startsWith(".") ? path.resolve(path.dirname(importer), id).replace(/\.(?:js|ts)$/, "") : undefined
        if (id === entry.specifier || relative === entry.original.slice(0, -3)) return entry.adapter
      }
      if (id === "#v1-migration") return v1Migration
      if (id === "bun:sqlite") return bunSqliteShim
    },
    transform(code: string, id: string) {
      const undici = keepHostDispatcher(code, id)
      if (undici !== undefined) {
        undiciCopies++
        return undici
      }
      const certificate = certificateThroughProxy(code, id)
      if (certificate !== undefined) {
        certificateSenders++
        return certificate
      }
      const alone = withoutClaudeSdk(code, id)
      if (alone !== undefined) return alone
      const delegated = packageManagerShellSource(code, path.resolve(id))
      const directoryAccess = projectDirectoryAccessSource(delegated ?? code, path.resolve(id))
      if (directoryAccess !== undefined) return directoryAccess
      if (delegated !== undefined) return delegated
      if (path.resolve(id) !== v1Migration) return
      return transformV1MigrationSource(code)
    },
  },
  ...(config.plugins ?? []).filter((plugin) => !(plugin && "name" in plugin && plugin.name === "opencode:simulation-graph")),
  {
    name: "codepuppy:components",
    generateBundle(_, chunks) {
      packed.push(...packedByRollup(Object.values(chunks).filter((chunk) => chunk.type === "chunk")))
    },
  },
]
// `#1662`:上游 banner 里的 CommonJS 前导代码(下面四句)不留在引擎包里。这份包被 electron-vite 再打成 out/main 的一个 chunk,
// electron.vite.config.ts 的 main banner 给每个 chunk 声明同样四个名字,两份并存 ⇒ main 构建报 `"__cjs_mod__" has already been
// declared`。引擎包里对这四个名字的引用(上游 banner 的 `__cjs_mod__.registerHooks`、打包进来的 CommonJS 依赖)由那份 banner 绑定,
// 所以 dist-engine/engine.mjs 不单独装载(net-failure-real-stack.test.ts 装的是 main 构建出的 chunk)。缺一句或多一句即构建失败。
const CJS_SHIM = [
  `import __cjs_mod__ from "node:module"`,
  `const __filename = import.meta.filename`,
  `const __dirname = import.meta.dirname`,
  `const require = __cjs_mod__.createRequire(import.meta.url)`,
]
function engineBanner(banner: string) {
  const lines = banner.replace(/^#!.*\n/, "").split("\n")
  for (const statement of CJS_SHIM) {
    const count = lines.filter((line) => line === statement).length
    if (count !== 1) throw new Error(`upstream node banner: expected exactly one line \`${statement}\`, found ${count}`)
  }
  return [...lines.filter((line) => !CJS_SHIM.includes(line)), ...(buildId ? [buildMark(buildId)] : [])].join("\n")
}
function buildMark(build: BuildId) {
  const mark = JSON.stringify({ buildId: build, sdkMode: BUILDS[build], engine: version })
  return `globalThis[Symbol.for(${JSON.stringify(BUILD_MARK)})] = Object.freeze({ ...${mark}, module: import.meta.url })`
}
const output = config.build?.rollupOptions?.output as { banner?: string } & Record<string, unknown>
config.build = {
  ...config.build,
  ssr: entry,
  outDir: ENGINE_OUT_DIR,
  emptyOutDir: false,
  target: "node24",
  minify: false,
  rollupOptions: {
    ...config.build?.rollupOptions,
    output: {
      ...output,
      entryFileNames: ENGINE_BUNDLE,
      banner: typeof output.banner === "string" ? engineBanner(withoutTerminalFiles(output.banner)) : output.banner,
    },
  },
}
await build(config)
const brought = notLeftOut(packed)
if (brought.length > 0) throw new Error(`the engine brings along what it is not to (engine/left-out.ts): ${brought.join(", ")}`)
writeComponents(ENGINE_OUT_DIR, packed)
if (undiciCopies === 0 || certificateSenders === 0) throw new Error("the engine no longer bundles undici for client certificates: read engine/undici-dispatcher-transform.ts again")
console.log(`built ${path.relative(process.cwd(), path.join(ENGINE_OUT_DIR, ENGINE_BUNDLE))} (OpenCode ${version}, node24, ${assets.length} native assets)`)
