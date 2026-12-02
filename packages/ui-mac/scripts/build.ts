#!/usr/bin/env bun
// #1882 R-04(DESIGN §4.4 补 1):公开 `bun run build` / `ship:mac` 的唯一入口。树不变量(preserve)包住
// prebuild 图执行 + 资源组装 + electron-vite build 全过程:已有开发改动原样保留,构建新增 / 改写 / 删除任何
// 受控或未忽略路径即报 build-mutated-working-tree;不恢复、不 stage、不补 ignore。
import { spawnSync } from "node:child_process"
import path from "node:path"
import { withBuildTreeInvariant } from "./build-tree-invariant.ts"
import { currentDesktopTarget } from "./desktop-resources.ts"
import { runPrebuild } from "./prebuild.ts"

const packageDir = path.resolve(import.meta.dir, "..")
const repoRoot = path.resolve(packageDir, "..", "..")

await withBuildTreeInvariant({
  repoRoot,
  operation: "build",
  policy: "preserve",
  run: async () => {
    await runPrebuild({ packageDir, target: currentDesktopTarget() })
    const result = spawnSync("bun", ["x", "electron-vite", "build"], { cwd: packageDir, stdio: "inherit", env: process.env })
    if (result.status !== 0) throw new Error(`electron-vite build failed (${result.error?.message ?? `exit ${result.status ?? result.signal}`})`)
  },
})
