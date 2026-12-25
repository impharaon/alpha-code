// Real OpenCode 2 plugin host for the policy tests (not a stand-in): the production plugin service, promise adapter,
// tool registry, permission engine, agents, sessions and session context from packages/core, wired the way core's
// own plugin tests wire them (packages/core/test/plugin/fixture.ts), with the production permission engine kept.
//
// Isolation (dispatch: engine tests never touch owner data): HOME and every XDG root point at a fresh temp directory
// and the database is in memory *before* any core module loads, because core computes its global paths at import
// (packages/util/src/global-roots.ts). Network: core's test runner refuses non-loopback fetches.
//
// `.cases.ts`: a helper, not a test file — no `bun test` entry, no typecheck surface (packages/ext/tsconfig.json).
import { afterAll, beforeAll } from "bun:test"
import { createHash } from "node:crypto"
import fs from "node:fs"
import os from "node:os"
import path from "node:path"
import { publishTestBootstrap, unpublishTestBootstrap } from "../../test-fixtures/codepuppy-bootstrap"
import { tryCodePuppyBootstrap } from "../../../util/src/codepuppy-bootstrap"

export const ROOT = fs.mkdtempSync(path.join(os.tmpdir(), "codepuppy-policy-host-"))
const ISOLATED: Record<string, string> = {
  HOME: path.join(ROOT, "home"),
  OPENCODE_TEST_HOME: path.join(ROOT, "home"),
  XDG_DATA_HOME: path.join(ROOT, "data"),
  XDG_CONFIG_HOME: path.join(ROOT, "config"),
  XDG_CACHE_HOME: path.join(ROOT, "cache"),
  XDG_STATE_HOME: path.join(ROOT, "state"),
  OPENCODE_DB: ":memory:",
}
// The process's own values of those keys (the shared test-isolation preload's) from before this host first changed them.
const OUTSIDE = Object.fromEntries(Object.keys(ISOLATED).map((key) => [key, process.env[key]]))

function apply() {
  for (const [key, value] of Object.entries(ISOLATED)) {
    fs.mkdirSync(value === ":memory:" ? ROOT : value, { recursive: true })
    process.env[key] = value
  }
  if (!process.env.XDG_DATA_HOME?.startsWith(ROOT)) throw new Error("policy host: isolated XDG_DATA_HOME was not applied")
  // `#1698`:registerPolicy 从 sidecar 发布的启动文档读随包清单与 Office 清单的路径;这里发布一份(都不在场 = 不给声明)
  publishTestBootstrap({ globalRoot: path.join(ROOT, "state") })
}

function restore() {
  for (const [key, value] of Object.entries(OUTSIDE)) {
    if (value === undefined) delete process.env[key]
    else process.env[key] = value
  }
  unpublishTestBootstrap()
}

/**
 * Call once at the top of every file that uses this host. bun runs a package's test files in one process and caches
 * this module, so the host's environment is applied before the file's tests (another file may have changed HOME / XDG
 * since import, and the policy reads its data root at call time, as production does) and taken back after them: the
 * keys return to the process's own values and the bootstrap document is unpublished, so a later file never runs with
 * this host's HOME or global root.
 */
export function isolate() {
  beforeAll(apply)
  afterAll(restore)
}
apply()

/**
 * `#1698` G2:工具策略的账户分区来自启动文档的 policy.account(main 算的 `acct:<sha256>`);用例换账户 = 重新发布一份,
 * 已发布文档里的 Office 清单与云 MCP 原样带上。
 */
export function publishPolicyAccount(tag: string): string {
  const account = `acct:${createHash("sha256").update(`${tag}-${Math.random()}`).digest("hex")}`
  const current = tryCodePuppyBootstrap()
  publishTestBootstrap({
    globalRoot: path.join(ROOT, "state"),
    ...(current ? { officeMcpManifest: current.paths.officeMcpManifest, cloudMcp: current.cloudMcp } : {}),
    policyAccount: account,
  })
  return account
}

/**
 * `#1698` G3:审批期限来自启动文档的 permission.askTimeoutMs(main 从运维导出的 CODEPUPPY_PERMISSION_ASK_TIMEOUT_MS 判一次);用例换期限 =
 * 重新发布一份,已发布文档里的 Office 清单、云 MCP 与账户分区原样带上。
 */
