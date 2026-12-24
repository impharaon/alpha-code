import { hostCodeSupervisor } from "./host-code-supervisor"
import { HOST_CODE_TIMING, type HostCodeBeginRequest, type HostCodeSettle } from "../../../ext/host/shared/host-code"
import { readRuntimeSnapshot } from "../../../ext/host/shared/extension-runtime-snapshot-read"
import { declaredAddonCommands } from "../../../ext/host/shared/extension-runtime-snapshot"
import { parseUnattendedAck } from "../../../ext/host/main/codepuppy-sidecar-messages"
import type { EnginePurpose } from "../../../ext/host/shared/host-code"
import { unattendedRuns } from "../../../ext/host/main/codepuppy-unattended"
import { endpointRouteSelection } from "./codepuppy-endpoints"
import { configureUserDataPath } from "../../../ext/host/main/user-data-path"
import { desktopUserDataPath } from "../../../ext/host/main/user-data-path"
import { layoutPaths } from "../../../ext/host/main/user-data-layout"

import type { EngineStoragePaths } from "@opencode/util/codepuppy-bootstrap"
import { createFenceRevisionRequester } from "./execution-fence-revision"
import { requestSidecarStop } from "../../../ext/host/main/sidecar-stop"
import { createPluginSessionRequester, watchPluginSessionNotifications } from "../../../ext/host/main/plugin-session-lifecycle"
import type { CodePuppySidecarHost } from "./hub-view"
import { HOMEBREW_PREFIXES } from "./platform/darwin"
import { loadPackageManagerNative, packageManagerHelperPath } from "./package-manager-helper"
import { createAppBundles } from "./app-bundles"
import { createAppEndpoints, loadListeningProcesses, mainStateHome } from "./app-endpoints"
import { createContainerConnectors, electronPinFetch } from "./container-connectors"
import { currentCuaDaemonHost } from "./cua-daemon-host"
import type { HomebrewInstallation } from "./homebrew-installation"
import { readHomebrewInstallations, homebrewFenceLocations } from "./homebrew-installation"
import { engineAuthorization } from "../../../ext/host/main/engine-authorization"
import { toPermissionRequest } from "../shared/engine-types"
import type { WriteScopeOutcome, WriteScopeRequest, WriteScopeReply } from "../../../ext/host/main/codepuppy-sidecar-messages"
import { parsePackageManagerEnvironmentRequest, type PackageManagerEnvironmentReply } from "../../../ext/host/shared/package-manager-environment"
import { publishVideoEnvironment } from "./codepuppy-video-environment"
import { recordForkBootstrap } from "../../../ext/host/main/fork-bootstrap"
import { VIDEO_DECLARATION_ID } from "../../../ext/host/shared/video-service"
import { engineClient } from "./engine-client"
import { configurePluginMcpProxy, attachPluginMcpProxyPublisher, pluginMcpProxySnapshot } from "./plugin-mcp-proxy"
import type { PluginMcpProxies } from "@opencode/util/codepuppy-plugin-mcp"
import { publishPluginDataHome, publishPluginEnvironment } from "./plugin-package-data"
import { clearOfficialConnectorRuntime, clearOfficialConnectorRuntimeOnExit, officialAvailabilityPublished, restoreCommittedOfficialConnectors } from "./official-connector-resources"
import { policyAccountPartition } from "../../../ext/host/main/capability-policy-store"
import { existsSync } from "node:fs"
import { delimiter, dirname, join } from "node:path"
import { fileURLToPath } from "node:url"
// `#1423`:**命名空间导入,不是具名导入** —— 这一行曾是仓内唯一的
// `import { app, utilityProcess } from "electron"`,而它让 server.ts 在 `bun test src` 全量里**链接期**就抛
// (macOS:`Missing 'default' export in module …/electron/index.js`;ubuntu:`Export named 'utilityProcess'
// not found`),于是 import 面能走到 ./server 的三个测试文件整份夭折、几十条断言一条没跑。
// 机制与 codepuppy-keychain-backend.ts 头注记的同一条:bun 的 `mock.module("electron", …)` 把该模块的**导出名集合**
// 钉死在测试进程里**第一个**被实例化的工厂上,后来的工厂只改值、静默丢掉新名字,而 bun 的文件顺序不是 CLI 顺序 ——
// 于是具名导入的成败取决于**哪个无关测试文件的 electron mock 先跑**。命名空间导入不点名任何导出,恒能链接。
import * as electronNs from "electron"
import type { Details } from "electron"
import { resolveExtPluginPath } from "./codepuppy-ext-plugin"
import { engineGlobalConfigDirectory, resolveEngineStoragePaths, standaloneOpenCodeConfigDirectory } from "./engine-paths"
import { legacyCredentialImportRefusal } from "./engine-legacy-credentials"
import { CHANNEL } from "./constants"
import { cloudAccessState, getAuthIdentityTag } from "./codepuppy-auth"
import { noteRelayFailureSignal, preferredEndpoints, relayConfigured } from "./codepuppy-endpoints"
import { installationMachineId } from "./artifact-service"
import { tryGetCodePuppyEnvironment } from "../../../ext/host/main/codepuppy-environment"
import { buildCodePuppyBootstrap, usableExportedPaths } from "./codepuppy-bootstrap-build"
import { exportedFlag } from "@opencode/util/codepuppy-bootstrap"
import { resourcesRoot } from "./runtime-resources"
import { desktopResourcesRequired, type DesktopResourceSource, type DesktopResources } from "../shared/desktop-resources"
import { defaultDesktopResourceSource, forkDesktopResources } from "./fork-desktop-resources"
import { syncSecretFiles } from "../../../ext/host/main/codepuppy-secret-files"
import { buildCredentialTable, mainCredentialLayout } from "./codepuppy-credential-table"
import { answerCredentialsMessage, attachCredentialPublication, createCredentialRecovery, type CredentialsMessage } from "../../../ext/host/main/sidecar-credentials"
import { customProviderSecretValues } from "./codepuppy-byok-keys"
import { ignoredConfigProviderBlocks, ignoredConfigRemoteMcpEntries } from "./ext-config"
import { readCustomProviderRecords } from "./custom-provider-records"
import { installedMcpDestinations } from "./packages-store/queries"
import { packagesStore } from "./packages-store/service"
import { onRuntimeSnapshotWritten } from "./packages-store/snapshot"
import { createMcpSkillConsentHost } from "./mcp-skill-consent-host"
import { createMcpRuntimeClient } from "../../../ext/host/main/mcp-runtime-message"
import type { McpRuntimeEvent } from "@opencode/util/codepuppy-mcp-runtime"
import { buildCodePuppyModelConfig } from "../../../ext/host/main/codepuppy-models"
import { watchExplicitSources, writeEngineConfigForFork } from "./engine-explicit-config"
import { egressProxyEnvFor } from "./network-egress-upstream"
import { pinAppliedCatalog } from "../../../ext/host/main/codepuppy-live-allowlist"
import { loadCodePuppySecrets, userEnvFile } from "./codepuppy-secrets"
import { posixModesEffective } from "./platform"
import { pollUntilHealthy } from "./health-poll"
import { getLogger, rotateServerLogs, write } from "./logging"
import { createSidecarEnv, sidecarEgressProxyEnv } from "../../../ext/host/main/sidecar-env"
import { applyTrustedShellEnvironment, getUserShell, loadShellEnv, queryGoInstallTarget, minimalProbeEnv, useGenerationFence, type ShellProbeFenceContext } from "./shell-env"
import { probeShellEnvAsync, readShellEnvCache, sanitizeCachedShellEnv, writeShellEnvCache } from "./shell-env-cache"
import { getStore } from "./store"
import { DEFAULT_SERVER_URL_KEY } from "./store-keys"
import { isEphemeralLocalServerUrl } from "../shared/ephemeral-server-url"
import { ensureEngineScratchCwd } from "./engine-scratch-cwd"
import { markStartupTimeline } from "./startup-timeline"
import { codepuppyUserWorkspaceDir } from "./codepuppy-user-workspace"
import type { CodePuppySidecarOutbound } from "../../../ext/host/main/codepuppy-sidecar-messages"
import { consumeDanglingSweepCredit } from "./dangling-sweep-latch"
// REQ-159 `#1321`:进程围栏计划 —— fork 之前渲染 + 试编译可写集、解析原生模块路径,经 StartCommand 交给
// sidecar 在 import 引擎之前 apply。计划做不出来 = 拒绝 fork(fail-closed,原因可读),不静默无围栏。
import { fenceAllowsWriteAt, planCredentialStores, plannedWritableTarget, plannedWriteCovered, planPackageManagerCaches, planUserWritableLocations, planProtectedLocations, planProcessFence, planWriteApproval, type ProcessFencePlan, type WriteApprovalKind } from "./process-fence-plan"
import { configureCommandSourceFence } from "./plugin-command-source"
import { trialCompileProfile } from "./process-fence-compile"
import type { ProcessFenceStartInput } from "../../../ext/host/main/process-fence-apply"
// REQ-137 `#1337`:网络出网的强制半场接线。围栏(profile N1–N4)把 sidecar 那棵树的出网收成 loopback 上**一个**端口,
// 那个端口上听着的是本进程(main,围栏外 —— `(deny network*)` 连带拦 DNS,代理必须在围栏外才解析得了域名,
// `#1073` 裁决三)里的策略代理;它只放行 network-egress-registry.ts 登记过的 `host:port`。代理在第一次 fork 之前起、
// 跨 respawn 复用;起不来 = 拒绝 fork(与围栏计划失败同一条 fail-closed 路)。sidecar 的八个代理变量在这里整份改写
// 成指向它(sidecarEgressProxyEnv),main 自己的 process.env 一个字都不动 —— main / renderer 的出网不在覆盖内(AC5)。
import { startEgressPolicyProxy, type EgressLogRecord, type EgressProxyHandle } from "./network-egress-proxy"
// REQ-137 `#1379`:出网授权的**动态半场**。静态表装不下 BYOK 直连的目的地(它由用户配置了谁决定),
// 所以放行集合从这一代要注入给引擎的那份有效配置里的 `provider.<id>.options.baseURL` 派生,fork 前整份替换。
import { deriveEgressDestinations, deriveMcpEgressDestinations, egressDestinationFromBaseUrl, setConfiguredEgressDestinations } from "./network-egress-derived"
// `#1412`:出网授权的**第三个半场** —— 用户当场批准的目的地。两条轴(`webfetch` 的 URL 与 `bash` 里命令
// 自带的目的地)的目的地由模型即时生成,没有配置来源可派生,所以它们的真源只能是「用户点的那一下」。
// REQ-159 `#1322`:工作区写探针的 main 半场 —— 请求/应答簿记住在 workspace-write-probe.ts,这里只接线到子进程。
import { createProjectConfigViewRequester } from "../../../ext/host/main/project-config-view-message"
import type { ProjectConfigView } from "@opencode/schema/codepuppy-project-config"
import { createWriteProbeRequester, type WorkspaceWriteGrantResult, type WorkspaceWriteProbeFact } from "../../../ext/host/main/workspace-write-probe"
import { configFenceLocations, fenceDenyBeneath, fenceNameKey, fenceRealpath, processFenceRulesCover, processFenceRulesReachBundle, processFenceWriteRules, resolveEngineRoots, type ProcessFenceWriteRule, type ProcessFenceWriteRules, type WorkspaceDirectoryInput } from "../../../ext/host/main/process-fence-profile"
import { codepuppyGlobalRoot, codepuppyJsoncPath } from "../../../ext/host/main/engine-config-truth"
import { ensureUserWorkspaceDir } from "./codepuppy-user-workspace"
import { readWorkspaceTruthOrThrow, type FenceRunWritable } from "./process-fence-workspaces"
import { homedir } from "node:os"
import { lstatSync, mkdirSync, readFileSync, realpathSync, statSync } from "node:fs"
import { defaultPolicyBaseDir } from "../../../ext/src/policy/resolver"
import { receiveToolPolicyWrite } from "../../../ext/src/policy/store"
import { createPinnedFileMainBridge, pinnedFileAuthority } from "./connector-launch-host"
import { createConnectorLaunchState, installConnectorLaunchState } from "./connector-launch-state"
import { hostLauncherPlatform } from "./connector-launchers"
import { forkLauncherAuthority, openConnectorLaunchMain } from "./connector-launch-generation"
import type { LaunchActionResult } from "../../../util/src/codepuppy-connector-launch"
import { DOCUMENT_RUNTIME_LAUNCH_SERVER } from "../../../util/src/codepuppy-document"
import { attributeConnectorEgress, isConnectorAttributionHeader } from "./connector-egress-attribution"

import { openDocumentGeneration } from "./document-generation"
import type { EngineWrites } from "./document-chromium"
import { documentBootstrap } from "./document-resources"
import type { SidecarControlPort, StartCommand } from "../../../ext/host/main/sidecar-protocol"
import { phaseTimelineFields, type SidecarReadyMessage } from "../../../ext/host/main/sidecar-ready-message"
import { documentRuntimeLocations } from "./document-runtime"
import { readPinnedFiles } from "./pinned-files"

export type HealthCheck = { wait: Promise<void> }

// #613:ready 可携带注入失败(sidecar.ts 同构镜像)——引擎起来了但 alpha 配置整份丢失。
// #881:ready 另外携带 prewarm 的结局与耗时 —— `phase=ready` 结构上不等于「目录已收敛」,
// 这三个字段是打包证据里唯一能回答「ready 是等到了什么才发的」的东西。
type SidecarMessage =
  | {
      type: "ready"
      injectionFailure?: { message: string; stack?: string }
      prewarmOutcome?: string
      prewarmMs?: number
      prewarmStatus?: number
      phases?: SidecarReadyMessage["phases"]
    }
  | { type: "stopped" }
  | { type: "error"; error: { message: string; stack?: string } }

const engineStates = new Map<EnginePurpose, {
  writeScopeRevision: number
  pushCredentialTable?: () => void
  plannedConfigFenceRoots?: readonly string[]
  forkedSecrets?: ReadonlySet<string>
  explicitConfigWatch?: () => void
  officialRuntime: string[]
}>()
function engineState(purpose: EnginePurpose) {
  const existing = engineStates.get(purpose)
  if (existing) return existing
  const state = { writeScopeRevision: 0, officialRuntime: [] as string[] }
  engineStates.set(purpose, state)
  return engineStates.get(purpose)!
}

const proxyControls = new Set<SidecarControlPort>()
export async function refreshSidecarProxyEnvironment() {
  const environment = await egressProxyEnvFor(["https://registry.npmjs.org", "https://github.com"])
  for (const control of proxyControls) control.post({ type: "egress-proxy", environment })
}

