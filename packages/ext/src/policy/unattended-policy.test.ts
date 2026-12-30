import { createCapabilityPolicyStore, capabilityRulesFile } from "../../host/main/capability-policy-store"
import { tryCodePuppyBootstrap } from "../../../util/src/codepuppy-bootstrap"
// #1699:真实权限服务、Promise 适配器与执行链;逻辑时钟不前进,Asked 事件与结局竞争。
import { canonicalJsonDigest } from "./store"
import { expect } from "bun:test"
import { mkdirSync, mkdtempSync, realpathSync, renameSync, rmSync, symlinkSync, writeFileSync } from "node:fs"
import os from "node:os"
import path from "node:path"
import type { Context } from "@opencode/plugin/promise/plugin"
import {
  UNATTENDED_DENIAL_KEY,
  type UnattendedProfile,
} from "../../../schema/src/codepuppy-unattended"
import { buildUnattendedLive } from "../../host/main/codepuppy-sidecar-messages"
import { policyWorkspace, registerPolicy } from "./index"
import { createUnattendedState } from "./unattended"
import { createToolPolicyStore, defaultPolicyBaseDir, mcpBindingEvidence } from "./resolver"
import * as sourceGate from "./gate"
import { separatelyBundledExtPolicy } from "../engine-runtime.harness"
import { toSessionError } from "../../../core/src/session/to-session-error"
import {
  Bus,
  E,
  isolate,
  it,
  Location,
  PermissionPolicy,
  Permission,
  Plugin,
  PluginHooks,
  promisePlugin,
  publishPolicyAccount,
  ROOT,
  seedProject,
  Session,
  Tool,
  mcpToolMark,
} from "./policy-host.cases"

const { Effect, Exit, Cause, Deferred, Fiber } = E
isolate()
const allow = { action: "*", resource: "*", effect: "allow" as const }

