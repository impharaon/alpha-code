import { createManagedMcpConvergence, managedMcpNamesOf } from "./package-mcp-activation"
import { installedPackages } from "./packages-store/queries"
import { credentialsPublished } from "../../../ext/host/main/sidecar-credentials"
import { fenceRealpath, LOCAL_SIDECAR_SERVER_KEY } from "../../../ext/host/main/process-fence-profile"
import { bindHostCodeSupervisor, createHostCodeSupervisor, hostCodeSupervisor } from "./host-code-supervisor"
import { HOST_CODE_TIMING } from "../../../ext/host/shared/host-code"
import { sessionGrantRegistry } from "./ext-session-grants"
import type { SessionGrantsEndedEventWire } from "../shared/ext-session-grant-wire"
import { cleanupLegacyLayout } from "./layout-cleanup"
import { initializePackagesStore, closePackagesStore, onPackagesCommitted, packagesStore } from "./packages-store/service"
import { createCuaDaemonHost, cuaRuntimeDirectory, currentCuaDaemonHost, installCuaDaemonHost } from "./cua-daemon-host"
import { CUA_DRIVER_RESOURCE_DIR, computerUseEnabled, cuaDriverExecutable } from "../../../ext/host/shared/computer-use-service"
import { readRuntimeSnapshot } from "../../../ext/host/shared/extension-runtime-snapshot-read"
import { defaultDesktopResourceSource, forkDesktopResources } from "./fork-desktop-resources"
import { layoutPaths } from "../../../ext/host/main/user-data-layout"
// DESIGN-desktop-ux-standardization §4.6(U-06,Slice 3C):活动、记忆、会话检查、运行环境四个领域服务。
import { connectMcpTaskActivity, registerActivityIpc } from "./activity-ipc"
import { registerMemoryIpc } from "./memory-ipc"
import { registerSessionInspectorIpc } from "./session-inspector-ipc"
import { MEMORY_CONTEXT_DIR } from "../../../ext/host/shared/memory-context"
import { registerRuntimesIpc } from "./runtimes-ipc"
import { codepuppyGlobalRoot } from "../../../ext/host/main/engine-config-truth"
import { pinnedFileAuthority } from "./connector-launch-host"
import { hostLauncherPlatform } from "./connector-launchers"
import { readPinnedFiles } from "./pinned-files"
import { writeLayerFile } from "../../../ext/host/main/layer-file"
import { configureUserDataPath } from "../../../ext/host/main/user-data-path"
import { stopPackageManagerExecutions } from "./package-manager-execution"
import { createDirectoryWriteApproval } from "./directory-write-approval"
import type { WorkspaceWritableChanged } from "../../../ext/host/main/workspace-write-probe"
import { createNetworkEgressApproval } from "./network-egress-approval"
import { createEgressSiteStore, createEgressPassStore } from "./egress-grant-records"
import { networkEgressActivity } from "../../../ext/host/main/network-egress-activity"
import { configureEgressGrantApproval } from "./network-egress-grants"
import { registerNetworkEgressIpcHandlers } from "./network-egress-ipc"
import { clearOfficialConnectorRuntimeOnExit } from "./official-connector-resources"
import { randomUUID } from "node:crypto"
import { existsSync, mkdirSync, readFileSync, rmSync, statSync } from "node:fs"
import * as http from "node:http"
import { createServer } from "node:net"
import { homedir, tmpdir } from "node:os"
import { dirname, join } from "node:path"
import { fileURLToPath, pathToFileURL } from "node:url"
import { getCACertificates, setDefaultCACertificates } from "node:tls"
import type { Event } from "electron"
import { app, BrowserWindow, dialog, ipcMain, powerMonitor, shell, systemPreferences } from "electron"

import { Deferred, Effect } from "effect"
import contextMenu from "electron-context-menu"

import { rendererEngineView, type EngineConnection } from "../../../ext/host/main/engine-authorization"
import { DEEP_LINK_SCHEMES, isDeepLink } from "../shared/route-manifest"
// Deep-link ingress. The manifest DECODES here and only the decoded delivery crosses into the
// arm's-length upstream renderer, so no second URL codec can exist downstream. Queue-vs-live
// arbitration (exactly-once across cold start, live delivery, renderer reload, renderer crash,
// window close and `window.new`) lives in deep-link-queue.ts, where every timing is a unit test;
// deep-links.ts is its one Electron adapter, shared with windows.ts so that every window is wired.
import { deepLinks } from "./deep-links"
import { checkAppExists, resolveAppPath } from "./apps"
import { CHANNEL } from "./constants"
import { registerIpcHandlers, sendMenuCommand } from "./ipc"
import { registerExtIpcHandlers, secretMaskDiagnosticsIn } from "./ext-ipc"
import { refreshRemoteCatalog } from "./remote-catalog"
import { registerAccountIpcHandlers } from "./account-ipc"
import { cloudNativeAccess, cloudNativeTools, cloudRunAdmissionSettled, onCloudAuthChanged, onCloudRunReady, registerCloudIpcHandlers, resumeCloudRunDelivery } from "./cloud-ipc"
import { registerArtifactIpcHandlers } from "./artifact-ipc"
import { initializeArtifactQuotaEnvironment } from "./artifact-service"
import { registerHtmlPreviewIpcHandlers } from "./html-preview-host"
import { configureRailPreviewHighFidelity, purgeRailPreviewJobs, purgeRailPreviewPartitions, registerRailPreviewIpcHandlers } from "./rail-preview-host"
import { createDocumentPreviewClient } from "./document-preview-client"
import { generationBootstrap } from "../../../ext/host/main/fork-bootstrap"
import { registerNativeViewIpc } from "./native-view-coordinator"
import { registerWorkspaceFileIpcHandlers } from "./workspace-file-service"
import { registerAutomationIpcHandlers } from "./automation-ipc"
import { interruptAutomationRun, startAutomationScheduler, waitForAutomationIdle } from "./automation-scheduler"
import { initAutomationLlm } from "./automation-llm"
import { registerToolPolicyIpcHandlers } from "./tool-policy-ipc"
import { pullCloudScheduleRuns } from "./codepuppy-cloud-schedules"
import { registerFeedbackIpcHandlers } from "./feedback-ipc"
import { applyDownloadedModelCatalog, registerModelsIpcHandlers } from "./models-ipc"
import { onDownloadedCatalogChanged, requestCatalogRefresh } from "./catalog-refresher"
import { registerProviderIpcHandlers } from "./provider-ipc"
import { setProviderLifecycleDeps } from "./provider-lifecycle"
import { forwardInitializationFailure, openWindowFirst } from "./initialization"
import { exportDebugLogs, initCrashReporter, initLogging, serverLogRoots, startNetLog, write as writeLog } from "./logging"
import { getStore } from "./store"
import { CLOUD_AWAITING_ADMISSION_KEY, CLOUD_PENDING_RUNS_KEY } from "./store-keys"
import { bootFenceWorkspaceTruth } from "./process-fence-workspaces"
import { GLOBAL_RENDERER_STORE, TABS_INFO_KEY, TABS_KEY, TABS_RECENT_KEY } from "../../../ext/host/main/process-fence-profile"
import { parseMarkdown } from "./markdown"
import { createDbMenuActions, runDbPreflightBoot } from "./db-safety-boot"
import { createDataClearAction } from "./data-clear-boot"
import { createMenu } from "./menu"
import { currentConfigFenceRoots, forkedSecretNames, pushCredentialsToSidecar, getDefaultServerUrl, mcpRuntime, mcpSkillConsents, onMcpRuntimeChange, preferAppEnv, startupShellProbeFence, setDefaultServerUrl, spawnLocalServer, type SidecarListener } from "./server"
import { registerMcpIpc } from "./mcp-ipc"
import { createMcpAppServices, mcpAppBindingKey } from "./mcp-app-services"
import { createElectronMcpAppCarrier } from "./mcp-app-host-electron"
import { applyPlatformCredentialsHot } from "../../../ext/host/main/codepuppy-secret-files"
import { setupAutoUpdater } from "./updater"
import { CHECK_FOR_UPDATES_COMMAND } from "../shared/desktop-menu-contract"
import { revealWindow, windowClose } from "./window-close"
import { createMainWindow, productWindows, isRecoveryWebContents, registerRendererProtocol, setRelaunchHandler, setBackgroundColor, setDockIcon, setEngineConnection, setWslEngineConnection } from "./windows"
import { createWslServersController } from "./wsl/servers"
import { registerWslIpcHandlers } from "./wsl/ipc"
import { spawnWslSidecar } from "./wsl/sidecar"
import { APP_IDS, LEGACY_APP_IDS, prepareUserDataMigration, finishUserDataMigration } from "./user-data-migration"
import { resolveEngineStoragePaths, engineDatabasePath, configureEngineStoragePaths } from "./engine-paths"
import { migrateEngineData } from "./engine-data-migration"
import { usableExportedPaths } from "./codepuppy-bootstrap-build"
import { catalogRegistryChannel, initCodePuppyEnvironment, resolveAppEnvironment } from "../../../ext/host/main/codepuppy-environment"


import { readSettingsValue, registerSettingsIpcHandlers } from "./settings-ipc"
import { installedEditors, openTextFile } from "./editor-apps"
import { ensureCodePuppyLayoutDefault } from "./codepuppy-defaults"
import { initialSelfHealState, noteSpawn, planSelfHeal } from "./sidecar-self-heal"
import { ensureEngineScratchCwd } from "./engine-scratch-cwd"
import { ENGINE_RUNAWAY_WINDOW_MS, armEngineRunawayGuard, decideEngineRunawayGuard, disarmEngineRunawayGuard, initialEngineRunawayGuardState, resetEngineRunawayGuard } from "./engine-runaway-guard"
// #564:catalog-liveness 看门狗(决策逻辑在 catalog-liveness.ts;此处只接线)。
import { CATALOG_LIVENESS_PROBE_INTERVAL_MS, armCatalogLiveness, decideCatalogLiveness, disarmCatalogLiveness, initialCatalogLivenessState, resetCatalogLiveness, resolveCatalogProbeDirectory, probeCatalogMarker, startCatalogLivenessProbes } from "./catalog-liveness"
import { codepuppyUserWorkspaceDir } from "./codepuppy-user-workspace"
// #408:session-grant 生命周期接线(会话边界 = sidecar 运行期;栅栏语义见 ext-session-grants.ts)。


import { initEndpoints, resolveEndpoints } from "./codepuppy-endpoints"
import { registerEndpointsIpcHandlers } from "./endpoints-ipc"
import { registerAppVersionIpcHandler } from "./app-version-ipc"
import { registerBuildIdentityIpcHandler } from "./build-identity-ipc"
import { registerContractHealthIpcHandlers, reportContractFailure } from "./codepuppy-contract-health"
import { registerCatalogHealthIpcHandlers } from "./codepuppy-catalog-health"
import { registerSurfaceIpc } from "./codepuppy-surfaces"
import { createRecoveryService, type RecoveryService } from "./recovery-service"
import { registerRecoveryIpcHandlers } from "./recovery-ipc"
import { RECOVERY_ACTIONS } from "../shared/recovery"
import { initByokKeys, injectByokKeysIntoEnv, setByokKeyDeps } from "./codepuppy-byok-keys"
import { sweepEngineConfigDanglingUnlocked, type DanglingSweepOutcome } from "./engine-config-dangling"
import { runBootDanglingSweep } from "./boot-dangling-sweep"
import { creditDanglingSweepForSpawn } from "./dangling-sweep-latch"





import { cleanupLegacyFactorySkillLinks } from "./factory-skills"
import { reconcilePreinstalledPackages } from "./first-party-reconcile"
import { readPreinstallSeed, seedPackageFiles } from "./first-party-seed"
import { resourcesRoot } from "./runtime-resources"
import { enableProxy, applyAuthEnv, onCloudAccessChanged, ensureFreshToken, getAuthRenewalTiming, getAuthState, getTokenGeneration, initAuthEnv, isStoredTokenExpired, logout as authLogout, getArchiveAccessToken, getAuthIdentityEpoch, getAuthIdentityTag, markTokenGenerationApplied, setAuthDeps, setAuthMode, startAuth } from "./codepuppy-auth"
import { resetWalletSession } from "./wallet-window"
import { openChatArchiveCursor } from "./chat-archive-cursor"
import { createChatArchiveUploader } from "./chat-archive-uploader"
import { mainCloudHttp, archiveFetch, archiveSend, catalogChannelFetch } from "./main-cloud-http"
import { setMainOutboundFetch, electronMainOutboundFetch } from "./main-outbound"
import { upstreamProxyDecision } from "./network-egress-upstream"
import { SIDECAR_EGRESS_NO_PROXY } from "../../../ext/host/main/sidecar-env"
import { SIDECAR_SERVICE_NAME, refreshConfiguredEgressDestinations, refreshSidecarProxyEnvironment, releaseOwnedContainers, sweepLeftoverContainers } from "./server"
import { startMemorySampler } from "./memory-sampler"
import { setCatalogChannelDefaultFetch } from "./catalog-channels"
import { initModerationKeywords, notifyModerationAuthChanged } from "./moderation-keywords"
import { registerModerationIpcHandlers } from "./moderation-ipc"
import { errorOutcome, initStartupTimeline, markStartupTimeline } from "./startup-timeline"
import { awaitBootRenewalGrace, createAuthRenewalScheduler } from "./auth-renewal"
import { createSidecarRespawnReadiness, armRespawnGenerationTerminal, createSidecarRespawnQueue, planUnhealthyForkRetry, type SidecarRespawnTrigger } from "./sidecar-lifecycle"
import { armBootGenerationTerminal, createSidecarGenerationState, type SidecarGenerationState } from "./sidecar-generation"

