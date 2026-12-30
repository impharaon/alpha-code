// #1882 R-02(DESIGN desktop-build-and-delivery-tiers §4.2):Electron 包随包运行时的声明 = 两种包共用的服务
// (packages/ext/scripts/bundled-runtimes.manifest.ts)+ 只有这个包才有的构建与资源。prebuild 的构建节点、electron-builder 的资源映射与
// 打包各阶段的核对都从这里派生;每个相对路径从本包(packages/ui-mac)算起。
import { join } from "node:path"
import { MAC, build, bundledServices, resource, type BundledRuntimeManifest } from "../../ext/scripts/bundled-runtimes.manifest.ts"

/** 引擎原生资源(node-pty / parcel watcher / FFI .node …),electron.vite.config.ts 拷来,整棵 asar 解包。 */
export const ENGINE_ASSETS_DIR = "out/main/chunks/assets"
/** The sidecar's sandboxed file worker (electron.vite.config.ts nodeEntrypoints); sidecar.ts finds it next to itself. */
export const EXECUTION_FILE_WORKER = "out/main/execution-file-worker.js"

const services = join("..", "ext")
/** These two are looked at with the engine's own files here (`assertMacTargetArch`, `assertPackagedEngineAssets` in target-arch.ts). */
const lookedAtElsewhere = ({ stage, check }: { stage: string; check: string }) => stage !== "beforePack" && (check === "office-runtime" || check === "ripgrep")

export const bundledRuntimes: BundledRuntimeManifest = {
  builds: [
    ...bundledServices.builds.map((node) => ({ ...node, cwd: join(services, node.cwd) })),
    build("icons", ["bun", "./scripts/copy-icons.ts"]),
    build("metainfo", ["bun", "./scripts/copy-metainfo.ts"]),
    build("db-expected", ["bun", "./scripts/gen-db-expected.ts"]),
    build("office-preview", ["bun", "../ext/scripts/build-office-page.ts", "--out", "out/office-preview"]),
    build("fence-addon", ["bun", "../ext/scripts/build-fence-addon.ts", "--out", "native/codepuppy-fence/build/codepuppy_fence.node"]),
    build("package-manager-helper", ["bun", "./scripts/build-package-manager-helper.ts"], ["fence-addon"]),
    build("ext", ["bun", "run", "build"], [], "../ext"),
    build("engine", ["bun", "../ext/scripts/build-engine.ts", "--out", "dist-engine"]),
  ],
  resources: [
    ...bundledServices.resources.map((item) => ({ ...item, source: join(services, item.source), checks: item.checks.filter((entry) => !lookedAtElsewhere(entry)) })),
    resource({
      id: "codepuppy-ext", build: ["ext"], source: "../ext/dist", destination: "codepuppy-ext",
      requiredFiles: ["server.js", "bundled-tools.json"], runtimeFiles: { exclude: ["**/*.map"] },
    }),
    // The native client makes one of what it is made of (`scripts/native-package/notices.ts`).
    resource({ id: "notice", source: "../ext/resources/NOTICE.txt", destination: "NOTICE.txt" }),
    resource({ id: "db-expected", build: ["db-expected"], source: "out/generated-inputs/db-expected-migrations.json", destination: "db-expected-migrations.json" }),
    resource({
      id: "fence", targets: [MAC], build: ["fence-addon", "package-manager-helper"],
      source: "native/codepuppy-fence/build", destination: "codepuppy-fence", checks: [{ stage: "afterPack", check: "fence" }],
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