const setup = (
  selected: UnattendedProfile | undefined,
  options: {
    ask?: boolean
    disabled?: boolean
    changed?: boolean
    agentAsk?: boolean
    agentRawAsk?: boolean
    laterAsk?: boolean
    fixedDeny?: boolean
  } = {},
) =>
  Effect.gen(function* () {
    const location = yield* Location.Service
    const plugins = yield* Plugin.Service
    const state = createUnattendedState()
    const account = publishPolicyAccount("unattended")
    const agent = "build"
    const counts = { writes: 0 }
    yield* plugins.activate([
      promisePlugin("unattended-config", async (ctx: Context) => {
        await ctx.agent.transform((editor) => {
          for (const name of ["build", "codepuppy-ask"])
            editor.update(name, (draft) =>
              draft.permissions.push(
                allow,
                // A ruleset-axis ask on the tool's identity. Written by the agent's rules, not the session row: since I-13 L2
                // only a session row's deny entries take part (packages/ext/src/policy/session-row-rules.test.ts).
                ...(options.agentAsk ? [{ action: "mcp:unattended:write", resource: "*", effect: "ask" as const }] : []),
                // An ask on the raw permission action (not the identity), so the engine's first verdict is ask while the
                // ruleset axis does not ask; also on the agent's rules since I-13 L2.
                ...(options.agentRawAsk ? [{ action: "unattended_write", resource: "*", effect: "ask" as const }] : []),
              ),
            )
        })
        await ctx.mcp.transform((editor) => editor.set("unattended", { type: "remote", url: "http://127.0.0.1:1/mcp" }))
      }),
      promisePlugin("unattended-policy", async (ctx: Context) => {
        const policy = await registerPolicy(ctx, state, async () => undefined)
        await policy.seal()
      }),
      promisePlugin("unattended-mcp", async (ctx: Context) => {
        await ctx.tool.transform((editor) => {
          for (const name of ["write", "code_write"])
            editor.add({
              name,
              description: "真实副作用计数",
              input: { type: "object", properties: {} },
              options: { namespace: "unattended", codemode: name === "code_write" },
              ...mcpToolMark("unattended", name),
              execute: async () => {
                counts.writes++
                return { content: "written" }
              },
            })
        })
        if (options.laterAsk)
          await ctx.permission.hook("evaluate", (event) => {
            if (event.action === "later-ask") event.effect = "ask"
          })
      }),
    ])
    yield* plugins.awaitActivation
    yield* seedProject
    const sessions = yield* Session.Service
    const session = yield* sessions.create({
      location: { directory: location.directory },
      agent,
      ...(options.fixedDeny
        ? {
            permissions: ["read", "subagent", "external_directory"].map((action) => ({
              action,
              resource: "*",
              effect: "deny",
            })),
          }
        : {}),
    } as never)
    const store = createToolPolicyStore({
      baseDir: defaultPolicyBaseDir(path.join(ROOT, "data", "opencode")),
      account: () => account,
      workspace: () => policyWorkspace(location as never),
    })
    if (selected !== undefined)
      state.install(
        buildUnattendedLive({
          seq: 1,
          nonce: "host-nonce",
          sessions: [{ sessionID: session.id, promptID: "msg_owned", ...(selected === "none" ? {} : { agent }) }],
        }),
      )
    const hooks = yield* PluginHooks.Service
    yield* hooks.trigger("session", "prompt", {
      sessionID: session.id,
      messageID: "msg_owned",
      prompt: { text: "go" },
      delivery: "queue",
    } as never)
    const asked = yield* Deferred.make()
    const bus = yield* Bus.Service
    const unsubscribe = yield* bus.listen((event: { type: string }) =>
      event.type === "permission.asked" ? Deferred.succeed(asked, "asked").pipe(Effect.asVoid) : Effect.void,
    )
    yield* Effect.addFinalizer(() => unsubscribe)
    const registry = yield* Tool.Service
    const snapshot = yield* registry.snapshot(PermissionPolicy.fromRules([allow]))
    // 先拿到真实工具清单再改策略,覆盖已选出工具随后被停用的竞态。
    if (options.ask || options.disabled || options.changed)
      yield* Effect.promise(() =>
        store.setRecord({
          selector: { level: "service", source: "mcp", origin: "unattended" },
          state: options.disabled ? "disabled" : options.changed ? "enabled" : "ask",
          ...(options.changed
            ? {
                bindingDigest: canonicalJsonDigest(
                  mcpBindingEvidence("unattended", { type: "remote", url: "http://127.0.0.1:2/mcp" }),
                ),
              }
            : {}),
        }),
      )
    const execute = (name = "unattended_write", input: unknown = {}) =>
      snapshot
        .execute({
          sessionID: session.id,
          agent,
          messageID: "msg_owned",
          call: { type: "tool-call", id: `call_${crypto.randomUUID()}`, name, input },
        })
        .pipe(Effect.exit)
    const immediate = (operation = execute()) => Effect.raceFirst(operation, Deferred.await(asked))
    return { session, agent, counts, execute, immediate, store, snapshot, state, asked, account }
  })

for (const ask of [false, true])
  it.effect(`自动档${ask ? "每次询问立即拒绝" : "普通允许照常执行"},零 Asked`, () =>
    Effect.gen(function* () {
      const host = yield* setup("standard", { ask })
      const result = yield* host.immediate()
      expect(result).not.toBe("asked")
      expect(Exit.isSuccess(result)).toBe(!ask)
      expect(host.counts.writes).toBe(ask ? 0 : 1)
      const permission = yield* Permission.Service
      expect(yield* permission.list()).toEqual([])
    }),
  )

for (const item of [
  { profile: "standard" as const, options: { disabled: true }, reason: "needs-confirmation" },
  { profile: "standard" as const, options: { changed: true }, reason: "needs-confirmation" },
  { profile: "none" as const, options: { ask: true }, reason: "refused" },
])
  it.effect(`${item.profile} ${JSON.stringify(item.options)} 立即具名拒绝,没有计时器推进或副作用`, () =>
    Effect.gen(function* () {
      const host = yield* setup(item.profile, item.options)
      const result = yield* host.immediate()
      expect(result).not.toBe("asked")
      expect(Exit.isFailure(result)).toBe(true)
      const failure = Cause.squash(result.cause) as InstanceType<typeof Tool.Error>
      expect(failure.metadata?.[UNATTENDED_DENIAL_KEY]).toMatchObject({
        version: 1,
        reason: item.reason,
        tool: "write",
      })
      expect(host.counts.writes).toBe(0)
    }),
  )

