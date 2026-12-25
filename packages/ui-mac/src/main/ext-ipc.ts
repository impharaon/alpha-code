import { hostCodeSupervisor } from "./host-code-supervisor"
import { createHostCodeActions } from "./host-code-actions"
import { packageNodeRecord } from "./packages-store/queries"
import { evaluateCatalogPackagesForHost, resolveVerifiedPackageV1 } from "./package-installability"
import { acceptedCatalogPackage, prepareCatalogPackage } from "./packages-store/catalog"
import type { PlannerDeps } from "./ext-install-planner"
import { cancelOAuthPrerequisite, createOAuthAttemptTracker, createPackageMcpOauthEngineV1 } from "./package-mcp-oauth"
import { grantSessionGrant, revokeSessionGrant, sessionGrantRegistry } from "./ext-session-grants"
import { fetchCurationBlob } from "./curation-blobs"
import { installCustomMcp, installCustomAgent } from "./packages-store/custom"
import { installedPackages, installedPackageCapabilities } from "./packages-store/queries"
import { readLedgerV2, readPackageLedgerStateV1 } from "./packages-store/queries"
import { setPackagesReload, packagesStoreDegradedReason, packagesStore, packagesStoreForRead } from "./packages-store/service"
import { verifyVideoCall } from "./codepuppy-video-call"
import { videoCacheRoot } from "./codepuppy-video-environment"
import { checkConnectorRuntimeDependencies, hostProgramEnvironment } from "./connector-runtime-dependencies"
import { connectorPackageRunner } from "@opencode/util/codepuppy-command-head"
import { engineClient } from "./engine-client"
import { pluginsLoaded } from "../shared/engine-plugins-loaded"
import type { PackageGraphV1 } from "../shared/installed-package-view"
import type { ProjectConfigView } from "@opencode/schema/codepuppy-project-config"
import { projectExecutableRows, projectNativeRows, projectTrustDialogCopy } from "../../../ext/host/main/codepuppy-ext-trust"


// Extension Hub IPC handlers (main process). Mirrors ipc.ts's ipcMain.handle pattern. Three thin
// privileged operations the renderer can't do itself: persist/remove an MCP server in the user
// config (ext-config.ts), and a runtime which-check so the UI can warn before adding a local MCP
// whose binary (uv/node/…) is missing. All validation lives in ext-config / here — see ADR-014 §8.

import { listAdvisoryBlockedFacts, makeAdvisoryGate } from "./ext-advisory-gate"
import { BrowserWindow, dialog, ipcMain, type IpcMainInvokeEvent } from "electron"
import { devSwitch } from "../../../ext/host/main/env-injection-guard"
import fs from "node:fs"
import { homedir, release as osRelease, tmpdir } from "node:os"
import { sanitizeTransportError } from "./codepuppy-artifact-download"
import path from "node:path"
import { extensionsGranted, hasExtensionsDecision, listProjectExecutables } from "../../../ext/host/main/codepuppy-ext-trust"

import { projectTrustIdentity, readProjectTrustEntry } from "../../../ext/host/main/project-trust-truth"
import { recordProjectTrustDecision } from "./project-trust-truth-write"
import { projectIpcHandler, resolveProjectIpcEntry, withProjectIpcEntryIdentity } from "./ext-project-entry"
import type { InstalledPackagesResultV1, ProjectMcpState } from "../preload/types"
import type { EngineConnection } from "../../../ext/host/main/engine-authorization"

import { codepuppyGlobalRoot } from "../../../ext/host/main/engine-config-truth"
import { listInstalls } from "./packages-store/queries"


import { configHealth } from "./ext-config"

import { officeRuntimeReadiness } from "./ext-mcp-policy"
import { probeProjectMcpActivation } from "./ext-mcp-activation"
import { codepuppyUserWorkspaceDir, ensureUserWorkspaceDir } from "./codepuppy-user-workspace"
import { cloneSkillGitToTmp, readBuiltinSkill } from "./ext-fs-installer"
import { validGitUrl, parseAgentImport } from "./ext-import-validate"





import { randomUUID } from "node:crypto"
import { pickedFiles } from "./ipc"
import { readCachedCatalog, readLocalCatalog, refreshRemoteCatalog, registerPackageCatalogReadIpcHandlers } from "./remote-catalog"
import { applyBuiltinPolicy, normalizeBuiltinPolicy, protectionInfo, readBuiltinPolicy, resetBuiltinPolicy } from "./codepuppy-builtin-policy"
import { factoryDeniedSkills } from "../../../ext/src/factory-deny"
import { detectExternalSources, discoverExternalCandidates, importSelectedCandidates } from "./ecosystem-import"
// REQ-099(ADR-028):main-only 安装计划 + v2 账本。随包 catalog 快照 = 验签远端/缓存不可用时的
// 兜底真源(ADR-023 两级真源;与 renderer 的 B20 兜底同一字节)。
import { verifyCatalogSnapshot, type DecodedCatalog, type SignedCatalogSnapshot } from "./catalog-channels"
import bundledSnapshot from "../../../ext/resources/catalog-v2/snapshot.json"
import type { Catalog } from "../renderer/extensions/catalog-types"
import { assertCodePuppyEnvironmentIdentity, getCodePuppyEnvironment } from "../../../ext/host/main/codepuppy-environment"
import { createInventoryQuery } from "./ext-inventory"
import { uninstallPackageV1 } from "./ext-package-uninstall"
import { decodeCatalogInstallIntent, decodeSetStateIntent, decodeUninstallIntent, installCatalog, setInstallStateByKey, setPackageStateV1, uninstallByKey } from "./ext-install-planner"


// #408:session-grant 会话级启用(main 内存登记 + 栅栏;生命周期接线在 index.ts)。


import { GATED_WRITE_CHANNELS, HUB_READ_CHANNELS, LOCAL_PACKAGE_READ_CHANNELS } from "./ext-write-channels"
// REQ-234 `#1529`:三档状态的唯一权威 + 重载请求方/记录方 + parentPort `codepuppy.*` 分发(基线 §2.2 / §2.5 / §2.6)。
import { buildDiagnosticsReport, createActivePackageOperations, createCodePuppySidecarHost, createHubRequestStages, createHubViewService, type CodePuppySidecarHost } from "./hub-view"
import { packageScope, type PackageScope } from "./packages-store/packages"
import {
  decodeCredentialValues,
  decodeExtensionScope,
  decodeInstallReference,
  decodePackageScopeKey,
  decodeStatusQuery,
  type ExternalCandidate,
  type ImportSelectedCandidatesResult,
  type InstallResult,
  type PackageActionResult,
  type PackageScopeKey,
} from "../../../ext/host/shared/extension-status-projection"
import { createReloadCoordinator, ledgerDelta, reloadRequestFromIpc, skillContentReload, type LedgerPackage } from "./reload-coordinator"
import { bindConnectorWorkspace } from "./connector-workspace-binding"
import type { CatalogPackageViewV1 } from "../shared/catalog-package-view"
import { isHubRequestId, type HubDiagnosticEntry } from "../../../ext/host/main/codepuppy-sidecar-messages"
import { packageVersionFromRecordsV1 } from "./packages-store/queries"

import { projectScopeIdentity } from "./packages-store/queries"
import { createNativeSources } from "./native-sources"
import { decodeHubEntityRef, packageEntityDetail } from "./hub-entity-detail"
import type { HubEntityDetailResultV1 } from "../shared/hub-entity-detail"
import { desktopUserDataPath } from "../../../ext/host/main/user-data-path"
import type { NativeSourceRowsResultV1 } from "../../../ext/host/shared/native-source-view"




import { getLogger } from "./logging"

import { readPackageAuthorizationV1, savePackageSecretsV1, splitPackageCredentialValues, type PackageAdmissionDeps } from "./package-admission"
import { accountSignInNeeded } from "../shared/package-admission"

import { createPackageUpdateChecker } from "./package-updates"
import { missingPackagePrograms } from "./package-preflight"
import { candidateRuntime, createPluginSources, installedPackageIdentity, parseGitHubSource, suggestPluginVersion, type PreparePluginSourceResultV1 } from "./plugin-sources"
import { locateCommandSource } from "./plugin-command-source"
import { locatedFiles } from "./plugin-command-fence"
import { capturedPluginAdmission, createSourceInstaller, installCatalogFromSource, installedConnectorDeclaration } from "./install-from-source"
import { createPackageDeclarationResolver } from "./package-declarations"
import { connectorAttemptsOf, createManagedMcpConvergence, extensionTargetsOf, managedMcpNamesOf, packageMcpNamesFor } from "./package-mcp-activation"
import { credentialsPublished } from "../../../ext/host/main/sidecar-credentials"


import { isInstallOutcomeV1, packageRemoteHosts, type InstallRequestV1 } from "../../../ext/host/shared/plugin-install"




// REQ-076 T2 的探测 PATH(posix 补包管理器目录,GUI 启动 PATH 不全;win32 原样)不变。#1760 R5(design F-02):判定改用启动前
// 同一个谓词 —— 两类运行器的 uv/Node 由随包启动器提供,git 不再以 /usr/bin 下的开发者工具 shim 存在为可用,且从不执行被判定的程序。
function checkRuntime(tool: unknown, command: unknown): Promise<{ ok: boolean }> {
  if (typeof tool !== "string") return Promise.resolve({ ok: false })
  return checkConnectorRuntimeDependencies({ runtimeDep: [tool], runner: Array.isArray(command) ? connectorPackageRunner(command) : undefined, environment: hostProgramEnvironment() }).then((facts) => ({ ok: facts.missing.length === 0 }))
}

/** registryChannel:冻结环境快照的 registry 通道(REQ-098 #302),由 composition root(index.ts)
 *  注入 —— IPC handler 与 planner 的 catalog 拉取共用同一份,类型必填(无缺省可静默回落 stable)。 */
export { secretMaskDiagnosticsIn } from "../../../ext/host/main/codepuppy-sidecar-messages"