export type SidecarListener = {
  permissionRequest(sessionID: string, requestID: string): Promise<ReturnType<typeof toPermissionRequest> | undefined>
  readWriteScope(request: Pick<WriteScopeRequest, "access" | "targets">): Promise<WriteScopeReply["result"]>
  projectConfigView: (directory: string) => Promise<ProjectConfigView | undefined>
  stop: () => Promise<void>
  kill: () => void
  /**
   * REQ-159 `#1322`:让**被围栏的 sidecar** 在 `directory` 真写一次再删,回答 writable / denied / unknown。
   * 超时、进程已退出、应答形状不对 ⇒ unknown(呈现层 unknown = 无标记,不猜)。
   */
  probeWrite: (directory: string) => Promise<WorkspaceWriteProbeFact>
  readonly fenced: boolean
  /**
   * Main's eligibility consumer is the sole caller; successful grants live only in this listener. `"new-path"`: a path
   * directly in HOME that does not exist yet (SPEC v8 BR-08), issued as itself without being created.
   */
  grantWrite: (path: string, kind?: WriteApprovalKind) => Promise<WorkspaceWriteGrantResult>
  /**
   * Whether this generation's sandbox already writes at `path`, by main's own knowledge: the rules of the last profile main
   * rendered and the sidecar acknowledged (processFenceRulesCover), never the fenced probe. `kind` is the question asked
   * (DESIGN-engine-config-fence D20): "directory" (default) — writes inside the folder land; "file" — the node itself;
   * "reach" — whether the fence could touch it at all (distrust only). Rules unreadable ⇒ true (never issue).
   */
  generationWrites: (path: string, kind?: "directory" | "file" | "reach") => boolean
}

export const SIDECAR_SERVICE_NAME = "opencode server"
const SIDECAR_START_STALL_TIMEOUT = HOST_CODE_TIMING.startupStall

export type SpawnLocalServerOptions = {
  /**
   * #1882 R-04:这一代读资源的唯一来源,入口解析一次。省略时:打包产品 = packaged;普通测试(preload 置
   * CODEPUPPY_TEST_BUILD_OUTPUTS=0)= source-only;真实 dev 或显式 =1 = development-build(out/generated-resources)。
   */
  resources?: DesktopResourceSource
  purpose?: EnginePurpose
  userDataPath: string
  onStdout?: (message: string) => void
  onStderr?: (message: string) => void
  onExit?: (code: number) => void
  healthCheck?: typeof checkHealth
  fork?: typeof electronNs.utilityProcess.fork
  timelineContext?: "boot" | "respawn"
  /** `#1555`:这一代 sidecar 的序号,记进 fork 前钉住的「已应用目录」(诊断用)。 */
  generation?: number
  /**
   * REQ-159 `#1321`:围栏计划器。缺省 = 生产计划器(store 并集 + 真 sandbox-exec 试编译 + 原生模块解析);
   * 测试用假子进程时注入替身。返回 undefined 只允许在非 darwin(那里没有 seatbelt);darwin 上
   * 生产计划器要么给出计划、要么抛出 —— 抛出 = 这一代 fork 被拒(与 codepuppy-secrets sync 失败同一条路)。
   */
  planFence?: (input: ProductionFenceInput) => PlannedFence | undefined | Promise<PlannedFence | undefined>
  /** INT-safety R3: main's run-lifetime writable history (the workspace tracker). Absent ⇒ nothing is carried. */
  fenceRun?: FenceRunWritable
  /**
   * REQ-137 `#1337`:策略代理的提供者。缺省 = 生产单例(ensureEgressPolicyProxy:本进程内真起一个,跨 fork 复用);
   * 测试注入一个假端口以免每条用例都起监听。reject = 这一代 fork 被拒。只在 darwin 上被调用 —— 围栏只在那里,
   * 没有强制层的平台不装策略层(如实:那里的引擎本来就没有围栏,不假装有一半)。
   */
  egressProxy?: () => Promise<{ port: number }>
  /**
   * REQ-234 `#1529`:parentPort 上 `codepuppy.*` 窄消息的 main 侧接收者(hub-view.ts 的 createCodePuppySidecarHost)。
   * `receive` 与 writeProbes 并列挂在 `child.on("message")` 上;ready 之后 `attach`,子进程退出时调它返回的断开函数。
   */
  codepuppySidecar?: CodePuppySidecarHost
  /** R8: rewrite an explicit connector cwd through its existing writer; `location` means the chosen folder is the reconnect Location. */
  connectorWorkspace?: (identity: { directory: string; server: string }, folder: string) => import("./connector-workspace-binding").ConnectorWorkspaceBinding
}

/** DESIGN-stored-credentials-fence §4.3:T1 / P / T2 的整表(codepuppy-credential-table.ts,测试里扮演 main 的也用它)。 */
const credentialTable = buildCredentialTable

// T2:当前这一代 sidecar 的推送口(start 发出之后才有;子进程退出即撤)。
// Credential publication is per-purpose; the public push multicasts to every live instance.

/** DESIGN-stored-credentials-fence §4.3 T2:续期写盘之后把整表推给当前子进程。没有子进程 ⇒ 跳过;发送抛 ⇒ 抛(调用方按 needs-structural)。 */
export function pushCredentialsToSidecar(): void {
  for (const state of engineStates.values()) state.pushCredentialTable?.()
}

// ── REQ-137:策略代理单例(main 进程内,围栏外)──────────────────────────────────────────
// 一次起、跨 respawn 复用:端口写进每一代的 profile(N4)与 sidecar env,换代不换端口。起失败时把单例清掉,
// 下一次 fork 再试(不把一次失败钉成永久失败)。它的结构化记录(每条 CONNECT 的 allow / deny 与原因)进 main 日志,
// deny 走 warn —— 「工具把数据发到未授权目的地时失败且可见」的可见就在这一行。
let egressProxySingleton: Promise<EgressProxyHandle> | undefined

// #1886 r2(Option B):交互用引擎这一代的 MCP 运行面中继(任务卡、App 视图、动态技能预览);子进程退出即撤。
let mcpRuntimeClient: ReturnType<typeof createMcpRuntimeClient> | undefined
/** Engine events, plus `mcp.engine.stopped` when the interactive engine exits (its Locations and views are gone). */
export type McpHostEvent = McpRuntimeEvent | { type: "mcp.engine.stopped" }
const mcpRuntimeListeners = new Set<(event: McpHostEvent) => void>()
/** The live interactive engine's MCP runtime relay, or undefined while no engine runs. */
export function mcpRuntime() {
  return mcpRuntimeClient
}
export function onMcpRuntimeChange(listener: (event: McpHostEvent) => void): () => void {
  mcpRuntimeListeners.add(listener)
  return () => mcpRuntimeListeners.delete(listener)
}

// MCP 2026 §4.3 / §4.8:远端技能同意的 main 半边。一个 app 运行一份(观察修订号跨 sidecar 换代递增),同意行只在 packages.db。
// 动态技能的根文件只能由引擎读:预览与重启后的复核都经上面的中继。
export const mcpSkillConsents = createMcpSkillConsentHost(() => packagesStore(), {
  readRoot: (ref) => mcpRuntimeClient?.request<Uint8Array | undefined>({ op: "skills.readRoot", ref }) ?? Promise.resolve(undefined),
})
// DESIGN-connector-local-reach §4.4: one container owner per main (its owner label, the one Docker opening, quit and startup
// cleanup) and one app-bundle reader. Fence writability follows the newest engine generation; before any, nothing counts as
// safe (no connector can start before one exists).
const appBundles = createAppBundles()
let containerWrites: (path: string) => boolean = () => true
/** Whether the newest generation's fence reaches an app bundle (it, an ancestor, or anything inside; B-6). */
let bundleWrites: (bundle: string) => boolean = () => true
let containerAddon: string | undefined
let containerSingleton: ReturnType<typeof createContainerConnectors> | undefined
const containerNative = () => {
  try {
    return containerAddon ? loadPackageManagerNative(containerAddon) : undefined
  } catch {
    return undefined
  }
}
/** Whether the newest generation's fence can write a container App location (a socket and its resolved path; §4.4). */
export function containerFenceWritable(path: string): boolean {
  return containerWrites(path)
}
export function containerConnectors(): ReturnType<typeof createContainerConnectors> {
  if (containerSingleton) return containerSingleton
  const native = containerNative()
  // Without the kernel's process identity a live owner cannot be told from a reused pid: no sweep then (C-7).
  const birth = native ? (pid: number) => native.packageManagerProcessIdentity(pid)?.startAbstime.toString() : undefined
  containerSingleton = createContainerConnectors({
    fenceWritable: containerFenceWritable,
    installedApps: (bundleId, names) => appBundles.installedApps(bundleId, names),
    channel: () => {
      const { port1, port2 } = new electronNs.MessageChannelMain()
      port1.start()
      return {
        local: { post: (value) => port1.postMessage(value), onMessage: (listener) => void port1.on("message", (event) => listener(event.data)), onClose: (listener) => void port1.on("close", listener), close: () => port1.close() },
        remote: port2,
      }
    },
    owner: { pid: process.pid, birth: birth?.(process.pid) ?? "0" },
    ...(birth ? { processBirth: birth } : {}),
    // §4.2: a dedicated policy-proxy listener admitting only the registry (and its token realm), on a throwaway session.
    openPinFetch: electronPinFetch(electronNs, (admits) => startEgressPolicyProxy({ log: (record) => getLogger()?.log(`network egress (image pin) ${JSON.stringify(record)}`), declared: { admits } })),
    log: (line) => getLogger()?.log(line),
  })
  return containerSingleton
}
/**
 * C-7 at boot: containers and networks whose owner main is gone are removed if Docker answers now. If it does not, the sweep
 * runs the first time it does — a search, a start, or once main opened Docker (container-connectors.ts counts it only once
 * it completed).
 */
export async function sweepLeftoverContainers(): Promise<void> {
  await containerConnectors().sweep()
}
/** App quit (P-28): after the sidecars stopped, every container and network this main created goes (bounded; §4.4). */
export async function releaseOwnedContainers(): Promise<void> {
  await containerSingleton?.releaseOwned()
}
/** The bundle-identified app's display name for the install card (B-6: never from a copy the fence can write). */
export function installedAppName(bundleId: string): Promise<string | undefined> {
  return appBundles.appName(bundleId, (path) => bundleWrites(path))
}
function ensureEgressPolicyProxy(): Promise<EgressProxyHandle> {
  if (!egressProxySingleton) {
    const log = (record: EgressLogRecord) => {
      if (relayConfigured() && ((record.event === "egress.connect" && record.reason === "dial-failed") || record.event === "egress.tunnel-silent")) {
        const endpoints = preferredEndpoints()
        if ([endpoints.platform, endpoints.cloud].some((base) => new URL(base).hostname.toLowerCase() === record.host)) noteRelayFailureSignal()
      }
      const line = `network egress ${JSON.stringify(record)}`
      // `#1412`:用户拒掉一个目的地,与代理自己拒掉一个目的地同级别 —— 两者都是「有东西没发出去」,
      // 都要在日志里显眼(「工具把数据发到未授权目的地时失败且可见」的可见就在这两行)。
      const denied = (record.event === "egress.connect" && record.verdict === "deny") || (record.event === "egress.grant" && record.decision === "refused")
      // `#1572`:代理主动关掉一条上游零回应的 TLS 隧道 —— 正是「没人看见的静默隧道」,同样走 warn。
      if (denied || record.event === "egress.tunnel-silent") getLogger()?.warn(line)
      else getLogger()?.log(line)
    }
    // Conversation approval is registered by the main composition root before the sidecar starts.
    egressProxySingleton = startEgressPolicyProxy({ log, attribute: attributeConnectorEgress, attributionHeader: isConnectorAttributionHeader }).then(
      (handle) => {
        configurePluginMcpProxy(handle)
        getLogger()?.log(`network egress policy proxy listening on ${handle.host}:${handle.port} — the only way out of the engine tree (REQ-137); destinations = network-egress-registry.ts`)
        return handle
      },
      (error) => {
        egressProxySingleton = undefined
        throw error
      },
    )
  }
  return egressProxySingleton
}

// ── REQ-137 `#1379`:出网授权的动态半场,每代重算一次 ───────────────────────────────────
// 静态表(network-egress-registry.ts)只装常量,装不下「用户配置了哪几家 BYOK」。放行集合因此从
// **引擎真正会去连的那个值**派生 —— `buildCodePuppyModelConfig` 产出的那份 provider 表里的
// `options.baseURL`。sidecar 那边 injectCodePuppyConfig 调的是**同一个函数、同一个 userDataPath**,
// 而密钥文件刚由上面那次 syncSecretFiles 落定 ⇒ 两边不可能分叉。必须排在 syncSecretFiles **之后**、
// fork 之前:前者决定哪些 BYOK 节点存在,后者是这一代的起点。
//
// **输入只有这一个,配置文件刻意不读**(`#1380` R1 Blocker):provider 块住的那三条路径
// (codepuppy.jsonc / `<XDG_CONFIG_HOME>/opencode` / `~/.opencode`)当初全在 seatbelt 的可写集里(W2 / W6 / W16),
// 是**被围栏的引擎树自己写得了**的地方;三行现已删,三处都是受保护配置位置(SPEC-engine-config-fence CF-1 / CF-8 / CF-9,
// process-fence-profile.ts),围栏内写不进。不读的理由照旧:读它等于让引擎
// 写一行 baseURL 就给自己铸一条出网通道(confused deputy)。而注入面里这三条路径只贡献 `enabled_providers`
// 与 `options.apiKey`(codepuppy-models.ts 第 (3) 段),**从不贡献 baseURL** —— 判据在
// network-egress-derived.test.ts 的 B1 那条(带对照臂)。
// `#1392`(基线 I3):配置文件里既有的 provider 块从此被忽略(它们全在围栏的可写集里,不再参与注入面与放行集合)。
// `#1381`:配置文件里既有的 `mcp.*` **远程**条目同样被忽略(sidecar 侧 mcp-default-deny.ts 把它们压成 enabled:false)。
// 不采信、不迁移、不建「待确认」面 —— 只在每个进程第一次 fork 时出声一次,说清忽略了哪些、在哪个文件、为什么、怎么办。
let ignoredConfigRecordsLogged = false
function logIgnoredConfigRecordsOnce(): void {
  if (ignoredConfigRecordsLogged) return
  if (!(tryGetCodePuppyEnvironment() || process.env.CODEPUPPY_GLOBAL_DIR)) return // no environment root ⇒ no config file to speak of (unit-test forks); not latched
  let blocks: Array<{ file: string; ids: string[] }>
  let mcpEntries: Array<{ file: string; names: string[] }>
  try {
    blocks = ignoredConfigProviderBlocks()
    mcpEntries = ignoredConfigRemoteMcpEntries()
  } catch {
    return
  }
  ignoredConfigRecordsLogged = true
  for (const { file, ids } of blocks)
    getLogger()?.log(
      `custom providers: ignoring provider.* in ${file} (ids: ${ids.join(", ")}) — config files are writable by the fenced engine tree, ` +
        "so they no longer feed the model list or the egress allowlist (#1392); a service you added yourself must be re-added from the model picker",
    )
  for (const { file, names } of mcpEntries)
    getLogger()?.log(
      `remote MCP servers: ignoring remote mcp.* entries in ${file} (names: ${names.join(", ")}) — config files are writable by the fenced engine tree, ` +
        "so they are neither injected nor authorized (#1381); a connector you added yourself must be re-added from the extension hub",
    )
}