it.effect("none 档初值 allow 被后续钩子改 ask 仍立即拒绝,无工具调用的断言同样不等人", () =>
  Effect.gen(function* () {
    const host = yield* setup("none", { laterAsk: true })
    const permission = yield* Permission.Service
    const result = yield* host.immediate(
      permission
        .assert({ sessionID: host.session.id, action: "later-ask", resources: ["*"], save: [], metadata: {} })
        .pipe(Effect.exit),
    )
    expect(result).not.toBe("asked")
    expect(Exit.isFailure(result)).toBe(true)
    expect(yield* permission.list()).toEqual([])
  }),
)

it.effect("Code Mode 子调用的第一条拒绝补在外层成功终态上", () =>
  Effect.gen(function* () {
    const host = yield* setup("standard", { ask: true })
    const result = yield* host.immediate(
      host.execute("execute", { code: "return await tools.unattended.code_write({})" }),
    )
    expect(result).not.toBe("asked")
    expect(Exit.isSuccess(result)).toBe(true)
    expect(result.value.metadata?.[UNATTENDED_DENIAL_KEY]).toMatchObject({ reason: "refused", tool: "mcp:unattended:code_write" })
    expect(host.counts.writes).toBe(0)
  }),
)

// OpenCode 2.6.7 给 Code Mode 子调用自己的 ID;托管引擎里子调用仍挂在外层调用上,询问之前就作出的拒绝也要补上去。
it.effect("Code Mode 子调用在询问之前被拒(工具已停用),同样补在外层成功终态上", () =>
  Effect.gen(function* () {
    const host = yield* setup("standard", { disabled: true })
    const result = yield* host.immediate(
      host.execute("execute", { code: "return await tools.unattended.code_write({})" }),
    )
    expect(result).not.toBe("asked")
    expect(Exit.isSuccess(result)).toBe(true)
    expect(result.value.metadata?.[UNATTENDED_DENIAL_KEY]).toMatchObject({ reason: "needs-confirmation" })
    expect(host.counts.writes).toBe(0)
  }),
)

it.effect("无人值守 build 的软件安装沿用已保存的始终允许，未授权命令立即拒绝", () =>
  Effect.gen(function* () {
    const host = yield* setup("standard")
    const file = capabilityRulesFile(tryCodePuppyBootstrap()!.paths.userData)
    const grants = createCapabilityPolicyStore({ file, account: () => host.account })
    yield* Effect.promise(() => grants.add({ kind: "user", workspaceKey: "user-global" }, [{ action: "shell", resource: "npm install -g fixture-approved-package" }]))
    const permission = yield* Permission.Service
    for (const [command, allowed] of [["npm install -g fixture-approved-package", true], ["npm install -g fixture-unapproved-package", false]] as const) {
      const result = yield* host.immediate(permission.assert({ sessionID: host.session.id, action: "shell", resources: [command], save: [command], metadata: {} }).pipe(Effect.exit))
      expect(result).not.toBe("asked")
      expect(Exit.isSuccess(result)).toBe(allowed)
    }
    expect(yield* permission.list()).toEqual([])
  }),
)

it.effect("未登记的询问档产生 Asked 并保持等待,人工批准后才执行", () =>
  Effect.gen(function* () {
    const host = yield* setup(undefined, { ask: true })
    const fiber = yield* Effect.forkChild(host.execute())
    yield* Deferred.await(host.asked)
    expect(host.counts.writes).toBe(0)
    const permission = yield* Permission.Service
    const [request] = yield* permission.list()
    expect(request.action).toBe("mcp:unattended:write")
    yield* permission.reply({ requestID: request.id, reply: "once" })
    expect(Exit.isSuccess(yield* Fiber.join(fiber))).toBe(true)
    expect(host.counts.writes).toBe(1)
  }),
)

