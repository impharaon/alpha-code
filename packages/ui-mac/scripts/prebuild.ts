#!/usr/bin/env bun
// #1882 R-02:构建步骤、依赖与顺序只在 bundled-runtimes.manifest.ts 声明;这里按目标拓扑序逐个执行,
// 每个节点一次,失败即停(其依赖者不再运行)。channel 由 copy-icons / copy-metainfo 自己从同一 env 解析。
// #1882 R-04:图执行完后按 package readiness 组装 out/generated-resources/(缺任何声明资源即失败)。
// 不再是 package.json 的 `prebuild` 生命周期钩子(那会在树不变量的保护之外自动运行):公开 build(scripts/build.ts)
// 在守卫内调用这里的执行器;独立运行本文件复用同一个执行器。
import { spawnSync } from "node:child_process"
import path from "node:path"
import { selectBundledBuilds, type DesktopTarget } from "../../ext/scripts/bundled-runtimes.manifest.ts"
import { bundledRuntimes } from "./bundled-runtimes.manifest.ts"
import { currentDesktopTarget, materializeDesktopResources } from "./desktop-resources.ts"

export async function runPrebuild(input: { packageDir: string; target: DesktopTarget }) {
  for (const node of selectBundledBuilds({ manifest: bundledRuntimes, target: input.target })) {
    const [command, ...args] = node.command
    const result = spawnSync(command, args, { cwd: path.resolve(input.packageDir, node.cwd), stdio: "inherit" })
    if (result.status !== 0)
      throw new Error(`prebuild ${node.id} failed (${result.error?.message ?? `exit ${result.status ?? result.signal}`}); its dependents were not run`)
  }
  return materializeDesktopResources({ manifest: bundledRuntimes, target: input.target, packageDir: input.packageDir, readiness: "package" })
}

if (import.meta.main) await runPrebuild({ packageDir: path.resolve(import.meta.dir, ".."), target: currentDesktopTarget() })