export function publishAskTimeout(askTimeoutMs: number | undefined): void {
  const current = tryCodePuppyBootstrap()
  publishTestBootstrap({
    globalRoot: path.join(ROOT, "state"),
    ...(current
      ? { officeMcpManifest: current.paths.officeMcpManifest, cloudMcp: current.cloudMcp, ...(current.policy.account ? { policyAccount: current.policy.account } : {}) }
      : {}),
    ...(askTimeoutMs === undefined ? {} : { askTimeoutMs }),
  })
}

const core = path.resolve(import.meta.dir, "../../../core")
const load = (relative: string) => import(path.join(core, relative))
const resolve = (specifier: string) => import(Bun.resolveSync(specifier, core))

export const E = await resolve("effect")
const { Effect, Layer } = E
const { AppNodeBuilder } = await load("src/effect/app-node-builder.ts")
const { LayerNode } = await resolve("@opencode/util/effect/layer-node")
const { LayerNodePlatform } = await resolve("@opencode/util/effect/app-node-platform")
const { AppProcess } = await resolve("@opencode/util/process")
const { FSUtil } = await resolve("@opencode/util/fs-util")
const { Global } = await resolve("@opencode/util/global")
const { Npm } = await resolve("@opencode/util/npm")

export const { Plugin } = await load("src/plugin.ts")
export const { PluginHooks } = await load("src/plugin/hooks.ts")
export const { Tool } = await load("src/tool.ts")
export const { PermissionPolicy } = await load("src/permission/policy.ts")
export const { Permission } = await load("src/permission.ts")
export const { PermissionSaved } = await load("src/permission/saved.ts")
export const { Agent } = await load("src/agent.ts")
export const { Session } = await load("src/session.ts")
export const { SessionContext } = await load("src/session/context.ts")
export const { Location } = await load("src/location.ts")
export const { Rpc } = await load("src/rpc.ts")
export const { Mcp } = await load("src/mcp/index.ts")
// OpenCode 2's MCP layer: registers each listed MCP tool into the tool registry (slice E2: and marks it as its own).
export const { McpTool } = await load("src/tool/mcp.ts")
// The MCP layer's mark (slice E2). Tests that stand in for the MCP layer with a plugin take the mark from this, the same
// module instance the real layer uses; a real plugin has no way to issue one.
export const { mcpToolMark } = await load("src/tool/codepuppy-mcp-tool-mint.ts")
export const { Bus } = await load("src/bus.ts")
// Upstream tool plugins activated as builtins by the E6 / #1572 cases (register-policy.test.ts `internal`).
export const { SubagentTool } = await load("src/tool/plugin/subagent.ts")
// The builtin agents (`general` is the subagent the E6 cases ask for).
export const { AgentPlugin } = await load("src/plugin/agent.ts")
export const { WebFetchTool } = await load("src/tool/plugin/webfetch.ts")
// The upstream read tool (I-05 contract B: the directory card is built from its structured listing).
export const { ReadTool } = await load("src/tool/plugin/read.ts")
export const { McpResourceTools } = await load("src/tool/plugin/mcp-resource.ts")
// Subtask commands (#1129 E6): the config command plugin, the Command service, a config with commands, a shell picker.
export const { ConfigCommandPlugin } = await load("src/config/plugin/command.ts")
export const { Command } = await load("src/command.ts")
export const { Config } = await load("src/config.ts")
export const { ShellSelect } = await load("src/shell/select.ts")
const { Shell } = await import("../../../core/src/shell")
export const ConfigSchema = await resolve("@opencode/schema/config")
export const { SessionPrompt } = await load("src/session/prompt.ts")
export const { fromPromise } = await resolve("@opencode/plugin/promise/adapter")
export const SchemaTool = (await resolve("@opencode/schema/tool")).Tool