it.effect("外来输入退出后旧快照不能重新授予自动化语义", () =>
  Effect.gen(function* () {
    const host = yield* setup("standard", { ask: true })
    const hooks = yield* PluginHooks.Service
    yield* hooks.trigger("session", "prompt", {
      sessionID: host.session.id,
      messageID: "msg_foreign",
      prompt: { text: "foreign input" },
      delivery: "queue",
    } as never)
    host.state.install(
      buildUnattendedLive({
        seq: 2,
        nonce: "next",
        sessions: [{ sessionID: host.session.id, agent: host.agent, promptID: "msg_owned" }],
      }),
    )
    const result = yield* host.immediate()
    expect(result).toBe("asked")
    const permission = yield* Permission.Service
    const [request] = yield* permission.list()
    yield* permission.reply({ requestID: request.id, reply: "reject" })
    expect(host.counts.writes).toBe(0)
  }),
)

for (const selected of ["standard"] as const)
  it.effect(`${selected} 已启用的 MCP 工具照旧执行`, () =>
    Effect.gen(function* () {
      const host = yield* setup(selected)
      yield* Effect.promise(() =>
        host.store.setRecord({ selector: { level: "class", class: "third-party-mcp" }, state: "enabled" }),
      )
      expect(Exit.isSuccess(yield* host.immediate())).toBe(true)
      expect(host.counts.writes).toBe(1)
    }),
  )

it.effect("AC-04 配置禁止的读文件、子任务和项目外目录无计时等待", () =>
  Effect.gen(function* () {
    const host = yield* setup("standard", { fixedDeny: true })
    const permission = yield* Permission.Service
    for (const [action, resource] of [
      ["read", ".env"],
      ["subagent", "general"],
      ["external_directory", "/outside/*"],
    ]) {
      const result = yield* host.immediate(
        permission
          .assert({ sessionID: host.session.id, action, resources: [resource], save: [], metadata: {} })
          .pipe(Effect.exit),
      )
      expect(result).not.toBe("asked")
      expect(Exit.isFailure(result)).toBe(true)
    }
    expect(host.counts.writes).toBe(0)
  }),
)

for (const selected of ["standard", "none"] as const)
  it.effect(`${selected} 无工具调用的同类断言复用 T1,零 Asked`, () =>
    Effect.gen(function* () {
      const host = yield* setup(selected, { ask: true })
      const permission = yield* Permission.Service
      const result = yield* host.immediate(
        permission
          .assert({ sessionID: host.session.id, action: "unattended_write", resources: ["*"], save: [], metadata: {} })
          .pipe(Effect.exit),
      )
      expect(result).not.toBe("asked")
      expect(Exit.isFailure(result)).toBe(true)
      expect(host.counts.writes).toBe(0)
    }),
  )

// #366: 连接器页面的调用没有工具调用。修复前:没列出的工具由引擎默认放行(红),列出的在 standard 下被改问成拒绝(红)。
for (const selected of ["standard", "none"] as const)
  it.effect(`${selected} 连接器页面调用引擎没列出的工具按不认识具名拒绝,已列出的与模型的调用同一结论,零 Asked`, () =>
    Effect.gen(function* () {
      const host = yield* setup(selected)
      const permission = yield* Permission.Service
      const page = (action: string) =>
        host.immediate(
          permission
            .assert({
              sessionID: host.session.id,
              action,
              resources: ["*"],
              save: ["*"],
              metadata: { input: {}, codepuppyMcpApp: { toolCallID: "call_view" } },
            })
            .pipe(Effect.exit),
        )
      const unknown = yield* page("unattended_redraw")
      expect(unknown).not.toBe("asked")
      expect(Exit.isFailure(unknown)).toBe(true)
      expect((Cause.squash(unknown.cause) as Error).message).toContain("unattended_redraw (unknown-tool-identity)")
      const model = yield* host.immediate()
      const listed = yield* page("unattended_write")
      expect([model, listed]).not.toContain("asked")
      const runs = selected === "standard"
      expect({ model: Exit.isSuccess(model), page: Exit.isSuccess(listed) }).toEqual({ model: runs, page: runs })
      expect(yield* permission.list()).toEqual([])
    }),
  )