/** 仅测试:让下一次 fork 再出声一次(生产每进程一次)。 */
export function __resetIgnoredConfigProvidersLogForTests(): void {
  ignoredConfigRecordsLogged = false
}

// `#1381`:放行集合的动态半场有两个成员 —— BYOK / 自定义节点(注入面的 provider 表)与用户自配的远程 MCP 服务器(真源
// mcp-servers/<env>.json)。两份经同一个准入函数派生,并成**一次**整份替换;日志一句点名全部,出处标签区分(`mcp:<name>`)。
/** sidecar 子进程树按 endpoint 放行的键:网页、平台模型代理与账户;`cloud`、`mcp` 不在内(#1897)。 */
export const SIDECAR_ENDPOINT_KEYS: ReadonlySet<string> = new Set(["web", "platform", "account"])

/** fork 时一次;DESIGN-v033-core-reliability §4.5(#1919):托管 MCP 收敛之前再热替换一次(失败同样清空,绝不保留旧集合)。 */
export function refreshConfiguredEgressDestinations(userDataPath: string) {
  const selection = endpointRouteSelection()
  try {
    let mcpServers: ReturnType<typeof installedMcpDestinations> = []
    try { mcpServers = installedMcpDestinations(userDataPath) }
    catch (error) { getLogger()?.error("network egress: installed MCP destinations unavailable; remote MCP calls will be refused until ledger recovery", error) }
    // #1897(ADR-055):云控制面(`cloud`)与云 MCP(`mcp`)只由主进程访问,sidecar 子进程树不再放行它们;按键排除,
    // 与 `platform` 同主机时平台照常放行(计划风险 7)。
    const platform = (entries: Record<string, string>, prefix: string) => Object.entries(entries).flatMap(([key, url]) => {
      if (!SIDECAR_ENDPOINT_KEYS.has(key)) return []
      const destination = egressDestinationFromBaseUrl(url, `${prefix}:${key}`)
      return destination ? [destination] : []
    })
    const accepted = setConfiguredEgressDestinations([
      ...platform(selection.preferred, "platform"),
      ...(selection.routeMode === "relay" ? platform(selection.direct, "platform-direct") : []),
      // main 自己的环境(applyAuthEnv 写的平台地址)—— sidecar 拿到的是同一个值经启动文档(`#1698`)
      ...deriveEgressDestinations(
        buildCodePuppyModelConfig(userDataPath, {
          baseURL: process.env.CODEPUPPY_BASE_URL,
          defaultModel: process.env.CODEPUPPY_DEFAULT_MODEL,
          disabled: exportedFlag(process.env.CODEPUPPY_MODELS_DISABLE) === true,
        })?.provider,
      ),
      ...deriveMcpEgressDestinations(mcpServers),
    ])
    getLogger()?.log(
      `network egress: ${accepted.length} configured destination(s) authorized for this generation — ` +
        (accepted.map((d) => `${d.host}:${d.port} (${d.providerId})`).join(", ") || "none"),
    )
  } catch (error) {
    // 派生失败不拒 fork:配置读坏只该让 BYOK 调用与远程 MCP 被拒(403,原因可读),不该让整个应用起不来。
    // 但**必须清空** —— 留着上一代的集合等于拿旧配置给新一代放行,那是 fail-open 的方向。
    setConfiguredEgressDestinations([])
    getLogger()?.error(
      "network egress: failed to derive this generation's configured destinations — BYOK direct calls and remote MCP servers will be refused (403 unregistered) until the next fork",
      error,
    )
  }
  return selection
}

/**
 * The plan's own W1 list (the authority that rendered the profile) travels with it; required when fenceRun is set.
 * `configFenceRoots`: the protected configuration directories that same plan rendered (eligibility reads them, below).
 */
// Main owns the user values before R8 fills absent roots. Keyed by the app data identity.
const packageManagerUserEnvironments = new Map<string, { xdgCacheHome: string | null; bunInstall: string | null }>()
function capturePackageManagerUserEnvironment(userDataPath: string, source: Record<string, string | undefined>) {
  const known = packageManagerUserEnvironments.get(userDataPath)
  if (known) return known
  const exported = usableExportedPaths({ env: source, home: homedir(), log: () => {} })
  const snapshot = Object.freeze({ xdgCacheHome: exported.env.XDG_CACHE_HOME || null, bunInstall: source.BUN_INSTALL || null })
  packageManagerUserEnvironments.set(userDataPath, snapshot)
  return snapshot
}

/** `eligibility`: the planner's identity/eligibility input (the same one R4 uses); R6 answers `ineligible` from it. */
type PlannedFence = ProcessFenceStartInput & { revise?: (granted: ReadonlyMap<string, WriteApprovalKind>) => Pick<ProcessFencePlan, "profile">; workspaces?: readonly string[]; newPaths?: readonly string[]; configFenceRoots?: readonly string[]; fixedWritable?: readonly ProcessFenceWriteRule[]; eligibility?: WorkspaceDirectoryInput; cacheEnv?: Readonly<Record<string, string>>; refreshGoEnvironment?: () => Promise<Readonly<Record<string, string>>>; cancelGoQuery?: () => void; homebrewInstallations?: readonly HomebrewInstallation[]; configFence?: ProcessFencePlan["configFence"]; protectedTargets?: readonly string[]; roots?: ProcessFencePlan["roots"] }

type ProductionFenceInput = {
  engineStorage: EngineStoragePaths
  standaloneConfigDirectory: string
  userDataPath: string
  sidecarEnv: Record<string, string>
  egressProxyPort: number | undefined
  carriedWorkspaces: readonly string[]
  /** SPEC v8 BR-08 (design v7 NP5): new paths in HOME the user approved during this run (the tracker's run-lifetime set). */
  carriedNewPaths: readonly string[]
  /** SPEC-engine-config-fence CF-8:the start document's engineConfigDirectory (the same value). */
  engineConfigDirectory: string
  /** CF-4 (实现期修订 2 A):the env file main reads at start (codepuppy-secrets.ts userEnvFile — the one authority); unset = absent. */
  envFile?: string
  /** Code review r1 (F1): whether another generation of this run can rewrite a path as a node (the tracker's generationsRewrite). */
  carriedRewrites?: (path: string) => boolean
}

// SPEC-engine-config-fence BR-05 / DESIGN §4.3:资格判定(checkWorkspaceDirectory)要的受保护配置目录。用最近一次计划渲染进 profile 的那一份;
// 本运行还没计划过(boot 时装载工作区真源)就用同一个位置清单按主进程环境现算(资格判定按 device + inode 比,软链目标由它自己解析)。
// 非 darwin 没有围栏,为空;冻结环境还没初始化(只有单测会这样)也为空 —— 末尾的拒写块不依赖这份清单,它只决定签不签、显示哪一句。

export function currentConfigFenceRoots(purpose: EnginePurpose = "interactive"): readonly string[] {
  const plannedConfigFenceRoots = engineState(purpose).plannedConfigFenceRoots
  if (process.platform !== "darwin") return []
  if (plannedConfigFenceRoots) return plannedConfigFenceRoots
  const info = tryGetCodePuppyEnvironment()
  if (!info) return []
  return preplanConfigFenceRoots({ env: process.env, home: homedir(), userDataPath: electronNs.app.getPath("userData"), appStateRoot: info.casBaseRoot, codepuppyGlobalRoot: codepuppyGlobalRoot() })
}

/**
 * 计划之前的受保护配置目录(审查 B 第 2 条):路径变量与主目录经 spawnLocalServer 的同一个函数(usableExportedPaths)取 —— 用户导出的相对
 * OPENCODE_CONFIG_DIR / XDG_CONFIG_HOME 当没设,与启动文档的 engineConfigDirectory、计划器的受保护目录是同一个来源,不按主进程的 cwd 解析。
 * 不记日志:每次资格判定都调它,被忽略的变量由 fork 那一步记一行。
 */
export function preplanConfigFenceRoots(input: { env: Record<string, string | undefined>; home: string; userDataPath: string; appStateRoot: string; codepuppyGlobalRoot: string }): string[] {
  const exported = usableExportedPaths({ env: input.env, home: input.home, log: () => {} })
  return configFenceLocations({
    userDataPath: input.userDataPath,
    appStateRoot: input.appStateRoot,
    codepuppyGlobalRoot: input.codepuppyGlobalRoot,
    engineConfigDirectory: engineGlobalConfigDirectory(input.userDataPath),
    standaloneConfigDirectory: standaloneOpenCodeConfigDirectory(exported.env, exported.home),
    configHome: resolveEngineRoots(exported.env, exported.home).configHome,
    home: exported.home,
    dataHome: resolveEngineStoragePaths({ packaged: electronNs.app.isPackaged, channel: CHANNEL, env: exported.env, home: exported.home, userDataPath: input.userDataPath }).dataHome,
  }).flatMap((rule) => (rule.kind === "subpath" ? [rule.path] : []))
}

/** 生产计划器:把 electron / store / fs 接进 electron-free 的 planProcessFence。 */
async function planProductionFence(input: ProductionFenceInput): Promise<PlannedFence | undefined> {
  if (process.platform !== "darwin") return undefined
  if (input.egressProxyPort === undefined) throw new Error("process fence plan: no egress proxy port on darwin — the fence's only outbound door is unknown, refusing to plan")
  const egressProxyPort = input.egressProxyPort
  const moduleDir = dirname(fileURLToPath(import.meta.url))
  const info = tryGetCodePuppyEnvironment()
  if (!info) throw new Error("package manager cache: application environment not initialized")
  const exported = usableExportedPaths({ env: input.sidecarEnv, home: homedir(), log: (line) => getLogger()?.warn(line) })
  const roots = { ...resolveEngineRoots(exported.env, exported.home), dataHome: input.engineStorage.dataHome, cacheHome: input.engineStorage.cacheHome }
  const userEnvironment = packageManagerUserEnvironments.get(input.userDataPath) ?? { xdgCacheHome: exported.env.XDG_CACHE_HOME || null, bunInstall: input.sidecarEnv.BUN_INSTALL || null }
  const locationInput = { platform: "darwin" as const, goInstallBin: null, xdgCacheHome: userEnvironment.xdgCacheHome, bunInstall: userEnvironment.bunInstall, home: roots.home, userDataPath: input.userDataPath, configHome: roots.configHome,
    appData: electronNs.app.getPath("appData"), localAppData: join(roots.home, "Library", "Caches"), truthPath: layoutPaths(desktopUserDataPath()).writeLocations,
    eligibility: { homeDir: roots.home, appStateRoot: info.casBaseRoot, configFenceRoots: () => preplanConfigFenceRoots({ env: input.sidecarEnv, home: roots.home, userDataPath: input.userDataPath, appStateRoot: info.casBaseRoot, codepuppyGlobalRoot: codepuppyGlobalRoot() }), realpath: (path) => fenceRealpath(path), isDirectory: (path) => statSync(path).isDirectory() },
  } satisfies Parameters<typeof planPackageManagerCaches>[0]
  const prepareCaches = (goInstallBin: string | null) => planPackageManagerCaches({ ...locationInput, goInstallBin })
  if (userEnvironment.bunInstall !== null) input.sidecarEnv.BUN_INSTALL = userEnvironment.bunInstall
  else delete input.sidecarEnv.BUN_INSTALL
  const caches = prepareCaches(null)
  if (caches.excluded.length) getLogger()?.warn(`process fence: excluded package manager cache locations ${JSON.stringify(caches.excluded)}`)
  const originalEnv = { ...input.sidecarEnv }
  const makePlan = (homebrewFence: Parameters<typeof planProcessFence>[0]["homebrewFence"], userWritableLocations: Parameters<typeof planProcessFence>[0]["userWritableLocations"], granted: ReadonlyMap<string, WriteApprovalKind> = new Map()) => planProcessFence(
    {
      userWritableLocations,
      userDataPath: input.userDataPath,
      packageManagerCaches: caches.rules,
      sidecarEnv: input.sidecarEnv,
      addon: { packaged: electronNs.app.isPackaged, resourcesPath: process.resourcesPath, moduleDir, exists: existsSync },
      egressProxyPort,
      carriedWorkspaces: [...input.carriedWorkspaces, ...[...granted].filter(([, kind]) => kind === "directory").map(([directory]) => directory)],
      carriedNewPaths: [...input.carriedNewPaths, ...[...granted].filter(([, kind]) => kind === "new-path").map(([directory]) => directory)],
      engineConfigDirectory: input.engineConfigDirectory,
      engineStorage: input.engineStorage,
      standaloneConfigDirectory: input.standaloneConfigDirectory,
      ...(input.envFile ? { envFile: input.envFile } : {}),
      ...(input.carriedRewrites ? { carriedRewrites: input.carriedRewrites } : {}),
      // DESIGN-stored-credentials-fence §4.5:C1 的存放点与 T1 / P / T2 的表同一份清单
      homebrewFence, credentialStores: mainCredentialLayout(input.userDataPath).fence,
    },
    {
      homeDir: () => roots.home,
      codepuppyGlobalRoot,
      // `#1390`:应用状态根 = 冻结环境快照的 casBaseRoot(index.ts 在任何根消费方之前 initCodePuppyEnvironment,失败即 app.exit)。
      // 没有快照就没有可信的状态根 ⇒ 不做计划(fail-closed,与别的计划失败同一条「拒 fork」路),不拿 CODEPUPPY_GLOBAL_DIR 反推。
      appStateRoot: () => {
        const info = tryGetCodePuppyEnvironment()
        if (!info) throw new Error("process fence plan: alpha environment not initialized — the app state root is unknown, refusing to plan")
        return info.casBaseRoot
      },
      // `#1390`:必须是 fenceRealpath(它内部用 `.native`:libc realpath(3),归一大小写;JS 版 realpathSync 在 Electron 内嵌 node 里只解软链)。
      // D21:再按身份收成 seatbelt 认的那种写法(Electron 的 realpath 保留 /System/Volumes/Data 写法)。
      realpath: (p) => fenceRealpath(p),
      // `~/code-puppy` 是唯一允许 lazy 代建的目录(ADR-025);建不出来就让并集判它不存在 ⇒ planner 拒 fork。
      defaultWorkspace: () => ensureUserWorkspaceDir() ?? codepuppyUserWorkspaceDir(),
      // `#1394`:工作区清单从围栏写不到的真源读(<appData>/codepuppy-state/fence-workspaces/<env>.json,只有 main 写;
      // index.ts 在首次 fork 之前播种 / 装载,ipc.ts 随 renderer 的 store-set 更新)。electron store 那份(opencode.global.dat)
      // 住在 W3 之下、被围栏的引擎树写得了,**从此不再喂给围栏**。缺失 / 坏 ⇒ 抛 ⇒ planner 退到默认工作区并出声。
      readWorkspaces: () => {
        const info = tryGetCodePuppyEnvironment()
        if (!info) throw new Error("alpha environment not initialized — the workspace truth location is unknown")
        return readWorkspaceTruthOrThrow(layoutPaths(desktopUserDataPath()).workspaces, { readFileSync })
      },
      isDirectory: (p) => {
        try {
          return statSync(p).isDirectory()
        } catch {
          return false
        }
      },
      mkdirp: (p) => void mkdirSync(p, { recursive: true }),
      compile: trialCompileProfile,
      log: (line) => getLogger()?.log(line),
    },
  )
  // Discover from the existing fenced write set, before adding any global-bin permissions.
  const initial = makePlan([], [])
  const installations = readHomebrewInstallations(HOMEBREW_PREFIXES, processFenceWriteRules(initial.profile).allow)
  const protectedInstallations = planProtectedLocations(homebrewFenceLocations(installations), undefined, { realpath: (path) => fenceRealpath(path) }).configFence.filter((rule) => rule.kind !== "dat-files")
  const userLocations = planUserWritableLocations(locationInput)
  if (userLocations.excluded.length) getLogger()?.warn(`process fence: excluded fixed writable locations ${JSON.stringify(userLocations.excluded)}`)
  const helperProtection = planProtectedLocations([{ kind: "literal", path: packageManagerHelperPath(initial.addonPath) }], undefined, { realpath: (path) => fenceRealpath(path) }).configFence.filter((rule) => rule.kind !== "dat-files")
  // SPEC v9 BR-12 (design v8 RT2): the prepared LibreOffice runtime, its staging copies and the versions prepared later are
  // main's own program identity, like the helper; main pre-creates the folder because planProtectedLocations needs its parent.
  const { programs } = documentRuntimeLocations(input.userDataPath)
  mkdirSync(programs, { recursive: true })
  const runtimeProtection = planProtectedLocations([{ kind: "subpath", path: programs }], undefined, { realpath: (path) => fenceRealpath(path) }).configFence.filter((rule) => rule.kind !== "dat-files")
  const plan = makePlan([...protectedInstallations, ...helperProtection, ...runtimeProtection], userLocations.rules)
  const cancellation = new AbortController()
  // The Go query and main's own helper commands run under this generation's profile and command environment.
  const generation: ShellProbeFenceContext = { trustedRoots: { ...process.env }, profile: plan.profile, env: originalEnv, roots: { ...roots, stateHome: plan.roots.stateHome, engineConfigDirectory: input.engineConfigDirectory } }
  useGenerationFence(generation)
  let target: Awaited<ReturnType<typeof queryGoInstallTarget>> = null
  let projected = caches
  let pending: Promise<Readonly<Record<string, string>>> | undefined
  const refreshGoEnvironment = (): Promise<Readonly<Record<string, string>>> => {
    if (target) return Promise.resolve(projected.cacheEnv)
    if (pending) return pending
    pending = queryGoInstallTarget(generation, dirname(caches.env.GOCACHE!), (reason) => getLogger()?.warn(reason), cancellation.signal).then((found) => {
      target = found
      if (found) {
        projected = prepareCaches(found.directory)
        // Keep a configured GOBIN native, so later go env -w changes remain visible.
        if (found.configured) { delete projected.env.GOBIN; delete projected.cacheEnv.GOBIN }
      }
      return projected.cacheEnv
    }).finally(() => { pending = undefined })
    return pending
  }
  await refreshGoEnvironment()
  Object.assign(input.sidecarEnv, projected.env)
  // The R7-verified R1/R3 fixed table: the write scope reports these targets as "fixed" (R6).
  return { ...plan, revise: (granted) => makePlan([...protectedInstallations, ...helperProtection, ...runtimeProtection], userLocations.rules, granted), fixedWritable: userLocations.rules, eligibility: locationInput.eligibility, homebrewInstallations: installations, cacheEnv: projected.cacheEnv, refreshGoEnvironment, cancelGoQuery: () => cancellation.abort() }
}

