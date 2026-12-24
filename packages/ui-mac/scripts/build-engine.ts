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
// 找它们);electron.vite.config.ts 再把它们拷到 out/main/chunks/assets。
import { copyFile, mkdir, readFile, rm } from "node:fs/promises"
import path from "node:path"
import { build } from "vite"
import { mainConfig } from "../../cli/vite.node.config"
import { nodeTarget } from "../../cli/src/node/target"
import { collectNodeAssets, hashNodeAssets } from "../../cli/script/node-assets"
import { projectDirectoryAccessSource } from "../engine/file-access-transform"
import { certificateThroughProxy, keepHostDispatcher } from "../engine/undici-dispatcher-transform"
import { transformV1MigrationSource } from "../engine/v1-migration-transform"
import { packageManagerScannerPlugin } from "./package-manager-build"
import { packageManagerShellSource } from "../engine/package-manager-shell-transform"

const uiMac = path.resolve(import.meta.dirname, "..")
export const ENGINE_OUT_DIR = path.join(uiMac, "dist-engine")
export const ENGINE_BUNDLE = "engine.mjs"
const entry = path.join(uiMac, "engine", "engine-embed.ts")
const v1Migration = path.resolve(uiMac, "..", "core", "src", "database", "v1-migration.bun.ts")
const bunSqliteShim = path.join(uiMac, "engine", "bun-sqlite-shim.ts")
const packageManagerAdapters = [
  { specifier: "@opencode/util/fs-util", original: path.resolve(uiMac, "../util/src/fs-util.ts"), adapter: path.join(uiMac, "engine/fenced-fs-util.ts") },
  { specifier: "@opencode/core/pty", original: path.resolve(uiMac, "../core/src/pty.ts"), adapter: path.join(uiMac, "engine/package-manager-pty-service.ts") },
  { specifier: "@opencode/util/cross-spawn-spawner", original: path.resolve(uiMac, "../util/src/cross-spawn-spawner.ts"), adapter: path.join(uiMac, "engine/package-manager-spawner.ts") },
  { specifier: "@opencode/util/npm-config", original: path.resolve(uiMac, "../util/src/npm-config.ts"), adapter: path.join(uiMac, "engine/package-manager-npm-config.ts") },
]

const target = nodeTarget(process.platform, process.arch)
const assets = await collectNodeAssets(target)
const version = JSON.parse(await readFile(path.resolve(uiMac, "..", "core", "package.json"), "utf8")).version as string

await rm(ENGINE_OUT_DIR, { recursive: true, force: true })
await Promise.all(
  assets.map(async (asset) => {
    const file = path.join(ENGINE_OUT_DIR, "assets", asset.key)
    await mkdir(path.dirname(file), { recursive: true })
    await copyFile(asset.source, file)
  }),
)

const config = mainConfig({
  version,
  channel: "latest",
  // I-46(INT-upstream-upgrade-readiness,owner U-21):不随包带 models.dev 目录(上游默认带 6,132 条)。空目录要显式给 ——
  // 不给或给空串,上游的 raw-text 插件就读仓库里那份完整快照(cli/vite.node.config.ts 的 rawTextPlugin)。2.6.7 起它是
  // `core/src/models-dev/bundled.ts` 的模块源码:导出原始目录文本,`"{}"` 解码为零条(对象形态是压缩目录,`{}` 解码即崩)。
  // 引擎里读它的插件 opencode.models.dev 也已由注入的移除指令关掉(codepuppy-config-injection.ts 的 UPSTREAM_ONLY_PLUGINS)。
  modelsSnapshot: 'export const bundled = "{}"\n',
  assetHash: await hashNodeAssets(assets),
  target,
})
let undiciCopies = 0
let certificateSenders = 0
config.plugins = [
  packageManagerScannerPlugin(),
  {
    name: "codepuppy:v1-migration-on-node",
    enforce: "pre" as const,
    resolveId(id: string, importer?: string) {
      if (id === "#pty") return path.join(uiMac, "engine/package-manager-pty.ts")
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
      const delegated = packageManagerShellSource(code, path.resolve(id))
      const directoryAccess = projectDirectoryAccessSource(delegated ?? code, path.resolve(id))
      if (directoryAccess !== undefined) return directoryAccess
      if (delegated !== undefined) return delegated
      if (path.resolve(id) !== v1Migration) return
      return transformV1MigrationSource(code)
    },
  },
  ...(config.plugins ?? []).filter((plugin) => !(plugin && "name" in plugin && plugin.name === "opencode:simulation-graph")),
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
  return lines.filter((line) => !CJS_SHIM.includes(line)).join("\n")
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
      banner: typeof output.banner === "string" ? engineBanner(output.banner) : output.banner,
    },
  },
}
await build(config)
if (undiciCopies === 0 || certificateSenders === 0) throw new Error("the engine no longer bundles undici for client certificates: read engine/undici-dispatcher-transform.ts again")
console.log(`built ${path.relative(uiMac, path.join(ENGINE_OUT_DIR, ENGINE_BUNDLE))} (OpenCode ${version}, node24, ${assets.length} native assets)`)