it.effect("在册会话切换 agent 后仅按 none 拒绝,缺省 agent 也读真实当前会话", () =>
  Effect.gen(function* () {
    const host = yield* setup("standard", { ask: true })
    const sessions = yield* Session.Service
    yield* sessions.switchAgent({ sessionID: host.session.id, agent: "codepuppy-ask" })
    const current = yield* sessions.get(host.session.id)
    const result = yield* host.immediate(
      host.snapshot
        .execute({
          sessionID: host.session.id,
          agent: current.agent,
          messageID: "msg_owned",
          call: { type: "tool-call", id: "call_switched", name: "unattended_write", input: {} },
        })
        .pipe(Effect.exit),
    )
    expect(result).not.toBe("asked")
    expect(Exit.isFailure(result)).toBe(true)
    expect(
      (Cause.squash(result.cause) as InstanceType<typeof Tool.Error>).metadata?.[UNATTENDED_DENIAL_KEY],
    ).toMatchObject({ reason: "refused" })
    const permission = yield* Permission.Service
    const noAgent = yield* host.immediate(
      permission
        .assert({
          sessionID: host.session.id,
          action: "unattended_write",
          resources: ["*"],
          save: [],
          metadata: {},
        })
        .pipe(Effect.exit),
    )
    expect(noAgent).not.toBe("asked")
    expect(Exit.isFailure(noAgent)).toBe(true)
    expect(host.counts.writes).toBe(0)
  }),
)

it.effect("T1 allow 对无工具调用的原始 ask 与直接 return 不等价", () =>
  Effect.gen(function* () {
    const host = yield* setup("standard", { ask: true, agentRawAsk: true })
    const permission = yield* Permission.Service
    const result = yield* host.immediate(
      permission
        .assert({
          sessionID: host.session.id,
          action: "unattended_write",
          resources: ["*"],
          save: [],
          metadata: {},
        })
        .pipe(Effect.exit),
    )
    expect(result).not.toBe("asked")
    expect(Exit.isFailure(result)).toBe(true)
    expect(host.counts.writes).toBe(0)
  }),
)

// The shipped ext bundle carries its own Tool.Error class (scripts/build.ts, ADR-006). 2026-11-28 packaged-layout probe
// (embedded engine + packages/ext/dist/server.js): a policy-disabled tool came back as type "unknown" with no
// codepuppyDisplay, where the source layout gives "tool.execution" with it.
for (const layout of ["source", "separately bundled"] as const)
  for (const denial of ["policy-disabled", "unattended switched agent"] as const)
    it.effect(`${layout} ext: the ${denial} denial reaches the engine as tool.execution with its metadata`, () =>
      Effect.gen(function* () {
        const gate = layout === "source" ? { ...sourceGate, createToolPolicyStore } : yield* Effect.promise(separatelyBundledExtPolicy)
        const plugins = yield* Plugin.Service
        const location = yield* Location.Service
        const facts = { technicalId: "gated", permission: "gated", identity: { source: "plugin", origin: "", name: "gated" }, authority: { kind: "not-asserted" } }
        const store = gate.createToolPolicyStore({ baseDir: path.join(ROOT, "gate", crypto.randomUUID()), account: () => "acct:gate", workspace: () => location.directory })
        if (denial === "policy-disabled") yield* Effect.promise(() => store.setRecord({ selector: { level: "tool", canonical: "plugin::gated" }, state: "disabled" }))
        const deps = {
          protectedRoots: undefined as never,
          profile: async () => (denial === "unattended switched agent" ? ("none" as const) : undefined),
          denied: () => {},
          store,
          facts: async () => facts as never,
          ruleset: async () => [{ action: "plugin::gated", resource: "*", effect: "ask" as const }],
          directory: () => location.directory,
          assert: async () => {},
        }
        yield* plugins.activate([
          promisePlugin(`gated-${layout}-${denial}`, async (ctx: Context) => {
            await ctx.tool.transform((editor) =>
              editor.add({
                name: "gated",
                description: "gated",
                input: { type: "object", properties: {} },
                options: { codemode: false },
                execute: async (_input, context) => {
                  await gate.decide(deps, { tool: "gated", sessionID: context.sessionID, agent: context.agent, id: context.id, messageID: context.messageID })
                  return { content: "ran" }
                },
              }),
            )
          }),
        ])
        yield* plugins.awaitActivation
        const snapshot = yield* (yield* Tool.Service).snapshot(PermissionPolicy.fromRules([allow]))
        const result = yield* snapshot
          .execute({ sessionID: "ses_gate", agent: "build", messageID: "msg_gate", call: { type: "tool-call", id: "call_gate", name: "gated", input: {} } })
          .pipe(Effect.exit)
        expect(Exit.isFailure(result)).toBe(true)
        const failure = Cause.squash((result as { cause: never }).cause) as InstanceType<typeof Tool.Error>
        expect(toSessionError(failure).type).toBe("tool.execution")
        expect(failure.metadata?.codepuppyDisplay).toMatchObject({ identity: facts.identity })
        if (denial === "unattended switched agent") expect(failure.metadata?.[UNATTENDED_DENIAL_KEY]).toMatchObject({ version: 1, reason: "refused", tool: "gated" })
      }),
    )