const nodes = {
  Artifact: (await load("src/artifact.ts")).Artifact,
  AISDK: (await load("src/aisdk.ts")).AISDK,
  Command: (await load("src/command.ts")).Command,
  Config: (await load("src/config.ts")).Config,
  Credential: (await load("src/credential.ts")).Credential,
  Database: (await load("src/database/database.ts")).Database,
  Environment: (await load("src/environment/index.ts")).Environment,
  FileAccess: (await load("src/file-access.ts")).FileAccess,
  Bus: (await load("src/bus.ts")).Bus,
  FileSystem: (await load("src/filesystem.ts")).FileSystem,
  Form: (await load("src/form.ts")).Form,
  Generate: (await load("src/generate.ts")).Generate,
  InstructionDiscovery: (await load("src/instruction-discovery.ts")).InstructionDiscovery,
  Integration: (await load("src/integration.ts")).Integration,
  Job: (await load("src/job.ts")).Job,
  KV: (await load("src/kv.ts")).KV,
  Model: (await load("src/model.ts")).Model,
  Provider: (await load("src/provider.ts")).Provider,
  SharedCache: (await load("src/shared-cache.ts")).SharedCache,
  SubagentJob: (await load("src/session/subagent-job.ts")).SubagentJob,
  InstructionEntry: (await load("src/session/instruction-entry.ts")).InstructionEntry,
  PersistentPty: (await load("src/persistent-pty/index.ts")).PersistentPty,
  SessionInstructions: (await load("src/session/instructions.ts")).SessionInstructions,
  LocationServiceMap: (await load("src/location-service-map.ts")).LocationServiceMap,
  Reference: (await load("src/reference.ts")).Reference,
  Skill: (await load("src/skill.ts")).Skill,
  SkillDiscovery: (await load("src/skill/discovery.ts")).SkillDiscovery,
  Watcher: (await load("src/filesystem/watcher.ts")).Watcher,
  Vcs: (await load("src/vcs.ts")).Vcs,
  WebSearch: (await load("src/websearch.ts")).WebSearch,
  Worktree: (await load("src/worktree.ts")).Worktree,
  WorktreeStrategies: (await load("src/worktree/strategies.ts")).WorktreeStrategies,
  // OpenCode 2.6.7: what its builtin plugins newly need (packages/core/test/plugin/fixture.ts lists the same nodes).
  App: (await load("src/app.ts")).App,
  Automation: (await load("src/automation.ts")).Automation,
  BlobStore: (await load("src/blob-store.ts")).BlobStore,
  Flag: (await load("src/flag.ts")).Flag,
  Identity: (await load("src/identity.ts")).Identity,
  Machines: (await load("src/machine/machines.ts")).Machines,
  ModelsDev: (await load("src/models-dev.ts")).ModelsDev,
  ProviderRefresh: (await load("src/plugin/provider/refresh.ts")).ProviderRefresh,
  PushList: (await load("src/push/list.ts")).PushList,
  PushSender: (await load("src/push/sender.ts")).PushSender,
  RipgrepBinary: (await load("src/ripgrep/binary.ts")).RipgrepBinary,
  SessionInbox: (await load("src/session/inbox.ts")).SessionInbox,
  SessionRunnerModel: (await load("src/session/runner/model.ts")).SessionRunnerModel,
  VideoGeneration: (await load("src/video-generation.ts")).VideoGeneration,
}
const { aiHttpClient } = await load("src/effect/app-node-platform.ts")
const { tempLocationLayer } = await load("test/fixture/location.ts")
const { emptyMcp } = await load("test/fixture/mcp.ts")
const { State } = await load("src/state.ts")
const { offlineModels } = await load("test/fixture/models.ts")
const { testEffect } = await load("test/lib/effect.ts")

const npmLayer = Layer.succeed(
  Npm.Service,
  Npm.Service.of({
    add: (name: string) => Effect.succeed({ directory: "", name }),
    resolve: (name: string) => Effect.succeed({ directory: "", name }),
    check: () => Effect.succeed(false),
    update: (name: string) => Effect.succeed({ directory: "", name }),
    follows: () => Effect.succeed(false),
    reject: () => Effect.succeed(false),
    which: () => Effect.undefined,
  }),
)
const generateLayer = Layer.succeed(
  nodes.Generate.Service,
  nodes.Generate.Service.of({ text: () => Effect.succeed(""), image: () => Effect.die("unused"), decisions: () => Effect.die("unused") }),
)
const configLayer = nodes.Config.testLayer()
// Only this module's integration fixture gains writer services; literal imports keep PR selection traceable.
const { FileMutation } = await import("../../../core/src/file-mutation")
const { FileWrite } = await import("../../../core/src/file-write")
const { Formatter } = await import("../../../core/src/formatter")

/**
 * The tools the MCP runtime reports as listed by its servers (`Mcp.tools()`); empty unless a test fills it. The real
 * MCP layer (`McpTool`) registers them into the registry on `flush`. A test that fills it empties it again.
 */
export const mcpListing: unknown[] = []

/**
 * MCP with a real configuration state (core `State`, the editor semantics of packages/core/src/mcp/index.ts) and no
 * runtime: plugins' `mcp.transform` callbacks run and see each other's servers in order; nothing connects.
 */