// #1895 R1:插件目录的默认传输经 MainCloudHttpClient(`none` 域)。装在模块求值时 —— 早于任何 refreshRemoteCatalog
// (启动预热、定制中心各 IPC);catalog-channels 不引入 main-cloud-http,没装就具名失败。
setCatalogChannelDefaultFetch(catalogChannelFetch)

// Electron 应用名 = macOS 钥匙串 safeStorage 条目名的来源(`<应用名> Safe Storage` / `<应用名> Key`)。
const APP_NAMES: Record<string, string> = {
  dev: "Code Puppy Dev",
  beta: "Code Puppy Beta",
  prod: "Code Puppy",
}
const TEST_ONBOARDING = process.env.OPENCODE_TEST_ONBOARDING === "1"
const jsCallStackFeature = "DocumentPolicyIncludeJSCallStacksInCrashReports"

let logger: ReturnType<typeof initLogging>
let mainWindow: BrowserWindow | null = null
let server: SidecarListener | null = null
let rendererReloadCount = 0
// 「首个 fork **启动时**继承的 token 代」——只用于 boot 后那次「登录发生在 fork 之前吗」的
// 判断(它问的是继承事实,不是健康事实)。
let bootForkTokenGeneration = 0
/** boot generation 终态的上界(#577:「等健康 → 发终态」的兜底)。 */
const BOOT_GENERATION_TERMINAL_MS = 30_000

let restoreEnvProxy: (() => void) | undefined
function useEnvProxy() {
  try {
    restoreEnvProxy?.()
    restoreEnvProxy = undefined
    const decision = upstreamProxyDecision()
    if (decision.kind === "env") {
      const stack = http as typeof http & { setGlobalProxyFromEnv(env: NodeJS.ProcessEnv): () => void }
      restoreEnvProxy = stack.setGlobalProxyFromEnv({ ...process.env, HTTP_PROXY: decision.httpProxy || decision.allProxy || decision.httpsProxy, HTTPS_PROXY: decision.httpsProxy || decision.allProxy || decision.httpProxy, http_proxy: decision.httpProxy || decision.allProxy || decision.httpsProxy, https_proxy: decision.httpsProxy || decision.allProxy || decision.httpProxy, NO_PROXY: SIDECAR_EGRESS_NO_PROXY, no_proxy: SIDECAR_EGRESS_NO_PROXY })
      setMainOutboundFetch(((input, init) => fetch(input, init)) as typeof fetch)
    } else {
      setMainOutboundFetch((async (input, init) => {
        await app.whenReady()
        const { net, session } = await import("electron")
        if (decision.kind === "system") await session.defaultSession.resolveProxy(input instanceof Request ? input.url : String(input))
        return electronMainOutboundFetch(net, session.defaultSession)(input, init)
      }) as typeof fetch)
    }
    if (app.isReady()) void refreshSidecarProxyEnvironment().catch(error => logger.warn("proxy propagation failed", error))
  } catch (error) { logger.warn("failed to load proxy environment", error) }
}

async function killSidecar() {
  interruptAutomationRun()
  stopEngineRunawayMeter()
  stopCatalogLivenessWatchdog()
  if (!server) return
  const current = server
  server = null
  // #408:蓄意停止 = 会话结束 —— 在任何 await 之前推栅栏(endSession 先撤 active 标记再清 Map),
  // 此后一切在途 grant 授权的迟到 commit 都被拒,复活窗口闭合(Codex 裁决 Q3 竞态不变量)。

  endSessionGrants("sidecar-stop")
  await current.stop()
}

// #408:会话结束的统一收口(蓄意 kill = "sidecar-stop";崩溃 = "sidecar-exit")。幂等:无活跃
// 会话(endedGen=null,如 respawn 里 killSidecar 已收口后的迟到 exit)不重复发事件。事件 =
// renderer 把全部会话开关归位的权威信号(respawn 后的 renderer reload 会重查到空集,双保险)。


function endSessionGrants(reason: SessionGrantsEndedEventWire["reason"]) {
  const ended = sessionGrantRegistry.endSession()
  if (ended.endedGen === null) return
  if (ended.grants.length > 0)
    writeLog("utility", "session grants ended with the engine session", { reason, count: ended.grants.length })
  if (mainWindow && !mainWindow.isDestroyed()) mainWindow.webContents.send("ext-session-grants-ended", { reason })
}

// B5 crash self-heal(wiring;决策逻辑在 sidecar-self-heal.ts)。gen 区分「本代 child 崩了」与
// 「上一代 child 的迟到 exit」;蓄意 kill 的信号 = killSidecar 先把 `server` 置 null 再 stop。
let quittingApp = false
let sidecarGen = 0
/** DESIGN-v033-core-reliability §4.6:最近一次开始读取环境与凭据的 fork 的代;重启请求带着它,早于它的请求已被那次 fork 覆盖。 */
let forkStartedGeneration = 0
// #395/#428:startup reconcile 发现「本应禁用的扩展无法保证从引擎配置移除」或退休桥无法确认
// 已断链时置位 —— 首个 sidecar fork 前 fail-closed 阻断,绝不让引擎依赖未收敛的旧桥/配置启动。
let bootEnforcementGap: string[] | null = null

let selfHeal = initialSelfHealState()
let selfHealTimer: NodeJS.Timeout | null = null
let engineRunawayGuard = initialEngineRunawayGuardState()
let engineRunawayTimer: NodeJS.Timeout | null = null
// #564:catalog-liveness 看门狗状态(strikes 跨代保留,反无限 kill 循环 —— 退化代 uptime ≈
// deadline ≥ SELF_HEAL_RESET_UPTIME_MS,self-heal 阶梯每次都被重置,上界只能由这里给)。
let catalogLiveness = initialCatalogLivenessState()
let catalogLivenessTimer: NodeJS.Timeout | null = null
let catalogLivenessProbeInFlight = false
let pendingHostCodeRecovery: "clean-restart" | "recovery" | undefined
let requestSidecarRespawn: ((trigger: SidecarRespawnTrigger) => Promise<boolean>) | null = null
/** 「重试本地引擎」(RECOVERY_ACTIONS.retryEngine)的公共效果:清掉自愈阶梯,结构性换代。
 *  恢复页三处 incident 与输入框状态行的「重启引擎」(#1557)共用这一份;各 incident 自己的闸门复位留在调用点。
 *  时间线原因是 `retry-engine`(REQ-236 §2.6:renderer 只发意图,引擎停摆走 retry-engine)。 */
async function retryEngineRespawn(): Promise<boolean> {
  selfHeal = initialSelfHealState()
  hostCodeSupervisor()?.resetRecovery()
  return (await requestSidecarRespawn?.("retry-engine")) ?? false
}
let recoveryService: RecoveryService | null = null
const sidecarGeneration = createSidecarGenerationState()

// R1 Major3:发布必须是全函数(never throws)。它是终态生产者、pre-arm catch 与 latch 三条
// 路径共用的收口点,任何一次抛出都会把「恰好一个终态」变成零个,或让 latch 收到 rejected
// respawn 而不再武装重试。状态先落 store(renderer 经 getState 回读得到同一事实),
// 只有 IPC 推送这一步可能因窗口崩溃/销毁失败,失败降级为一条日志。
function publishSidecarGeneration(next: SidecarGenerationState) {
  sidecarGeneration.update(next)
  try {
    markStartupTimeline("main.sidecar.generation.emit", {
      generation: next.generation,
      phase: next.status,
      reason: next.reason,
    })
    if (mainWindow && !mainWindow.isDestroyed()) mainWindow.webContents.send("sidecar-generation", next)
  } catch (error) {
    logger.warn("sidecar generation publish failed", error)
  }
}

function recordDanglingSweep(context: "boot" | "respawn", outcome: DanglingSweepOutcome) {
  if (outcome.stripped.length > 0)
    logger.warn("[req053-dangling-sweep] confirmed-absent Code Puppy config references stripped", {
      context,
      stripped: outcome.stripped.length,
      files: outcome.changedFiles,
    })
  outcome.warnings.forEach((warning) => logger.warn(`[req053-dangling-sweep] ${context}: ${warning}`))
}

async function handleSidecarExit(gen: number, code: number) {
  writeLog("utility", "sidecar exited", { code }, "warn")
  if (quittingApp) return
  if (gen !== sidecarGen) return
  interruptAutomationRun()
  stopEngineRunawayMeter()
  stopCatalogLivenessWatchdog()
  endSessionGrants("sidecar-exit")
  const decision = await hostCodeSupervisor()?.onEngineFailed({ purpose: "interactive", generation: gen, stage: "post-ready", cause: "engine-exit" })
  if (decision && decision !== "existing") return
  if (gen !== sidecarGen || !server) return
  // #408:崩溃 = 会话结束(栅栏先行;respawn 后新会话从空集开始,grant 无从复活)。

  const plan = planSelfHeal(selfHeal, Date.now())
  selfHeal = plan.state
  if (plan.action === "give-up") {
    writeLog(
      "utility",
      "sidecar crash-loop — self-heal gave up; login/proxy toggles still respawn manually",
      { attempts: selfHeal.attempts },
      "error",
    )
    showEngineRecovery(plan)
    return
  }
  writeLog("utility", "sidecar self-heal scheduled", { delayMs: plan.delayMs, attempt: selfHeal.attempts }, "warn")
  if (selfHealTimer) clearTimeout(selfHealTimer)
  selfHealTimer = setTimeout(() => {
    selfHealTimer = null
    void requestSidecarRespawn?.("crash-self-heal")
  }, plan.delayMs)
}

function showEngineRecovery(plan: ReturnType<typeof planSelfHeal>) {
  if (!recoveryService || !mainWindow || mainWindow.isDestroyed()) return
  const incident = recoveryService.register({
      source: { kind: "engine", plan },
      senderID: mainWindow.webContents.id,
      effects: {
        [RECOVERY_ACTIONS.retryEngine]: async () => {
          const applied = await retryEngineRespawn()
          return applied ? { applied: true } : { applied: false, retryable: true }
        },
      },
    })
  if (incident) mainWindow.webContents.send("codepuppy-recovery-incident", incident)
}
function consumeHostCodeRecovery() {
  if (quittingApp) return
  if (pendingHostCodeRecovery === "clean-restart" && requestSidecarRespawn) {
    pendingHostCodeRecovery = undefined
    void requestSidecarRespawn("crash-self-heal")
  }
  if (pendingHostCodeRecovery === "recovery" && mainWindow) {
    pendingHostCodeRecovery = undefined
    showEngineRecovery({ action: "give-up", state: selfHeal })
  }
}

function stopEngineRunawayMeter() {
  if (engineRunawayTimer) clearInterval(engineRunawayTimer)
  engineRunawayTimer = null
  engineRunawayGuard = disarmEngineRunawayGuard(engineRunawayGuard, Date.now())
}

// #564:sidecar 停止/退出时看门狗必须一起停(与 stopEngineRunawayMeter 同纪律),
// 否则旧代的探针会打在下一代身上、或打在一个不存在的端口上白记失败。
function stopCatalogLivenessWatchdog() {
  if (catalogLivenessTimer) clearInterval(catalogLivenessTimer)
  catalogLivenessTimer = null
  catalogLivenessProbeInFlight = false
  catalogLiveness = disarmCatalogLiveness(catalogLiveness)
}

