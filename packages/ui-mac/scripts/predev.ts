import { $ } from "bun"

await $`bun ./scripts/copy-icons.ts ${process.env.OPENCODE_CHANNEL ?? "dev"}`

// REQ-159(`#1321`):进程围栏的原生模块(dev 下 sidecar 从 native/codepuppy-fence/build/ 加载;没有它引擎不起)。
await $`bun ../ext/scripts/build-fence-addon.ts --out native/codepuppy-fence/build/codepuppy_fence.node`
await $`bun ./scripts/build-package-manager-helper.ts`

// Bundle @codepuppy/ext to self-contained ESM so the embedded Node server can load it
// without resolving raw TS at runtime (see docs/decisions/DECISIONS.md ADR-006).
await $`cd ../ext && bun run build`

// `#1667`(#1662 L5,清点表 H2):与 prebuild 同一个 OpenCode 2 引擎包(上游 Node 构建配置 + ext 的 packages/ext/engine/engine-embed.ts)。
await $`bun ../ext/scripts/build-engine.ts --out dist-engine`

// #1229:Office 版式预览宿主页(跑在隔离 WebContentsView 里,与主渲染世界零共享)。
// 单独打包的理由见该脚本文件头;产物落 out/office-preview/,由 rail-preview-host 按固定资产表服务。
await $`bun ../ext/scripts/build-office-page.ts --out out/office-preview`

// #1882 R-04:development readiness 组装 out/generated-resources/(快速生成 DB 声明,物化已有的 launcher / 原生资源与声明;
// 缺的重资源明确缺席,不在这里编译 Office / video)。dev 主进程从这棵树读 document / launcher / Office 声明。
await $`bun ./scripts/desktop-resources.ts development`