export function registerExtIpcHandlers(
  userDataPath: string,
  registryChannel: "stable" | "preview" | "dev",
  awaitServer: () => Promise<EngineConnection>,
  homeDir: string = homedir(),
  officialRuntime: { stop(): Promise<void>; refresh(): Promise<boolean> } | undefined,
  projectConfigView: (directory: string) => Promise<ProjectConfigView | undefined>,
  /** #1897(ADR-055):原生云工具在 main 的执行面与就绪态(cloud-ipc,main/index.ts 接线);缺席 ⇒ not-authenticated / logged-out。 */
  cloud?: Parameters<typeof createCodePuppySidecarHost>[0]["cloud"],
  /** DESIGN-v033-core-reliability §4.5(#1919):托管 MCP 收敛之前热替换出网放行集(server.ts,main/index.ts 接线;失败即清空)。 */
  refreshEgress?: () => void,
  /** #1994:`extensions-*` 只认产品窗口的主框架(main/index.ts 的 `isAppRenderer`);缺席 = 一律拒绝。 */
  isAppRenderer?: (senderId: number) => boolean,
  /** #1994 §4.1.3:诊断报告里的应用版本与渠道(main/index.ts 接线)。 */
  appInfo: { version: string; channel: string } = { version: "unknown", channel: "unknown" },
) {
assertCodePuppyEnvironmentIdentity()
  const ledgerReady = Promise.resolve()
  /** #1994 R1 #4:`extensions-*` 的统一入口 —— 只认产品窗口的主框架(子框架、别的窗口一律拒),再等账本就绪。 */
  const productHandler = <A extends unknown[], R>(fn: (event: IpcMainInvokeEvent, ...a: A) => R | Promise<R>) =>
    async (event: IpcMainInvokeEvent, ...a: A): Promise<R> => {
      if (!isProductSender(event, isAppRenderer)) throw new Error("extensions: untrusted sender")
      await ledgerReady
      return fn(event, ...a)
    }
  const packageAdmissionDeps: PackageAdmissionDeps = { root: codepuppyGlobalRoot, userDataPath, loadVerifiedCatalog: async () => { const loaded = await refreshRemoteCatalog(userDataPath, registryChannel); return loaded.source === "none" ? loaded : { source: loaded.source, catalog: loaded.catalog, snapshotDigest: loaded.snapshotDigest } }, versionSuggestion: suggestPluginVersion, advisoryGate: input => makeAdvisoryGate(userDataPath)(input), mcpOauthEngine: createPackageMcpOauthEngineV1(awaitServer) }
  const plannerDeps = (): PlannerDeps => {
    // 每次调用解析一次 effective catalog(bundle 会对逐子条目调 resolveEntry —— 不重复打网络)。
    // `#817`:raw 随行保留 —— 签名 package child 启停要从**同一份**已验 catalog 的 `packages[]`
    // 解析。`ac#1136` 勘破更新前提:随包快照自 2026-08-25.2 起**携带** raw package envelope ——
    // 失败是 availability 类(security 类在下方 resolvePackage 里先行拒绝,不触 bundled)、又无
    // LKG 时,resolvePackage 从 bundled 解析到 **found**,不再是 missing。收编理由:与 entries 的
    // bundled 兜底同一信任根(随 app 签名分发),且 enable 侧还要 envelopeDigest / payloadDigest
    // 与准入期 V3 图逐项相等(ext-install-planner.verifyPackageCandidate)—— bundled 永远启不动
    // 一份不是逐字节同一 envelope 的安装。行为钉在 ext-set-state-tx.test.ts 的 `#1136` describe。
    let effective: Promise<{ entries: Catalog["entries"]; raw: DecodedCatalog; channel: "remote" | "cache" | "bundled"; version: string }> | null = null
    const effectiveCatalog = () =>
      (effective ??= (async () => {
        const rc = await refreshRemoteCatalog(userDataPath, registryChannel)
        if (rc.source !== "none") {
          const cat = rc.catalog
          return { entries: [], raw: rc.catalog, channel: rc.source, version: String(cat.version ?? rc.version) }
        }
        // #314/#315:security 类失败落到 bundled 只用于**浏览**;激活解析拒绝(review B2)。
        if (rc.reasonClass === "security") {
          securityBlocked = true
          console.error(`[ext-ipc] catalog SECURITY failure (${rc.error}) — bundled catalog is browse-only; activation resolution REFUSED`)
        }
        const bundled = verifyCatalogSnapshot(bundledSnapshot as SignedCatalogSnapshot, "stable", Date.now())
        if (!bundled) throw Error("Bundled V2 catalog verification failed")
        return { entries: [], raw: bundled.catalog, channel: "bundled" as const, version: bundled.catalog.version }
      })())
    // #315(review B1):advisory 视图**懒冻结** —— 首次取用发生在 resolveEntry 的 await
    // 刷新(可能持久化更新公示)之后,保证本操作用的是刷新后的视图;冻结后 bundle fan-out
    // 与后续位点共享同一份(操作内不再变)。
    let gateMemo: ReturnType<typeof makeAdvisoryGate> | null = null
    const advisoryGate: ReturnType<typeof makeAdvisoryGate> = (input) => (gateMemo ??= makeAdvisoryGate(userDataPath))(input)
    // #315(review B2):security 类失败下 bundled 只许浏览 —— 激活面的条目解析直接拒绝,
    // 不得借道随包 catalog 完成安装(合同「browse-only」不是修辞)。
    let securityBlocked = false
    return {
      ...packageAdmissionDeps,
      advisoryGate,
      resolveEntry: async (catalogId) => {
        const cat = await effectiveCatalog()
        if (securityBlocked) {
          console.error(`[ext-ipc] resolveEntry(${catalogId}) refused: catalog in security-failure state (browse-only)`)
          return null
        }
        const entry = cat.entries.find((e) => e.id === catalogId)
        return entry ? { entry, channel: cat.channel, catalogVersion: cat.version } : null
      },
      // `#817`:签名 package child 启停的解析面 —— 同一份 effective catalog 的 `packages[]`,
      // **(packageId, version) 双键**精确选择(resolveVerifiedPackageV1;同 packageId 多版本可
      // 合法并存,单键 .find 会错拿版本)。security browse-only 与 entries 同语义:整体拒绝。
      resolvePackage: async (packageId, version) => {
        const cat = await effectiveCatalog()
        if (securityBlocked) {
          console.error(`[ext-ipc] resolvePackage(${packageId}@${version}) refused: catalog in security-failure state (browse-only)`)
          return { status: "refused", reason: "verified catalog is in security-failure state (browse-only)" }
        }
        const resolved = resolveVerifiedPackageV1(cat.raw, packageId, version)
        return resolved.status === "found"
          ? { status: "found", channel: cat.channel, identity: resolved.identity }
          : resolved.status === "missing"
            ? { status: "missing", channel: cat.channel, anyVersionPresent: resolved.anyVersionPresent }
            : resolved
      },
      globalRoot: codepuppyGlobalRoot,
    }
  }

const resolveProjectEntry = (projectDir: unknown) => resolveProjectIpcEntry(projectDir, homeDir)

const projectMcpState = async (name: string, projectDir: string, disabled: boolean): Promise<ProjectMcpState> => {
    // `#1709`:与 ext 同一份记录(project-trust-truth.ts),不读项目 prefs
    const identity = projectTrustIdentity(projectDir)
    const decision = identity ? readProjectTrustEntry(identity, (line) => getLogger().warn(line)) : undefined
    if (!hasExtensionsDecision(decision)) return "awaiting-consent"
    if (!extensionsGranted(decision)) return "consent-denied"
    if (disabled) return "disabled"
    return probeProjectMcpActivation(name, projectDir, awaitServer)
  }

const hubViewChangedListeners = new Set<() => void>()

const notifyHubViewChanged = () => {
    for (const listener of hubViewChangedListeners) {
      try { listener() } catch (error) { getLogger()?.warn(`ext-hub-view-changed listener failed: ${error instanceof Error ? error.message : String(error)}`) }
    }
  }

// #1994 §4.3.1:逐包操作的唯一账本;只有用户 / 助手发起、已受理的变更进入它。
const packageOperations = createActivePackageOperations()
packageOperations.onChange(notifyHubViewChanged)
// #1994 D-1:renderer 交来的 OAuth 尝试由 main 自己读到终态;失败原因按连接器进投影。
const oauthEngine = packageAdmissionDeps.mcpOauthEngine!
const oauthAttempts = createOAuthAttemptTracker(oauthEngine, notifyHubViewChanged)
const scopeKeyOf = (directory: unknown) => {
  if (typeof directory !== "string") return ""
  try { return packageScope({ project: directory }).scopeKey } catch { return "" }
}
const installTargetOf = (request: InstallRequestV1) => ({
  targetKey: request.source?.kind === "catalog" ? request.source.catalogId : "ref:" + JSON.stringify(request.source ?? null),
  scopeKey: request.effect?.kind === "project" ? scopeKeyOf(request.effect.directory) : "",
})
const trackedInstall = (request: InstallRequestV1) =>
  packageOperations.run(installTargetOf(request), "installing", async (bind) => {
    const result = await installFromSource(request)
    if (isInstallOutcomeV1(result) && result.ok) bind(result.packageId)
    return result
  }, request.requestId)

const runManagedMcp = createManagedMcpConvergence({ root: codepuppyGlobalRoot, awaitServer, directory: codepuppyUserWorkspaceDir, userDataPath: () => userDataPath, log: (line) => getLogger()?.warn(line), credentialsPublished })

const mcpDependencyErrors = new Map<string, string>()

const mcpDependencyKey = (directory: string, name: string) => JSON.stringify([directory, name])

const convergeManagedMcp = async (names: readonly string[], directory?: string, options?: { restart?: boolean }) => {
    // DESIGN-v033-core-reliability §4.5(#1919):连接器增删的出网放行先在 main 热替换,收敛再连;失败清空动态半场(fail-closed)。
    refreshEgress?.()
    const results = await runManagedMcp(names, directory, options)
    for (const result of results) {
      const key = mcpDependencyKey(result.directory, result.name)
      if (result.detail?.startsWith("dependency-missing:")) mcpDependencyErrors.set(key, result.detail)
      else mcpDependencyErrors.delete(key)
    }
    notifyHubViewChanged()
    return results
  }

const reloads = createReloadCoordinator({
    restartEngine: () => officialRuntime?.refresh() ?? Promise.resolve(false),
    // #1994 §2.2-B/C:engine-ready 才全量;重载只收敛该代条目所属的包,认不出的条目不产生目标。
    applyPackageMcp: async (convergence) => {
      const state = readPackageLedgerStateV1(codepuppyGlobalRoot(), { sideEffectFree: true })
      if (!state.ok) return
      const names = packageMcpNamesFor(state.packageGraphs, convergence.phase === "engine-ready" ? convergence : { phase: "reload", targets: extensionTargetsOf(state.packageGraphs, convergence.items.map(item => item.id)) })
      if (names.length) await convergeManagedMcp(names, convergence.phase === "engine-ready" ? convergence.directory : undefined)
    },
    log: (line) => getLogger()?.log(line),
    onChange: notifyHubViewChanged,
  })


const hostCodeDefinitions = () => packagesStoreForRead(userDataPath)?.read(db => JSON.stringify(db.prepare("SELECT p.pkg,p.manifest_digest,p.desired_state,c.entry_id,c.enabled,c.tripped_at,c.runtime_digest FROM packages p JOIN components c ON c.pkg = p.pkg WHERE c.kind = 'opencode-plugin' ORDER BY p.pkg,c.entry_id").all()))
let previousHostCodeDefinitions = hostCodeDefinitions()

// DESIGN-v033-core-reliability §4.4(#1919):提交后只按作用域发差集;声明式变更经热层、托管收敛与快照监视就地生效,
// 只有技能内容 / 云条目要非强制重建 Location,只有宿主代码在空闲后重启引擎。
const ledgerScopeOf = (scope: "global" | { project: string }) => (graph: PackageGraphV1) =>
  scope === "global" ? !graph.effect : graph.effect?.kind === "project" && graph.effect.projectPath === scope.project
const ledgerPackagesIn = (state: ReturnType<typeof readPackageLedgerStateV1>, scope: "global" | { project: string }): LedgerPackage[] => {
  if (!state.ok) return []
  const enabled = new Map(state.records.map(record => [record.id, record.desiredState === "enabled"]))
  return state.packageGraphs.filter(ledgerScopeOf(scope)).map(graph => ({
    packageId: graph.packageId,
    components: [graph.root, ...graph.children].map(node => ({ id: node.componentId, kind: node.kind, digest: node.manifestDigest, enabled: enabled.get(node.componentId) ?? enabled.get(graph.packageId) ?? true })),
  }))
}
let previousLedger = readPackageLedgerStateV1(codepuppyGlobalRoot(), { sideEffectFree: true })
setPackagesReload(scope => {
  const ledger = readPackageLedgerStateV1(codepuppyGlobalRoot(), { sideEffectFree: true })
  const delta = ledgerDelta(ledgerPackagesIn(previousLedger, scope), ledgerPackagesIn(ledger, scope))
  previousLedger = ledger
  const nextHostCode = hostCodeDefinitions()
  const hostCodeChanged = nextHostCode !== previousHostCodeDefinitions
  previousHostCodeDefinitions = nextHostCode
  const items = delta.items.map(id => ({ id, scope: scope === "global" ? "global" as const : "project" as const }))
  const target = scope === "global" ? "global" as const : { directory: scope.project }
  if (hostCodeChanged) reloads.request({ origin: "host-code", scope: "global", items, reason: "host code changed" })
  else if (delta.rebuild) reloads.request({ origin: "ledger-commit", scope: target, items, reason: "package ledger committed" })
  notifyHubViewChanged()
})

const hubRequests = createHubRequestStages({ log: (line) => getLogger()?.warn(line), onChange: notifyHubViewChanged })

const nativeSources = createNativeSources({
    root: codepuppyGlobalRoot,
    home: homeDir,
    descriptions: async (directory) => {
      const client = engineClient(await awaitServer())
      const location = { directory }
      await pluginsLoaded(() => client.plugin.list({ location })) // 2.6.7: a cold folder's lists answer empty
      const [skills, agents, commands] = await Promise.all([client.skill.list({ location }), client.agent.list({ location }), client.command.list({ location })])
      const records = (value: { data: readonly unknown[] }) => value.data.filter((item): item is Record<string, unknown> => !!item && typeof item === "object")
      return { skills: records(skills), agents: records(agents), commands: records(commands) }
    },
    consent: (projectDir) => {
      const identity = projectTrustIdentity(projectDir)
      const decision = identity ? readProjectTrustEntry(identity, (line) => getLogger().warn(line)) : undefined
      if (!hasExtensionsDecision(decision)) return "awaiting-consent"
      return extensionsGranted(decision) ? "granted" : "consent-denied"
    },
    pending: (directory) => reloads.pendingFor(directory ?? codepuppyUserWorkspaceDir()) !== undefined,
    defaultDirectory: () => codepuppyUserWorkspaceDir(),
    ownRoots: () => [desktopUserDataPath()],
    requestReload: (reason, kind) => void reloads.request({ origin: kind === "plugin" ? "host-code" : "native-source", scope: "global", items: [], reason }),
    log: (line) => getLogger()?.warn(line),
  })

ipcMain.handle("ext-config-health", async () => {
    const { checkEngineConfigDocument } = await import("virtual:opencode-server")
    return configHealth(checkEngineConfigDocument)
  })

ipcMain.handle("ext-check-runtime", (_event: IpcMainInvokeEvent, tool: unknown, command?: unknown) => checkRuntime(tool, command))

ipcMain.handle("ext-office-runtime", () => officeRuntimeReadiness())

// `#1889`: no factory-skill bypass is left; first-party skills are preinstalled packages with their own rows.
ipcMain.handle("ext-factory-skill-ids", () => [])

ipcMain.handle("builtin-read", () => {
    const gov = readBuiltinPolicy()
    return { gov, protection: protectionInfo(), factoryDenied: factoryDeniedSkills() }
  })

ipcMain.handle("builtin-apply", (_event: IpcMainInvokeEvent, gov: unknown, visibleAgents: unknown, confirmBuildDisable?: boolean) => {
    const agents = Array.isArray(visibleAgents) ? visibleAgents.filter((a): a is string => typeof a === "string") : []
    return applyBuiltinPolicy(normalizeBuiltinPolicy(gov), agents, confirmBuildDisable === true)
  })

ipcMain.handle("builtin-reset", () => resetBuiltinPolicy())

const issuedAgentImports = new Map<string, { name: string; composed: string }>()

ipcMain.handle("ext-import-agent-preview", async (event: IpcMainInvokeEvent, token: string, filePath: string) => {
    try {
      if (typeof token !== "string" || typeof filePath !== "string" || !filePath.endsWith(".md"))
        return { ok: false, reason: "请选择 .md agent 文件" }
      const bytes = await pickedFiles.read(event.sender.id, token, filePath) // 授权校验 + 单次消费(codex H1)
      if (bytes.byteLength > 256 * 1024) return { ok: false, reason: "文件过大(>256KB)" }
      const parsed = parseAgentImport(Buffer.from(bytes).toString("utf8"))
      if (!parsed.ok) return parsed
      const previewId = randomUUID()
      issuedAgentImports.set(previewId, { name: parsed.name, composed: parsed.composed })
      if (issuedAgentImports.size > 16) issuedAgentImports.delete(issuedAgentImports.keys().next().value!)
      return { ...parsed, previewId }
    } catch (error) {
      return { ok: false, reason: error instanceof Error ? error.message : "读取失败" }
    }
  })

ipcMain.handle(LOCAL_PACKAGE_READ_CHANNELS.listNativeSources, async (_event: IpcMainInvokeEvent, projectDir?: unknown): Promise<NativeSourceRowsResultV1> => {
    await ledgerReady
    const project = projectDir === undefined ? undefined : resolveProjectEntry(projectDir)
    if (project && !project.ok) return { ok: false, reason: "unreadable" }
    try {
      return { ok: true, rows: await nativeSources.rows(project?.projectDir) }
    } catch (error) {
      getLogger().error(`[d6-native-sources] native source bindings unreadable: ${error instanceof Error ? error.message : String(error)}`)
      return { ok: false, reason: "unreadable" }
    }
  })

// 0.3.7 r2:定制中心单个技能 / 助手详情(只读)。包里的条目读包账本;本机条目只读此刻列表里看得见的那条绑定。
ipcMain.handle(LOCAL_PACKAGE_READ_CHANNELS.entityDetail, async (_event: IpcMainInvokeEvent, ref: unknown): Promise<HubEntityDetailResultV1> => {
    await ledgerReady
    const decoded = decodeHubEntityRef(ref)
    if (!decoded) return { ok: false, reason: "not-found" }
    try {
      if (decoded.source === "package") return packageEntityDetail(decoded, installedPackages())
      const project = decoded.projectDir === undefined ? undefined : resolveProjectEntry(decoded.projectDir)
      if (project && !project.ok) return { ok: false, reason: "not-found" }
      return await nativeSources.detail({ ...decoded, ...(project ? { projectDir: project.projectDir } : {}) })
    } catch (error) {
      getLogger().error(`[hub-entity-detail] unreadable: ${error instanceof Error ? error.message : String(error)}`)
      return { ok: false, reason: "unreadable" }
    }
  })

ipcMain.handle(LOCAL_PACKAGE_READ_CHANNELS.listInstalledPackages, async (): Promise<InstalledPackagesResultV1> => {
    await ledgerReady
    const state = readPackageLedgerStateV1(codepuppyGlobalRoot())
    if (!state.ok) {
      // 账本失败可能带本机路径；日志保留细节，IPC 只发布稳定原因码和用户文案。
      getLogger().error(`[req128-local-packages] package ledger unreadable: ${state.reason}`)
      return {
        ok: false as const,
        reasonCode: "ledger-unreadable" as const,
        reason: "本机的已安装清单这次读不出来,所以这里暂时列不出已装的扩展包 —— 这不代表没装。",
      }
    }
    // Design v3.4 R-l: the sidecar host keeps the latest state for this package's current tree only.
    const languageServersOf = (graph: (typeof state.packageGraphs)[number]) => {
      const languageServers = codepuppySidecarHost.languageServers(graph.packageId, graph.pluginTree?.treeDigest ?? graph.pluginLink?.bindingId)
      return languageServers.length ? { languageServers } : {}
    }
    // #2000:远程连接器的主机名(详情页头「mcp.supabase.com」那一截)。
    const remoteHostsOf = (graph: (typeof state.packageGraphs)[number]) => {
      const hosts = packageRemoteHosts(graph.declarations)
      return hosts.length ? { remoteHosts: hosts } : {}
    }
    // #2000:在哪里运行,与搜索结果同一事实(安装卡头一行「本地 / 云端 · 来源」读它)。
    const manifests = installedPackages()
    const runsOf = (graph: (typeof state.packageGraphs)[number]) => {
      const manifest = manifests.find((pkg) => pkg.manifest.id === graph.packageId && pkg.scopeKey === (graph.effect?.projectPathHash ?? ""))?.manifest
      const runs = manifest ? candidateRuntime(manifest).runs : undefined
      return runs ? { runs } : {}
    }
    return {
      ok: true as const,
      packages: state.packageGraphs.filter(graph => graph.root.kind !== "mcp" || graph.children.length > 0).map((graph) => ({
        packageId: graph.packageId,
        desiredState: packageNodeRecord(graph, graph.root, state.records)?.desiredState ?? null,
        installedGraphDigest: graph.installedGraphDigest,
        // `#784`(owner 裁决):插件作者自己声明的显示名。存量图没有这个字段 ⇒ `null`,
        // 由呈现层回退到 root 组件名。**这一栏只管显示**,任何判定都不许读它。
        displayName: graph.displayName ?? null,
        ...(graph.description ? { description: graph.description } : {}),
        ...remoteHostsOf(graph),
        ...runsOf(graph),
        // 回退用的 root 组件名。它**是**一个技能的名字,不是包名 —— 只在没有显示名时才用。
        rootComponentName: graph.root.name,
        version: packageVersionFromRecordsV1(graph, state.records),
        origin: packageNodeRecord(graph, graph.root, state.records)?.origin ?? null,
        ...(graph.source ? { source: graph.source } : {}),
        ...(graph.upstreamOrigin ? { upstreamOrigin: graph.upstreamOrigin } : {}),
        ...(graph.effect ? { effect: graph.effect } : {}),
        ...(graph.notRunning ? { notRunning: graph.notRunning } : {}),
        ...languageServersOf(graph),
        components: [graph.root, ...graph.children].map((node) => ({
          componentId: node.componentId,
          kind: node.kind as string,
          name: node.name,
          required: node.required,
          // 裁决 B 之后本地包装完默认 `disabled` ⇒ 这个面必须交出开关的当前值,
          // 否则 Hub 画不出「已安装但未启用」,用户装完拿不到任何东西。
          desiredState: packageNodeRecord(graph, node, state.records)?.desiredState ?? null,
        })),
      })),
    }
  })

registerPackageCatalogReadIpcHandlers(
    (channel, handler) => ipcMain.handle(channel, handler),
    () => refreshRemoteCatalog(userDataPath, registryChannel),
  )

ipcMain.handle("ext-package-authorization", async (_event: IpcMainInvokeEvent, packageId: unknown, scopeKey: unknown) => {
    await ledgerReady
    if (typeof packageId !== "string") return { ok: false, reason: "invalid package identity" }
    return readPackageAuthorizationV1(packageId, packageAdmissionDeps, typeof scopeKey === "string" ? scopeKey : "")
  })

ipcMain.handle("ext-package-installed", (_event: IpcMainInvokeEvent, catalogId: unknown) => {
    if (typeof catalogId !== "string" || catalogId.length === 0 || catalogId.length > 160)
      return { ok: false as const, reason: "invalid catalogId" }
    const state = readPackageLedgerStateV1(codepuppyGlobalRoot())
    // 「读不出来」与「没装」不是一回事:折叠成 installed:false 会让用户在一本损坏的账本上
    // 看到一个装好的包显示成没装,而「移除」按钮随之消失。
    if (!state.ok) return { ok: false as const, reason: state.reason }
    const graph = state.packageGraphs.find((candidate) => candidate.packageId === catalogId)
    if (!graph) return { installed: false as const }
    return {
      installed: true as const,
      packageId: graph.packageId,
      installedGraphDigest: graph.installedGraphDigest,
      components: [graph.root, ...graph.children].map((node) => ({
        componentId: node.componentId,
        kind: node.kind as string,
        name: node.name,
        required: node.required,
      })),
    }
  })

// DESIGN-v033-plugins-preview-office §4.5 / R8:已安装包的能力视图,只读包账本;读不出时为 null(组件按目录视图显示)。
ipcMain.handle("ext-installed-capabilities", async (_event: IpcMainInvokeEvent, packageId: unknown, scope: unknown) => {
    if (typeof packageId !== "string" || packageId.length === 0) return null
    // 与其它账本读方一样,等恢复与迁移收敛后再读。
    await ledgerReady
    const target = scope === "global" ? "global" as const
      : typeof scope === "object" && scope !== null && "project" in scope && typeof scope.project === "string" ? { project: scope.project } : undefined
    return target ? installedPackageCapabilities(packageId, target) : null
  })

ipcMain.handle("ext-read-builtin-skill", (_event: IpcMainInvokeEvent, builtinAssetKey: string) =>
    readBuiltinSkill(builtinAssetKey),
  )

const pickImportSkillDir = async (): Promise<{ ok: true; srcDir: string } | { ok: false; canceled: true; reason: string }> => {
    // headless/测试短路;打包态不读(#1850,打包事实取启动时冻结的环境快照),目录只能由用户在系统对话框里选
    const fixed = devSwitch("CODEPUPPY_OPEN_DIR", getCodePuppyEnvironment().packaged)
    if (fixed) return { ok: true, srcDir: fixed }
    const result = await dialog.showOpenDialog({
      properties: ["openDirectory"],
      title: "选择要添加的插件文件夹",
      defaultPath: ensureUserWorkspaceDir() ?? undefined,
    })
    if (result.canceled || result.filePaths.length === 0) return { ok: false, canceled: true, reason: "已取消" }
    return { ok: true, srcDir: result.filePaths[0]! }
  }

ipcMain.handle("ext-list-installs", async (_event: IpcMainInvokeEvent, projectDir?: string) => {
    if (projectDir === undefined) return listInstalls()
    const resolved = resolveProjectEntry(projectDir)
    if (resolved.ok) {
      const view = listInstalls(resolved.projectDir)
      const disabledMcpNames = new Set(
        readLedgerV2(resolved.root, { sideEffectFree: true }).records
          .filter((record) => record.kind === "mcp" && record.desiredState === "disabled")
          .map((record) => record.name),
      )
      return {
        ...view,
        project: await Promise.all(
          view.project.map(async (receipt) =>
            receipt.type === "mcp"
              ? {
                  ...receipt,
                  projectMcpState: await projectMcpState(
                    receipt.name,
                    resolved.projectDir,
                    disabledMcpNames.has(receipt.name),
                  ),
                }
              : receipt,
          ),
        ),
      }
    }
    const view = listInstalls()
    view.warnings.push(resolved.reason)
    return view
  })

ipcMain.handle("ext-trust-check", (event: IpcMainInvokeEvent, requestedDirectory: unknown, origin?: unknown) => projectIpcHandler(
    homeDir,
    (reason) => ({ prompted: false, granted: false, reason }),
    async (event: IpcMainInvokeEvent, project) => {
    const directory = project.projectDir
    // #356:project 账本 v1→v2 adoption —— 必须在下面两个早退(无 executable / 已有信任决策)
    // **之前**执行:纯文本 skill/agent 项目与已决策项目同样收编。等 ledgerReady(全局恢复收敛)
    // 后进行;拒绝 loud log 零改动 —— busy/transient 在下一次项目打开的 trust-check 自然重试
    // (adoption 幂等,renderer 的一次性 checked 吞不掉);gate/锁只罩迁移,不横跨原生确认框。
    await ledgerReady
    // `#1709`:身份 = 规范项目目录 + 目录 inode;在弹框前取下,写入前复核。
    const identityRead = withProjectIpcEntryIdentity(project, homeDir, (current) => projectTrustIdentity(current.projectDir))
    if (!identityRead.ok) return { prompted: false, granted: false, reason: identityRead.reason }
    const identity = identityRead.value
    if (!identity) return { prompted: false, granted: false, reason: "fail closed: project directory identity cannot be confirmed" }
    const decision = readProjectTrustEntry(identity, (line) => getLogger().warn(line))
    if (hasExtensionsDecision(decision)) return { prompted: false, granted: extensionsGranted(decision) }

    const configRead = withProjectIpcEntryIdentity(project, homeDir, (current) => {
      try {
        return fs.readFileSync(path.join(current.root, "codepuppy.jsonc"), "utf8")
      } catch {
        return null
      }
    })
    if (!configRead.ok) return { prompted: false, granted: false, reason: configRead.reason }
    const pluginsRead = withProjectIpcEntryIdentity(project, homeDir, (current) => {
      try {
        return fs.readdirSync(path.join(current.root, "plugins"))
      } catch {
        return []
      }
    })
    if (!pluginsRead.ok) return { prompted: false, granted: false, reason: pluginsRead.reason }
    const jsoncText = configRead.value
    const pluginFiles = pluginsRead.value
    const exec = listProjectExecutables(jsoncText, pluginFiles)

    const view = await (async () => {
      for (let attempt = 0; attempt < 2; attempt++) {
        // Location 沿用会话路由拼写;回复里的规范身份仍与准入结果核对。
        const current = await projectConfigView(requestedDirectory as string).catch(() => undefined)
        if (current?.directory === directory && current.complete) return current
      }
      return undefined
    })()
    if (!view) {
      getLogger().log(`[req060-trust] project config view incomplete: ${directory}`)
      return { prompted: false, granted: false, incomplete: true }
    }
    const executable = [...projectExecutableRows(exec, view.withheld), ...installedPackages().filter(pkg => pkg.scope !== "global" && pkg.scope.project === directory).flatMap(pkg => pkg.entries.filter(item => ["mcp", "hook", "lsp", "monitor", "opencode-plugin"].includes(item.entry.kind)).map(item => item.entry.sourceName))]
    // I-47:打开会话时只问可执行物(只有技能的项目不弹框);用户在定制中心卡上点「允许」时,项目里等待同意的本机条目也由同一个框问一次。
    const rows = executable.length || origin !== "hub-allow" ? executable
      : projectNativeRows(await nativeSources.rows(directory).catch((error: unknown) => (getLogger().warn(`[req060-trust] native source bindings unreadable: ${String(error)}`), [])))
    if (!rows.length) return { prompted: false, granted: false }
    const parent = BrowserWindow.fromWebContents(event.sender) ?? undefined
    const { type, message, detail, buttons, checkboxLabel } = projectTrustDialogCopy(rows.join("\n"), executable.length > 0)
    const opts = { type, title: "项目自带扩展加载确认(首次)", message, detail, buttons, defaultId: 1, cancelId: 1, checkboxLabel, checkboxChecked: false }
    const res = parent ? await dialog.showMessageBox(parent, opts) : await dialog.showMessageBox(opts)
    const granted = res.response === 0 && res.checkboxChecked
    // 「允许」但未勾知情确认 = 未决(不落盘,下次再弹)——落 denied 会把手滑变成永久拒绝。
    if (res.response === 0 && !res.checkboxChecked) {
      getLogger().log(`[req060-trust] allow clicked without acknowledgement — treated as undecided: ${directory}`)
      return { prompted: true, granted: false }
    }
    // 确认框开着期间目录被换掉(改名 / 删掉后重建)⇒ 这次决定不落到另一个目录上
    const still = withProjectIpcEntryIdentity(project, homeDir, (current) => projectTrustIdentity(current.projectDir))
    const written =
      still.ok && still.value?.ino === identity.ino
        ? await recordProjectTrustDecision(identity, granted, new Date().toISOString(), (line) => getLogger().warn(line))
        : { ok: false as const, reason: "project directory identity changed while the dialog was open" }
    if (!written.ok) {
      getLogger().error(`[req060-trust] failed to persist decision: ${written.reason}`)
      return { prompted: true, granted: false, persistError: written.reason }
    }
    getLogger().log(`[req060-trust] ${granted ? "granted" : "denied"} for project: ${directory}`)
    return { prompted: true, granted }
    },
  )(event, requestedDirectory))

const resolveEffectiveCatalog = async (): Promise<{
    entries: Catalog["entries"]
    channel: "remote" | "cache" | "bundled"
    version: string
    packages?: CatalogPackageViewV1[]
  }> => {
    const rc = await refreshRemoteCatalog(userDataPath, registryChannel)
    if (rc.source !== "none") {
      const cat = rc.catalog
      // REQ-234 `#1531`(审计 R1 Major 2):同一次刷新里 main 评估过的签名包视图,三档视图据此把包列给 agent。
      return { entries: [], channel: rc.source, version: String(cat.version ?? rc.version), ...(rc.packageViews ? { packages: rc.packageViews } : {}) }
    }
    const bundled = verifyCatalogSnapshot(bundledSnapshot as SignedCatalogSnapshot, "stable", Date.now())
        if (!bundled) throw Error("Bundled V2 catalog verification failed")
    return { entries: [], channel: "bundled" as const, version: bundled.catalog.version }
  }

const pluginSources = createPluginSources({
    locateCommand: locateCommandSource,
    locatedFiles,
    // #2000: an update or rebuilt own plugin inherits, per field, what its installed package declared (the install plan).
    installedDeclaration: (converted, scope) => installedConnectorDeclaration(userDataPath, converted, scope),
    // DESIGN-connector-local-reach §4.2: container images pinned through the policy proxy, app names read from installed bundles,
    // and Docker's state for container candidates — all main's one owner of each (server.ts).
    pinImage: async (reference) => (await import("./server")).containerConnectors().pinImage(reference),
    appName: async (bundleId) => (await import("./server")).installedAppName(bundleId),
    dockerState: async () => (await import("./server")).containerConnectors().dockerState(),
    installed: () => {
      const state = readPackageLedgerStateV1(codepuppyGlobalRoot(), { sideEffectFree: true })
      if (!state.ok) return []
      return [
        ...state.packageGraphs.map(graph => ({ packageId: graph.packageId, ...installedPackageIdentity(graph), enabled: packageNodeRecord(graph, graph.root, state.records)?.desiredState === "enabled" })),
        ...state.records.map(record => ({ packageId: record.id, name: record.name, enabled: record.desiredState === "enabled" })),
      ]
    },
    catalog: async () => {
      const loaded = await packageAdmissionDeps.loadVerifiedCatalog()
      if (loaded.source === "none") return []
      const evaluated = await evaluateCatalogPackagesForHost(loaded.catalog)
      return evaluated.views.filter(view => view.verdict === "compatible").map(view => {
        const manifest = loaded.catalog.usable.find(item => item.manifest.id === view.catalogId)!.manifest
        const kind = manifest.entries.length === 1 ? manifest.entries[0]!.kind : "plugin"
        return {
          id: view.catalogId, source: "catalog" as const, name: manifest.name,
          displayName: view.presentation.displayName, description: view.presentation.description,
          kind: kind === "mcp" || kind === "skill" || kind === "agent" ? kind : "plugin" as const,
          ...candidateRuntime(manifest), upstream: { version: view.presentation.version },
        }
      })
    },
    catalogPackage: async (id, version) => {
      const loaded = await packageAdmissionDeps.loadVerifiedCatalog()
      if (loaded.source === "none") return
      const item = (await acceptedCatalogPackage({ catalog: loaded.catalog, packageId: id })).manifest
      return !version || item.version === version ? item : undefined
    },
  })

const packageUpdates = createPackageUpdateChecker({
    installed: () => {
      const state = readPackageLedgerStateV1(codepuppyGlobalRoot(), { sideEffectFree: true })
      return state.ok ? state.packageGraphs.map(graph => ({
        graph: !graph.source && packageNodeRecord(graph, graph.root, state.records)?.origin === "catalog" ? { ...graph, source: { kind: "catalog" as const } } : graph,
        version: packageVersionFromRecordsV1(graph, state.records),
      })) : []
    },
    sources: pluginSources,
    catalogVersion: async id => {
      const loaded = await packageAdmissionDeps.loadVerifiedCatalog()
      if (loaded.source === "none") return
      const item = loaded.catalog.usable.find(item => item.manifest.id === id)
      return item ? { listed: true as const, version: item.manifest.version ?? loaded.catalog.version } : { listed: false as const }
    },
  })

ipcMain.handle(LOCAL_PACKAGE_READ_CHANNELS.preflightPackageSource, async (_event: IpcMainInvokeEvent, candidateId: unknown): Promise<string[]> => {
    if (typeof candidateId !== "string" || pluginSources.isCommandCandidate(candidateId)) return []
    try {
      const converted = await pluginSources.convertCandidate(candidateId)
      return converted.ok ? await missingPackagePrograms(converted.package.entries, hostProgramEnvironment()) : []
    } catch { return [] }
  })

ipcMain.handle(LOCAL_PACKAGE_READ_CHANNELS.checkPackageUpdates, async (_event: IpcMainInvokeEvent, packageId: unknown) => {
    await ledgerReady
    return packageUpdates.check(typeof packageId === "string" ? packageId : undefined)
  })

const readClonedCommit = (directory: string): string | undefined => {
    try {
      const head = fs.readFileSync(path.join(directory, ".git", "HEAD"), "utf8").trim()
      if (/^[0-9a-f]{40}$/.test(head)) return head
      const ref = head.replace(/^ref: /, "")
      const loose = path.join(directory, ".git", ref)
      if (fs.existsSync(loose)) return fs.readFileSync(loose, "utf8").trim()
      return fs.readFileSync(path.join(directory, ".git", "packed-refs"), "utf8").split("\n").find(line => line.endsWith(" " + ref))?.slice(0, 40)
    } catch { return undefined }
  }

const sourceFailureDetail = (error: unknown, fallback: string, paths: readonly string[] = []) => {
    const detail = error instanceof Error ? error.message
      .replace(/Cloning into '[^']*'\.{0,3}\s*/gi, "")
      .replace(/:\/\/[^\s/@]+@/g, "://[redacted]@")
      .replace(/[^\s"'<>]*codepuppy-import-git-[^\s"'<>]*/g, "[redacted]") : ""
    const line = sanitizeTransportError(detail, [...paths, tmpdir()]).split("\n")[0]!.replace(/\s+/g, " ").trim().slice(0, 200)
    return line || fallback
  }

const preparePluginSource = async (input: unknown): Promise<PreparePluginSourceResultV1> => {
    if (!input || typeof input !== "object" || Array.isArray(input))
      return { ok: false, detail: "Invalid source selection" }
    const raw = input as Record<string, unknown>
    if (raw.kind === "folder" && Object.keys(raw).every(key => key === "kind")) {
      const picked = await pickImportSkillDir()
      if (!picked.ok) return { ok: false, canceled: true, detail: picked.reason }
      try {
        return { ok: true, prepared: await pluginSources.prepareCapture(await pluginSources.captureFolder(picked.srcDir)) }
      } catch (error) {
        return { ok: false, detail: sourceFailureDetail(error, "The selected folder could not be read as a plugin package", [picked.srcDir]) }
      }
    }
    if (raw.kind !== "git" || typeof raw.url !== "string" || !Object.keys(raw).every(key => key === "kind" || key === "url"))
      return { ok: false, detail: "Invalid source selection" }
    try {
      const github = parseGitHubSource(raw.url)
      if (github) return { ok: true, prepared: await pluginSources.prepareCapture(await pluginSources.captureGit(github.repository, github.ref, github.path)) }
      if (URL.parse(raw.url)?.hostname !== "github.com") {
        if (!validGitUrl(raw.url)) return { ok: false, detail: "This address is not a supported Git repository" }
        const cloned = await cloneSkillGitToTmp(raw.url)
        if (!cloned.ok) return { ok: false, detail: sourceFailureDetail(new Error(cloned.reason), "Git source preparation failed: the source could not be read as a plugin package or marketplace") }
        try {
          const folder = await pluginSources.captureFolder(cloned.srcDir)
          // The clone directory is temporary: the package's provenance is the address and the commit it resolved to.
          const commit = readClonedCommit(cloned.srcDir)
          if (!commit) return { ok: false, detail: "Git source preparation failed: the source could not be read as a plugin package or marketplace" }
          return { ok: true, prepared: await pluginSources.prepareCapture({ ...folder, source: { kind: "git", locator: raw.url as string, repository: raw.url as string, commit, pluginPath: "" } }) }
        } finally { cloned.cleanup() }
      }
      return { ok: false, detail: "This address is not a supported Git repository" }
    } catch (error) {
      return { ok: false, detail: sourceFailureDetail(error, "Git source preparation failed: the source could not be read as a plugin package or marketplace") }
    }
  }

ipcMain.handle(LOCAL_PACKAGE_READ_CHANNELS.preparePluginSource, (_event: IpcMainInvokeEvent, input: unknown) => preparePluginSource(input))

const activatePackageMcp = (packageId: string) => convergeManagedMcp(managedMcpNamesOf(codepuppyGlobalRoot(), packageId))

// DESIGN-v033-core-reliability §4.4(#1919 R1):只有链接包原样重装会走到这里;按包自己的作用域发,不看默认目录有没有在途代(在途代不一定含它)。
const reloadPackageSkills = (packageId: string, scope: "global" | { project: string }) => {
  const state = readPackageLedgerStateV1(codepuppyGlobalRoot(), { sideEffectFree: true })
  const graphs = state.ok ? state.packageGraphs.map(graph => ({ packageId: graph.packageId, ...(graph.effect?.kind === "project" ? { projectPath: graph.effect.projectPath } : {}), componentIds: [graph.root, ...graph.children].map(node => node.componentId) })) : []
  reloads.request(skillContentReload(packageId, scope, graphs))
}


  const sourceInstaller = createSourceInstaller({ userDataPath, sources: pluginSources, activateMcp: activatePackageMcp, reloadSkills: reloadPackageSkills,
    deferConvergence: (request) => deferredConvergence.has(request.requestId),
    catalogInstall: (id, request) => installCatalogFromSource(id, request, { admission: packageAdmissionDeps, catalogInstall: intent => installCatalog(intent, plannerDeps()) }) })
  // DESIGN-v033-core-reliability §4.4(#1919):自建连接器的增删由托管收敛逐 Location 生效,不重建 Location、不重启引擎。
  const persistMcpBody = async (name: string, server: Record<string, unknown>, vars?: string[]) => {
    const result = await installCustomMcp(userDataPath, name, server, vars)
    if (result.ok) await convergeManagedMcp([result.name])
    return result
  }
  const removeMcpLegacyBody = async (name: unknown) => {
    const result = await uninstallByKey({ type: "mcp", name, scope: "global" })
    if (result.ok && typeof name === "string") await convergeManagedMcp([name])
    return result
  }
  const importAgentConfirmBody = async (previewId: unknown) => {
    const issued = typeof previewId === "string" ? issuedAgentImports.get(previewId) : undefined
    if (!issued) return { ok: false, reason: "Preview is unavailable" }
    const result = await installCustomAgent(userDataPath, issued.name, issued.composed)
    if (result.ok) issuedAgentImports.delete(previewId as string)
    return result
  }
  const gatedWrite = {
    installCatalog: (intent: unknown) => installCatalog(intent, plannerDeps()),
    uninstallV2: (intent: unknown) => uninstallByKey(intent),
    uninstallPackage: async (packageId: unknown, projectDir?: unknown) => {
      const before = installedPackages().filter(pkg => pkg.manifest.id === packageId).flatMap(pkg => pkg.entries.filter(item => item.entry.kind === "mcp").map(item => item.hostName))
      if (projectDir !== undefined && !resolveProjectEntry(projectDir).ok) return { ok: false, reason: "Project identity cannot be confirmed" }
      const result = await uninstallPackageV1(packageId, { scope: typeof projectDir === "string" ? { project: projectDir } : "global" })
      if (result.ok) await convergeManagedMcp(before)
      return result
    },
    setNativeSourceState: (intent: unknown) => nativeSources.setState(intent),
    setPackageState: (intent: unknown) => setPackageStateV1(intent, plannerDeps()),
    savePackageSecrets: (intent: unknown) => savePackageSecretsV1(intent, packageAdmissionDeps),
    installFromSource: (request: unknown) => sourceInstaller(request as InstallRequestV1),
    setInstallState: (intent: unknown) => setInstallStateByKey(intent, plannerDeps()),
    removeMcpLegacy: removeMcpLegacyBody,
    persistMcp: persistMcpBody,
    importAgentConfirm: importAgentConfirmBody,
    reloadRequest: async (input: unknown) => {
      const decoded = reloadRequestFromIpc(input)
      if (!decoded.ok) return decoded
      const { scope } = decoded.request
      if (scope !== "global" && !resolveProjectEntry(scope.directory).ok) return { ok: false, reason: "Project identity cannot be confirmed" }
      return { ok: true, ...reloads.request(decoded.request) }
    },
  }

  const resolvePackageDeclarationsV1 = createPackageDeclarationResolver()

ipcMain.handle("ext-advisory-active", () => listAdvisoryBlockedFacts(userDataPath))

  ipcMain.handle("ext-session-grant", async (_event: IpcMainInvokeEvent, input: unknown) => {
    await ledgerReady
    const deps = plannerDeps()
    return grantSessionGrant(input, {
      registry: sessionGrantRegistry,
      globalRoot: codepuppyGlobalRoot,
      resolveEntry: deps.resolveEntry,
      advisoryGate: deps.advisoryGate,
    })
  })
  ipcMain.handle("ext-session-grant-revoke", (_event: IpcMainInvokeEvent, input: unknown) =>
    revokeSessionGrant(input, { registry: sessionGrantRegistry }),
  )
  ipcMain.handle("ext-session-grants", () => ({ grants: sessionGrantRegistry.list() }))

ipcMain.handle("ext-curation-blob", (_event: IpcMainInvokeEvent, catalogId: unknown, kind: unknown) => fetchCurationBlob({ resolveEntry: plannerDeps().resolveEntry }, catalogId, kind))

const barrier = <A extends unknown[], R>(fn: (...a: A) => Promise<R>) =>
    async (_event: IpcMainInvokeEvent, ...a: A) => {
      await ledgerReady // #309:账本写方等 recovery+迁移收敛
      const degraded = packagesStoreDegradedReason()
      if (degraded) return { ok: false as const, code: degraded.code, reason: "扩展记录无法读取" }
      return fn(...a)
    }

ipcMain.handle(GATED_WRITE_CHANNELS.installCatalog, barrier(async (intent: unknown) => {
  const decodedTarget = decodeCatalogInstallIntent(intent)
  if (!decodedTarget.ok) return gatedWrite.installCatalog(intent)
  const scope = decodedTarget.intent.scope
  return packageOperations.run({ targetKey: decodedTarget.intent.catalogId, scopeKey: scope.scope === "project" ? scopeKeyOf(scope.projectDir) : "" }, "installing", async () => {
  const result = await gatedWrite.installCatalog(intent)
  if (!result.ok || !("kind" in result)) return result
  // DESIGN-v033-core-reliability §4.4–§4.5(#1919):目录包(全局 / 项目,首装 / 重装)的 MCP 与其他安装入口一样经托管收敛就地生效;收敛先热刷新出网放行。
  const decoded = decodeCatalogInstallIntent(intent)
  if (decoded.ok) await activatePackageMcp(decoded.intent.catalogId)
  return { ok: true as const, kind: result.kind, name: result.name, manifestDigest: result.manifestDigest, ...("installedDisabled" in result ? { installedDisabled: result.installedDisabled } : {}) }
  })
}))

ipcMain.handle(GATED_WRITE_CHANNELS.uninstallV2, barrier(async (intent: unknown) => {
    const result = await gatedWrite.uninstallV2(intent)
    const decoded = decodeUninstallIntent(intent)
    if (decoded.ok && decoded.intent.type === "mcp") await convergeManagedMcp([decoded.intent.name])
    return result
  }))

ipcMain.handle(GATED_WRITE_CHANNELS.uninstallPackage, barrier((packageId: unknown, projectDir?: unknown) =>
  typeof packageId === "string"
    ? packageOperations.run({ targetKey: packageId, scopeKey: scopeKeyOf(projectDir) }, "removing", () => gatedWrite.uninstallPackage(packageId, projectDir))
    : gatedWrite.uninstallPackage(packageId, projectDir)))

const hostCodeActions = createHostCodeActions({ userDataPath, sources: pluginSources, catalog: async () => { const result = await packageAdmissionDeps.loadVerifiedCatalog(); if (result.source === "none") throw Error("runtime-unavailable"); return result.catalog } })
const hostCodeWindows = new Set<number>()
ipcMain.handle("ext-host-code-preview", async (event: IpcMainInvokeEvent, request: import("../../../ext/host/shared/host-code").HostCodePreviewRequest) => {
  await ledgerReady
  if (!hostCodeWindows.has(event.sender.id)) {
    hostCodeWindows.add(event.sender.id)
    const sender = event.sender.id
    event.sender.once("destroyed", () => { hostCodeWindows.delete(sender); hostCodeActions.dispose(sender) })
  }
  return hostCodeActions.preview(event.sender.id, request)
})
ipcMain.handle(GATED_WRITE_CHANNELS.hostCodeConfirm, async (event: IpcMainInvokeEvent, request: { previewId: string; requestId: string }) => {
  await ledgerReady
  return hostCodeActions.confirm(event.sender.id, request)
})

ipcMain.handle("ext-host-code-view", async (_event: IpcMainInvokeEvent, directory?: unknown) => {
  await ledgerReady
  try {
    const supervisor = hostCodeSupervisor()
    return supervisor ? { ok: true, value: supervisor.view(typeof directory === "string" ? directory : undefined) } : { ok: false, code: "runtime-unavailable" }
  } catch { return { ok: false, code: "runtime-unavailable" } }
})
ipcMain.handle(GATED_WRITE_CHANNELS.hostCodeRecover, async (_event: IpcMainInvokeEvent, request: import("../../../ext/host/shared/host-code").HostCodeRecoveryRequest) => {
  await ledgerReady
  return hostCodeSupervisor()?.recover(request) ?? { ok: false, code: "runtime-unavailable" }
})

const folderSelections = new Map<string, Promise<PreparePluginSourceResultV1>>()

const installFromSource = async (request: InstallRequestV1) => {
    await ledgerReady
    if (packagesStoreDegradedReason()) return { ok: false as const, code: "transaction-failed" as const, detail: "扩展记录无法读取" }
    if (request?.source?.kind === "folder") {
      if (!isHubRequestId(request.requestId) || !Object.keys(request.source).every(key => key === "kind"))
        return { ok: false as const, code: "unknown-id" as const, detail: "Invalid folder request" }
      const selection = folderSelections.get(request.requestId) ?? preparePluginSource({ kind: "folder" })
      folderSelections.set(request.requestId, selection)
      const prepared = await selection
      if (!prepared.ok) return { ok: false as const, code: "source-unreachable" as const, detail: prepared.detail }
      if (prepared.prepared.kind !== "package")
        return { ok: false as const, code: "unknown-id" as const, detail: "Choose an individual plugin from this marketplace" }
      return installFromSource({ ...request, source: { kind: "candidate", candidateId: prepared.prepared.candidateId } })
    }
    const project = request?.effect?.kind === "project" ? projectScopeIdentity(request.effect.directory) : undefined
    if (project && !project.ok) return { ok: false as const, code: "transaction-failed" as const, detail: project.reason }
    if (request?.source?.kind === "candidate" || request?.source?.kind === "created") {
      try {
        const { convertCreatedPlugin } = await import("./created-plugin")
        const converted = request.source.kind === "candidate" ? await pluginSources.convertCandidate(request.source.candidateId) : await convertCreatedPlugin(request.source.draft)
        if (!converted.ok) return converted
        await pluginSources.catalogComparisons(converted.package.name, request.requestId)
      } catch {
        return { ok: false as const, code: "source-unreachable" as const, detail: "Selected source could not be prepared" }
      }
    }
    if (project?.ok && request.effect.kind === "project") {
      const current = projectScopeIdentity(request.effect.directory)
      if (!current.ok || current.scope.projectPathHash !== project.scope.projectPathHash)
        return { ok: false as const, code: "transaction-failed" as const, detail: "Project identity changed during source capture" }
    }
    const result = await gatedWrite.installFromSource(request)
    return result
  }

ipcMain.handle(GATED_WRITE_CHANNELS.installFromSource, (_event: IpcMainInvokeEvent, request: InstallRequestV1) => {
    if (request?.source?.kind === "created" || request?.effect?.kind !== "all-projects")
      return { ok: false, code: "unknown-id", detail: "This renderer entry installs existing packages for all projects" }
    return trackedInstall({ ...request, via: "hub" })
  })

ipcMain.handle(GATED_WRITE_CHANNELS.installPackage, async (_event: IpcMainInvokeEvent, packageId: unknown) => {
    if (typeof packageId !== "string") return { ok: false, reason: "invalid package identity" }
    const result = await trackedInstall({ requestId: "hub_" + randomUUID(), source: { kind: "catalog", catalogId: packageId }, effect: { kind: "all-projects" }, via: "hub" })
    return isInstallOutcomeV1(result) && !result.ok ? { ok: false, code: result.code, reason: result.detail } : result
  })

const packageIdOf = (intent: unknown) =>
    intent && typeof intent === "object" && "packageId" in intent && typeof intent.packageId === "string" ? intent.packageId : undefined

ipcMain.handle(GATED_WRITE_CHANNELS.setNativeSourceState, barrier((intent: unknown) => gatedWrite.setNativeSourceState(intent)))

ipcMain.handle(GATED_WRITE_CHANNELS.setPackageState, barrier(async (intent: unknown) => {
    const packageId = packageIdOf(intent)
    if (!packageId) return gatedWrite.setPackageState(intent)
    return packageOperations.run({ targetKey: packageId, scopeKey: scopeKeyOf((intent as { projectDir?: unknown }).projectDir) }, "activating", async () => {
      const result = await gatedWrite.setPackageState(intent)
      await activatePackageMcp(packageId)
      return result
    })
  }))

ipcMain.handle(GATED_WRITE_CHANNELS.savePackageSecrets, barrier(async (intent: unknown) => {
    try {
      const packageId = packageIdOf(intent)
      if (!packageId) return await gatedWrite.savePackageSecrets(intent)
      return await packageOperations.run({ targetKey: packageId, scopeKey: scopeKeyOf((intent as { projectDir?: unknown }).projectDir) }, "activating", async () => {
        const result = await gatedWrite.savePackageSecrets(intent)
        await convergeManagedMcp(managedMcpNamesOf(codepuppyGlobalRoot(), packageId))
        return result
      })
    } finally {
      // secrets 设计 v3.6 §4.3.2 (c):保存返回时新令牌已登记(这一代 sidecar 回执了含它的整表),不论连接器启用、停用
      await credentialsPublished()
    }
  }))

ipcMain.handle(GATED_WRITE_CHANNELS.setInstallState, barrier(async (intent: unknown) => {
    const result = await gatedWrite.setInstallState(intent)
    const decoded = decodeSetStateIntent(intent)
    if (decoded.ok && decoded.intent.type === "mcp") await convergeManagedMcp([decoded.intent.name])
    return result
  }))

ipcMain.handle(GATED_WRITE_CHANNELS.removeMcpLegacy, barrier(gatedWrite.removeMcpLegacy))

ipcMain.handle(GATED_WRITE_CHANNELS.persistMcp, barrier(gatedWrite.persistMcp))

ipcMain.handle(GATED_WRITE_CHANNELS.importAgentConfirm, barrier(gatedWrite.importAgentConfirm))

ipcMain.handle(GATED_WRITE_CHANNELS.reloadRequest, barrier(gatedWrite.reloadRequest))

const inventoryQuery = createInventoryQuery({
    resolveCatalog: resolveEffectiveCatalog,
    seedDir: null,
    globalRoot: codepuppyGlobalRoot,
  })

// Hub paints use the last local projection; network refresh publishes a change separately.
let hubCatalog: Awaited<ReturnType<typeof resolveEffectiveCatalog>> | undefined
let hubCatalogInitial: Promise<Awaited<ReturnType<typeof resolveEffectiveCatalog>>> | undefined
let hubCatalogRefresh: Promise<void> | undefined
let hubCatalogReadAt = 0
const resolveHubCatalog = async () => {
  if (!hubCatalog) {
    hubCatalogInitial ??= readLocalCatalog(userDataPath, registryChannel).catch(() => {
      const bundled = verifyCatalogSnapshot(bundledSnapshot as SignedCatalogSnapshot, "stable", Date.now())
      if (!bundled) throw Error("Bundled V2 catalog verification failed")
      return { entries: [], channel: "bundled" as const, version: bundled.catalog.version }
    })
    hubCatalog = await hubCatalogInitial
  }
  if (!hubCatalogRefresh && Date.now() - hubCatalogReadAt > 30_000) {
    hubCatalogReadAt = Date.now()
    hubCatalogRefresh = Promise.resolve().then(resolveEffectiveCatalog).then(next => {
      if (JSON.stringify(next) === JSON.stringify(hubCatalog)) return
      hubCatalog = next
      notifyHubViewChanged()
    }).catch(() => getLogger().warn("hub: catalog refresh failed")).finally(() => { hubCatalogRefresh = undefined })
  }
  return hubCatalog
}

const hubViewDeps: Parameters<typeof createHubViewService>[0] = {
    resolveCatalog: resolveHubCatalog,
    advisoryBlocked: () => new Set(listAdvisoryBlockedFacts(userDataPath).ids),
    seedDir: null,
    globalRoot: codepuppyGlobalRoot,
    projectEntry: (directory) => resolveProjectEntry(directory),
    defaultDirectory: codepuppyUserWorkspaceDir,
    projectMcpState: (name, projectDir) => projectMcpState(name, projectDir, false),
    mcpDependencyError: (directory, name) => mcpDependencyErrors.get(mcpDependencyKey(directory, name)),
    awaitServer,
    // #1994 §4.3.1:操作只来自逐包变更;前置条件、host-code 运行态与 OAuth 终态并进同一份投影。
    operations: packageOperations,
    packageAuthorization: (packageId, scopeKey) => readPackageAuthorizationV1(packageId, packageAdmissionDeps, scopeKey),
    hostCodeView: (directory) => hostCodeSupervisor()?.view(directory) ?? [],
    authFailure: (key, componentId) => oauthAttempts.failure(key, componentId),
    // #1897:云表单卡片的就绪 = 云能力就绪 ∧ 原生 cloud_dispatch 在已实例化工具表里。
    cloudAccess: () => cloud?.access().state ?? "logged-out",
    reloadFailure: (directory, componentId) => {
      const reason = reloads.pendingFor(directory, componentId)
      return reason?.code === "reload-failed" ? reason : undefined
    },
  }
const hubView = createHubViewService(hubViewDeps)

ipcMain.handle(HUB_READ_CHANNELS.hubView, (_event: IpcMainInvokeEvent, directory?: unknown) =>
    hubView.view(typeof directory === "string" ? directory : undefined),
  )

// #1994 §4.3.1:列表、详情、问题提醒读同一份投影(推送沿用 ext-hub-view-changed)。
ipcMain.handle("extensions-status", productHandler((_event: IpcMainInvokeEvent, query?: unknown) => {
  const decoded = decodeStatusQuery(query)
  return decoded ? hubView.status(decoded) : []
}))

ipcMain.handle(HUB_READ_CHANNELS.sourcesSearch, (event: IpcMainInvokeEvent, query: unknown, requestId?: unknown) => {
    if (typeof query !== "string") throw Error("Invalid source query")
    return pluginSources.searchSources(query, typeof requestId === "string" ? result => {
      try { if (!event.sender.isDestroyed?.()) event.sender.send("ext-sources-search-progress", requestId, result) }
      catch { getLogger()?.warn("Source search progress target is unavailable") }
    } : undefined)
  })

ipcMain.handle(HUB_READ_CHANNELS.hubRequest, (_event: IpcMainInvokeEvent, requestId: unknown) => isHubRequestId(requestId) ? hubRequests.get(requestId) : null)

let videoDisconnected: (() => Promise<void>) | undefined
/** #2000: where an assistant install goes, as the install plan reads it; this project needs its folder. */
const installScopeOf = (call: { scope?: "all-projects" | "this-project"; directory?: string }): PackageScope | undefined =>
  call.scope === "this-project" ? (call.directory ? { project: call.directory } : undefined) : "global"

const sidecarHostDeps: Parameters<typeof createCodePuppySidecarHost>[0] = {
    videoDisconnected: async () => { await videoDisconnected?.() },
    video: async request=>{
      const referencePath=request.action === "start" || request.action === "prepare" ? await verifyVideoCall(request,engineClient(await awaitServer()),videoCacheRoot()) : undefined
      const { handleVideoCloudRequest, videoCloudService } = await import("./cloud-ipc")
      videoDisconnected = () => videoCloudService.disconnect()
      return handleVideoCloudRequest(request,referencePath)
    },
    view: hubView,
    requests: hubRequests,
    installName: ref => ref.kind === "created" ? ref.draft.name : pluginSources.displayNameForId(ref.id),
    installSubject: async (ref, call) => {
      const scope = installScopeOf(call)
      return scope ? pluginSources.installSubjectFor(ref, { ...(call.connector ? { connector: call.connector } : {}), scope }) : { ok: false, code: "unavailable" }
    },
    diagnostics: (directory) => diagnosticsReport(directory),
    packageAuthorization: async (packageId) => {
      await ledgerReady
      const state = readPackageLedgerStateV1(codepuppyGlobalRoot(), { sideEffectFree: true })
      if (!state.ok || !state.packageGraphs.some(graph => graph.packageId === packageId)) return { ok: false, reason: "Unknown installed package" }
      return readPackageAuthorizationV1(packageId, packageAdmissionDeps)
    },
    searchSources: (query) => pluginSources.searchSources(query),
    install: async (request) => {
      // #2000: the call's ref, declaration and scope make the install plan; with the approved card's digest (`shown`) it is
      // re-made and compared, and the source handed on is that plan. A catalog entry keeps the declarations it was listed with.
      const scope = installScopeOf(request)
      const source = scope && await pluginSources.resolveInstallSource(request.ref.kind === "created" ? request.ref : request.ref.id, request.shown, { ...(request.connector ? { connector: request.connector } : {}), scope })
      if (!source) return { ok: false, code: "unknown-id", detail: "The ID was not issued by the application" }
      if (source.kind === "changed") return { ok: false, code: "source-changed", detail: "What this installs changed after it was shown; ask again" }
      await ledgerReady
      const result = await trackedInstall({ requestId: request.requestId, source, effect: request.scope === "all-projects" ? { kind: "all-projects" } : { kind: "project", directory: request.directory }, via: "chat" })
      return isInstallOutcomeV1(result) ? result : { ok: false, code: "transaction-failed", detail: "Installation recovery is incomplete" }
    },
    reloads,
    languageStatusChanged: notifyHubViewChanged,
    nativeSources: async (directory, sources) => {
      await ledgerReady
      return nativeSources.sync(directory, sources)
    },
    log: (line) => getLogger()?.warn(line),
    // #1897(ADR-055):原生云工具交给 main 执行;就绪态只看凭据与续期态。
    ...(cloud ? { cloud } : {}),
  }
const codepuppySidecarHost = createCodePuppySidecarHost(sidecarHostDeps)

const codepuppySidecar = {
    ...codepuppySidecarHost,
    /** 「待重载」原因变了(请求 / 报告 / sidecar 连上或断开)。返回退订函数。 */
    onViewChanged(listener: () => void): () => void {
      hubViewChangedListeners.add(listener)
      return () => hubViewChangedListeners.delete(listener)
    },
  }

ipcMain.handle("ext-inventory-view", async (_event: IpcMainInvokeEvent, projectDir?: unknown) => {
    if (projectDir === undefined) return inventoryQuery()
    const resolved = resolveProjectEntry(projectDir)
    if (resolved.ok) return inventoryQuery(resolved.projectDir)
    const view = await inventoryQuery()
    view.warnings.push(resolved.reason)
    return view
  })

const connectorWorkspace = (identity: { directory: string; server: string }, folder: string) => bindConnectorWorkspace({ identity, folder }, reloads.request)



const isRecord = (value: unknown): value is Record<string, unknown> => !!value && typeof value === "object" && !Array.isArray(value)
// ── #1994 §4.3.3:标准安装 / 授权动作;main 是唯一实现者,renderer 只交身份与输入 ─────────────────────
const ledgerGraphOf = (key: PackageScopeKey) => {
  const state = readPackageLedgerStateV1(codepuppyGlobalRoot(), { sideEffectFree: true })
  return state.ok ? state.packageGraphs.find((graph) => graph.packageId === key.packageId && (graph.effect?.projectPathHash ?? "") === key.scopeKey) : undefined
}
const projectionOf = async (key: PackageScopeKey) => {
  const graph = ledgerGraphOf(key)
  const items = await hubView.status({ id: key.packageId, ...(graph?.effect?.kind === "project" ? { directory: graph.effect.projectPath } : {}) })
  return items.find((item) => item.scopeKey === key.scopeKey)
}
const actionResult = async (key: PackageScopeKey): Promise<PackageActionResult> => {
  const status = await projectionOf(key)
  return status ? { ok: true, status } : { ok: false, code: "not_found" }
}
const mcpServiceOf = (key: PackageScopeKey, componentId?: string) => {
  const graph = ledgerGraphOf(key)
  const nodes = graph ? [graph.root, ...graph.children].filter((node) => node.kind === "mcp" && (!componentId || node.componentId === componentId)) : []
  return nodes[0] ? { componentId: nodes[0].componentId, name: nodes[0].name } : undefined
}
const installResultOf = async (outcome: unknown, operationId: string): Promise<InstallResult> => {
  if (!isInstallOutcomeV1(outcome)) return { status: "failed", code: "io" }
  if (!outcome.ok)
    return { status: "failed", code: outcome.code === "unknown-id" || outcome.code === "not-searched" ? "unknown_entry" : outcome.code === "source-changed" ? "source_changed" : outcome.code === "consent-required" ? "denied" : outcome.code === "invalid-draft" || outcome.code === "nothing-runnable" ? "invalid_package" : "io" }
  const graph = readPackageLedgerStateV1(codepuppyGlobalRoot(), { sideEffectFree: true })
  const installed = graph.ok ? graph.packageGraphs.find((item) => item.packageId === outcome.packageId) : undefined
  const authorization = await readPackageAuthorizationV1(outcome.packageId, packageAdmissionDeps, installed?.effect?.projectPathHash ?? "").catch(() => undefined)
  const items = authorization?.ok ? authorization.items : []
  const needsKey = items.some((item) => (item.kind === "secret" && !item.optional && !item.saved) || (item.kind === "option" && item.required && !item.configured))
  const needsLogin = items.some((item) => item.kind === "mcp-oauth" && accountSignInNeeded(item))
  return { status: "installed", packageId: outcome.packageId, scopeKey: installed?.effect?.projectPathHash ?? "", operationId, nextAction: needsKey ? "prompt_api_key" : needsLogin ? "prompt_oauth" : "none" }
}

ipcMain.handle("extensions-install", productHandler(async (_event: IpcMainInvokeEvent, reference: unknown, scope: unknown): Promise<InstallResult> => {
  const ref = decodeInstallReference(reference)
  const target = decodeExtensionScope(scope)
  if (!ref || !target) return { status: "failed", code: "unknown_entry" }
  await ledgerReady
  const source = ref.kind === "catalog" ? await pluginSources.resolveInstallSource(ref.id)
    : ref.kind === "candidate" ? await pluginSources.resolveInstallSource(ref.id)
    : await pluginSources.resolveInstallSource(`marketplace:${ref.marketplace}#${ref.plugin}`)
  if (!source || source.kind === "changed") return { status: "failed", code: "unknown_entry" }
  const request: InstallRequestV1 = { requestId: "hub_" + randomUUID(), source, effect: target.kind === "project" ? { kind: "project", directory: target.directory } : { kind: "all-projects" }, via: "hub" }
  // 安装结束(含拿到 nextAction)即结束 installing;缺凭据不让卡片继续转圈。
  return packageOperations.run(installTargetOf(request), "installing", async (bind, operationId) => {
    const outcome = await installFromSource(request)
    if (isInstallOutcomeV1(outcome) && outcome.ok) bind(outcome.packageId)
    return installResultOf(outcome, operationId)
  }, request.requestId)
}))

ipcMain.handle("extensions-save-credentials", productHandler(barrier(async (input: unknown): Promise<PackageActionResult> => {
  const key = decodePackageScopeKey(input, ["componentId", "values"])
  const values = key ? decodeCredentialValues(key.values) : undefined
  if (!key || !values) return { ok: false, code: "invalid_input" }
  const graph = ledgerGraphOf(key)
  if (!graph) return { ok: false, code: "not_found" }
  const projectDir = graph.effect?.kind === "project" ? graph.effect.projectPath : undefined
  const authorization = await readPackageAuthorizationV1(key.packageId, packageAdmissionDeps, key.scopeKey)
  const split = splitPackageCredentialValues(values, authorization.ok ? authorization.items : [])
  if (!split) return { ok: false, code: "invalid_input" }
  try {
    const saved = await packageOperations.run({ targetKey: key.packageId, scopeKey: key.scopeKey }, "activating", async () => {
      const result = await gatedWrite.savePackageSecrets({
        packageId: key.packageId,
        ...(projectDir ? { projectDir } : {}),
        ...(Object.keys(split.secrets).length ? { secrets: split.secrets } : {}),
        ...(Object.keys(split.options).length ? { options: split.options } : {}),
        ...(Object.keys(split.mcpVersions).length ? { mcpVersions: split.mcpVersions } : {}),
      })
      if (result.ok) await convergeManagedMcp(managedMcpNamesOf(codepuppyGlobalRoot(), key.packageId))
      return result
    })
    // 「已保存」与「连接失败」分开报:保存失败才是失败;连没连上由投影的 connection 说。
    if (!saved.ok) return { ok: false, code: "io", message: saved.reason }
  } finally {
    await credentialsPublished()
  }
  return actionResult(key)
})))

ipcMain.handle("extensions-cancel-prerequisite", productHandler(async (_event: IpcMainInvokeEvent, input: unknown): Promise<PackageActionResult> => {
  // 不卸载:包留在「待配置 / 待授权」,随时可补。
  const key = decodePackageScopeKey(input, ["componentId"])
  if (!key) return { ok: false, code: "invalid_input" }
  const service = mcpServiceOf(key, typeof key.componentId === "string" ? key.componentId : undefined)
  // 只结束进行中的那一次尝试;已存的 OAuth 凭据只有「重置授权配置」才会删。
  if (service) await cancelOAuthPrerequisite(oauthEngine, oauthAttempts, key, service.componentId)
  return actionResult(key)
}))

ipcMain.handle("extensions-reconnect", productHandler(async (_event: IpcMainInvokeEvent, input: unknown): Promise<PackageActionResult> => {
  const key = decodePackageScopeKey(input, ["componentId"])
  if (!key) return { ok: false, code: "invalid_input" }
  const graph = ledgerGraphOf(key)
  if (!graph) return { ok: false, code: "not_found" }
  const nodes = [graph.root, ...graph.children].filter(node => node.kind === "mcp" && (key.componentId === undefined || node.componentId === key.componentId))
  if (!nodes.length) return { ok: false, code: "not_found" }
  const results = await packageOperations.run({ targetKey: key.packageId, scopeKey: key.scopeKey }, "reconnecting", () => convergeManagedMcp(nodes.map(node => node.name), graph.effect?.projectPath, { restart: true }))
  // C2 / AC-12:本次测试的结果就是这一次收敛的观测,不另查一遍;没有可归属的观测就是未确认。
  const result = await actionResult(key)
  return result.ok ? { ...result, attempts: connectorAttemptsOf(results, key, nodes.map(node => node.componentId)) } : result
}))

ipcMain.handle("extensions-reset-oauth-client", productHandler(async (_event: IpcMainInvokeEvent, input: unknown): Promise<PackageActionResult> => {
  const key = decodePackageScopeKey(input, ["componentId"])
  if (!key) return { ok: false, code: "invalid_input" }
  const service = mcpServiceOf(key, typeof key.componentId === "string" ? key.componentId : undefined)
  if (!service) return { ok: false, code: "not_found" }
  const reset = await oauthEngine.resetClient?.(service.name, oauthAttempts.lastAttempt(key, service.componentId)?.attemptID)
  oauthAttempts.clear(key, service.componentId)
  if (!reset?.ok) return { ok: false, code: "io", ...(reset ? { message: reset.reason } : {}) }
  return actionResult(key)
}))

ipcMain.handle("extensions-track-oauth-attempt", productHandler(async (_event: IpcMainInvokeEvent, input: unknown): Promise<boolean> => {
  const key = decodePackageScopeKey(input, ["componentId", "integrationID", "attemptID"])
  if (!key || typeof key.integrationID !== "string" || typeof key.attemptID !== "string" || !key.integrationID || !key.attemptID || key.attemptID.length > 256) return false
  const service = mcpServiceOf(key, typeof key.componentId === "string" ? key.componentId : undefined)
  if (!service) return false
  oauthAttempts.track({ packageId: key.packageId, scopeKey: key.scopeKey, componentId: service.componentId, serviceName: service.name, integrationID: key.integrationID, attemptID: key.attemptID })
  return true
}))

// R1 #13:授权尝试还没建出来就被服务方拒绝(动态注册客户端被拒)。只收客户端配置类的码,文案由 main 定,不收 renderer 的原文。
ipcMain.handle("extensions-report-oauth-failure", productHandler(async (_event: IpcMainInvokeEvent, input: unknown): Promise<boolean> => {
  const key = decodePackageScopeKey(input, ["componentId", "code"])
  if (!key || (key.code !== "invalid_client" && key.code !== "unrecognized_client_id")) return false
  const service = mcpServiceOf(key, typeof key.componentId === "string" ? key.componentId : undefined)
  if (!service) return false
  oauthAttempts.record({ packageId: key.packageId, scopeKey: key.scopeKey }, service.componentId, { code: key.code, message: "" })
  return true
}))

// §4.2.1 导入抽屉:候选编号只认本进程的抽屉发出去的。
const externalCandidates = new Set<string>()
const deferredConvergence = new Set<string>()
ipcMain.handle("extensions-discover-external-candidates", productHandler(async (_event: IpcMainInvokeEvent, input: unknown): Promise<ExternalCandidate[]> => {
  const source = isRecord(input) && (input.source === "claude" || input.source === "codex") ? input.source : undefined
  const scope = isRecord(input) ? decodeExtensionScope(input.scope) : undefined
  if (!source || !scope) return []
  const scopeKey = scope.kind === "project" ? scopeKeyOf(scope.directory) : ""
  const candidates = await discoverExternalCandidates(detectExternalSources(homedir(), source, scope.kind === "project" ? scope.directory : undefined), {
    prepare: async (origin) => {
      const prepared = await pluginSources.prepareCapture("dir" in origin ? await pluginSources.captureFolder(origin.dir) : origin.capture)
      if (prepared.kind !== "package") return
      const converted = await pluginSources.convertCandidate(prepared.candidateId)
      return { candidateId: prepared.candidateId, name: prepared.displayName, componentCount: converted.ok ? converted.package.entries.length : 0 }
    },
    installedNames: () => new Set(installedPackages().filter((pkg) => pkg.scopeKey === scopeKey).map((pkg) => pkg.manifest.name)),
  })
  for (const candidate of candidates) externalCandidates.add(candidate.candidateId)
  return candidates
}))

ipcMain.handle("extensions-import-selected-candidates", productHandler(barrier(async (input: unknown): Promise<ImportSelectedCandidatesResult> => {
  const scope = isRecord(input) ? decodeExtensionScope(input.scope) : undefined
  const ids = isRecord(input) && Array.isArray(input.candidateIds) && input.candidateIds.length <= 256 && input.candidateIds.every((id) => typeof id === "string") ? (input.candidateIds as string[]) : undefined
  if (!scope || !ids) return { ok: false, code: "invalid_candidate" }
  await ledgerReady
  let revision = 0
  return importSelectedCandidates({ candidateIds: ids, scope }, {
    known: (id) => externalCandidates.has(id),
    validate: async (id, target) => {
      const converted = await pluginSources.convertCandidate(id)
      if (!converted.ok) return converted.code === "source-changed" ? "source_changed" : "invalid_package"
      // R1 #7:与安装同一份准入判定 —— 需要运行代码授权的、没有可运行组件的,都在提交任何一个之前就拒掉整批。
      const admission = capturedPluginAdmission(userDataPath, converted, target.kind === "project" ? { project: target.directory } : "global")
      return admission.verdict === "ok" ? "ok" : admission.verdict === "consent-required" ? "consent_required" : "invalid_package"
    },
    install: async (id, target) => {
      const request: InstallRequestV1 = { requestId: "hub_" + randomUUID(), source: { kind: "candidate", candidateId: id }, effect: target.kind === "project" ? { kind: "project", directory: target.directory } : { kind: "all-projects" }, via: "hub" }
      deferredConvergence.add(request.requestId)
      try {
        const outcome = await trackedInstall(request)
        if (!isInstallOutcomeV1(outcome) || !outcome.ok) return { ok: false, code: isInstallOutcomeV1(outcome) && outcome.code === "source-changed" ? "source_changed" : isInstallOutcomeV1(outcome) && (outcome.code === "nothing-runnable" || outcome.code === "invalid-draft") ? "invalid_package" : "io" }
        externalCandidates.delete(id)
        revision++
        return { ok: true, packageId: outcome.packageId }
      } finally {
        deferredConvergence.delete(request.requestId)
      }
    },
    converge: async (packageIds) => {
      const names = [...new Set(packageIds.flatMap((packageId) => managedMcpNamesOf(codepuppyGlobalRoot(), packageId)))]
      if (names.length) await convergeManagedMcp(names)
    },
    revision: () => revision,
  })
})))

// #1994 AC-01:密钥遮盖失败的有界诊断环(index.ts 从 sidecar stderr 登记)。
const DIAGNOSTICS_RING_SIZE = 50
const diagnosticsRing: HubDiagnosticEntry[] = []
const recordDiagnostic = (entry: HubDiagnosticEntry) => {
  diagnosticsRing.push(entry)
  if (diagnosticsRing.length > DIAGNOSTICS_RING_SIZE) diagnosticsRing.splice(0, diagnosticsRing.length - DIAGNOSTICS_RING_SIZE)
  notifyHubViewChanged()
}
// §4.1.3:IPC 与 hubBridge(`codepuppy_diagnostics`)读同一份报告 —— 同一个构造,同一套白名单。
const diagnosticsReport = async (directory?: string) =>
  buildDiagnosticsReport({
    ...appInfo,
    os: `${process.platform} ${osRelease()} ${process.arch}`,
    shell: process.env.SHELL,
    extensions: await hubView.status(directory ? { directory } : {}).catch(() => []),
    diagnostics: diagnosticsRing,
  })
ipcMain.handle("extensions-diagnostics", productHandler((_event: IpcMainInvokeEvent, input?: unknown) =>
  diagnosticsReport(isRecord(input) && typeof input.directory === "string" && input.directory.length <= 4096 ? input.directory : undefined),
))
  const reloadModelCatalog = () => {
    const request = { origin: "model-catalog" as const, scope: "global" as const, items: [], reason: "model catalog updated" }
    reloads.request(request)
  }
  return { ledgerReady, recordDiagnostic, codepuppySidecar, pluginSources, installFromSource, resolvePackageDeclarationsV1, resolveEffectiveCatalog, connectorWorkspace, reloadModelCatalog }
}

/** #1994 R1 #4:产品窗口的主框架才算可信的调用方(与 ipc.ts 的 appRenderer 同一判据)。 */
export function isProductSender(event: Pick<IpcMainInvokeEvent, "sender" | "senderFrame">, isAppRenderer: ((senderId: number) => boolean) | undefined): boolean {
  return !!isAppRenderer && !!event.sender && event.senderFrame === event.sender.mainFrame && isAppRenderer(event.sender.id)
}