function armEngineRunawayMeter(gen: number) {
  stopEngineRunawayMeter()
  engineRunawayGuard = armEngineRunawayGuard(engineRunawayGuard, Date.now())
  const activeLog = join(serverLogRoots()[0], "opencode.log")
  engineRunawayTimer = setInterval(() => {
    if (gen !== sidecarGen || !server) {
      stopEngineRunawayMeter()
      return
    }
    const sample = (() => {
      try {
        return { status: "available" as const, size: statSync(activeLog).size }
      } catch {
        return { status: "unavailable" as const }
      }
    })()
    const decision = decideEngineRunawayGuard(Date.now(), sample, engineRunawayGuard)
    engineRunawayGuard = decision.state
    if (decision.action === "none") return

    stopEngineRunawayMeter()
    const current = server
    if (!current) return
    if (decision.action === "kill-and-respawn") {
      writeLog(
        "utility",
        "engine log runaway detected — killing sidecar for self-heal respawn",
        { strikes: engineRunawayGuard.strikes },
        "error",
      )
      endSessionGrants("sidecar-stop")
    current.kill()
      return
    }

    writeLog(
      "utility",
      "engine repeatedly produced runaway logs — sidecar paused for explicit recovery",
      { strikes: engineRunawayGuard.strikes },
      "error",
    )
    server = null

    current.kill()
    if (!recoveryService || !mainWindow || mainWindow.isDestroyed()) return
    const plan = { action: "give-up" as const, state: selfHeal }
    const incident = recoveryService.register({
      source: { kind: "engine", plan },
      senderID: mainWindow.webContents.id,
      effects: {
        [RECOVERY_ACTIONS.retryEngine]: async () => {
          engineRunawayGuard = resetEngineRunawayGuard()
          const applied = await retryEngineRespawn()
          return applied ? { applied: true } : { applied: false, retryable: true }
        },
      },
    })
    if (incident) mainWindow.webContents.send("codepuppy-recovery-incident", incident)
  }, ENGINE_RUNAWAY_WINDOW_MS)
}

function ensureLoopbackNoProxy() {
  const loopback = ["127.0.0.1", "localhost", "::1"]
  const upsert = (key: string) => {
    const items = (process.env[key] ?? "")
      .split(",")
      .map((value: string) => value.trim())
      .filter((value: string) => Boolean(value))

    for (const host of loopback) {
      if (items.some((value: string) => value.toLowerCase() === host)) continue
      items.push(host)
    }

    process.env[key] = items.join(",")
  }

  upsert("NO_PROXY")
  upsert("no_proxy")
}

function observeEnsureFreshToken(path: "boot" | "scheduled") {
  const started = performance.now()
  markStartupTimeline(`main.auth.${path}.ensure.start`)
  const refreshing = ensureFreshToken()
  void refreshing.then(
    (result) =>
      markStartupTimeline(`main.auth.${path}.ensure.end`, {
        durationMs: performance.now() - started,
        outcome: "ok",
        result: result.outcome,
        generation: result.generation,
      }),
    (error) =>
      markStartupTimeline(`main.auth.${path}.ensure.end`, {
        durationMs: performance.now() - started,
        outcome: errorOutcome(error),
      }),
  )
  return refreshing
}

// The tracker invokes this callback for user actions after IPC registration, not while it boots.
function publishWorkspaceWritable(change: WorkspaceWritableChanged) {
  for (const win of BrowserWindow.getAllWindows()) {
    if (!win.webContents.isDestroyed()) win.webContents.send("workspace-writable-changed", change)
  }
}