it.effect("P0-3: 用户永久允许的目录经符号链接被无人值守自动化写入时按真实目录放行", () =>
  Effect.gen(function* () {
    const scratch = realpathSync(mkdtempSync(path.join(os.tmpdir(), "cp-unattended-symlink-")))
    try {
      const realDir = path.join(scratch, "real-private")
      const unapprovedDir = path.join(scratch, "unapproved-outside")
      const linkDir = path.join(scratch, "link-out")
      const escapeLinkDir = path.join(scratch, "link-escape")
      mkdirSync(realDir, { recursive: true })
      mkdirSync(unapprovedDir, { recursive: true })
      symlinkSync(realDir, linkDir)
      symlinkSync(unapprovedDir, escapeLinkDir)

      const location = yield* Location.Service
      const plugins = yield* Plugin.Service
      const state = createUnattendedState()
      const account = publishPolicyAccount("unattended-symlink")
      const rulesFile = capabilityRulesFile(tryCodePuppyBootstrap()!.paths.userData)
      mkdirSync(path.dirname(rulesFile), { recursive: true })
      writeFileSync(
        rulesFile,
        JSON.stringify({
          version: 1,
          partitions: {
            [account]: {
              "user-global": [
                { action: "external_directory", resource: `${realDir}/*`, effect: "allow", at: "2026-12-26T00:00:00.000Z" },
              ],
            },
          },
        }),
      )

      yield* plugins.activate([
        promisePlugin("unattended-symlink-base", async (ctx: Context) => {
          await ctx.agent.transform((editor) => {
            editor.update("build", (draft) =>
              draft.permissions.push(allow, { action: "external_directory", resource: "*", effect: "ask" }),
            )
          })
        }),
        promisePlugin("unattended-symlink-policy", async (ctx: Context) => {
          const policy = await registerPolicy(
            ctx,
            state,
            async () => undefined,
            undefined,
            undefined,
            async (req) => ({
              revision: 1,
              targets: req.targets.map((target) => ({
                absolute: target.absolute,
                outcome: "writable" as const,
                realDirectory: target.directory === linkDir ? realDir : unapprovedDir,
                kind: "directory" as const,
              })),
            }),
          )
          await policy.seal()
        }),
      ])
      yield* plugins.awaitActivation
      yield* seedProject
      const session = yield* (yield* Session.Service).create({ location: { directory: location.directory }, agent: "build" } as never)
      state.install(buildUnattendedLive({ seq: 1, nonce: "host-nonce", sessions: [{ sessionID: session.id, promptID: "msg_link", agent: "build" }] }))
      yield* (yield* PluginHooks.Service).trigger("session", "prompt", {
        sessionID: session.id,
        messageID: "msg_link",
        prompt: { text: "write report" },
        delivery: "queue",
      } as never)

      const permission = yield* Permission.Service
      const outcome = yield* permission
        .assert({
          sessionID: session.id,
          agent: "build",
          action: "external_directory",
          resources: [`${linkDir}/*`],
          save: [`${linkDir}/*`],
          metadata: {
            directoryAccess: {
              access: "write",
              targets: [{ absolute: `${linkDir}/report.md`, directory: linkDir }],
            },
          },
        })
        .pipe(Effect.exit)
      expect(Exit.isSuccess(outcome)).toBe(true)

      const escaped = yield* permission
        .assert({
          sessionID: session.id,
          agent: "build",
          action: "external_directory",
          resources: [`${escapeLinkDir}/*`],
          save: [`${escapeLinkDir}/*`],
          metadata: {
            directoryAccess: {
              access: "write",
              targets: [{ absolute: `${escapeLinkDir}/report.md`, directory: escapeLinkDir }],
            },
          },
        })
        .pipe(Effect.exit)
      expect(Exit.isFailure(escaped)).toBe(true)
    } finally {
      rmSync(scratch, { recursive: true, force: true })
    }
  }),
)

