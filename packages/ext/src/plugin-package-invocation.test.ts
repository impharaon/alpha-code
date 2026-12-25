// DESIGN-v033-core-reliability §4.4 / R29(#1919):项目包的 agent / command 不写全局显式文件;运行时快照前进时,
// 已加载的 Location 经引擎既有的 agent.reload / command.reload 热加载,不重建 Location、不重启引擎。
import { expect, test } from "bun:test"
import { mkdtempSync, renameSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import type { Plugin } from "@opencode/plugin"
import { registerPackageInvocations } from "./plugin-package-invocation"

async function until(check: () => boolean) {
  for (let n = 0; n < 3000 && !check(); n++) await new Promise((resolve) => setTimeout(resolve, 10))
}

test("the runtime snapshot advancing hot-reloads agents and commands in this Location", async () => {
  const root = mkdtempSync(join(tmpdir(), "package-invocation-"))
  const publish = (revision: number) => {
    const staged = join(root, `.snapshot-${revision}`)
    writeFileSync(staged, JSON.stringify({ v: 1, revision, packages: [], projectTrust: [], enabledSkillDirs: [] }))
    renameSync(staged, join(root, "runtime-snapshot.json"))
  }
  publish(1)
  const reloads = { agent: 0, command: 0 }
  const noop = async () => {}
  const context = {
    location: { directory: root },
    agent: { transform: noop, reload: async () => void reloads.agent++ },
    command: { transform: noop, reload: async () => void reloads.command++ },
    session: { hook: noop },
    tool: { transform: noop, hook: noop },
  } as unknown as Plugin.Context
  const registered = await registerPackageInvocations(context, {
    root,
    projectRoot: () => root,
    policy: {} as never,
    hooks: { onPrompt: () => () => {} } as never,
    log: () => {},
  })
  try {
    await new Promise((resolve) => setTimeout(resolve, 30))
    expect(reloads).toEqual({ agent: 0, command: 0 })
    publish(2)
    await until(() => reloads.agent > 0 && reloads.command > 0)
    expect(reloads).toEqual({ agent: 1, command: 1 })
  } finally {
    await registered.dispose()
    rmSync(root, { recursive: true, force: true })
  }
})