const main = Effect.gen(function* () {
  contextMenu({
    showSaveImageAs: true, showCopyImage: true, showLookUpSelection: false, showSearchWithGoogle: false,
    labels: { copy: "复制", cut: "剪切", paste: "粘贴", selectAll: "全选", copyImage: "复制图片", saveImageAs: "保存到…", copyImageAddress: "复制图片地址", inspect: "检查元素" },
  })

  process.env.OPENCODE_DISABLE_EMBEDDED_WEB_UI = "true"

  const appId = app.isPackaged ? APP_IDS[CHANNEL] : APP_IDS.dev
  const onboardingTestRoot = ((): string | undefined => {
    if (!TEST_ONBOARDING) return

    const root = join(tmpdir(), `opencode-onboarding-${randomUUID()}`)
    rmSync(root, { recursive: true, force: true })
    ;["data", "config", "cache", "state", "desktop", "session"].forEach((dir) =>
      mkdirSync(join(root, dir), { recursive: true }),
    )
    process.env.OPENCODE_DB = ":memory:"
    process.env.XDG_DATA_HOME = join(root, "data")
    process.env.XDG_CONFIG_HOME = join(root, "config")
    process.env.OPENCODE_CONFIG_DIR = join(root, "config", "opencode")
    process.env.XDG_CACHE_HOME = join(root, "cache")
    process.env.XDG_STATE_HOME = join(root, "state")
    // 安装真源与引擎桥根不在 XDG 下 → 测试态显式改道,
    // 否则隔离 test build 的定制中心安装会写进真实 home(os.homedir() 不吃 env 重定向)。
    process.env.CODEPUPPY_OPENCODE_HOME = join(root, "opencode-home")
    return root
  })()
  const electronAppName = app.isPackaged ? APP_NAMES[CHANNEL] : APP_NAMES.dev
  app.setName(electronAppName)
  app.setAppUserModelId(appId)
  // B15: surface the MIT attribution in the native About panel (opencode is MIT — its copyright +
  // permission notice must ship with the app; full text in resources/NOTICE.txt).
  app.setAboutPanelOptions({
    applicationName: "Code Puppy",
    applicationVersion: app.getVersion(),
    copyright: "© 2025 opencode (MIT). Code Puppy fork build.",
    credits: "Built on OpenCode (MIT) — https://github.com/anomalyco/opencode",
  })
  app.setPath(
    "userData",
    onboardingTestRoot ? join(onboardingTestRoot, "desktop") : join(app.getPath("appData"), appId),
  )
  app.setPath("sessionData", onboardingTestRoot ? join(onboardingTestRoot, "session") : app.getPath("userData"))
  // macOS apps can start in `/`. Keep MAIN and directory-less sidecar work in an empty app-owned
  // directory instead of HOME; if userData is unavailable this early, fail over to OS temp only.
  try {
    process.chdir(ensureEngineScratchCwd(app.getPath("userData")))
  } catch {
    process.chdir(ensureEngineScratchCwd(join(tmpdir(), "codepuppy")))
  }
  logger = initLogging()
  initStartupTimeline((record) => {
    queueMicrotask(() => {
      try {
        writeLog("startup-timeline", JSON.stringify(record))
      } catch {
        // Startup observation is intentionally best-effort.
      }
    })
  })
  initCrashReporter()
  recoveryService = createRecoveryService({
    log: (event, detail) => writeLog("recovery", event, detail, event === "recovery-action-failed" ? "warn" : "info"),
  })

  const wslServers = createWslServersController(
    app.getVersion(),
    async (distro) => {
      logger.log("spawning wsl sidecar", { distro })
      return spawnWslSidecar(distro, {
        onLine: (line) => logger.log("wsl sidecar", { distro, stream: line.stream, text: line.text }),
      })
    },
    {
      logger: {
        log: (message, meta) => logger.log(message, meta),
        error: (message, meta) => logger.error(message, meta),
      },
      // `#1667` I8:WSL 引擎的口令只留在 main,由 windows.ts 按源补头。
      onEngineConnection: (id, connection) => setWslEngineConnection(id, connection),
    },
  )
  const stopSidecars = async () => {
    await stopPackageManagerExecutions()
    await killSidecar()
    wslServers.stopAll()
  }
  const relaunch = () => {
    void stopSidecars().finally(() => {
      app.relaunch()
      app.exit(0)
    })
  }

  try {
    setDefaultCACertificates([...new Set([...getCACertificates("default"), ...getCACertificates("system")])])
  } catch (error) {
    logger.warn("failed to load system certificates", error)
  }

  logger.log("app starting", {
    version: app.getVersion(),
    packaged: app.isPackaged,
    onboardingTest: Boolean(onboardingTestRoot),
  })

  ensureLoopbackNoProxy()
  useEnvProxy()
  app.commandLine.appendSwitch("proxy-bypass-list", "<-loopback>")
  const features = app.commandLine.getSwitchValue("enable-features")
  app.commandLine.appendSwitch("enable-features", features ? `${jsCallStackFeature},${features}` : jsCallStackFeature)
  // Dev always exposes CDP for the visual-audit harness. #1850: a packaged build never opens it — an
  // environment variable must not hand any local process a debugger on the user's real, logged-in app.
  if (!app.isPackaged) app.commandLine.appendSwitch("remote-debugging-port", "9222")

  // 失锁必须在 ready 前 `app.exit(0)`,不能 `app.quit()`(#1571 第 0b 步实测):quit 退出前 Chromium 仍会查
  // 钥匙串,exit(0) 一次钥匙串调用都不发生。顺序由 keychain-boot-order.test.ts 判。
  if (!app.requestSingleInstanceLock()) {
    app.exit(0)
    return
  }

  const environment = resolveAppEnvironment({ isPackaged: app.isPackaged, channel: CHANNEL })
  configureUserDataPath(app.getPath("userData"))
  const storageInput = { packaged: app.isPackaged, channel: CHANNEL, env: usableExportedPaths({ env: process.env, home: homedir(), log: line => logger.warn(line) }).env, home: homedir(), userDataPath: app.getPath("userData") }
  const engineStorage = resolveEngineStoragePaths(storageInput)
  configureEngineStoragePaths(engineStorage)
  const userMigrationInput = { userData: app.getPath("userData"), legacyUserData: join(onboardingTestRoot || app.getPath("appData"), LEGACY_APP_IDS[environment]), environment, globalRoot: "", stateBase: "", dataHome: engineStorage.dataHome }
  const userMigration = (() => {
    try { return prepareUserDataMigration(userMigrationInput) } catch (error) {
      const message = `user-data 1a (${userMigrationInput.userData}): ${error instanceof Error ? error.message : String(error)}`
      logger.error("user-data migration did not complete — startup stopped", { message })
      if (!TEST_ONBOARDING) dialog.showErrorBox("Code Puppy 升级迁移没有完成", message)
      app.exit(1)
      return null
    }
  })()
  if (!userMigration) return
  // REQ-098/#428:在任何 root 消费方前冻结 canonical 新根。packaged onboarding 只把内部生成
  // 的临时 base 作为函数参数传入；环境变量 override 不能授权 packaged 状态落点。
  const codepuppyEnv = (() => {
    try {
      return initCodePuppyEnvironment({
        isPackaged: app.isPackaged,
        channel: CHANNEL,
        appDataDir: app.getPath("appData"),
        userDataPath: app.getPath("userData"),
      })
    } catch {
      logger.error("alpha environment initialization refused (external override or root identity is invalid)")
      app.exit(1)
      return null
    }
  })()
  if (!codepuppyEnv) return
  try {
    finishUserDataMigration({ ...userMigrationInput, globalRoot: codepuppyEnv.mutableRoot, stateBase: codepuppyEnv.casBaseRoot, migration: userMigration })
  } catch (error) {
    const message = `user-data 1b (${userMigrationInput.userData}): ${error instanceof Error ? error.message : String(error)}`
    logger.error("user-data credential reference migration did not complete — startup stopped", { message })
    if (!TEST_ONBOARDING) dialog.showErrorBox("Code Puppy 升级迁移没有完成", message)
    app.exit(1)
    return
  }
  cleanupLegacyLayout({ userDataPath: app.getPath("userData"), appDataPath: onboardingTestRoot || app.getPath("appData"), environment: codepuppyEnv.environment, log: line => logger.warn(line) })
  try { initializePackagesStore(app.getPath("userData"), engineStorage.dataHome, line => logger.warn(line)) }
  catch (cause) {
    logger.error(`扩展记录无法读取: ${cause instanceof Error ? cause.message : String(cause)}`)
  }
  // DESIGN-computer-use §4.2 / §5: the computer-use host only listens here; no driver process starts before a tool call.
  if (process.platform === "darwin" || process.platform === "win32") {
    const platform = process.platform
    const cuaHost = createCuaDaemonHost({
      platform,
      executable: join(forkDesktopResources(defaultDesktopResourceSource({ packaged: app.isPackaged })).resourcesRoot, CUA_DRIVER_RESOURCE_DIR, cuaDriverExecutable(platform)),
      runtimeDir: cuaRuntimeDirectory(layoutPaths(app.getPath("userData")).connectorRuntime),
      bundleId: appId,
      enabled: () => computerUseEnabled(readRuntimeSnapshot(codepuppyGlobalRoot())),
      permissions: {
        registerAccessibility: () => void systemPreferences.isTrustedAccessibilityClient(true),
        openSettings: (item) => void shell.openExternal(`x-apple.systempreferences:com.apple.preference.security?${item === "accessibility" ? "Privacy_Accessibility" : "Privacy_ScreenCapture"}`),
      },
      log: (message, extra) => logger.warn(message, extra),
    })
    installCuaDaemonHost(cuaHost)
    void cuaHost.start().catch((error) => logger.error("computer-use host could not listen", { error: String(error) }))
    onPackagesCommitted(() => void cuaHost.packagesChanged())
  }
  try {
    const circuit = createHostCodeSupervisor({ store: packagesStore(), userDataPath: app.getPath("userData"),
      changed: () => { if (mainWindow && !mainWindow.isDestroyed()) mainWindow.webContents.send("ext-hub-view-changed") },
      failed: (_failure, decision) => {
        if (decision === "existing") return
        if (selfHealTimer) { clearTimeout(selfHealTimer); selfHealTimer = null }
        pendingHostCodeRecovery = decision
        setImmediate(consumeHostCodeRecovery)
      }, log: line => logger.warn(line),
    })
    bindHostCodeSupervisor(circuit)
    yield* Effect.promise(() => circuit.incompleteStart())
    sidecarGen = circuit.generation()
    const heartbeatTimer = setInterval(() => { void circuit.tick().catch(error => logger.error("Host-code watchdog failed", error)) }, HOST_CODE_TIMING.heartbeat)
    heartbeatTimer.unref()
    const suspend = () => circuit.suspend()
    const resume = () => circuit.resume()
    powerMonitor.on("suspend", suspend)
    powerMonitor.on("resume", resume)
    app.once("will-quit", () => { clearInterval(heartbeatTimer); powerMonitor.removeListener("suspend", suspend); powerMonitor.removeListener("resume", resume) })
  } catch (error) { logger.error("Runtime plugin supervision unavailable; third-party admission remains closed", error) }
  logger.log("alpha environment resolved", {
    environment: codepuppyEnv.environment,
    registryChannel: codepuppyEnv.registryChannel,
    mutableRoot: codepuppyEnv.mutableRoot,
    rootOverridden: codepuppyEnv.rootOverridden,
  })
  // Load the endpoint resolver (userData pin + persisted login discovery) BEFORE initAuthEnv, so the
  // proxy URL it derives reflects discovery/pin, not just the hardcoded default. See codepuppy-endpoints.ts.
  initEndpoints(app.getPath("userData"), reportContractFailure, (line) => logger.log(line))
  let serverReady = Deferred.makeUnsafe<EngineConnection, unknown>()
  // `#1394`(REQ-159 `#1390` 第二步):围栏工作区清单的真源 —— 首次启动从 store 播种一次,之后只经 store-set IPC 更新
  // (process-fence-workspaces.ts 文件头)。位置必须在 IPC 注册与首次 fork
  // **之前**(计划器读的是这里播好 / 装好的文件;IPC 一来就要有 tracker 接)。store 读挂不炸 boot:按空 store 处理并出声。
  const fenceWorkspaces = bootFenceWorkspaceTruth({
    truthPath: layoutPaths(app.getPath("userData")).workspaces,
    eligibility: {
      homeDir: homedir(), appStateRoot: codepuppyEnv.casBaseRoot, configFenceRoots: currentConfigFenceRoots, realpath: (path) => fenceRealpath(path),
      isDirectory: (directory) => statSync(directory).isDirectory(),
    },
    onWritableChanged: publishWorkspaceWritable,
    store: (() => {
      try {
        const store = getStore(GLOBAL_RENDERER_STORE)
        return { tabs: store.get(TABS_KEY), recent: store.get(TABS_RECENT_KEY), info: store.get(TABS_INFO_KEY) }
      } catch (error) {
        logger.error("process fence: renderer tab store unreadable at boot — workspace truth seeding / quarantine see an empty store", error)
        return { tabs: undefined, recent: undefined, info: undefined }
      }
    })(),
    fs: { readFileSync, writeLayerFile },
    log: (line) => logger.log(line),
  })
  // A failing probe preparation is logged and skips only the login-shell merge; each engine fork still plans its own fence (fail-closed).
  const probeFence = yield* Effect.promise(() => startupShellProbeFence())
  preferAppEnv(app.getPath("userData"), probeFence, useEnvProxy)
  // ⚠️ initAuthEnv / initByokKeys 不能在这里调(REQ-002 联调实锤,2026-07-03):它们解密 safeStorage
  // 凭证,而 macOS 上 app ready 之前 safeStorage 不可用 → 解密静默失败 → 每次冷启动都"未登录"、
  // BYOK 钥匙库曾因此走明文兜底。已移至 whenReady 之后、sidecar fork 之前(见下)。

  // Auth callbacks contain a single-use PKCE code and CSRF state — strip the query before
  // logging so the single-use PKCE code / CSRF state never lands in main.log (exportDebugLogs ships it).
  const redactDeepLink = (u: string): string => {
    try {
      const p = new URL(u)
      return p.search ? `${p.origin}${p.pathname}?<redacted>` : `${p.origin}${p.pathname}`
    } catch {
      return "<invalid-url>"
    }
  }

  app.on("second-instance", (_event: Event, argv: string[]) => {
    const urls = argv.filter(isDeepLink)
    if (urls.length) {
      logger.log("deep link received via second-instance", { urls: urls.map(redactDeepLink) })
      deepLinks.ingest(argv)
    }
    revealWindow(productWindows())
  })

  app.on("open-url", (event: Event, url: string) => {
    event.preventDefault()
    logger.log("deep link received via open-url", { url: redactDeepLink(url) })
    deepLinks.ingest([url])
    // Bring the app to the foreground. The auth callback arrives while the browser is focused;
    // unlike "second-instance", "open-url" does NOT auto-activate the app, so login would otherwise
    // complete silently in the background. steal:true overrides macOS focus-stealing prevention.
    revealWindow(productWindows())
    app.focus({ steal: true })
  })

  // #1753:macOS 点程序坞图标 ⇒ 把(关窗时隐藏的)同一个窗口带回来。
  app.on("activate", () => revealWindow(productWindows()))

  let quitCleanup: Promise<void> | undefined
  let quitReady = false
  app.on("before-quit", (event) => {
    windowClose.markQuitting() // #1753:退出期的关窗不再被拦成"隐藏"
    quittingApp = true // B5:退出期的 sidecar exit 不触发自愈
    if (selfHealTimer) clearTimeout(selfHealTimer)
    if (quitReady) return
    event.preventDefault()
    // DESIGN-connector-local-reach §4.4: connector containers this main started go with it (bounded; leftovers are swept next start).
    quitCleanup ??= stopSidecars().then(() => Promise.all([releaseOwnedContainers(), currentCuaDaemonHost()?.stop()])).then(() => { quitReady = true; app.quit() }, (error) => {
      writeLog("utility", "application child cleanup failed", { error: String(error) }, "error")
      quitCleanup = undefined
    })
  })

  app.on("will-quit", () => {
    clearOfficialConnectorRuntimeOnExit()
    quittingApp = true
    if (selfHealTimer) clearTimeout(selfHealTimer)
    void stopSidecars()
  })

  app.on("child-process-gone", (_event, details) => {
    writeLog("utility", "child process gone", { details }, "error")
  })

  app.on("render-process-gone", (_event, webContents, details) => {
    if (isRecoveryWebContents(webContents)) return
    writeLog("window", "app render process gone", { url: webContents.getURL(), details }, "error")
  })

  setRelaunchHandler(() => {
    relaunch()
  })

  for (const signal of ["SIGINT", "SIGTERM"] as const) {
    process.on(signal, () => {
      void Promise.allSettled([stopSidecars(), currentCuaDaemonHost()?.stop()]).finally(() => app.exit(0))
    })
  }

  // I8:main 内部的连接(带口令);renderer 经 await-initialization 只拿到 rendererEngineView 投影出的 `{ url }`。
  let authScheduler: ReturnType<typeof createAuthRenewalScheduler> | null = null
  let pendingAuthRespawn: SidecarRespawnTrigger | null = null

  yield* Effect.promise(() => app.whenReady())
  markStartupTimeline("main.app.ready")
  // #2000: a memory sample a minute (main.memory.sample in the startup timeline).
  app.once("will-quit", startMemorySampler({ metrics: () => app.getAppMetrics(), engineServiceName: SIDECAR_SERVICE_NAME, mark: markStartupTimeline }))

  const artifactQuotaEnvironment = yield* Effect.promise(() =>
    initializeArtifactQuotaEnvironment(app.getPath("userData")),
  )
  if (!artifactQuotaEnvironment.ok)
    writeLog("utility", "artifact quota environment unavailable", { error: artifactQuotaEnvironment.error }, "warn")

  // Derive the platform proxy env (CODEPUPPY_BASE_URL/CODEPUPPY_API_KEY for the model proxy + cloud MCP)
  // from any stored login or DEV_PLATFORM_TOKEN,AFTER app ready(safeStorage 可用)且 BEFORE
  // sidecar fork(~L400)。修复:冷启动登录态恢复(原 pre-ready 调用解密恒失败)。A6:CODEPUPPY_BASE_URL
  // 过 sidecar env 白名单;密钥不进 sidecar env,由 spawnLocalServer 在 fork 时经 syncSecretFiles
  // 落入 {file:} 通道(codepuppy-secret-files.ts)。
  initAuthEnv(app.getPath("userData"))
  // auth 依赖必须在任何网络续期开始前安装。冷启动时 structural 变化先记账;首 fork 若已
  // 采用当前 generation 则自然消解,否则 respawn 入口建成后补一次 structural respawn。
  setAuthDeps({
    getWindow: () => mainWindow,
    // #1686 R1 M1:身份变化送达每一个产品窗口(菜单「新建窗口」建的也算)。
    getWindows: productWindows,
    respawn: (trigger) => {
      if (requestSidecarRespawn) {
        void requestSidecarRespawn(trigger)
        return
      }
      pendingAuthRespawn = pendingAuthRespawn ?? trigger
    },
    // REQ-236 §2.1(`#1562`):同身份续期把新凭据原子写进引擎现读的文件,不重启引擎;在场性变了或写失败
    // ⇒ needs-structural,codepuppy-auth 自己请求 credential-change 重启并等它确认。
    // DESIGN-stored-credentials-fence §4.3 T2:写盘与回读摘要都通过之后把整表推给当前 sidecar(引擎进程只从这张表读凭据)。
    applyCredentials: () => applyPlatformCredentialsHot(app.getPath("userData"), process.env, forkedSecretNames(), pushCredentialsToSidecar),
    onIdentityChanged: resetWalletSession,
    onChanged: () => {
      authScheduler?.rearm("auth-change")
      // `#1387`:违规词表只在启动同步一次 + 每 15 分钟一次,而冷启动那一次常常跑在令牌换好
      // **之前**的零点几秒里(实测 0.4 秒),`getArchiveAccessToken()` 对过期令牌返回 undefined
      // ⇒ 静默放弃 ⇒ 此后最长一刻钟发送前的拦截是空的。令牌换好了走的正是这个回调。
      // 未初始化 ⇒ no-op;在途的同步会合流,所以每次 publish 都调是安全的,也不会打日志。
      notifyModerationAuthChanged()
      // `#1555`:续期每次都走到这里;刷新器自己比对身份标签,只有身份真变了才拉平台目录。同步返回,不 await。
      requestCatalogRefresh("identity-change")
      // `#1551`:云任务交付绑定登录身份代;身份代变了 ⇒ 作废在途交付(abort 下载、丢弃迟到回包),纯续期不打断。
      onCloudAuthChanged()
    },
  })
  // Windows/Linux cold start: the OS launches the FIRST process with the link on its command
  // line. That process wins the single-instance lock, so "second-instance" never fires, and there
  // is no macOS "open-url" either — without this the link is lost outright. Deliberately AFTER
  // initAuthEnv: a `codepuppy://auth/callback` can arrive this way too (browser wakes a closed
  // app on Windows/Linux), and the PKCE exchange needs safeStorage, which is only usable now.
  {
    const urls = process.argv.filter(isDeepLink)
    if (urls.length) logger.log("deep link received via first-process argv", { urls: urls.map(redactDeepLink) })
    deepLinks.ingest(process.argv)
  }
  // A′:过期 token 在恢复存储后立即开始续期和 1.2s hard grace，和迁移、配置预检、端口分配
  // 并行。到首 fork 点只消费这个已运行的 race，绝不重新起一段宽限。
  const storedTokenExpired = isStoredTokenExpired()
  markStartupTimeline("main.auth.boot.token_check", { expired: storedTokenExpired })
  const bootRenewalRace = storedTokenExpired
    ? awaitBootRenewalGrace(observeEnsureFreshToken("boot"))
    : null
  // Load alpha's encrypted key vault (REQ-226 `#1343`: no auth.json migration, no plaintext fallback —
  // keychain unavailable ⇒ empty store, keys are re-entered) and bridge each catalog BYOK key into its
  // provider's keyEnv in MAIN's env BEFORE the sidecar forks — the source syncSecretFiles mirrors into the
  // {file:} channel (A6). Off-catalog keys skip env (spawnLocalServer → extra). See codepuppy-byok-keys.ts.
  initByokKeys(app.getPath("userData"))
  injectByokKeysIntoEnv()
  // `#1889` §4.4 item 3 (channel 1): first-party packages come from the preinstall seed shipped in the app, into
  // packages.db, before the first engine spawn — so the first fork already sees them. Leftover factory links from
  // earlier versions are removed first. Each package fails on its own; nothing here blocks startup.
  if (!TEST_ONBOARDING) {
    try {
      const cleanup = cleanupLegacyFactorySkillLinks()
      if (cleanup.removed.length) logger.log("[first-party] legacy factory skill links removed", { removed: cleanup.removed })
      for (const skipped of cleanup.skipped) logger.warn(`[first-party] legacy factory link left: ${skipped.path} — ${skipped.reason}`)
    } catch (error) {
      logger.warn("[first-party] legacy factory link cleanup failed (non-fatal)", error)
    }
    yield* Effect.promise(async () => {
      try {
        const root = resourcesRoot()
        const report = await reconcilePreinstalledPackages({
          store: packagesStore(app.getPath("userData")),
          userDataPath: app.getPath("userData"),
          seed: readPreinstallSeed(root),
          readSeedFiles: item => seedPackageFiles(root, item),
          warn: warning => logger.warn("[first-party] preinstall reconcile failed", warning),
        })
        logger.log("[first-party] preinstall reconciled", { installed: report.installed, upgraded: report.upgraded, skipped: report.skipped })
      } catch (error) {
        logger.warn("[first-party] preinstall reconcile skipped (non-fatal)", error)
      }
    })
  }
  // REQ-053 AC2: boot dangling sweep is not skipped under OPENCODE_TEST_ONBOARDING.
  // Isolation still omits REQ-059/065/104 reconcile and the global ecosystem gate.
  const danglingBoot = runBootDanglingSweep({
    userDataPath: app.getPath("userData"),
    engineDataPath: engineStorage.data,
    log: logger,
  })
  recordDanglingSweep("boot", danglingBoot.outcome)
  if (danglingBoot.enforcementGap.length > 0) {
    bootEnforcementGap = [...(bootEnforcementGap ?? []), ...danglingBoot.enforcementGap]
  } else {
    // `#982`: only a gap-free sweep credits the spawn throat latch.
    creditDanglingSweepForSpawn()
  }
  ensureCodePuppyLayoutDefault()
  // Packaged builds only: on macOS this sets the user-level Launch Services handler pref to the
  // bundle the process runs from — in dev that is node_modules' bare Electron.app, which then hijacks
  // the schemes system-wide: auth callbacks cold-start a blank Electron welcome window instead of the
  // installed app (until the installed app relaunches and re-registers). Dev deep-link testing:
  // CODEPUPPY_DEV_PROTOCOL=1, and keep the dev instance running so open-url is delivered to it.
  if (app.isPackaged || process.env.CODEPUPPY_DEV_PROTOCOL === "1") {
    // Register every manifest-declared transport scheme; registration remains an OS/main concern.
    DEEP_LINK_SCHEMES.forEach((scheme) => app.setAsDefaultProtocolClient(scheme))
  }
  registerRendererProtocol()
  setDockIcon()
  const directoryWrites = createDirectoryWriteApproval({
    eligibility: { homeDir: homedir(), appStateRoot: codepuppyEnv.casBaseRoot, configFenceRoots: currentConfigFenceRoots, realpath: (path) => fenceRealpath(path), isDirectory: (directory) => statSync(directory).isDirectory() },
    tracker: fenceWorkspaces,
    sidecar: () => server,
    current: (sessionID, requestID) => server?.permissionRequest(sessionID, requestID) ?? Promise.resolve(undefined),
  })
  const updater = setupAutoUpdater(stopSidecars)
  // UX-10:系统菜单与窗口菜单的「检查更新」交给窗口里的更新条 —— 中文、就地显示这次检查的结果,不弹系统英文对话框。
  const requestUpdateCheck = () => {
    const win = mainWindow && !mainWindow.isDestroyed() ? mainWindow : null
    if (!win) return void updater.check()
    if (!win.isVisible()) win.show()
    sendMenuCommand(win, CHECK_FOR_UPDATES_COMMAND)
  }
  const networkEgress = process.platform === "darwin" ? createNetworkEgressApproval({
    available: true, activity: networkEgressActivity,
    store: createEgressSiteStore((line) => logger.warn(line)), log: (line) => logger.warn(line),
    passes: createEgressPassStore((line) => logger.warn(line)),
  }) : undefined
  if (networkEgress) configureEgressGrantApproval(networkEgress)
  registerNetworkEgressIpcHandlers({ ipc: ipcMain, windows: productWindows, service: networkEgress })
  // #1886 r2:MCP 2026 的三处界面 —— 技能同意条、任务卡、右栏 App 视图 —— 都经交互用引擎的运行面中继(Option B)。
  const isAppRenderer = (id: number) => productWindows().some((window) => window.webContents.id === id)
  const mcpAppBindings = new Set<string>()
  registerMcpIpc({ isAppRenderer, consents: mcpSkillConsents, runtime: mcpRuntime, onTaskChange: onMcpRuntimeChange, appBindings: mcpAppBindings })
  registerActivityIpc({ isAppRenderer })
  connectMcpTaskActivity({ runtime: mcpRuntime, onTaskChange: onMcpRuntimeChange })
  registerMemoryIpc({ isAppRenderer, globalRoot: codepuppyGlobalRoot })
  registerSessionInspectorIpc({
    isAppRenderer,
    engine: () => Effect.runPromise(Deferred.await(serverReady)).catch(() => null),
    instructionFiles: () => [
      { id: "codepuppy-identity", label: "Code Puppy 身份", file: layoutPaths(app.getPath("userData")).identity },
      { id: "codepuppy-behavior", label: "Code Puppy 行为规则", file: layoutPaths(app.getPath("userData")).behavior },
    ],
    memoryContextDir: () => join(codepuppyGlobalRoot(), MEMORY_CONTEXT_DIR),
  })
  const runtimes = registerRuntimesIpc({
    isAppRenderer,
    manifest: readPinnedFiles(),
    launcherPlatform: hostLauncherPlatform(),
    osPlatform: process.platform,
    userData: app.getPath("userData"),
    files: () => pinnedFileAuthority(app.getPath("userData")),
  })
  registerIpcHandlers({
    mcpApps: {
      carrier: createElectronMcpAppCarrier({
        window: () => (mainWindow && !mainWindow.isDestroyed() ? mainWindow : undefined),
        packaged: app.isPackaged,
        preloadRoot: join(dirname(fileURLToPath(import.meta.url)), "../preload"),
        log: (record) => logger.log(`mcp app egress ${JSON.stringify(record)}`),
      }),
      services: createMcpAppServices(mcpRuntime),
      verifiedOwner: (owner) => mcpAppBindings.has(mcpAppBindingKey(owner.directory, owner.serverKey)),
      // §5.3: a closed connection, a disposed Location or a stopped engine closes the views bound to it.
      onClosed: (close) =>
        void onMcpRuntimeChange((event) => {
          if (event.type === "mcp.engine.stopped") {
            mcpAppBindings.clear()
            close(() => true)
          } else if (event.type === "mcp.location.closed") close((owner) => owner.directory === event.directory)
          else if (event.type === "mcp.server.closed")
            close((owner) => owner.directory === event.directory && owner.serverKey === event.serverKey)
        }),
    },
    directoryWrites,
    isAppRenderer,
    fenceWorkspaces,
    killSidecar: () => killSidecar(),
    sidecarGenerationState: () => sidecarGeneration.get(),
    // REQ-159 `#1322`:探针必须在被围栏的 sidecar 里跑;没有活着的 sidecar 就如实答 unknown。
    probeWorkspaceWrite: (input) => fenceWorkspaces.probeWrite(input, server),
    grantWorkspaceWrite: async (input) => { await fenceWorkspaces.grantWrite(input, server) },
    relaunch,
    awaitInitialization: Effect.fnUntraced(
      function* () {
        logger.log("awaiting server ready")
        const res = yield* Deferred.await(serverReady)
        logger.log("server ready", { url: res.url })
        return rendererEngineView(res)
      },
      (e) => Effect.runPromise(e),
    ),
    consumeInitialDeepLinks: (rendererId) => deepLinks.consumeInitial(rendererId),
    acknowledgeDeepLinks: (rendererId, batchId) => deepLinks.acknowledge(rendererId, batchId),
    getDefaultServerUrl: () => getDefaultServerUrl(),
    setDefaultServerUrl: (url) => setDefaultServerUrl(url),
    getDisplayBackend: async () => null,
    setDisplayBackend: async () => undefined,
    parseMarkdown: async (markdown) => parseMarkdown(markdown),
    checkAppExists: (appName) => checkAppExists(appName),
    resolveAppPath: async (appName) => resolveAppPath(appName),
    installedEditors: () =>
      installedEditors({ icon: async (appPath) => (await app.getFileIcon(appPath, { size: "small" })).toDataURL() }),
    updater,
    requestUpdateCheck,
    setBackgroundColor: (color) => setBackgroundColor(color),
    exportDebugLogs: () => exportDebugLogs(),
    recordFatalRendererError: (error) => writeLog("renderer", "fatal renderer error", { ...error }, "error"),
    auth: {
      getState: () => getAuthState(),
      start: () => startAuth(),
      logout: () => authLogout(),
      setMode: (mode) => setAuthMode(mode),
      enableProxy: () => enableProxy(),
    },
  })
  registerWslIpcHandlers(wslServers)
  // #309:extLedgerReady = recovery→v1→v2 迁移 barrier;启动期账本写方在其后。
  // REQ-098 #302:catalog 读取通道经唯一权威取值点(catalogRegistryChannel = 冻结快照
  // registryChannel,prod→stable/beta→preview/dev→dev,已单测钉死映射),composition root
  // 一次注入,IPC/planner/预热同一份。
  const registryChannel = catalogRegistryChannel()
  // #390:解构出恢复-gate 包装的 global 技能安装器,传给首启 ecosystem gate(不绕恢复准入)。
  const { ledgerReady: extLedgerReady, recordDiagnostic, codepuppySidecar, connectorWorkspace, reloadModelCatalog } = registerExtIpcHandlers(
    app.getPath("userData"),
    registryChannel,
    () => Effect.runPromise(Deferred.await(serverReady)),
    homedir(),
    { stop: () => killSidecar(), refresh: () => requestSidecarRespawn?.("host-code") ?? Promise.resolve(false) },
    (directory) => server?.projectConfigView(directory) ?? Promise.resolve(undefined),
    // #1897(ADR-055):原生云工具交给 main 执行;就绪态只看凭据与续期态。
    { call: (request, connection) => cloudNativeTools.call(request, connection), cancel: (id, connection) => cloudNativeTools.cancel(id, connection), access: cloudNativeAccess, admissionSettled: cloudRunAdmissionSettled },
    () => void refreshConfiguredEgressDestinations(app.getPath("userData")),
    isAppRenderer,
    { version: app.getVersion(), channel: CHANNEL },
  )
  // #1897:云能力就绪态变化推给两台引擎;云任务回流推给两台,发起会话所在的那台受理(另一台答 elsewhere)。
  onCloudAccessChanged(() => {
    codepuppySidecar.cloudAccessChanged()
  })
  onCloudRunReady((run) => {
    codepuppySidecar.cloudRunReady(run)
  })
  // REQ-234 `#1529`:「待重载」原因变了(重载请求 / ext 报告 / sidecar 连上或断开)⇒ 定制中心重读三档视图。
  codepuppySidecar.onViewChanged(() => {
    if (mainWindow && !mainWindow.isDestroyed()) mainWindow.webContents.send("ext-hub-view-changed")
  })
  // REQ-135 retirement is a ledger mutation, so it waits for crash recovery and then takes the
  // same global extension lock before touching config/receipts. The result is awaited pre-sidecar.

  // REQ-032:启动预热远端 catalog(ETag 缓存;失败静默回退,进 hub 时再刷)
  const bootCatalogRefresh = refreshRemoteCatalog(app.getPath("userData"), registryChannel)
  void bootCatalogRefresh.catch(() => {})
  // REQ-102 #318:CAS GC 生产触发(5min 首跑 + 24h 链式周期;锁忙/mark 根损坏 = 本轮跳过等下轮)。
  // 配置经唯一权威取值点 productionCasGcConfig(冻结共享 CAS 根 + 三环境根 + 无条件 seed lock +
  // 显式非零 grace,已单测钉死)。



  registerSettingsIpcHandlers()
  registerAccountIpcHandlers()
  registerCloudIpcHandlers()
  // 上次退出时还没取回的云任务结果按同一退避接着取(cloud-run-tracker I9);令牌还没换好时由 onChanged 再接一次。
  // #1897:已落盘、还没被发起会话受理的回流再交给两台引擎一次(上面的 onCloudRunReady 已订阅;sidecar 接上时推出去)。
  resumeCloudRunDelivery({
    pending: {
      read: () => getStore().get(CLOUD_PENDING_RUNS_KEY),
      write: (runs) => getStore().set(CLOUD_PENDING_RUNS_KEY, runs),
    },
    awaiting: {
      read: () => getStore().get(CLOUD_AWAITING_ADMISSION_KEY),
      write: (runs) => getStore().set(CLOUD_AWAITING_ADMISSION_KEY, runs),
    },
  })
  // REQ-093(#185):run artifact manifest 只读查询面(artifacts.json + 磁盘 reconcile)。
  registerArtifactIpcHandlers()
  // REQ-096(#188):隔离 HTML preview 控制通道(main-owned 一次性静态 host,html-preview-host.ts)。
  registerHtmlPreviewIpcHandlers()
  // REQ-108(#244):右栏文件查看器 —— workspace 文件 descriptor/有界读取 + html/pdf 叠放载体。
  // Design §4.11 / S-02: a successful preview open reaches the same project's package language runtime in ext.
  registerWorkspaceFileIpcHandlers(
    (workspaceDir, file) => codepuppySidecar.openLanguageFile(workspaceDir, pathToFileURL(file).href),
    // #2000「打开文件用」:代码 / 文本文件交给设置里选的编辑器。
    (file) => openTextFile(file, { editor: () => readSettingsValue()?.general.openFilesWith, openPath: (target) => shell.openPath(target) }),
  )
  registerRailPreviewIpcHandlers()
  // #1964 design §4.12:PPTX 高保真预览 —— 就绪判据取 runtimes,Python 取本代 ext 收到的同一份,转换走 ext 的插件 RPC(围栏内)。
  configureRailPreviewHighFidelity({
    libreoffice: () => runtimes.libreofficeReady(),
    python: () => generationBootstrap()?.documents?.python,
    cacheDir: () => layoutPaths(app.getPath("userData")).officePreview,
    jobsDir: () => join(layoutPaths(app.getPath("userData")).documentRuntime, "jobs"),
    convert: createDocumentPreviewClient({ awaitServer: () => Effect.runPromise(Deferred.await(serverReady)) }),
  })
  registerNativeViewIpc({
    ipcMain,
    windowOf: (sender) => BrowserWindow.fromWebContents(sender as Electron.WebContents),
  })
  // 叠放载体的 session 必须落盘(PDF viewer 是扩展,内存 profile 里不装载 —— 见
  // rail-preview-host 文件头)。上次运行崩溃会留下分区目录,开机扫一次尾。
  purgeRailPreviewPartitions()
  // #1964:上次运行没收走的高保真预览作业目录(ext 转换完、main 已取消或崩溃)。
  purgeRailPreviewJobs()
  // 自动化(REQ-021 A1/ADR-022):IPC + 主进程调度器。执行链等 serverReady(与 renderer 同一
  // Deferred;respawn 后 url/password 不变故一次 await 长期有效)。应用未运行不执行(诚实边界)。
  registerAutomationIpcHandlers()
  const syncAutomationDirectories = (directories: readonly string[]) => {
    fenceWorkspaces.setAutomationDirectories(directories)
    for (const directory of directories)
      void fenceWorkspaces.grantWrite({ server: LOCAL_SIDECAR_SERVER_KEY, directory }, server).catch(error => logger.warn("automation: workspace grant failed", error))
  }
  const awaitAutomation = async (directory: string) => {
    const ready = await Effect.runPromise(Deferred.await(serverReady))
    await fenceWorkspaces.grantWrite({ server: LOCAL_SIDECAR_SERVER_KEY, directory }, server)
    const converge = createManagedMcpConvergence({ purpose: "interactive", root: codepuppyGlobalRoot, awaitServer: async () => ready, directory: () => directory, userDataPath: () => app.getPath("userData"), credentialsPublished })
    await converge(installedPackages().flatMap(pkg => managedMcpNamesOf(codepuppyGlobalRoot(), pkg.manifest.id)))
    return ready
  }
  startAutomationScheduler({ awaitServer: awaitAutomation, syncDirectories: syncAutomationDirectories })
  initAutomationLlm({ awaitServer: () => Effect.runPromise(Deferred.await(serverReady)) })
  ipcMain.handle("automation-engine-connection", async () => { const connection = await Effect.runPromise(Deferred.await(serverReady)); return { serverKey: LOCAL_SIDECAR_SERVER_KEY, url: connection.url } })
  // REQ-131(#1130):Settings「工具」节 —— 引擎 tool policy 面经 main 出口(同一 serverReady)。
  registerToolPolicyIpcHandlers({ awaitServer: () => Effect.runPromise(Deferred.await(serverReady)) })
  // REQ-160(#1324):每轮对话结束后把这一轮上报到 alpha-web 的存档面。主进程自己订一条
  // /global/event(renderer 那条在它自己的进程里,拿不到 archive_access_token)。游标在
  // userData/chat-archive-cursor.json,首次创建即「当下」—— 启用前的历史会话不回填。
  // 失败只记日志、不阻断对话(REQ-160 父票 AC6)。
  createChatArchiveUploader({
    awaitServer: () => Effect.runPromise(Deferred.await(serverReady)),
    webBase: () => resolveEndpoints().web,
    token: () => getArchiveAccessToken(),
    identityEpoch: () => getAuthIdentityEpoch(),
    // #1895:发往 web 的存档 POST 经 MainCloudHttpClient,令牌与身份代钉在这一趟取令牌的那一刻;
    // 本机引擎的读取仍是裸 fetch(Basic 认证)。
    webSend: archiveSend,
    cursor: openChatArchiveCursor({
      userDataPath: app.getPath("userData"),
      // 换账号即把 enabled_at 重铸成「当下」:owner 的「不回填」按账号各算一次,否则 A 登出后
      // 用 BYOK 聊的那些轮次会被 B 的 bearer 发出去。标记跨刷新稳定且**落盘**,所以「B 登录后
      // 没跑过一次 idle 就重启」也认得出来(R2)。
      identityTag: () => getAuthIdentityTag(),
      onWriteError: (error) => logger.warn("chat-archive: cursor persist failed", error),
    }),
    log: {
      info: (message, meta) => logger.info(message, meta),
      warn: (message, meta) => logger.warn(message, meta),
    },
  }).start()
  // REQ-160 AC2(`#1353`):把当前启用的违规关键词表同步到本机,并在发送前查一遍。同一个
  // `archive_access_token`、同一个 web 基址;词表只留在主进程(renderer 问的是布尔值)。
  // 这不是安全边界 —— 本机可绕过,留证的权威是服务端入库时的复判。读不到词表时不拦也不提示。
  initModerationKeywords({
    webBase: () => resolveEndpoints().web,
    token: () => getArchiveAccessToken(),
    fetch: archiveFetch,
    log: {
      info: (message, meta) => logger.info(message, meta),
      warn: (message, meta) => logger.warn(message, meta),
    },
  }).start()
  registerModerationIpcHandlers()
  // A3(REQ-025):开机拉回错过的云 schedule run(登录态才有 token;失败静默,面板刷新再拉)
  setTimeout(() => void pullCloudScheduleRuns().catch(() => {}), 8000)
  registerModelsIpcHandlers(app.getPath("userData"))
  // Subscribe before boot refresh; a fast first download must not be lost.
  const stopCatalogApplication = onDownloadedCatalogChanged(() => {
    try {
      applyDownloadedModelCatalog(app.getPath("userData"), sidecarGen, () => {
        for (const window of productWindows()) if (!window.isDestroyed()) window.webContents.send("models-catalog")
      }, reloadModelCatalog)
    } catch (error) { logger.warn("model catalog hot application failed", error) }
  })
  app.once("before-quit", stopCatalogApplication)
  requestCatalogRefresh("boot")
  registerFeedbackIpcHandlers(mainCloudHttp(), () => resolveEndpoints().web)
  registerProviderIpcHandlers()
  registerEndpointsIpcHandlers()
  registerAppVersionIpcHandler()
  registerBuildIdentityIpcHandler()
  registerContractHealthIpcHandlers(() => mainWindow)
  // #1084:平台目录刷新失败的出口(启动那次刷新跑在本行之前 —— 所以它靠 invoke 取,不靠推送)。
  registerCatalogHealthIpcHandlers(() => mainWindow)
  const recovery = recoveryService
  if (!recovery) throw new Error("Recovery service is unavailable")
  const recoveryIpc = registerRecoveryIpcHandlers(recovery)
  // #1557:输入框状态行的「重启引擎」= 恢复页「重试本地引擎」(RECOVERY_ACTIONS.retryEngine)的同一组效果;
  // 等待中的模型读取没有 incident 可交,所以不经 recovery-submit。
  ipcMain.handle("recovery-retry-engine", retryEngineRespawn)
  // REQ-084/090:surface 选择与 crash admission 共用 main-owned Recovery incident registry。
  registerSurfaceIpc(app.getPath("userData"), recovery)
  void updater.start()
  const updateTimer = setInterval(() => void updater.check(), 10 * 60 * 1000)
  updateTimer.unref()
  app.once("will-quit", () => clearInterval(updateTimer))

  yield* Effect.promise(() => startNetLog()).pipe(
    Effect.catch((error) =>
      Effect.sync(() => {
        logger.warn("failed to start net log", error)
      }),
    ),
  )

  const port = yield* Effect.gen(function* () {
    const fromEnv = process.env.OPENCODE_PORT
    if (fromEnv) {
      const parsed = Number.parseInt(fromEnv, 10)
      if (!Number.isNaN(parsed)) return parsed
    }

    const res = yield* Deferred.make<number, unknown>()
    const server = createServer()
    server.on("error", (e) => Deferred.failSync(res, () => e))
    server.listen(0, "127.0.0.1", () => {
      const address = server.address()
      if (typeof address !== "object" || !address) {
        server.close()
        Deferred.failSync(res, () => new Error("Failed to get port"))
        return
      }
      const port = address.port
      server.close(() => Effect.runSync(Deferred.succeed(res, port)))
    })

    return yield* Deferred.await(res)
  })
  const hostname = "127.0.0.1"
  const url = `http://${hostname}:${port}`
  const password = randomUUID()

  // #564:catalog-liveness 看门狗接线(决策与探针分类全在 catalog-liveness.ts —— index.ts
  // 跑不进单测,判定住在这里就只剩源码锚看得见)。存活性判据原本 = 「进程在 + ready IPC 已发
  // + /global/health 200」,不覆盖「引擎活着但治理目录从未收敛、model.list 持续 0」:真机
  // run 20260724T091738 该状态被动等到 t=225s 才被一次 respawn 救活。引擎 ready 终态之后,
  // main 直接对引擎问 marker 探针(目录就绪的唯一证明,docs/architecture/
  // 2026-08-10-catalog-readiness-signals.md);60s 窗口内从未 ready → kill 交给既有 self-heal
  // respawn;窗口内任一次 ready → confirmed 永久解除。30min 内 3 次裁决 → 停止自动 kill,
  // 转 Recovery incident(与 engine runaway 的 stop-and-report 同纪律,反无限 kill 循环)。
  const armCatalogLivenessWatchdog = (gen: number) => {
    stopCatalogLivenessWatchdog()
    // R2 Major:catalog 就绪是 per-directory 的(core/location.ts boundNode 按目录懒引导),
    // 固定探 ~/Alpha(空目录、全场最快收敛)= 票面自己的复现场景(多 tab + 大仓)下几秒
    // confirmed 永久解除、大仓 224s 0 模型一次都不裁决。探针目录 = 用户首屏实际目录:
    // renderer 的 tab 状态经 store-set IPC 落在 main 自己的 store(process-fence-profile 的同一组键),
    // 每代武装时解析一次(一窗一目录,窗口内不换靶 —— 换靶会把不同目录的 404 记进同一本账)。
    // 解析不出 / 目录已不在盘上(陈旧 tab)→ 回退默认工作区(= R1 行为)。
    const userDirectory = (() => {
      try {
        const store = getStore(GLOBAL_RENDERER_STORE)
        return resolveCatalogProbeDirectory({
          tabs: store.get(TABS_KEY),
          recent: store.get(TABS_RECENT_KEY),
          info: store.get(TABS_INFO_KEY),
        })
      } catch {
        return undefined // store 读挂了不许炸 boot 路径 —— 回退默认目录
      }
    })()
    const probeDirectory = userDirectory && existsSync(userDirectory) ? userDirectory : codepuppyUserWorkspaceDir()
    // R1 Blocker:探针目录不存在时 marker 端点**确定性 500**(实测 8/8,永不 404/200)——观测面
    // 不可用,不武装。也绝不顺手 mkdir:REQ-071/ADR-025「绝不代建」,启动即建目录是产品行为变更。
    // (~/Alpha 是 lazy 供给;首屏目录若存在则武装在它身上,~/Alpha 缺席不再一票否决。)
    if (!existsSync(probeDirectory)) {
      markStartupTimeline("main.sidecar.catalog_liveness.skipped", {
        generation: gen,
        reason: "workspace-dir-missing",
        directory: probeDirectory,
      })
      return
    }
    catalogLiveness = armCatalogLiveness(catalogLiveness, Date.now())
    // #1098:立刻巡查一次再进周期 —— 裸 setInterval 的首触发在 t=interval,
    // 头 5 秒一次巡查都不发(deadline / strike 上界一个没动,见 catalog-liveness.ts)。
    catalogLivenessTimer = startCatalogLivenessProbes(() => {
      if (gen !== sidecarGen || !server) {
        stopCatalogLivenessWatchdog()
        return
      }
      if (catalogLivenessProbeInFlight) return
      catalogLivenessProbeInFlight = true
      void probeCatalogMarker({ url, password, directory: probeDirectory }).then((sample) => {
        catalogLivenessProbeInFlight = false
        // 探针在途期间世界可能已换代/停表 —— 迟到样本不得写进新代的账。
        if (gen !== sidecarGen || !server || !catalogLivenessTimer) return
        const decision = decideCatalogLiveness(Date.now(), sample, catalogLiveness)
        catalogLiveness = decision.state
        if (decision.action === "none") return
        if (decision.action === "confirmed") {
          stopCatalogLivenessWatchdog()
          markStartupTimeline("main.sidecar.catalog_liveness.confirmed", {
            generation: gen,
            directory: probeDirectory,
            elapsedMs: decision.elapsedMs,
            probes: decision.probes,
          })
          return
        }
        if (decision.action === "indeterminate") {
          // R1 Blocker:窗口到期但引擎的应答全在协议外(如目录不存在的确定性 500)——弃权,
          // 不 kill 不记 strike。杀引擎要凭引擎自己的 404,不凭 500。
          stopCatalogLivenessWatchdog()
          markStartupTimeline("main.sidecar.catalog_liveness.indeterminate", {
            generation: gen,
            directory: probeDirectory,
            elapsedMs: decision.elapsedMs,
            probes: decision.probes,
            engineAnsweredNotReady: decision.engineNotReady,
            engineAnsweredUnclassified: decision.engineUnclassified,
            probeFailures: decision.probeFailures,
          })
          writeLog(
            "utility",
            "catalog liveness window closed without an authoritative not-converged signal — abstaining (no kill)",
            {
              directory: probeDirectory,
              elapsedMs: decision.elapsedMs,
              probes: decision.probes,
              engineAnsweredUnclassified: decision.engineUnclassified,
              probeFailures: decision.probeFailures,
            },
            "warn",
          )
          return
        }
        const current = server
        stopCatalogLivenessWatchdog()
        if (!current) return
        markStartupTimeline("main.sidecar.catalog_liveness.degraded", {
          generation: gen,
          directory: probeDirectory,
          action: decision.action,
          elapsedMs: decision.elapsedMs,
          probes: decision.probes,
          engineAnsweredNotReady: decision.engineNotReady,
          engineAnsweredUnclassified: decision.engineUnclassified,
          probeFailures: decision.probeFailures,
          strikes: catalogLiveness.strikes,
        })
        if (decision.action === "kill-and-respawn") {
          writeLog(
            "utility",
            "engine ready but governed catalog never converged — killing sidecar for self-heal respawn",
            {
              directory: probeDirectory,
              elapsedMs: decision.elapsedMs,
              probes: decision.probes,
              engineAnsweredNotReady: decision.engineNotReady,
              probeFailures: decision.probeFailures,
              strikes: catalogLiveness.strikes,
            },
            "error",
          )
          current.kill()
          return
        }
        // stop-and-report:不再自动 kill(退化实例仍在如实 serve「正在同步」,杀而不复只会更糟),
        // 留给显式恢复。
        writeLog(
          "utility",
          "governed catalog repeatedly never converged after ready — automatic respawn paused for explicit recovery",
          { strikes: catalogLiveness.strikes },
          "error",
        )
        if (!recoveryService || !mainWindow || mainWindow.isDestroyed()) return
        const incident = recoveryService.register({
          source: { kind: "engine", plan: { action: "give-up", state: selfHeal } },
          senderID: mainWindow.webContents.id,
          effects: {
            [RECOVERY_ACTIONS.retryEngine]: async () => {
              catalogLiveness = resetCatalogLiveness()
              const applied = await retryEngineRespawn()
              return applied ? { applied: true } : { applied: false, retryable: true }
            },
          },
        })
        if (incident) mainWindow.webContents.send("codepuppy-recovery-incident", incident)
      }).catch((error) => {
        // R2 Minor:回调体做 writeLog / markStartupTimeline / recoveryService.register /
        // webContents.send / current.kill(),任一抛出都不得变成 main 的 unhandled rejection
        // (同文件 respawn 链 `void terminal.catch` 是同一理由挂的守卫)。另一半:probeCatalogMarker
        // 自身 reject(结构上不应发生,但守卫防的就是"不应发生")会把 probeInFlight 卡死成
        // 永久 true —— 之后每个 tick 空转、永无裁决,看门狗静默失效,所以这里必须复位。
        catalogLivenessProbeInFlight = false
        try {
          writeLog(
            "utility",
            "catalog liveness probe tick failed unexpectedly",
            { message: error instanceof Error ? error.message : String(error) },
            "error",
          )
        } catch {
          // 守卫自己不许再抛
        }
      })
    }, CATALOG_LIVENESS_PROBE_INTERVAL_MS)
  }

  yield* Effect.gen(function* () {
    logger.log("sidecar connection started", { url })

    ensureLoopbackNoProxy()
    useEnvProxy()

    // 快路径拿新 token 单 fork;慢路径先让 local-dir/BYOK 起服务,续期在后台完成后热应用凭据文件
    // (fork 之前完成则由这次 fork 的 syncSecretFiles 带上),不再为它重启引擎(REQ-236 `#1562`)。
    if (bootRenewalRace) {
      const race = yield* Effect.promise(() => bootRenewalRace)
      markStartupTimeline("main.auth.boot.grace", {
        outcome: race.completed ? race.result.outcome : "timeout",
      })
    }




    // S17 T3(C17+B14)DB 安全带预检:水位比对 → DB 超前阻断 / 将前进先备份 / 损坏走恢复
    // The DB safety belt runs only on the initial spawn (not respawn: startup already verified,
    // 运行中水位不会倒退)；Recovery 接线自身故障 fail-closed，不能绕过安全选择继续启动。
    const migrated = yield* Effect.promise(() => migrateEngineData({
      userData: app.getPath("userData"), environment, sourceDatabase: engineDatabasePath(storageInput),
      sourceData: join(storageInput.env.XDG_DATA_HOME || join(storageInput.home, ".local", "share"), "opencode"),
      targetDatabase: engineStorage.database, targetData: engineStorage.data,
      eligible: userMigration.outcome === "copied", explicitDatabase: Boolean(storageInput.env.OPENCODE_DB),
    }, async () => {
      const preflight = await runDbPreflightBoot({ userDataPath: app.getPath("userData"), databasePath: engineStorage.database, recovery, presentRecovery: recoveryIpc.presentBoot })
      if (!preflight.proceed) throw new Error("db-safety: preflight stopped startup")
    }).then(() => true).catch(error => {
      const message = `engine-data (${engineStorage.database}): ${error instanceof Error ? error.message : String(error)}`
      logger.error("engine-data migration did not complete — startup stopped", { message })
      if (!TEST_ONBOARDING) dialog.showErrorBox("Code Puppy 升级迁移没有完成", message)
      return false
    }))
    if (!migrated) { app.exit(1); return }

    // #395/#428:startup reconcile 判定配置禁用面或退休桥断链无法保证 → fail-closed 拒绝
    // spawn 引擎。gap 细节已 error 记日志；只 gate 首次 spawn(respawn 不重跑 reconcile)。
    if (bootEnforcementGap) {
    logger.error("Engine startup prerequisites are incomplete", { gap: bootEnforcementGap })
    if (!TEST_ONBOARDING) dialog.showErrorBox("Code Puppy 启动准备没有完成", bootEnforcementGap.join("\n"))
    app.exit(1)
    return
  }

    yield* Effect.promise(() => extLedgerReady)
    logger.log("spawning sidecar", { url })
    const spawnGen = ++sidecarGen
    publishSidecarGeneration({ status: "recovering", generation: spawnGen, reason: "boot" })
    selfHeal = noteSpawn(selfHeal, Date.now())
    bootForkTokenGeneration = getTokenGeneration()
    const { listener } = yield* Effect.promise(() => {
      const started = performance.now()
      markStartupTimeline("main.sidecar.boot.fork.start", { generation: spawnGen })
      forkStartedGeneration = spawnGen
      applyAuthEnv() // Refresh app-filled preferred addresses before egress and bootstrap derivation.
      const spawning = spawnLocalServer(hostname, port, password, {
        userDataPath: app.getPath("userData"),
        onStdout: (message) => writeLog("server", "stdout", { message }),
        onStderr: (message) => { writeLog("server", "stderr", { message }, "warn"); for (const entry of secretMaskDiagnosticsIn(message, Date.now())) recordDiagnostic(entry) },
        onExit: (code) => { void handleSidecarExit(spawnGen, code).catch(error => logger.error("Engine failure reconciliation failed", error)) },
        timelineContext: "boot",
        generation: spawnGen,
        codepuppySidecar,
        connectorWorkspace,
        fenceRun: fenceWorkspaces, // INT-safety R3: this run's writable history carries into the next generation
      })
      // DESIGN-connector-local-reach C-7: connector containers a crashed run left behind go once the boot generation is up.
      void spawning.then(() => sweepLeftoverContainers()).catch((error: unknown) => logger.warn(`container: startup sweep failed: ${String(error)}`))
      void spawning.then(
        () =>
          markStartupTimeline("main.sidecar.boot.fork.end", {
            durationMs: performance.now() - started,
            generation: spawnGen,
            outcome: "ok",
          }),
        (error) =>
          markStartupTimeline("main.sidecar.boot.fork.end", {
            durationMs: performance.now() - started,
            generation: spawnGen,
            outcome: errorOutcome(error),
          }),
      )
      // #577:终态生产者与 spawn 同时武装。父 fiber 从 serverReady 醒来后毫秒级终止会
      // 连带杀死本被监督 fiber(forkChild auto supervision),曾把「等健康 → 发 ready」
      // 连同 30s 兜底一起杀死;spawn 在返回 health 之前失败(R1 Blocker1)则连武装的机会
      // 都没有。armBootGenerationTerminal 是与 doRespawnSidecar 同构的普通 promise 链,
      // 覆盖三条路(spawn 失败 / 健康通过 / 健康失败超时),恰好发布一个终态,
      // 本 fiber 与父 fiber 的生死不再影响它。禁止把它搬回 yield* —— 回归锁见
      // sidecar-generation.test.ts 的接线锚断言。
      void armBootGenerationTerminal({
        generation: spawnGen,
        spawning,
        timeoutMs: BOOT_GENERATION_TERMINAL_MS,
        publish: publishSidecarGeneration,
        log: (message) => logger.log(message),
        logError: (message) => logger.error(message),
      }).then(
        (terminal) => {
          // #564:看门狗只在干净 ready 终态时武装(injection-failed 不武装:配置整份丢失是
          // 确定性缺失,respawn 修不了,武装只会白撞 strike 上界;它已有自己的 loud 终态)。
          if (terminal === "ready" && spawnGen === sidecarGen) armCatalogLivenessWatchdog(spawnGen)
        },
        // 终态生产者已是全函数,这里只是不让一个意外 rejection 变成 main 进程的 unhandled rejection。
        () => {},
      )
      return spawning
    })
    server = listener
    armEngineRunawayMeter(spawnGen)
      sessionGrantRegistry.beginSession(spawnGen)
     // #408:新会话空集起步(grant 面绑本代)
    const connection: EngineConnection = { url, username: "opencode", password }
    // I8:renderer 发往引擎源的请求由 main 补口令(windows.ts 的 onBeforeSendHeaders);重启时地址与口令不变。
    setEngineConnection(connection)
    yield* Deferred.succeed(serverReady, connection)

    if (process.platform === "win32") {
      void wslServers.initialize().catch((error) => logger.error("wsl server initialization failed", error))
    }
  }).pipe(forwardInitializationFailure(serverReady), Effect.forkChild)

  // A1 (window-first), #2000 F8: open the window now, while the engine starts — it used to wait for the engine's ready
  // message (5–8 s). The renderer shows its starting splash and gates on this same serverReady via awaitInitialization;
  // the boot generation terminal (ready/failed) runs on a detached promise chain armed at spawn time
  // (armBootGenerationTerminal, #577). Boot then waits for serverReady to settle (not zero-wait), which keeps the forked
  // spawn alive to completion and holds the steps below until the engine is up; a failure still leaves the window open
  // to surface the connection error. Deep-link stream ownership is attached inside createMainWindow — for this window
  // and for every one the `window.new` menu action creates — so no window can exist unwired. See deep-links.ts.
  yield* openWindowFirst(serverReady, () => {
    mainWindow = createMainWindow()
  })

  // #1994 §4.2.1:启动时的一次性外部导入弹窗已退役;导入改为定制中心「添加 ▾ → 从本机其他工具导入」的显式入口。

  // In-place sidecar respawn — NOT a full app relaunch. Re-forks on the same host/port/password,
  // refreshes fork-time {file:} materialization and reloads the renderer once healthy. Only the named
  // triggers in SidecarRespawnTrigger reach here (REQ-236 §2.6); token renewal hot-applies instead.
  const doRespawnSidecar = async (trigger: SidecarRespawnTrigger) => {
    const readiness = createSidecarRespawnReadiness(serverReady)
    serverReady = readiness.ready
    return readiness.settle(async () => {
      if (quittingApp) return false
      // #600:发出 recovering 之后必须恰好发布一个终态。终态生产者(armRespawnGenerationTerminal)
      // 一经武装就独占发布权;它武装之前出错的路径由下面的 catch 兜住那唯一一个 failed。
      let announcedGeneration: number | null = null
      let terminal: Promise<boolean> | null = null
      // REQ-236 `#1562`:credential-change 的 fork 没健康完成 ⇒ 经崩溃自愈同一阶梯排一次有界重试(planUnhealthyForkRetry)。
      const retryUnhealthyFork = () => {
        if (hostCodeSupervisor()?.requiresRecovery()) return
        const plan = planUnhealthyForkRetry({ trigger, timerArmed: selfHealTimer !== null, selfHeal, now: Date.now() })
        if (!plan) return
        selfHeal = plan.state
        if (plan.action === "give-up") {
          writeLog("utility", "credential-change respawn keeps failing — self-heal gave up", { attempts: selfHeal.attempts }, "error")
          return
        }
        writeLog("utility", "credential-change respawn unhealthy — retry scheduled", { delayMs: plan.delayMs, attempt: selfHeal.attempts }, "warn")
        selfHealTimer = setTimeout(() => {
          selfHealTimer = null
          void requestSidecarRespawn?.(trigger)
        }, plan.delayMs)
      }
      try {
        logger.log("respawning sidecar", { reason: trigger })
        const lockedSweep = ({
          acquired: true as const,
          outcome: sweepEngineConfigDanglingUnlocked({
            phase: "respawn",
            userDataPath: app.getPath("userData"),
            engineDataPath: engineStorage.data,
          }),
        })
        recordDanglingSweep("respawn", lockedSweep.outcome)
        if (lockedSweep.outcome.enforcementGap.length > 0) {
          logger.error("[req053-dangling-sweep] respawn enforcement gap — refusing this spawn", {
            gap: lockedSweep.outcome.enforcementGap,
          })
          return false
        }
        // `#982`: gap-free respawn sweep credits the next spawnLocalServer fork.
        creditDanglingSweepForSpawn()
        const spawnGen = ++sidecarGen
        // REQ-236 §2.1-2(`#1562`):这次 fork 捕获的 token 代。只在**这次** fork 健康完成后交给
        // markTokenGenerationApplied;失败、20 秒超时都不交,迟到完成的旧 fork 捕获的是旧代 ⇒ 不确认新代。
        const forkTokenGeneration = getTokenGeneration()
        // R1 Major3:先记账再发布 —— 反过来的话,recovering 发布自身抛出时 catch 认不出
        // 「这一代已经宣告过」,补不上那个 failed。
        announcedGeneration = spawnGen
        publishSidecarGeneration({ status: "recovering", generation: spawnGen, reason: "structural" })
        await killSidecar()
        ensureLoopbackNoProxy()
        useEnvProxy()
        selfHeal = noteSpawn(selfHeal, Date.now())
        const started = performance.now()
        markStartupTimeline("main.sidecar.respawn.fork.start", { generation: spawnGen, reason: trigger })
        forkStartedGeneration = spawnGen
        applyAuthEnv() // Refresh app-filled preferred addresses before egress and bootstrap derivation.
        const spawning = spawnLocalServer(hostname, port, password, {
          userDataPath: app.getPath("userData"),
          onStdout: (message) => writeLog("server", "stdout", { message }),
          onStderr: (message) => { writeLog("server", "stderr", { message }, "warn"); for (const entry of secretMaskDiagnosticsIn(message, Date.now())) recordDiagnostic(entry) },
          onExit: (code) => { void handleSidecarExit(spawnGen, code).catch(error => logger.error("Engine failure reconciliation failed", error)) },
          timelineContext: "respawn",
          generation: spawnGen,
          codepuppySidecar,
          connectorWorkspace,
          fenceRun: fenceWorkspaces, // INT-safety R3: this run's writable history carries into the next generation
        })
        void spawning.then(
          () =>
            markStartupTimeline("main.sidecar.respawn.fork.end", {
              durationMs: performance.now() - started,
              generation: spawnGen,
              reason: trigger,
              outcome: "ok",
            }),
          (error) =>
            markStartupTimeline("main.sidecar.respawn.fork.end", {
              durationMs: performance.now() - started,
              generation: spawnGen,
              reason: trigger,
              outcome: errorOutcome(error),
            }),
        )
        // #600:recovering 已发出 ⇒ 终态生产者立刻武装(与 boot 的 armBootGenerationTerminal 同构),
        // spawn 在返回 health 之前失败 / 健康失败 / 20s 超时 三条路各发布恰好一个 failed,
        // 健康通过发布恰好一个 ready。旧接线只在 healthy 时发 ready,另两条路让 generation
        // 永久停在 recovering,而 renderer 探不出一个不存在的 sidecar。
        terminal = armRespawnGenerationTerminal({
          generation: spawnGen,
          spawning,
          timeoutMs: 20000,
          publish: publishSidecarGeneration,
          logError: (message) => logger.error(message),
        })
        // R1 Major3:spawn reject 时下面的 await 直接跳到 catch,没人再 await terminal ——
        // 挂一个吞异常的守卫,任何情况下都不会留下 unhandled rejection(main 进程有退出风险)。
        void terminal.catch(() => {})
        const { listener, injectionFailure } = await spawning
        server = listener
        armEngineRunawayMeter(spawnGen)
         // #408:respawn = 新会话,grant 恒从空集开始
        // B5 验收②:未健康不 reload —— reload 进死后端只会白屏(REQ-014 同族),留旧 renderer 状态。
        const healthy = await terminal
        if (healthy) {
          markTokenGenerationApplied(forkTokenGeneration)
          Effect.runSync(Deferred.succeed(readiness.ready, { url, username: "opencode", password }))
        }
        else retryUnhealthyFork()
        // #564:respawn 侧与 boot 同判据 —— 只有健康且注入完好才武装 catalog-liveness 看门狗。
        if (healthy && !injectionFailure && spawnGen === sidecarGen) armCatalogLivenessWatchdog(spawnGen)
        if (healthy && mainWindow && !mainWindow.isDestroyed()) {
          markStartupTimeline("main.renderer.reload", {
            candidate: "C",
            count: ++rendererReloadCount,
            trigger: "sidecar-respawn",
          })
          mainWindow.webContents.reload()
          logger.log("sidecar respawned + renderer reloaded")
        }
        return healthy
      } catch (error) {
        Effect.runSync(Deferred.failSync(readiness.ready, () => error))
        logger.error("sidecar respawn failed", error)
        // 终态生产者已武装 ⇒ 由它发布(spawn reject 也走那条路);尚未武装但已发出 recovering ⇒
        // 这里补上那唯一一个 failed,绝不让 generation 停在 recovering。
        if (announcedGeneration !== null && !terminal)
          publishSidecarGeneration({ status: "failed", generation: announcedGeneration, reason: "structural" })
        // fork 在子进程起来之前就失败(spawn reject)也走这里:server 仍为 null,handleSidecarExit 不会接手。
        if (announcedGeneration !== null) retryUnhealthyFork()
        return false
      }
    })
  }
  // 单飞 + 一轮排队合并(排队期间的请求由同一次 follow-up fork 覆盖);DESIGN-v033-core-reliability §4.6:请求带观察到的 fork 代,
  // 早于最近一次已开始 fork 的请求丢弃(那次 fork 已重读全部环境与凭据)。
  const respawnQueue = createSidecarRespawnQueue(doRespawnSidecar, () => forkStartedGeneration)
  const respawnSidecar = async (trigger: SidecarRespawnTrigger) => {
    const restart = () => respawnQueue({ trigger, observedGeneration: forkStartedGeneration })
    return trigger === "host-code" ? waitForAutomationIdle(restart) : restart()
  }

  requestSidecarRespawn = respawnSidecar // B5:崩溃自愈复用同一互斥/合并入口
  consumeHostCodeRecovery()
  if (pendingAuthRespawn && bootForkTokenGeneration !== getTokenGeneration()) void respawnSidecar(pendingAuthRespawn)
  pendingAuthRespawn = null
  setProviderLifecycleDeps({ refreshRuntime: () => respawnSidecar("provider-change") })
  // B21:BYOK 改键/删键即时生效 —— 持久化成功后重注 env(自有注入权威覆盖/清除,用户值不动)+
  // respawn(fork 时 A6 syncSecretFiles 把新 env 镜像进 {file:} 通道 → 新 sidecar 即用新 key)。
  setByokKeyDeps({
    onChanged: () => {
      injectByokKeysIntoEnv()
      void respawnSidecar("byok-change")
    },
  })
  authScheduler = createAuthRenewalScheduler({
    timing: getAuthRenewalTiming,
    renew: () => observeEnsureFreshToken("scheduled"),
    onArm: (reason, delayMs) =>
      markStartupTimeline("main.auth.scheduler.arm", {
        reason,
        ...(delayMs === null ? { outcome: "idle" } : { delayMs, outcome: "armed" }),
      }),
    onResult: (result) =>
      markStartupTimeline("main.auth.scheduler.result", {
        generation: result.generation,
        outcome: result.outcome,
      }),
  })
  const onResume = () => authScheduler?.rearm("resume")
  powerMonitor.on("resume", onResume)
  authScheduler.rearm("startup")
  app.once("will-quit", () => {
    powerMonitor.removeListener("resume", onResume)
    authScheduler?.stop()
  })
  if (mainWindow) {
    createMenu({
      trigger: (id) => {
        const win = BrowserWindow.getFocusedWindow() ?? mainWindow
        if (win) sendMenuCommand(win, id)
      },
      checkForUpdates: requestUpdateCheck,
      relaunch: () => {
        relaunch()
      },
      // S17 T3(B14①②):「数据」菜单 —— DB 手动备份/导出/打开备份文件夹
      data: createDbMenuActions({ userDataPath: app.getPath("userData"), databasePath: engineStorage.database, getWindow: () => mainWindow }),
      // S23(C16):清除数据(分级:仅凭证 / 全部数据)—— B14 同屏(验收④)
      dataClear: createDataClearAction({ userDataPath: app.getPath("userData"), stopSidecars, closePackagesStore }),
    })
  }
})

Effect.runFork(main)