/**
 * #1761 §4.8: a build without document resources still starts; the document tool then reports the missing projection. Packaging
 * already refuses a package without them (afterPack), so at run time this is a dev tree whose assets were not built: an info line.
 * #1882 R-04: reads only this generation's resolved root; source-only has no generated descriptor, so no document bootstrap.
 */
function forkDocumentBootstrap(userDataPath: string, resources: DesktopResources) {
  if (!resources.generatedAssets) {
    getLogger()?.log("document resources: this generation reads tracked sources only (no generated assets)")
    return undefined
  }
  try {
    // The resolved root mirrors the packaged Resources layout (packaged, fixture and the assembled dev tree alike).
    return documentBootstrap({ userData: realpathSync(userDataPath), resourcesRoot: resources.resourcesRoot, packaged: true, platform: process.platform, manifest: readPinnedFiles() })
  } catch (error) {
    getLogger()?.log(`document resources unavailable for this generation: ${serializeError(error).message}`)
    return undefined
  }
}

export function getDefaultServerUrl(): string | null {
  const value = getStore().get(DEFAULT_SERVER_URL_KEY)
  const url = typeof value === "string" ? value : null
  if (url && isEphemeralLocalServerUrl(url)) {
    // REQ-042(REQ-040 收尾):陈旧「具体端口本地 URL」默认的丢弃必须留痕(反静默,B11 纪律)且删键——
    // 否则该键永留 store、每次开机重判。set-default 写入时不拦(彼时 URL 真活),只在冷启动读取处治理。
    getLogger().log(
      `[server] discarding stale local default server url (${url}) — embedded sidecar port is random per launch; falling back to live sidecar (stale key removed)`,
    )
    getStore().delete(DEFAULT_SERVER_URL_KEY)
    return null
  }
  return url
}

export function setDefaultServerUrl(url: string | null) {
  if (url) {
    getStore().set(DEFAULT_SERVER_URL_KEY, url)
    return
  }

  getStore().delete(DEFAULT_SERVER_URL_KEY)
}

export function resolveShellProbeRoots(input: { env: Record<string, string | undefined>; home: string; userDataPath: string }): Pick<ShellProbeFenceContext, "roots" | "env" | "trustedRoots"> & { engineStorage: EngineStoragePaths; standaloneConfigDirectory: string } {
  const exported = usableExportedPaths({ env: input.env, home: input.home, log: (line) => getLogger()?.warn(line) })
  const engineStorage = resolveEngineStoragePaths({ packaged: electronNs.app.isPackaged, channel: CHANNEL, env: exported.env, home: exported.home, userDataPath: input.userDataPath })
  const roots = { ...resolveEngineRoots(exported.env, exported.home), dataHome: engineStorage.dataHome, cacheHome: engineStorage.cacheHome }
  const stateHome = engineStorage.stateHome
  const engineConfigDirectory = engineStorage.config
  return { roots: { ...roots, stateHome, engineConfigDirectory }, trustedRoots: { ...input.env }, engineStorage, standaloneConfigDirectory: standaloneOpenCodeConfigDirectory(exported.env, exported.home), env: {
    ...minimalProbeEnv(exported.env), HOME: roots.home,
    XDG_CONFIG_HOME: roots.configHome, XDG_DATA_HOME: roots.dataHome, XDG_CACHE_HOME: roots.cacheHome, XDG_STATE_HOME: stateHome,
    OPENCODE_CONFIG_DIR: engineConfigDirectory,
    ...(exported.env.BUN_INSTALL ? { BUN_INSTALL: exported.env.BUN_INSTALL } : {}),
    ...Object.fromEntries(["OPENCODE_CONFIG", "OPENCODE_DB"].flatMap((key) => exported.env[key] === undefined ? [] : [[key, exported.env[key]!]])),
  } }
}

export async function prepareShellProbeFence(): Promise<ShellProbeFenceContext> {
  const userDataPath = electronNs.app.getPath("userData")
  const info = tryGetCodePuppyEnvironment()
  if (!info) throw new Error("shell probe fence: application environment not initialized")
  // A probe may not take the engine planner's missing-truth fallback.
  readWorkspaceTruthOrThrow(layoutPaths(desktopUserDataPath()).workspaces, { readFileSync })
  capturePackageManagerUserEnvironment(userDataPath, process.env)
  const snapshot = resolveShellProbeRoots({ env: { ...process.env }, home: homedir(), userDataPath })
  const port = process.platform === "darwin" ? (await ensureEgressPolicyProxy()).port : undefined
  const env = { ...snapshot.env, ...(port === undefined ? {} : sidecarEgressProxyEnv(port)) }
  // `#1899`: the planner projects the sidecar's package-manager caches into the env it is handed; that projection is the
  // sidecar's, so the probe context keeps its own copy.
  const fence = await planProductionFence({ userDataPath, engineStorage: snapshot.engineStorage, standaloneConfigDirectory: snapshot.standaloneConfigDirectory, sidecarEnv: { ...env }, egressProxyPort: port, carriedWorkspaces: [], carriedNewPaths: [], engineConfigDirectory: snapshot.roots.engineConfigDirectory, ...(userEnvFile(process.env) ? { envFile: userEnvFile(process.env) } : {}) })
  return { ...snapshot, env, profile: fence?.profile ?? "" }
}

/** Startup: a failing preparation (planning, proxy, truth) must not end startup; preferAppEnv then skips only the login-shell merge. */
export async function startupShellProbeFence(): Promise<ShellProbeFenceContext | undefined> {
  try {
    return await prepareShellProbeFence()
  } catch (error) {
    getLogger()?.error(`shell probe fence unavailable — starting without the login-shell environment: ${error instanceof Error ? error.message : String(error)}`)
    return undefined
  }
}

export function preferAppEnv(userDataPath: string, probe: ShellProbeFenceContext | undefined, onApplied: () => void = () => {}) {
  // Without a probe fence the trusted roots still come from the same resolver; only the login-shell probe/cache merge is skipped.
  const context = probe ?? { ...resolveShellProbeRoots({ env: { ...process.env }, home: homedir(), userDataPath }), profile: "" }
  const userEnvironment = capturePackageManagerUserEnvironment(userDataPath, process.env)
  const apply = (source: Record<string, string>) => {
    // A default injected into the probe is not a user export when it comes back through env -0/cache.
    const inherited = Object.fromEntries(Object.entries(source).filter(([key]) => key !== "BUN_INSTALL"))
    applyTrustedShellEnvironment(process.env, inherited, context)
    if (userEnvironment.bunInstall === null) delete process.env.BUN_INSTALL
    else process.env.BUN_INSTALL = userEnvironment.bunInstall
    onApplied()
  }
  apply({})
  const logger = getLogger()
  const logShellEnvCache = (message: string, extra?: Record<string, unknown>) => write("main", message, extra)
  const shell = process.platform === "win32" || !probe ? null : getUserShell()
  // 1. Login-shell env first -- a real `export` wins over the secrets file and ordinary defaults;
  //    the websearch capability controls below are explicit local sovereignty overrides.
  // B1:缓存命中 → 0ms 套用 + 后台异步真探测(成功即更新缓存、按「真 export 赢」套差异,新值下次
  // fork 生效);未命中(首启/换 shell)→ 同步探测一次(fork 前必须有 PATH 等,宁可首启慢一次)。
  if (shell) {
    const cached = readShellEnvCache(userDataPath, shell, logShellEnvCache)
    if (cached) {
      apply(cached)
      logger.log(`[server] Shell env from cache (${Object.keys(cached).length} vars) — refreshing in background`)
      void probeShellEnvAsync(shell, context)
        .then((fresh) => {
          if (!fresh) return
          // REQ-098 #301:新鲜异步探测结果同样要剥离会话级控制键(CODEPUPPY_GLOBAL_DIR / OPENCODE_CONFIG_DIR
          // / CODEPUPPY_OPENCODE_HOME…),否则用户 rc 里的显式 export 会在环境冻结后覆盖 process.env,让根漂移
          // 并随 fork 传进 sidecar。此前仅缓存读路径净化,fresh 路径漏网(与冻结快照形成双真源)。
          const { env: cleanFresh, stripped } = sanitizeCachedShellEnv(fresh, userDataPath)
          if (stripped.length > 0)
            logger.log(
              `[server] [req301] stripped session-control keys from refreshed shell env: ${stripped.join(", ")}`,
            )
          writeShellEnvCache(userDataPath, shell, cleanFresh, logShellEnvCache)
          apply(cleanFresh)
          logger.log(`[server] Shell env refreshed in background (${Object.keys(cleanFresh).length} vars)`)
        })
        .catch(() => {})
    } else {
      // `#1899` R1:the cold-start probe goes through the same sanitize as the cache read and the background refresh,
      // so a session-control key the rc exports is dropped on all three paths, not only after the first relaunch.
      const probed = loadShellEnv(shell, logger, context)
      const clean = probed ? sanitizeCachedShellEnv(probed, userDataPath) : undefined
      if (clean && clean.stripped.length > 0)
        logger.log(`[server] [req301] stripped session-control keys from probed shell env: ${clean.stripped.join(", ")}`)
      apply(clean?.env ?? {})
      if (clean) writeShellEnvCache(userDataPath, shell, clean.env, logShellEnvCache)
    }
  }
  // 2. Fill missing API keys (EXA_API_KEY, *_API_KEY, ...) from the codepuppy.env secrets file, so app
  //    users never have to touch ~/.zshrc. Never overrides anything already set in step 1.
  loadCodePuppySecrets(userDataPath, logger)
  // 3. Desktop defaults(set-if-unset:用户 shell 的显式 export 优先)。两个桌面开关(文件监听默认开,B12 拍板 2026-07-05「外部变更感知」;
  // models.dev 拉取默认关,国内网络超时、随包快照够用,T1.7 / C4)的缺省 `#1698` 起只在 engineDesktopToggles(engine-server-options.ts,
  // 启动文档构建器在 main 调,结果进文档的 `engine`)里:没设 = 缺省。这里不再把缺省值写进环境 —— 引擎内核不读这两个名字(H1),
  // sidecar 读文档。v1 时代这里另写的 OPENCODE_CLIENT=desktop(→ `app.name`)、OPENCODE_EXPERIMENTAL_ICON_DISCOVERY、OPENCODE_ENABLE_EXA
  // 默认值、外部生态的两个 flag(→ 注入的移除指令)在 2.x 无读者,已删除(清点表 E2)。
}

