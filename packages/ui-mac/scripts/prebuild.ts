#!/usr/bin/env bun
// #1882 R-02:构建步骤、依赖与顺序只在 bundled-runtimes.manifest.ts 声明;这里按目标拓扑序逐个执行,
// 每个节点一次,失败即停(其依赖者不再运行)。channel 由 copy-icons / copy-metainfo 自己从同一 env 解析。
import { spawnSync } from "node:child_process"
import path from "node:path"
import { bundledRuntimes, selectBundledBuilds, type DesktopTarget } from "./bundled-runtimes.manifest.ts"

const packageDir = path.resolve(import.meta.dir, "..")
const target: DesktopTarget = process.platform === "win32" ? { platform: "win32", arch: "x64" } : { platform: "darwin", arch: "arm64" }

for (const node of selectBundledBuilds({ manifest: bundledRuntimes, target })) {
  const [command, ...args] = node.command
  const result = spawnSync(command, args, { cwd: path.resolve(packageDir, node.cwd), stdio: "inherit" })
  if (result.status !== 0)
    throw new Error(`prebuild ${node.id} failed (${result.error?.message ?? `exit ${result.status ?? result.signal}`}); its dependents were not run`)
}