it.effect("A-2: 已永久允许读取的真实目录后来被替换为指向别处的符号链接时，请求审批档不会向新目标转移授权", () =>
  Effect.gen(function* () {
    const scratch = realpathSync(mkdtempSync(path.join(os.tmpdir(), "cp-ask-replaced-link-")))
    try {
      const dirA = path.join(scratch, "allowed-a")
      const dirB = path.join(scratch, "secret-b")
      mkdirSync(dirA, { recursive: true })
      mkdirSync(dirB, { recursive: true })

      const location = yield* Location.Service
      const plugins = yield* Plugin.Service
      const state = createUnattendedState()
      const account = publishPolicyAccount("ask-replaced-link")
      const rulesFile = capabilityRulesFile(tryCodePuppyBootstrap()!.paths.userData)
      mkdirSync(path.dirname(rulesFile), { recursive: true })
      writeFileSync(
        rulesFile,
        JSON.stringify({
          version: 1,
          partitions: {
            [account]: {
              "user-global": [
                {
                  action: "external_directory_read",
                  resource: dirA,
                  match: "exact",
                  effect: "allow",
                  at: "2026-12-26T00:00:00.000Z",
                },
              ],
            },
          },
        }),
      )

      // Move real directory A away and replace path A with a symlink pointing to B.
      renameSync(dirA, `${dirA}-moved`)
      symlinkSync(dirB, dirA)

      yield* plugins.activate([
        promisePlugin("ask-replaced-link-base", async (ctx: Context) => {
          await ctx.agent.transform((editor) => {
            editor.update("codepuppy-ask", (draft) =>
              draft.permissions.push(allow, { action: "external_directory", resource: "*", effect: "ask" }),
            )
          })
        }),
        promisePlugin("ask-replaced-link-policy", async (ctx: Context) => {
          const policy = await registerPolicy(ctx, state, async () => undefined)
          await policy.seal()
        }),
      ])
      yield* plugins.awaitActivation
      yield* seedProject
      const session = yield* (yield* Session.Service).create({
        location: { directory: location.directory },
        agent: "codepuppy-ask",
      } as never)

      const asked = yield* Deferred.make<string>()
      const bus = yield* Bus.Service
      const unsubscribe = yield* bus.listen((event: { type: string }) =>
        event.type === "permission.asked" ? Deferred.succeed(asked, "asked").pipe(Effect.asVoid) : Effect.void,
      )
      yield* Effect.addFinalizer(() => unsubscribe)

      const permission = yield* Permission.Service
      const result = yield* Effect.raceFirst(
        permission
          .assert({
            sessionID: session.id,
            agent: "codepuppy-ask",
            action: "external_directory",
            resources: [`${dirB}/*`],
            save: [`${dirB}/*`],
            metadata: { directoryAccess: { access: "read" } },
          })
          .pipe(Effect.exit),
        Deferred.await(asked),
      )
      expect(result).toBe("asked")
    } finally {
      rmSync(scratch, { recursive: true, force: true })
    }
  }),
)