// REQ-236 §2.1-1(`#1562`):最近一次 fork 时写进 {file:} 通道的凭据名。续期热应用据它判「凭据在场性
// 变没变」(codepuppy-secret-files.applyPlatformCredentialsHot);还没 fork 过 = undefined。


// SPEC-engine-config-fence BR-03:当前这一代的显式文件监听(main 里跑)。fork 抛出时当场停;下一次 spawn 也先停掉上一份(兜底)。


export function forkedSecretNames(purpose: EnginePurpose = "interactive"): ReadonlySet<string> | undefined {
  return engineState(purpose).forkedSecrets
}

export async function spawnLocalServer(
  hostname: string,
  port: number,
  password: string,
  options: SpawnLocalServerOptions,
) {
  // REQ-053 `#982`: refuse fork unless this generation credited a dangling sweep
  // (boot / respawn). Fail closed before secrets sync or utilityProcess.fork.
  const purpose = options.purpose ?? "interactive"
  const circuit = hostCodeSupervisor()
  const generation = options.generation ?? 0
  const state = engineState(purpose)
  const serviceName = purpose === "interactive" ? SIDECAR_SERVICE_NAME : SIDECAR_SERVICE_NAME + " (automation)"
  if (purpose === "interactive") consumeDanglingSweepCredit()
  configureUserDataPath(options.userDataPath)
  clearOfficialConnectorRuntime(state.officialRuntime)

  // A6: mirror the secret env vars into the {file:} channel on EVERY fork (login/logout/key changes
  // respawn the sidecar through here, so the files always track the current auth/BYOK state), then
  // fork with the allowlisted env — secrets never enter the sidecar's process.env. Loud on failure:
  // without the files, the platform/BYOK providers silently vanish from the picker (anti-B11).
  try {
    // REQ-226 (`#1343`): off-catalog custom-provider keys go keychain store → key file directly (no env
    // hop): the set is "ids in the custom-provider TRUTH file ∩ ids in the store", named custom-provider--<id>.
    // `#1392`: the ids come from `<appData>/codepuppy-state/custom-providers/<env>.json` (custom-provider-records.ts,
    // the same reader the sidecar's buildCodePuppyModelConfig uses), never from codepuppy.jsonc. Without an alpha environment
    // root the truth location is unknown (unit-test forks) ⇒ nothing to materialize — same tolerance as the
    // registryChannel lookup further down.
    const customSecrets =
      tryGetCodePuppyEnvironment() || process.env.CODEPUPPY_GLOBAL_DIR
        ? customProviderSecretValues(readCustomProviderRecords((line) => getLogger()?.warn(line)).map((record) => record.id))
        : {}
    logIgnoredConfigRecordsOnce()
    const sync = syncSecretFiles(options.userDataPath, process.env, customSecrets)
    state.forkedSecrets = new Set(sync.written)
    getLogger()?.log(`codepuppy-secrets sync: wrote [${sync.written.join(", ")}] removed [${sync.removed.join(", ")}]`)
    // REQ-076 T2(ADR-026 §5,C28 反 placebo):0600/0700 在 NTFS 近乎 no-op —— 密钥文件的
    // owner-only 保证在 Windows 缺位(icacls ACL 待 T3 拍板)。loud,不静默装样子。
    if (!posixModesEffective())
      getLogger()?.warn(
        "codepuppy-secrets: POSIX 0600/0700 权限位在 Windows(NTFS)不生效 —— 密钥文件暂无 owner-only 保证(icacls ACL 待 REQ-076 T3 拍板)",
      )
  } catch (error) {
    // #223 对抗审计(2026-07-25):这里以前只 log 就继续 fork —— 登出时删不掉旧 token 文件的话,
    // 下面的主权闸读到陈旧文件仍判 `platformPays=true`,新 sidecar 带着**已作废的 token** 注册云
    // 工具;反向地,登录时写文件失败会静默回落 keyless。两者都破坏登录态迁移不变量。密钥文件是
    // fork 的前置条件而不是尽力而为的副作用 ⇒ fail closed:拒绝本次 fork,让两个调用点(boot /
    // respawn,index.ts)照既有路径发布 generation failed。
    getLogger()?.error("codepuppy-secrets sync FAILED — refusing to fork the sidecar (fail closed)", error)
    throw new Error(`codepuppy-secrets sync failed — sidecar fork refused: ${serializeError(error).message}`)
  }

  // REQ-237 `#1555`(方案 req236 §2.4):把当刻的已下载目录钉成「已应用目录」—— 引擎模型配置
  // (buildCodePuppyModelConfig,含下面的出网放行派生)与 picker 只读这一份,刷新器在后台怎么改 LKG 都不会让
  // 两边分叉。这里只读写本机文件,不碰网络:目录请求挂死不影响 fork。写失败与密钥文件同一条 fail-closed 路径。
  try {
    pinAppliedCatalog(options.userDataPath, options.generation ?? 0)
  } catch (error) {
    getLogger()?.error("applied model catalog pin FAILED — refusing to fork the sidecar (fail closed)", error)
    throw new Error(`applied model catalog pin failed — sidecar fork refused: ${serializeError(error).message}`)
  }

  // B6(=G1):解析 @codepuppy/ext 插件目录,经 StartCommand 传 sidecar(不走 env,免动 A6 白名单)。
  // 缺文件 loud warn(anti-B11:否则表现为「codepuppy_ping 工具静默不在」);CODEPUPPY_EXT_DISABLE=1 静默跳过。
  const ext = resolveExtPluginPath({
    packaged: electronNs.app.isPackaged,
    resourcesPath: process.resourcesPath,
    moduleDir: dirname(fileURLToPath(import.meta.url)),
    disabled: process.env.CODEPUPPY_EXT_DISABLE === "1",
    exists: existsSync,
  })
  if (ext.path) getLogger()?.log("codepuppy-ext: loading plugin bundle", { path: ext.path })
  else if (ext.reason?.includes("CODEPUPPY_EXT_DISABLE")) getLogger()?.log("codepuppy-ext: disabled by CODEPUPPY_EXT_DISABLE")
  else getLogger()?.warn(`codepuppy-ext: NOT loaded — ${ext.reason}`)

  // REQ-065:出厂技能 reconcile 已上移至 boot(index.ts,truth reconcile 之前)—— skills.paths
  // 直指 app 资源、codepuppyGlobalRoot() 不再落出厂链;fork 前无需重复(app 路径仅跨重启变化)。

  // REQ-159:围栏计划在 fork **之前**做(试编译失败 / 模块缺失 / 默认工作区不在 ⇒ 抛 ⇒ 这一代被拒,
  // 与上面 codepuppy-secrets sync 失败同一条 fail-closed 路径)。env 先算好:计划要读的 XDG_* / HOME
  // 必须是 sidecar 将拿到的那一份,不是 main 自己的 process.env。
  capturePackageManagerUserEnvironment(options.userDataPath, process.env)
  const sidecarEnv = createSidecarEnv(process.env, { packaged: electronNs.app.isPackaged })
  // DESIGN-domestic-cloud-connectivity §4.8:随包 ripgrep 的目录追加在 PATH 末尾 —— 用户自己装的 rg 照旧优先;没有时引擎的 which
  // 找到随包这一份,不再从 GitHub 下载。它因此也在用户 shell 命令与 MCP 子进程的 PATH 末尾(只在用户没有 rg 时被用到)。
  sidecarEnv.PATH = [sidecarEnv.PATH, join(resourcesRoot(), "ripgrep")].filter(Boolean).join(delimiter)
  // REQ-236 `#1575`(方案 §2.4 第 4 条):工具策略按登录账户分区。ext 读启动文档的 policy.account 选分区,缺席 = anonymous(未登录)。
  // 值是「本安装随机标识 + 账户标记」的哈希,不是凭据:混入安装标识后同一账户在另一台安装上是另一个值,不能据它跨安装关联。只由这里按
  // 当刻登录态算 —— shell 导出的同名变量选不了分区;账户或安装标识取不到都不给。登录、登出、换号都会重新 fork(codepuppy-auth 的
  // identity-change),fork 时算一次即可。`#1698`:不再写进 sidecar env(第三方 MCP / LSP / shell 子进程从此拿不到它)。
  const accountTag = getAuthIdentityTag()
  const installation = installationMachineId()
  const policyAccount = policyAccountPartition(accountTag, installation)
  // REQ-137 `#1379`:这一代的 BYOK 放行集合。平台无关(代理只在 darwin 起,但「放行集合 = 这一代的配置」
  // 这条不该长两个样子),排在密钥文件落定之后、fork 之前。
  const endpointRoute = refreshConfiguredEgressDestinations(options.userDataPath)
  // REQ-137:策略代理先于计划 —— 端口要渲染进 profile(N4)并改写进 sidecar env。起不来 = 拒 fork(fail-closed)。
  // 只在 darwin:围栏只在那里;别的平台既没有强制层也不装策略层(sidecar env 的代理变量照旧 = 用户导出的值)。
  const originalProxies = await egressProxyEnvFor(["https://registry.npmjs.org", "https://github.com"])
  let egressProxyPort: number | undefined
  if (process.platform === "darwin") {
    try {
      egressProxyPort = (await (options.egressProxy ?? ensureEgressPolicyProxy)()).port
    } catch (error) {
      getLogger()?.error("network egress policy proxy FAILED to start — refusing to fork the sidecar (fail closed; a fenced engine with no door out must not start)", error)
      throw new Error(`network egress policy proxy failed to start — sidecar fork refused: ${serializeError(error).message}`)
    }
    Object.assign(sidecarEnv, sidecarEgressProxyEnv(egressProxyPort))
  } else {
    // The instance-private MCP proxy is also used where the process-wide fence/proxy is absent.
    await (options.egressProxy ?? ensureEgressPolicyProxy)()
  }
  // `#1667`(基线 S2 / S7):会话库与全局配置目录由 main 算(与 db-safety / mcp-default-deny 同一推导),显式进 `start()` 的选项。
  // 数据目录里的独立 OpenCode `auth.json` 会在 OpenCode 2 第一次跑导入迁移时进凭证表 ⇒ 拒 fork(fail-closed,原因可读)。
  // 每种运行形态都查,对着引擎这次真要打开的库与数据目录:非打包态(`bun run dev`)的引擎同样读真实数据目录,
  // `OPENCODE_DB=<旧库副本>` 时同样会补跑导入迁移(审计 R1 第 1 条)。
  // `#1698`(编排器 2026-11-13 裁决):文档的路径字段只收绝对路径 —— 用户导出的相对路径变量(含 `.`)与相对的 HOME 当没设、回到缺省
  // 并记一行(codepuppy-bootstrap-build.ts 的 usableExportedPaths),不在 fork 前中止启动。会话库、数据根、全局配置目录、初始目录都按它推导。
  const exported = usableExportedPaths({
    env: { ...sidecarEnv, CODEPUPPY_USER_WORKSPACE_DIR: process.env.CODEPUPPY_USER_WORKSPACE_DIR },
    home: homedir(),
    log: (line) => getLogger()?.warn(line),
  })
  // 被忽略的变量在 sidecar 的环境里也当没设:引擎(上游在模块装载时按 XDG_* / HOME 算自己的根)与启动文档看到的是同一个「没设」。
  // HOME 不留空(子进程 —— git、shell —— 要它),写成与文档同一个回退值(系统账户的主目录,Node 在 HOME 未设时的同一来源)。
  for (const name of ["OPENCODE_CONFIG_DIR", "XDG_CONFIG_HOME", "XDG_DATA_HOME"])
    if (sidecarEnv[name] !== undefined && exported.env[name] === undefined) delete sidecarEnv[name]
  if (sidecarEnv.HOME !== undefined && sidecarEnv.HOME !== exported.home) sidecarEnv.HOME = exported.home
  const engineStorage = resolveEngineStoragePaths({ purpose, packaged: electronNs.app.isPackaged, env: exported.env, home: exported.home, channel: CHANNEL, userDataPath: options.userDataPath })
  const databasePath = engineStorage.database
  // #2004 item 14: the user's own environment, before the engine's storage (here) and the fence's caches (planProductionFence) point
  // at the app — what an approved installer runs with outside the fence (package-manager-execution.ts).
  const userEnvironment = { ...sidecarEnv }
  Object.assign(sidecarEnv, { XDG_DATA_HOME: engineStorage.dataHome, XDG_CACHE_HOME: engineStorage.cacheHome, XDG_STATE_HOME: engineStorage.stateHome, OPENCODE_CONFIG_DIR: engineStorage.config })
  const refusal = await legacyCredentialImportRefusal({ dataDir: engineStorage.data, databasePath })
  if (refusal) throw new Error(refusal)
  // `#1698`(DESIGN-upgrade-bootstrap-config §4.2 / §4.4):这一代交给 sidecar、ext 与引擎的决定收成一份启动文档,随 start 消息走,
  // 不进环境。构建失败(结构性缺陷,例如资源根 realpath 失败)⇒ 抛 ⇒ 与上面各项同一条拒 fork 路。
  // #397:catalog 通道在 MAIN 侧从冻结快照取 —— sidecar 进程没有快照。tryGet 仅为纯单测兜底(缺省 → sidecar loud 跳过 override 注入)。
  const registryChannel = tryGetCodePuppyEnvironment()?.registryChannel
  if (!registryChannel)
    getLogger()?.warn("alpha environment not initialized at sidecar spawn — disabled-override injection will be skipped")
  // #1760: the launcher descriptor consumes this fork's #1759 location binding, so the fence is planned before the document.
  const engineConfigDirectory = engineStorage.config

  let fence: PlannedFence | undefined
  try {
    fence = await (options.planFence ?? planProductionFence)({ userDataPath: options.userDataPath, engineStorage, standaloneConfigDirectory: standaloneOpenCodeConfigDirectory(exported.env, exported.home), sidecarEnv, egressProxyPort, carriedWorkspaces: options.fenceRun?.carriedWorkspaces() ?? [], carriedNewPaths: options.fenceRun?.carriedNewPaths() ?? [], carriedRewrites: (path) => options.fenceRun?.generationsRewrite(path) ?? false, engineConfigDirectory, ...(userEnvFile(process.env) ? { envFile: userEnvFile(process.env) } : {}) })
  } catch (error) {
    getLogger()?.error("process fence plan FAILED — refusing to fork the sidecar (fail closed; an unfenced engine must not start)", error)
    throw new Error(`process fence plan failed — sidecar fork refused: ${serializeError(error).message}`)
  }
  if (fence && options.fenceRun && !fence.workspaces)
    throw new Error("process fence plan carries no workspace list — this generation's W1 could not join the run's writable history, sidecar fork refused")
  if (!fence && process.platform === "darwin")
    throw new Error("process fence plan returned nothing on darwin — sidecar fork refused (an unfenced engine must not start)")
  if (fence?.configFenceRoots) state.plannedConfigFenceRoots = fence.configFenceRoots
  // #1859:插件数据根在 fork 之前定下,按与启动文档同一个主目录(exported.home)推导 —— Windows 默认没有 HOME,
  // 拿 sidecarEnv.HOME 推导会在 fork 之后抛 ERR_INVALID_ARG_TYPE,留下一个永远等不到 start 的子进程。
  const pluginDataHome = engineStorage.dataHome
  // DESIGN-local-plugin-install §4.16:命令来源的查找子进程用这一代的同一组 CF 规则与同一个代理端口;C1 另含主进程实际加载的自定义 env 文件。
  if (fence?.configFence && egressProxyPort !== undefined) {
    const envFile = userEnvFile(process.env)
    // 求不出凭据存放点的真实路径时不影响本代引擎;查找命令随后如实报「围栏未就绪」,不退回无围栏执行。
    try {
      configureCommandSourceFence({ egressProxyPort, configFence: fence.configFence, credentialStores: planCredentialStores([...mainCredentialLayout(options.userDataPath).fence, ...(envFile ? [{ path: envFile, kind: "file" as const }] : [])], { realpath: (path) => fenceRealpath(path) }) })
    } catch (error) {
      getLogger()?.warn(`plugin command source fence could not be prepared: ${serializeError(error).message}`)
    }
  }
  // #1760 §4.3: R1 locations as #1759 bound them for this fork (its R2 projection); win32 keeps whatever the fence code returns.
  // #1882 R-04:documents / launchers / Office 声明与本代其余资源读取共用这一次解析。
  const resourceSource = options.resources ?? defaultDesktopResourceSource({ packaged: electronNs.app.isPackaged })
  const resources = forkDesktopResources(resourceSource)
  // #1891: verified before the document carries it — the fence runs this Node for every sandboxed Node child.
  const launcher = await forkLauncherAuthority({
    userData: realpathSync(options.userDataPath),
    resources,
    required: desktopResourcesRequired(resourceSource),
    pins: readPinnedFiles(),
    packageManagerEnv: fence?.cacheEnv ?? {},
    stateHome: mainStateHome(),
    log: (line) => getLogger()?.warn(line),
  })
  const bootstrap = buildCodePuppyBootstrap({
    purpose,
    endpointRoute,
    userDataPath: options.userDataPath,
    globalRoot: codepuppyGlobalRoot(),
    userConfig: codepuppyJsoncPath(),
    initialDirectory: codepuppyUserWorkspaceDir(exported.env, exported.home),
    databasePath,
    engineConfigDirectory,
    engineStorage,
    standaloneConfigDirectory: standaloneOpenCodeConfigDirectory(exported.env, exported.home),
    extPluginPath: ext.path,
    // #1565:引擎在四个文档工具连上之前,用这份随包清单给出它们的声明定义(packages/core/src/mcp/codepuppy-first-party-mcp.ts)。
    // 与写策略(ext-mcp-policy)一样按资源根的 realpath 解析,配置里那四条命令才能逐 token 对上。
    // source-only 没有生成的声明:路径照给(启动文档要求绝对路径),引擎读不到即不发布声明。
    officeMcpManifest: resources.officeMcpManifest ?? join(resources.resourcesRoot, "office-mcp", "tools.json"),
    registryChannel,
    policyAccount,
    egressProxyPort,
    // `#1889`: no factory-skill bypass any more; first-party skills reach the engine as preinstalled packages.
    factorySkillDirs: [],
    env: process.env,
    log: (line) => getLogger()?.warn(line),
    sidecarGeneration: options.generation ?? 0,
    documents: forkDocumentBootstrap(options.userDataPath, resources),
    ...(launcher ? { launchers: launcher.environment } : {}),
  })
  // #1775 consumes FIRST-PARTY-CACHE-v2.2 and, for the attachment duration, the same launcher recipe entry; #1760 owns both producers.
  publishVideoEnvironment(bootstrap, launcher && ((id, signal) => launcher.prepareBundledEntry(pinnedFileAuthority(options.userDataPath), VIDEO_DECLARATION_ID, id, signal)))
  // #1889: main-side package projections render app-owned path slots from this same document (fork-bootstrap.ts).
  recordForkBootstrap(bootstrap)

  const packageManagerEnvironment = { ...sidecarEnv, ...fence?.cacheEnv }
  for (const [key, value] of Object.entries(originalProxies)) {
    if (value === undefined) delete packageManagerEnvironment[key]
    else packageManagerEnvironment[key] = value
  }
  // Lazy import keeps the virtual scanner in the production build, out of ordinary server-test startup.
  let packageManagers: ReturnType<typeof import("./package-manager-execution").openPackageManagerGeneration> | undefined
  const packageManagerControl: import("../../../ext/host/main/codepuppy-sidecar-messages").PackageManagerControlHandler = async (request) => {
    if (exited || !fence || egressProxyPort === undefined) return { ok: false, error: "unavailable" }
    if (request.op === "authorize") Object.assign(packageManagerEnvironment, await (fence.refreshGoEnvironment?.() ?? Promise.resolve(fence.cacheEnv ?? {})))
    if (!packageManagers) {
      const { openPackageManagerGeneration } = await import("./package-manager-execution")
      // A generation can exit while its first authorization is awaiting a Go query/import.
      if (exited) return { ok: false, error: "unavailable" }
      packageManagers ??= openPackageManagerGeneration({
        env: packageManagerEnvironment, userEnv: userEnvironment, installations: fence.homebrewInstallations ?? [], port: egressProxyPort, addon: fence.addonPath,
        // #2000 U-53: installed connectors' declared add-on commands, run on the same bundled runners as the connectors.
        addons: () => declaredAddonCommands(readRuntimeSnapshot(codepuppyGlobalRoot())),
        runners: () => (launcher ? launcher.resolveAssets() : Promise.reject(new Error("this build has no bundled connector launchers"))),
      })
    }
    return packageManagers.control(request)
  }
  const sidecar = join(dirname(fileURLToPath(import.meta.url)), "sidecar.js")
  rotateServerLogs(engineStorage)
  const runtimeGeneration = tryGetCodePuppyEnvironment() ? restoreCommittedOfficialConnectors(purpose) : []
  state.officialRuntime = runtimeGeneration
  // I-11(design v9 §4.4):官方配方的可运行性进了允许集;fork 之前等这次恢复带来的重发落盘,新一代的 Location 才读到它。
  if (tryGetCodePuppyEnvironment()) await officialAvailabilityPublished()
  // SPEC-engine-config-fence BR-03(DESIGN-engine-config-fence §4.4、§5):显式文件、模型底表与种子 codepuppy.jsonc 由 main 按这一份启动文档
  // 写(sidecar 只读,这些位置在围栏里写不到);没有模型底表的一代删掉上一代留下的 models.json。合成排在 fork 之前的最后一步:上面的官方
  // 连接器恢复会改写 codepuppy.jsonc(这一代的 {file:} 引用)与允许集,显式文件必须由改写之后的内容合成,不能指望监听去追。计划围栏不读这
  // 几个文件(受保护目录由计划器自己预建)。写或删失败 ⇒ 先清掉这一代的官方连接器运行期目录,再与密钥文件、已应用目录同一条路径拒绝 fork,
  // 不退回 sidecar 里写。写完即起显式文件的监听(codepuppy.jsonc 手改、main 装技能 ⇒ 重写,引擎不重启就生效),本代子进程退出时停。
  // 实现期修订 1:读不出的条目、软链条目每代只记一次(拉取每次装载都来)
  const credentialLines = new Set<string>()
  const credentialLog = (line: string) => {
    if (credentialLines.has(line)) return
    credentialLines.add(line)
    getLogger()?.warn(line)
  }
  let engineConfig: ReturnType<typeof writeEngineConfigForFork>
  try {
    const { normalizeEngineConfigDocument } = await import("virtual:opencode-server")
    engineConfig = writeEngineConfigForFork(bootstrap, buildCredentialTable(bootstrap.paths.userData, credentialLog), normalizeEngineConfigDocument, cloudAccessState())
  } catch (error) {
    clearOfficialConnectorRuntime(runtimeGeneration)
    const message = serializeError(error).message
    getLogger()?.error(`[I-13] engine config files could not be written — refusing to fork: ${message}`)
    throw new Error(`engine config files could not be written — sidecar fork refused: ${message}`)
  }
  if (engineConfig.files.userError)
    getLogger()?.warn(`[alpha-code#1667] ${bootstrap.paths.userConfig} is not valid (${engineConfig.files.userError}); the engine sees only Code Puppy's explicit layer`)
  engineConfig.files.diagnostics?.forEach(line => getLogger()?.warn(line))
  state.explicitConfigWatch?.()
  const stopExplicitConfigWatch = watchExplicitSources({ ...engineConfig.watch, log: (line) => getLogger()?.warn(line) })
  state.explicitConfigWatch = stopExplicitConfigWatch
  const spawned = (() => {
    try {
      const cwd = ensureEngineScratchCwd(options.userDataPath)
      const files = pinnedFileAuthority(options.userDataPath)
      const child = (options.fork ?? electronNs.utilityProcess.fork)(sidecar, [], {
        cwd,
        env: sidecarEnv,
        serviceName,
        stdio: "pipe",
      })
      return { child, files }
    } catch (error) {
      clearOfficialConnectorRuntime(runtimeGeneration)
      stopExplicitConfigWatch()
      if (state.explicitConfigWatch === stopExplicitConfigWatch) state.explicitConfigWatch = undefined
      throw error
    }
  })()
  const child = spawned.child
  let exited = false
  let readyReceived = false
  const terminate = () => {
    if (exited) return
    if (!child.pid) { child.kill(); return }
    try { process.kill(child.pid, "SIGKILL") }
    catch (error) { if (!(error instanceof Error) || !("code" in error) || error.code !== "ESRCH") throw error }
  }
  circuit?.start(purpose, generation, terminate)
  ++state.writeScopeRevision
  // #613:ready IPC 带回的注入失败。在此立即 error(main 侧无条件可观测,不依赖后续健康结果),
  // 并随返回值交给终态生产者(armBoot/armRespawnGenerationTerminal)发布 "injection-failed"。
  let injectionFailure: { message: string; stack?: string } | undefined
  const exit = defer<number>()

  const onProcessGone = (_event: unknown, details: Details) => {
    if (details.type !== "Utility" || details.name !== serviceName) return
    options.onStderr?.(`utility process gone reason=${details.reason} exitCode=${details.exitCode}`)
  }

  electronNs.app.on("child-process-gone", onProcessGone)
  // REQ-159 `#1322`:探针请求簿。sidecar 收到 write-probe 命令即同步回一条 write-probe-result;这里按 id 对号。
  // 子进程退出 ⇒ 在途请求全部答 unknown(不是「拒绝」,也不是「可写」)。
  // design §4.6: every main → sidecar control message (SidecarControlMessage) goes through this one typed port.
  const control: SidecarControlPort = { post: (message) => child.postMessage(message) }
  child.on("exit", () => proxyControls.delete(control))
  const projectConfigViews = createProjectConfigViewRequester((command) => control.post(command))
  const writeProbes = createWriteProbeRequester((command) => control.post(command))
  const fenceRevisions = createFenceRevisionRequester((command) => control.post(command))
  let fenceRevision = 0
  let revisionQueue = Promise.resolve()
  const grantedDirectories = new Map<string, WriteApprovalKind>()
  const granting = new Map<string, Promise<WorkspaceWriteGrantResult>>()
  publishPluginDataHome(pluginDataHome)
  publishPluginEnvironment(sidecarEnv)
  // The one source of this generation's write roots: the exact profile bytes it applies, parsed by the renderer's
  // module (its allow rules and, after them, the protected deny blocks). An unrecognised form leaves this undefined, and
  // scope queries then fail closed and profile revisions are disabled.
  let writeRules: ProcessFenceWriteRules | undefined
  try {
    writeRules = fence ? processFenceWriteRules(fence.profile) : undefined
  } catch (error) {
    getLogger()?.warn(`process fence: cannot read this generation's write rules — runtime grants are disabled for it: ${serializeError(error).message}`)
  }
  // A scope is active only after the new file worker is ready and the sidecar acknowledged its profile.
  const inFlight = (path: string) => [...granting].find(([pending]) => fenceNameKey(pending) === fenceNameKey(path))?.[1]
  const generationWrites: SidecarListener["generationWrites"] = (path, kind = "directory") => !writeRules || processFenceRulesCover(writeRules, path, kind)
  // D19: main writes on the engine's behalf (document generation) only where the fenced engine itself could, judged at the final
  // target. No fence ⇒ nothing is fenced; a fence whose rules this generation cannot read ⇒ nothing (same answer as readWriteScope).
  const engineWrites: EngineWrites = (path, kind) =>
    !fence || (!!writeRules && fenceAllowsWriteAt((p, k) => processFenceRulesCover(writeRules!, p, k), path, kind, (p) => fenceRealpath(p)))
  const grantWrite: SidecarListener["grantWrite"] = (directory, kind = "directory") => {
    if (exited || !child.pid) return Promise.resolve({ outcome: "failed", detail: "engine not running" })
    if (!fence) return Promise.resolve({ outcome: "failed", detail: "engine has no fence" })
    // The tracker supplies its freshly validated canonical identity. Never follow a later rebind. A new path: its parent is
    // still itself and nothing is there yet; a later symlink must not change the approved target.
    const unchanged = () => {
      if (kind === "directory") return fenceRealpath(directory) === directory
      if (fenceRealpath(dirname(directory)) !== dirname(directory)) return false
      try {
        lstatSync(directory)
        return false
      } catch (error) {
        return (error as NodeJS.ErrnoException)?.code === "ENOENT"
      }
    }
    try {
      if (!unchanged()) throw new Error("workspace path changed")
    } catch {
      getLogger()?.warn(`process fence: grant failed directory=${JSON.stringify(directory)} step=realpath errno=unknown`)
      return Promise.resolve({ outcome: "failed", detail: "workspace path changed" })
    }
    if (grantedDirectories.has(directory)) return Promise.resolve({ outcome: "granted" })
    const pending = inFlight(directory)
    if (pending) return pending
    const started = performance.now()
    const grant = revisionQueue.then(async (): ReturnType<SidecarListener["grantWrite"]> => {
      try {
        if (!fence?.revise) return { outcome: "failed", detail: "fence revision planner unavailable" }
        const granted = new Map([...grantedDirectories, [directory, kind]])
        const next = fence.revise(granted)
        const rules = processFenceWriteRules(next.profile)
        // D20: a directory is covered inside; a new path is not there yet, so it must be writable as a node and inside once made.
        const covers = (path: string, kind: "directory" | "file") => processFenceRulesCover(rules, path, kind)
        if ([...granted].some(([path, kind]) => !(kind === "new-path" ? plannedWriteCovered(covers, { target: path, missing: new Set([path]) }, "directory") : covers(path, "directory"))))
          return { outcome: "failed", detail: "approved directory did not survive profile compilation" }
        if (!unchanged()) return { outcome: "failed", detail: "workspace path changed" }
        const result = await fenceRevisions.request({ type: "fence-revision", revision: ++fenceRevision, profile: next.profile, granted: [...granted.keys()] })
        if (result.type === "fence-revision-ack" && !exited) {
          fence.profile = next.profile
          writeRules = rules
          grantedDirectories.set(directory, kind)
          ++state.writeScopeRevision
          getLogger()?.log(`process fence: revision acknowledged directory=${JSON.stringify(directory)} roundTripMs=${(performance.now() - started).toFixed(3)}`)
          return { outcome: "granted" }
        }
        return { outcome: "failed", detail: result.type === "fence-revision-failed" ? result.detail : "engine exited during revision" }
      } catch {
        // Only owned, constant revision diagnostics cross this boundary.
        getLogger()?.warn(`process fence: grant failed directory=${JSON.stringify(directory)} step=revision errno=unknown`)
        return { outcome: "failed", detail: "fence revision failed" }
      }
    })
    revisionQueue = grant.then(() => undefined, () => undefined)
    granting.set(directory, grant)
    void grant.finally(() => granting.delete(directory))
    return grant
  }
  const readWriteScope: SidecarListener["readWriteScope"] = async (request) => {
    if (exited || (fence && !writeRules)) return { error: "unavailable" }
    return { revision: state.writeScopeRevision, targets: request.targets.map((target): Extract<WriteScopeReply["result"], { targets: unknown }>["targets"][number] => {
      // Filesystem semantics, never lexical: `P/link/../b` is written in the link target's parent (design v6 §4.2, R1-F1).
      const directory = plannedWritableTarget(target.directory, (p) => fenceRealpath(p))
      const answer = (outcome: WriteScopeOutcome, realDirectory = directory.target, kind: WriteApprovalKind = "directory") => ({ absolute: target.absolute, outcome, realDirectory, kind })
      if (!fence) return answer("no-fence")
      const planned = plannedWritableTarget(target.absolute, (p) => fenceRealpath(p))
      const actual = planned.target
      if (processFenceRulesCover({ allow: writeRules!.deny, deny: [] }, actual, "file")) {
        // D23: a node frozen only by the ancestor-node literal — not a protected place itself, under no subpath / regex deny, with
        // a deny below it.
        const frozenOnly = !!fence.protectedTargets && !fence.protectedTargets.some((p) => fenceNameKey(p) === fenceNameKey(actual))
          && !processFenceRulesCover({ allow: writeRules!.deny.filter((rule) => rule.kind !== "literal"), deny: [] }, actual, "file")
          && fenceDenyBeneath(writeRules!, actual)
        // Written as itself (not there yet, or the asked folder is the node) ⇒ a folder. Renaming or removing the node asks its
        // parent ⇒ protected as before.
        const asFolder = planned.missing.has(actual) || fenceNameKey(directory.target) === fenceNameKey(actual)
        if (!frozenOnly || !asFolder) return answer("protected")
        // Granted inside this generation ⇒ writable; a node not there yet must be creatable, which its literal refuses.
        if (plannedWriteCovered((p, k) => processFenceRulesCover(writeRules!, p, k), planned, "directory")) return answer("writable", actual)
        if (!fence.eligibility) return answer("needs-approval", actual)
        const scope = planWriteApproval(fence.eligibility, { absolute: actual, directory: actual })
        return scope.eligible ? answer("needs-approval", actual) : answer("ineligible", scope.directory)
      }
      if (processFenceRulesCover({ allow: [...(fence.fixedWritable ?? [])], deny: writeRules!.deny }, actual, "file")) return answer("fixed")
      if (processFenceRulesCover(writeRules!, actual, "file")) return answer("writable")
      if (!fence.eligibility) return answer("needs-approval")
      // R4's own judgement (NP1): a target it would refuse is never offered (BR-11); a new path directly in HOME is offered as
      // that path itself (BR-08 v8).
      const scope = planWriteApproval(fence.eligibility, target)
      if (!scope.eligible) return answer("ineligible", scope.directory)
      return scope.kind === "new-path" ? answer("needs-approval", scope.root, "new-path") : answer("needs-approval")
    }) }
  }
  // REQ-234 `#1529`:`codepuppy.*` 分发与探针应答并列;不是本族的消息原样交还(返回 false)。
  let pluginNotifications: ReturnType<typeof watchPluginSessionNotifications> | undefined
  const packageSessions = createPluginSessionRequester(message => child.postMessage(message))
  const postCodePuppy = (message: CodePuppySidecarOutbound) => child.postMessage(message)
  const stopSnapshotNotices = onRuntimeSnapshotWritten((revision) => { if (!exited) postCodePuppy({ type: "codepuppy.runtime-snapshot.changed", revision }) })
  // #1760: this generation's connector-launch projection (design §4.7). Every action restarts through the engine's own connect,
  // so the new attempt goes through the same prepare path; none of them reports recovery by itself.
  const reconnect = async (server: string, directory: string): Promise<LaunchActionResult> => {
    try {
      await engineClient({ url: `http://${hostname}:${port}`, username: null, password }).experimental.mcp.connect({ server, location: { directory } })
      return { ok: true }
    } catch (error) {
      return { ok: false, error: "unavailable", detail: serializeError(error).message }
    }
  }
  const launches = createConnectorLaunchState(String(options.generation ?? 0), {
    retry: (identity) => reconnect(identity.server, identity.directory),
    // The document row has no engine process transcript; its generation answers with the preparation's own facts.
    diagnostic: (identity) =>
      (identity.server === DOCUMENT_RUNTIME_LAUNCH_SERVER ? documents?.diagnostic(identity) : connectorMain?.diagnostic(identity)) ??
      Promise.resolve({ ok: false, error: "unavailable" }),
    // R6: the approval authority keeps no refusal memory (#1757 v3), so a restarted attempt asks again through the same card.
    openNetworkApproval: (identity) => reconnect(identity.server, identity.directory),
    // R8: the system folder picker; an explicit cwd is rewritten by its existing writer and the reload restarts
    // the connector, otherwise {workspace} follows the chosen Location (engine projection). Cancel keeps the fact.
    chooseWorkspace: async (identity) => {
      const focused = electronNs.BrowserWindow.getFocusedWindow()
      const dialogOptions: Electron.OpenDialogOptions = { properties: ["openDirectory", "createDirectory"], defaultPath: identity.directory }
      const picked = await (focused ? electronNs.dialog.showOpenDialog(focused, dialogOptions) : electronNs.dialog.showOpenDialog(dialogOptions))
      const directory = picked.canceled ? undefined : picked.filePaths[0]
      if (!directory) return { ok: false, error: "cancelled" }
      const bound = options.connectorWorkspace?.(identity, directory) ?? { kind: "location" }
      if (bound.kind === "failed") return { ok: false, error: "unavailable", detail: bound.detail }
      return bound.kind === "cwd" ? { ok: true } : reconnect(identity.server, directory)
    },
  })
  const uninstallLaunches = installConnectorLaunchState(launches, purpose)
  // The ID-only bridge reaches the one pinned authority through the launcher authority (Python mirror, managed entries).
  const pinnedFiles = createPinnedFileMainBridge(
    launcher
      ? {
          ensureFile: (id, signal, progress) => launcher.ensureFile(spawned.files, id, signal, progress),
          ensureEntry: (id, binding, signal, progress) =>
            launcher.ensureEntry({ sidecarGeneration: String(options.generation ?? 0), snapshots: launches.api, manifestPath: bootstrap.paths.officeMcpManifest, files: spawned.files }, binding, id, signal, progress),
        }
      : spawned.files,
    String(options.generation ?? 0),
    (message) => child.postMessage(message),
  )
  // DESIGN-connector-local-reach §4.4: app endpoints are read with this generation's fence writability; containers belong to main.
  // Without a fence no process is fenced, so nothing is fence-writable; with one, its write rules decide (unreadable ⇒ all).
  containerWrites = fence ? (path) => generationWrites(fenceRealpath(path, (x) => x), "reach") : () => false
  bundleWrites = fence ? (bundle) => !writeRules || processFenceRulesReachBundle(writeRules, fenceRealpath(bundle, (x) => x)) : () => false
  containerAddon = fence?.addonPath ?? containerAddon
  const listening = (() => {
    try {
      return fence ? loadListeningProcesses(fence.addonPath) : undefined
    } catch (error) {
      getLogger()?.warn(`app endpoints unavailable: ${serializeError(error).message}`)
      return undefined
    }
  })()
  const appEndpoints = listening
    ? createAppEndpoints({ listeningProcesses: listening, bundleId: async (path) => (await appBundles.bundleInfo(path))?.bundleId, fenceWritable: bundleWrites })
    : async () => ({ loopbackPorts: [], unixSockets: [] })
  const connectorMain = launcher
    ? openConnectorLaunchMain({
        sidecarGeneration: String(options.generation ?? 0),
        authority: launcher,
        launches,
        proxyPort: egressProxyPort,
        appEndpoints,
        containers: containerConnectors(),
        // DESIGN-computer-use §4.2: the bridge's one-launch grant on main's constant endpoint (none before the host listens).
        cuaHostGrant: () => {
          const host = currentCuaDaemonHost()
          if (!host) throw new Error("computer use is not running in this app")
          return host.grant()
        },
        post: (message, transfer) => (transfer ? child.postMessage(message, transfer as Electron.MessagePortMain[]) : child.postMessage(message)),
      })
    : undefined
  // #1761 production composition on this lane; Node is the launcher authority's resolved entry.
  const launcherPlatform = hostLauncherPlatform()
  const documents = bootstrap.documents && launcherPlatform
    ? openDocumentGeneration({
        sidecarGeneration: options.generation ?? 0,
        userData: realpathSync(options.userDataPath),
        // bootstrap.documents exists only when this generation resolved generated assets (packaged layout).
        resourcesRoot: resources.resourcesRoot,
        packaged: true,
        platform: launcherPlatform,
        documents: bootstrap.documents,
        manifest: readPinnedFiles(),
        diagnosticsRoot: launcher?.environment.runtimeRoot ?? layoutPaths(options.userDataPath).connectorRuntime,
        node: () => (launcher ? launcher.resolveAssets().then((assets) => assets.node) : Promise.reject(new Error("this build has no bundled connector launchers"))),
        ensureFile: (id, signal, progress) => spawned.files.ensureFile(id, signal, progress),
        writes: engineWrites,
        // The same engine serverReady hands out (EngineConnection); the document host is composed per generation here.
        engine: async () => ({ url: `http://${hostname}:${port}`, username: "opencode", password }),
        launches,
      })
    : undefined
  // secrets 设计 v3.6 §4.3.2:这一代写盘后有回执推送的发送口(start 发出之后才登记;子进程退出即撤)
  let credentialPublication: ReturnType<typeof attachCredentialPublication> | undefined
  // DESIGN-v033-core-reliability §4.6(修订 DESIGN-stored-credentials-fence §4.2):拉取超时 / 读表失败不重启引擎 —— 推当前整表(T2a,等回执),
  // 读不出就有界退避重试,成功后请求一次非强制的 credential-recovery 重载;一次卡住来的好几次合并成一次,这一代退出即停。
  const credentialRecovery = createCredentialRecovery({
    push: () => credentialPublication?.push() ?? Promise.reject(new Error("credential channel not attached")),
    requestReload: (reason) => options.codepuppySidecar?.credentialRecovery(reason),
    log: (line) => getLogger()?.warn(line),
  })
  // DESIGN-stored-credentials-fence §4.2:引擎装载配置之前的拉取 —— 同步建表并回复(收到与回复之间没有 await)。
  const credentialReplies = {
    table: () => credentialTable(options.userDataPath, credentialLog),
    post: (message: CredentialsMessage) => control.post(message),
    recover: (reason: "pull-timeout" | "table-unreadable") => {
      // 非当前代(已退出)的子进程发来的不处理。
      if (exited) return void getLogger()?.warn(`Code Puppy credentials: ${reason} from an exited engine generation ignored`)
      credentialRecovery.recover(reason)
    },
    log: (line: string) => getLogger()?.warn(line),
  }
  // SPEC-engine-config-fence BR-03(DESIGN-engine-config-fence §4.5):ext 的工具策略改写由 main 写进这一代 sidecar 环境算出的数据目录(ext 读的同一处),写完再回复
  const toolPolicyBaseDir = defaultPolicyBaseDir(engineStorage.data)
  // #1886 r2:任务卡、App 视图只对交互用引擎;自动化那一代照样中继技能同意,但不接管界面。
  const runtimeClient = createMcpRuntimeClient(
    (message) => child.postMessage(message),
    (event) => {
      if (purpose !== "interactive") return
      for (const listener of mcpRuntimeListeners) listener(event)
    },
  )
  if (purpose === "interactive") mcpRuntimeClient = runtimeClient
  child.on("message", (message: unknown) => {
    if (message && typeof message === "object" && "type" in message) {
      if (message.type === "engine.heartbeat") { circuit?.heartbeat(purpose, generation, (message as { refusals?: unknown }).refusals); return }
      if (message.type === "host-code.begin") {
        const request = message as HostCodeBeginRequest
        void (circuit?.begin(purpose, generation, request) ?? Promise.resolve({ ok: false as const, code: "runtime-unavailable" as const })).then(result => {
          if (!exited) child.postMessage({ type: "host-code.begin.reply", requestId: request.requestId, result })
        }).catch(error => getLogger()?.warn("Host-code begin reply failed", error))
        return
      }
      if (message.type === "host-code.settle") {
        const request = message as HostCodeSettle
        void (circuit?.settle(purpose, generation, request) ?? Promise.reject(Error("runtime-unavailable"))).then(() => {
          if (!exited) child.postMessage({ type: "host-code.settle.reply", requestId: request.requestId, ok: true })
        }).catch(error => { if (!exited) child.postMessage({ type: "host-code.settle.reply", requestId: request.requestId, ok: false }); getLogger()?.warn("Host-code settlement failed", error) })
        return
      }
    }
    if (pinnedFiles.receive(message)) return
    if (mcpSkillConsents.receive(message, (reply) => child.postMessage(reply))) return
    if (runtimeClient.receive(message)) return
    if (connectorMain?.receive(message)) return
    if (documents?.receive(message, (reply) => child.postMessage(reply))) return
    if (packageSessions.receive(message)) return
    if (projectConfigViews.receive(message)) return
    if (writeProbes.receive(message)) return
    if (fenceRevisions.receive(message)) return
    const unattendedAck = parseUnattendedAck(message)
    if (unattendedAck) { if (purpose === "interactive") unattendedRuns.acknowledge(unattendedAck); return }
    if (answerCredentialsMessage(message, credentialReplies)) return
    if (credentialPublication?.receive(message)) return
    const cacheRequest = parsePackageManagerEnvironmentRequest(message)
    if (cacheRequest) {
      void (fence?.refreshGoEnvironment?.() ?? Promise.resolve(fence?.cacheEnv ?? {})).catch(() => {
        getLogger()?.warn("Go cache environment refresh unavailable")
        return fence?.cacheEnv ?? {}
      }).then((environment) => {
        if (!exited) child.postMessage({ type: "package-manager-environment.result", id: cacheRequest.id, environment } satisfies PackageManagerEnvironmentReply)
      }).catch(() => {}) // A port closed during the query belongs to an exited generation.
      return
    }
    if (receiveToolPolicyWrite(message, { baseDir: toolPolicyBaseDir, post: (reply) => child.postMessage(reply), log: (line) => getLogger()?.warn(line) })) return
    options.codepuppySidecar?.receive(message, postCodePuppy, readWriteScope, packageManagerControl)
  })
  let detachCodePuppy: ((reason: string) => void) | undefined
  let detachDocuments: (() => void) | undefined
  const pushThisGeneration = () => control.post({ type: "credentials", credentials: credentialTable(options.userDataPath, credentialLog) } satisfies CredentialsMessage)
  let proxyRevision = 0
  const pendingProxies = new Map<number, { resolve(): void; reject(error: Error): void }>()
  const detachProxies = attachPluginMcpProxyPublisher((bindings: PluginMcpProxies) => new Promise<void>((resolve, reject) => {
    const revision = ++proxyRevision
    pendingProxies.set(revision, { resolve, reject })
    try { control.post({ type: "plugin-mcp-proxies", revision, bindings }) }
    catch { pendingProxies.delete(revision); reject(Error("Plugin MCP proxy publication failed")) }
  }))
  child.on("message", (message: unknown) => {
    if (!message || typeof message !== "object" || !("type" in message) || message.type !== "plugin-mcp-proxies-ready" || !("revision" in message) || typeof message.revision !== "number") return
    pendingProxies.get(message.revision)?.resolve()
    pendingProxies.delete(message.revision)
  })
  child.once("exit", (code) => {
    runtimeClient.close()
    if (mcpRuntimeClient === runtimeClient) {
      mcpRuntimeClient = undefined
      for (const listener of mcpRuntimeListeners) listener({ type: "mcp.engine.stopped" })
    }
    void pinnedFiles.dispose()
    connectorMain?.dispose()
    void documents?.dispose()
    uninstallLaunches()
    detachProxies()
    for (const pending of pendingProxies.values()) pending.reject(Error("Sidecar exited before plugin MCP proxy publication"))
    pendingProxies.clear()
    if (state.pushCredentialTable === pushThisGeneration) state.pushCredentialTable = undefined
    credentialRecovery.close()
    credentialPublication?.detach()
    clearOfficialConnectorRuntimeOnExit(runtimeGeneration)
    stopExplicitConfigWatch()
    if (state.explicitConfigWatch === stopExplicitConfigWatch) state.explicitConfigWatch = undefined
    exited = true
    stopSnapshotNotices()
    fence?.cancelGoQuery?.()
    void packageManagers?.close().catch((error) => getLogger()?.error("package-manager generation cleanup failed", error))
    electronNs.app.off("child-process-gone", onProcessGone)
    void pluginNotifications?.stop()
    packageSessions.close()
    projectConfigViews.close()
    writeProbes.close(`sidecar exited with code ${code}`)
    fenceRevisions.close()
    grantedDirectories.clear()
    detachCodePuppy?.(`sidecar exited with code ${code}`)
    detachDocuments?.()
    exit.resolve(code)
    void (circuit?.onEngineFailed({ purpose, generation, stage: readyReceived ? "post-ready" : "pre-ready", cause: "engine-exit" }) ?? Promise.resolve("existing")).then(() => {
      circuit?.closed(purpose, generation)
      options.onExit?.(code)
    }).catch(error => getLogger()?.error("Host-code exit reconciliation failed", error))
  })
  child.on("error", (error) => options.onStderr?.(`utility process error: ${serializeError(error).message}`))

  child.stdout?.on("data", (chunk: Buffer) => options.onStdout?.(chunk.toString("utf8").trimEnd()))
  child.stderr?.on("data", (chunk: Buffer) => options.onStderr?.(chunk.toString("utf8").trimEnd()))

  await new Promise<void>((resolve, reject) => {
    let done = false
    let timeout: NodeJS.Timeout | undefined

    const fail = (error: Error) => {
      if (done) return
      done = true
      cleanup()
      reject(error)
    }

    const refreshTimeout = () => {
      clearTimeout(timeout)
      timeout = setTimeout(() => {
        // Host-code startup deadlines belong to the suspend-aware supervisor; other engines keep normal startup recovery.
        if (circuit?.hasHostCodeAttempts(purpose, generation)) return
        fail(new Error(`Sidecar did not become ready within ${SIDECAR_START_STALL_TIMEOUT}ms: ${sidecar}`, { cause: "startup-stall" }))
      }, SIDECAR_START_STALL_TIMEOUT)
    }

    const onMessage = (message: SidecarMessage) => {
      if (message.type === "ready") {
        if (done) return
        readyReceived = true
        circuit?.ready(purpose, generation)
        injectionFailure = message.injectionFailure
        if (injectionFailure)
          getLogger()?.error(
            `alpha config injection failed in sidecar — engine starts WITHOUT alpha config (models will be unavailable): ${injectionFailure.message}`,
          )
        markStartupTimeline("main.sidecar.ready_ipc", {
          context: options.timelineContext ?? "other",
          // #881:键名刻意避开 sanitizeExtra 的黑名单子串(env/token/secret/header…),命中即
          // **静默剔除**,打包跑完只会发现字段不在。判据在 startup-timeline.test.ts。
          ...(message.prewarmOutcome === undefined ? {} : { prewarmOutcome: message.prewarmOutcome }),
          ...(message.prewarmMs === undefined ? {} : { prewarmMs: message.prewarmMs }),
          ...(message.prewarmStatus === undefined ? {} : { prewarmStatus: message.prewarmStatus }),
          ...phaseTimelineFields(message.phases), // #2000: engine startup phases
        })
        done = true
        cleanup()
        resolve()
        return
      }
      if (message.type === "error") {
        fail(Object.assign(new Error(message.error.message), { stack: message.error.stack }))
      }
    }
    const onExit = (code: number) => {
      fail(new Error(`Sidecar exited before ready with code ${code}`))
    }
    const cleanup = () => {
      clearTimeout(timeout)
      child.off("message", onMessage)
      child.off("exit", onExit)
    }

    child.on("message", onMessage)
    child.on("exit", onExit)
    refreshTimeout()
    // DESIGN-stored-credentials-fence §4.3 T1:fork 之后同步建表、随 start 交过去(官方连接器运行期已在上面恢复)。读不出的条目按不在表里(修订 1)。
    const credentials = credentialTable(options.userDataPath, credentialLog)
    control.post({
      type: "start",
      hostname,
      port,
      password,
      bootstrap,
      packageManagerEnvironment: fence?.cacheEnv ?? {},
      credentials,
      pluginMcpProxies: pluginMcpProxySnapshot(),
      runtimeSnapshot: (() => {
        const snapshot = readRuntimeSnapshot(bootstrap.paths.globalRoot)
        return !snapshot || !circuit?.refusesThirdParty() ? snapshot : { ...snapshot, packages: snapshot.packages.map(pkg => ({ ...pkg, entries: pkg.entries.map(item => item.hostCode ? { ...item, enabled: false } : item) })) }
      })(),
      // REQ-159:profile 全文 + 模块路径。sidecar 在 import 引擎之前 apply;缺席(darwin)即拒绝启动。
      ...(fence ? { fence: { profile: fence.profile, addonPath: fence.addonPath, originalProxyEnvironment: originalProxies.HTTP_PROXY || originalProxies.HTTPS_PROXY ? originalProxies : {} } } : {}),
    } satisfies StartCommand)
    proxyControls.add(control)
    if (!exited) {
      state.pushCredentialTable = pushThisGeneration
      credentialPublication = attachCredentialPublication({ table: () => credentialTable(options.userDataPath, credentialLog), post: (message) => child.postMessage(message) })
    }
  }).catch(async (error) => {
    await circuit?.onEngineFailed({ purpose, generation, stage: "pre-ready", cause: error instanceof Error && error.cause === "startup-stall" ? "startup-stall" : "engine-exit" })
    terminate()
    throw error
  })
  // REQ-234 `#1529`:ready 之后接上重载请求的发送口(重发 main 记录里仍在途的 generation)。
  if (!exited) {
    const client = engineClient({ url: `http://${hostname}:${port}`, username: null, password })
    detachDocuments = documents?.attach((message) => child.postMessage(message))
    // SPEC-computer-use §5:删除 / 归档的会话立即结束它的桌面操控代理(不等五分钟空闲回收)。
    pluginNotifications = watchPluginSessionNotifications(client, (sessionId) => currentCuaDaemonHost()?.releaseSession(sessionId))
    const detachUnattended = purpose === "interactive" ? unattendedRuns.attach(postCodePuppy) : undefined
    const detachHost = options.codepuppySidecar?.attach(postCodePuppy, purpose === "interactive" ? options.generation : undefined, {
      session: async (ref) => {
        const info = await client.session.get({ sessionID: ref.sessionID })
        return info.location.directory === ref.directory ? { parentID: info.parentID } : undefined
      },
      shell: async (ref, id) => {
        const info = await client.shell.get({ id, location: { directory: ref.directory } })
        return info.data.status === "running" && info.data.metadata.sessionID === ref.sessionID
      },
    })
    detachCodePuppy = reason => { detachUnattended?.(reason); detachHost?.(reason) }
  }

  const wait = (async () => {
    const url = `http://${hostname}:${port}`
    let healthy = false
    const gone = exit.promise.then((code) => {
      if (healthy) return
      throw new Error(`Sidecar exited before health check passed with code ${code}`)
    })

    const ready = async () => {
      // D1: probe immediately, then back off ~100ms only after a failed check (was sleep-first,
      // costing every startup an upfront ~100ms). Mirrors wsl/startup.ts `pollWslHealth` ordering.
      await pollUntilHealthy(() => (options.healthCheck ?? checkHealth)(url, password), 100)
      healthy = true
    }

    await Promise.race([ready(), gone])
  })()

  let stopping: Promise<void> | undefined

  const listener: SidecarListener = {
      permissionRequest: async (sessionID, requestID) => {
        const response = await fetch(`http://${hostname}:${port}/api/session/${encodeURIComponent(sessionID)}/permission/${encodeURIComponent(requestID)}`, { headers: { authorization: engineAuthorization(password) } })
        if (response.status === 404) return
        if (!response.ok) throw new Error("permission request unavailable")
        return toPermissionRequest((await response.json()).data)
      },
      readWriteScope,
      kill: () => {
        void pinnedFiles.dispose()
        connectorMain?.dispose()
        if (!circuit) { terminate(); return }
        void circuit.plannedStop(purpose, generation).finally(terminate).catch(error => getLogger()?.error("Planned engine stop could not be recorded", error))
      },
      projectConfigView: (directory: string) => projectConfigViews.request(directory),
      probeWrite: (directory: string) => writeProbes.request(directory),
      fenced: !!fence,
      grantWrite,
      generationWrites,
      stop: () => {
        void pinnedFiles.dispose()
        connectorMain?.dispose()
        if (stopping) return stopping
        if (exited) return Promise.resolve()
        stopping = (async () => {
          try {
            if (circuit) await circuit.plannedStop(purpose, generation)
          } finally {
            await requestSidecarStop({ postMessage: command => control.post(command), kill: terminate }, exit.promise, purpose)
          }
        })()
        return stopping
      },
  }
  // This generation's W1 and approved new paths (the plan's own lists) join the run's writable history before anything can ask about it.
  if (fence?.workspaces) options.fenceRun?.noteGeneration(listener, fence.workspaces, fence.newPaths ?? [])

  return {
    listener,
    health: { wait },
    injectionFailure,
    // REQ-159 `#1322`:「围栏装上了」的信号,由**两个事实**共同给出 —— 本进程把计划放进了 start 命令
    // (darwin 上没有计划就不会走到这里),且 sidecar 发了 ready;而 sidecar.ts 的 start() 第一句就是
    // installProcessFence(apply 失败 ⇒ error IPC + exit(1),永远发不出 ready;接线锚在
    // process-fence-wiring.test.ts)。非 darwin 没有计划 ⇒ 不带这个字段 ⇒ 披露面不出现(没有围栏就不说有)。
    ...(fence ? { fence: "applied" as const } : {}),
  }
}