const configuredMcpLayer = Layer.sync(Mcp.Service, () => {
  const state = State.create({
    name: "mcp",
    initial: () => ({ servers: new Map<string, unknown>() }),
    editor: (editor: { servers: Map<string, any> }) => ({
      list: () => Array.from(editor.servers),
      get: (name: string) => editor.servers.get(name),
      set: (name: string, config: unknown) => void editor.servers.set(name, structuredClone(config)),
      update: (name: string, update: (config: any) => void) => {
        const current = editor.servers.get(name)
        if (current) update(current)
      },
      remove: (name: string) => void editor.servers.delete(name),
    }),
  })
  return Mcp.Service.of({ ...emptyMcp, transform: state.transform, reload: state.reload, tools: () => Effect.sync(() => [...mcpListing]) })
})

/** Core's plugin test graph with the production permission engine and the session context added. */
export const HostLayer = AppNodeBuilder.build(
  LayerNode.group([
    AppProcess.node,
    nodes.FileSystem.node,
    FSUtil.node,
    Location.node,
    Npm.node,
    nodes.Credential.node,
    nodes.Config.node,
    nodes.Database.node,
    nodes.Environment.node,
    nodes.FileAccess.node,
    FileMutation.node,
    FileWrite.node,
    Formatter.node,
    Global.node,
    nodes.Bus.node,
    nodes.Form.node,
    nodes.Generate.node,
    LayerNodePlatform.httpClient,
    Plugin.node,
    Agent.node,
    nodes.Artifact.node,
    nodes.AISDK.node,
    nodes.Provider.node,
    nodes.Model.node,
    nodes.Command.node,
    nodes.InstructionDiscovery.node,
    nodes.Integration.node,
    nodes.Job.node,
    Shell.node,
    ShellSelect.node,
    nodes.KV.node,
    Mcp.node,
    Session.node,
    SessionContext.node,
    McpTool.node,
    nodes.SubagentJob.node,
    nodes.SharedCache.node,
    nodes.InstructionEntry.node,
    nodes.PersistentPty.node,
    nodes.SessionInstructions.node,
    nodes.LocationServiceMap.node,
    Permission.node,
    PermissionSaved.node,
    PluginHooks.node,
    nodes.Reference.node,
    Rpc.node,
    nodes.Skill.node,
    nodes.SkillDiscovery.node,
    Tool.node,
    nodes.Vcs.node,
    nodes.Watcher.node,
    nodes.WebSearch.node,
    nodes.Worktree.node,
    nodes.WorktreeStrategies.node,
    nodes.App.node,
    nodes.Automation.node,
    nodes.BlobStore.node,
    nodes.Flag.node,
    nodes.Identity.node,
    nodes.Machines.node,
    nodes.ModelsDev.node,
    nodes.ProviderRefresh.node,
    nodes.PushList.node,
    nodes.PushSender.node,
    nodes.RipgrepBinary.node,
    nodes.SessionInbox.node,
    nodes.SessionRunnerModel.node,
    nodes.VideoGeneration.node,
    aiHttpClient,
  ]),
  [
    // The channel Code Puppy's engine is built with (packages/ext/scripts/build-engine.ts). A source run is `local`, where OpenCode
    // turns its experimental flags on; one of them moves shell and the file tools into Code Mode.
    nodes.App.node.replace(nodes.App.layer({ channel: "latest" })),
    Location.node.replace(tempLocationLayer),
    Npm.node.replace(npmLayer),
    nodes.Config.node.replace(configLayer),
    Mcp.node.replace(configuredMcpLayer),
    nodes.Generate.node.replace(generateLayer),
    // Watches in memory: no policy case is about watching, and the native module can end the process (plugin-host.harness.ts).
    nodes.Watcher.node.replace(nodes.Watcher.testLayer),
    offlineModels,
  ],
).pipe(Layer.provideMerge(configLayer))

export const it = testEffect(HostLayer)

const { ProjectTable } = await load("src/project/sql.ts")
const { Project } = await load("src/project.ts")

/** The project row saved approvals reference (`permission.project_id`), as core's permission tests seed it. */
export const seedProject = Effect.gen(function* () {
  const location = yield* Location.Service
  const { db } = yield* nodes.Database.Service
  yield* db
    .insert(ProjectTable)
    .values({ id: Project.ID.global, worktree: location.directory, sandboxes: [] })
    .onConflictDoNothing()
    .run()
    .pipe(Effect.orDie)
})

let generation = 0

/**
 * A promise-shaped plugin activated through the production adapter (`fromPromise`), as the module loader does.
 * Every call is a new revision, so re-activating restarts it (the supervisor keeps unchanged generations running).
 */
export function promisePlugin(id: string, setup: (context: any) => unknown) {
  generation += 1
  return { ...fromPromise({ id, setup }), revision: String(generation) }
}
