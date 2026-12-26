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

test("two trusted projects with the same agent name invoke the active project's agent", async () => {
  const { Schema } = await import("effect")
  const { pluginText } = await import("@codepuppy/kernel")
  const { registerPackageInstructionRenderer } = await import("@opencode/plugin/codepuppy-package-runtime")
  const root = mkdtempSync(join(tmpdir(), "package-invocation-two-proj-"))
  const projA = join(root, "proj-a")
  const projB = join(root, "proj-b")
  const renderer = registerPackageInstructionRenderer(
    { directory: projB },
    async (inp) => inp.parts.map((part) => (typeof part === "string" ? part : part.boundValue)).join(""),
    async () => ({ executable: "", argv: [], env: {} }),
  )
  const invocation = {
    fork: false,
    userInvocable: true,
    implicitInvocation: true,
    allowedTools: [],
    deniedTools: [],
    arguments: [],
    argumentSyntax: "literal" as const,
    paths: [],
    preloadSkills: [],
  }
  const makeAgent = (id: string, body: string) => ({
    id,
    kind: "agent" as const,
    sourceName: "reviewer",
    sourcePath: "agents/reviewer.md",
    instruction: pluginText(body, "instruction"),
    invocation,
  })
  const snapshot = {
    v: 1,
    revision: 1,
    projectTrust: [
      { scopeKey: "proj-a", projectPath: projA, decision: "trusted" },
      { scopeKey: "proj-b", projectPath: projB, decision: "trusted" },
    ],
    enabledSkillDirs: [],
    packages: [
      {
        packageId: "local:a-reviewer",
        provider: "claude-code",
        name: "reviewer",
        scope: { scopeKey: "proj-a", projectPath: projA },
        manifestDigest: `sha256:${"a".repeat(64)}`,
        packageRoot: join(root, "pkg-a"),
        pluginData: join(root, "data"),
        hostCode: false,
        entries: [{ entry: makeAgent("agent:reviewer", "BODY_FROM_PROJECT_A"), hostName: "reviewer", enabled: true, tripped: false }],
        secrets: [],
        options: {},
        secretRefs: {},
        grants: [],
      },
      {
        packageId: "local:b-reviewer",
        provider: "claude-code",
        name: "reviewer",
        scope: { scopeKey: "proj-b", projectPath: projB },
        manifestDigest: `sha256:${"b".repeat(64)}`,
        packageRoot: join(root, "pkg-b"),
        pluginData: join(root, "data"),
        hostCode: false,
        entries: [{ entry: makeAgent("agent:reviewer", "BODY_FROM_PROJECT_B"), hostName: "reviewer", enabled: true, tripped: false }],
        secrets: [],
        options: {},
        secretRefs: {},
        grants: [],
      },
    ],
  }
  const staged = join(root, ".snapshot-1")
  writeFileSync(staged, JSON.stringify(snapshot))
  renameSync(staged, join(root, "runtime-snapshot.json"))

  let subagentTool: {
    id: string
    input: unknown
    output?: unknown
    execute: (value: unknown, frame: unknown) => Promise<unknown>
  } = {
    id: "subagent",
    input: Schema.Struct({ agent: Schema.String, prompt: Schema.String }),
    execute: async (_value, frame) => {
      const f = frame as { progress: (u: { sessionID: string }) => Promise<void> }
      await f.progress({ sessionID: "child-session" })
      return { content: "ok", output: { status: "completed" } }
    },
  }
  let contextHook: ((event: { sessionID: string; agent: string; system: Array<{ type: string; text: string }>; messages: unknown[]; model: { variant?: string }; options: Record<string, unknown> }, call: { signal: AbortSignal }) => Promise<void>) | undefined
  const noop = async () => {}
  const context = {
    location: { directory: projB },
    agent: { transform: noop, reload: noop },
    command: { transform: noop, reload: noop },
    event: { subscribe: () => ({ [Symbol.asyncIterator]: () => ({ next: () => new Promise(() => {}) }) }) },
    session: {
      hook: async (name: string, fn: unknown) => {
        if (name === "context") contextHook = fn as typeof contextHook
      },
      get: async ({ sessionID }: { sessionID: string }) => ({ id: sessionID, parentID: sessionID === "child-session" ? "parent-session" : undefined }),
      context: async () => [],
      interrupt: noop,
    },
    tool: {
      transform: async (cb: (editor: { list: () => unknown[]; update: (name: string, fn: (tool: typeof subagentTool) => void) => void }) => void) => {
        cb({
          list: () => [subagentTool],
          update: (name, fn) => {
            if (name === "subagent") fn(subagentTool)
          },
        })
      },
      hook: noop,
    },
    skill: { list: async () => ({ data: [] }) },
    permission: { assert: noop },
  } as unknown as Plugin.Context
  const registered = await registerPackageInvocations(context, {
    root,
    projectRoot: () => projB,
    policy: {
      bindPackageAgent: () => {},
      bindPackageInvocation: () => () => {},
      clearPackageInvocation: () => {},
    } as never,
    hooks: {
      onPrompt: () => () => {},
      continuesTask: () => false,
      instructionEnvironment: async () => ({}),
      activateInstruction: () => () => {},
    } as never,
    log: () => {},
  })
  try {
    await subagentTool.execute(
      { agent: "reviewer", prompt: "check" },
      { sessionID: "parent-session", agent: "build", signal: new AbortController().signal, progress: async () => {} },
    )
    const system: Array<{ type: string; text: string }> = []
    await contextHook!(
      { sessionID: "child-session", agent: "reviewer", system, messages: [], model: {}, options: {} },
      { signal: new AbortController().signal },
    )
    const combined = system.map((item) => item.text).join("\n")
    expect(combined).toContain("BODY_FROM_PROJECT_B")
    expect(combined).not.toContain("BODY_FROM_PROJECT_A")
  } finally {
    renderer.dispose()
    await registered.dispose()
    rmSync(root, { recursive: true, force: true })
  }
})