/**
 * 健康 / 就绪探测(清点表 H7,`#1667`):OpenCode 2 的 `GET /api/info` —— 启动中 503 + `retry-after`、就绪 200、启动失败 500
 * (`packages/server/src/process.ts` 的 `infoResponse`)。v1 的 `/global/health` 在 2.x 不存在。
 */
export async function checkHealth(url: string, password?: string | null): Promise<boolean> {
  let healthUrl: URL
  try {
    healthUrl = new URL("/api/info", url)
  } catch {
    return false
  }

  const headers = new Headers()
  if (password) {
    const auth = Buffer.from(`opencode:${password}`).toString("base64")
    headers.set("authorization", `Basic ${auth}`)
  }

  try {
    const res = await fetch(healthUrl, {
      method: "GET",
      headers,
      signal: AbortSignal.timeout(3000),
    })
    return res.ok
  } catch {
    return false
  }
}

// createSidecarEnv moved to sidecar-env.ts (A6: allowlist, unit-testable without electron). The
// OPENCODE_* prefix passes through wholesale, which keeps the channel-suffixed DB behavior intact
// (`opencode-${InstallationChannel}.db` shared across dev + packaged — see the "lost on restart"
// note in that file's history / opencode-channel-db-persistence).

function delay(ms: number) {
  return new Promise<void>((resolve) => setTimeout(resolve, ms))
}

function serializeError(error: unknown) {
  if (error instanceof Error) return { message: error.message, stack: error.stack }
  return { message: String(error) }
}

function defer<T>() {
  let resolve!: (value: T) => void
  let reject!: (error: Error) => void
  const promise = new Promise<T>((res, rej) => {
    resolve = res
    reject = rej
  })
  return { promise, resolve, reject }
}
