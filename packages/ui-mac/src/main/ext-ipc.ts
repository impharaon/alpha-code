import { hostCodeSupervisor } from "./host-code-supervisor"
import { createHostCodeActions } from "./host-code-actions"
import { packageNodeRecord } from "./packages-store/queries"
import { evaluateCatalogPackagesForHost, resolveVerifiedPackageV1 } from "./package-installability"
import { acceptedCatalogPackage, prepareCatalogPackage } from "./packages-store/catalog"
import type { PlannerDeps } from "./ext-install-planner"
import { createPackageMcpOauthEngineV1 } from "./package-mcp-oauth"
import { grantSessionGrant, revokeSessionGrant, sessionGrantRegistry } from "./ext-session-grants"
import { fetchCurationBlob } from "./curation-blobs"
import { PROJECT_HIDDEN_DIR } from "../shared/project-hidden-dir"
import { readProjectPrefs, writeProjectPrefs } from "./codepuppy-workdir"
import { ecosystemInheritEnabled, detectExternal, hasExternalImportDecision, importExternalSkills, importProjectClaudeMd, withExternalImportDecision } from "./ecosystem-import"
import { installCustomMcp, installCustomAgent } from "./packages-store/custom"
import { installedPackages } from "./packages-store/queries"
import { readLedgerV2, readPackageLedgerStateV1 } from "./packages-store/queries"
import { setPackagesReload, packagesStoreDegradedReason, packagesStore, packagesStoreForRead } from "./packages-store/service"
import { verifyVideoCall } from "./codepuppy-video-call"
import { videoCacheRoot } from "./codepuppy-video-environment"
import { checkConnectorRuntimeDependencies, hostProgramEnvironment } from "./connector-runtime-dependencies"
import { connectorPackageRunner } from "@opencode/util/codepuppy-command-head"
import { engineClient } from "./engine-client"
import { pluginPackageStoreKey } from "../shared/installed-package-view"
import type { ProjectConfigView } from "@opencode/schema/codepuppy-project-config"
import { projectExecutableRows } from "./codepuppy-ext-trust"


// Extension Hub IPC handlers (main process). Mirrors ipc.ts's ipcMain.handle pattern. Three thin
// privileged operations the renderer can't do itself: persist/remove an MCP server in the user
// config (ext-config.ts), and a runtime which-check so the UI can warn before adding a local MCP
// whose binary (uv/node/…) is missing. All validation lives in ext-config / here — see ADR-014 §8.

import { listAdvisoryBlockedFacts, makeAdvisoryGate } from "./ext-advisory-gate"
import { BrowserWindow, dialog, ipcMain, type IpcMainInvokeEvent } from "electron"
import { devSwitch } from "./env-injection-guard"
import fs from "node:fs"
import { homedir, tmpdir } from "node:os"
import { sanitizeTransportError } from "./codepuppy-artifact-download"
import path from "node:path"
import { extensionsGranted, hasExtensionsDecision, listProjectExecutables } from "./codepuppy-ext-trust"

import { projectTrustIdentity, readProjectTrustEntry } from "./project-trust-truth"
import { recordProjectTrustDecision } from "./project-trust-truth-write"
import { projectIpcHandler, resolveProjectIpcEntry, withProjectIpcEntryIdentity } from "./ext-project-entry"
import type { InstalledPackagesResultV1, ProjectMcpState } from "../preload/types"
import type { EngineConnection } from "./engine-authorization"

import { codepuppyGlobalRoot } from "./engine-config-truth"
import { listInstalls } from "./packages-store/queries"


import { configHealth } from "./ext-config"

import { officeRuntimeReadiness } from "./ext-mcp-policy"
import { probeProjectMcpActivation } from "./ext-mcp-activation"
import { codepuppyUserWorkspaceDir, ensureUserWorkspaceDir } from "./codepuppy-user-workspace"
import { cloneSkillGitToTmp, readBuiltinSkill } from "./ext-fs-installer"
import { validGitUrl, parseAgentImport } from "./ext-import-validate"





import { randomUUID } from "node:crypto"
import { pickedFiles } from "./ipc"
import { readCachedCatalog, refreshRemoteCatalog, registerPackageCatalogReadIpcHandlers } from "./remote-catalog"
import { applyBuiltinPolicy, normalizeBuiltinPolicy, protectionInfo, readBuiltinPolicy, resetBuiltinPolicy } from "./codepuppy-builtin-policy"
import { factoryDeniedSkills } from "../../../ext/src/factory-deny"
import { type EcosystemPackageInstaller } from "./ecosystem-import"
// REQ-099(ADR-028):main-only 安装计划 + v2 账本。随包 catalog 快照 = 验签远端/缓存不可用时的
// 兜底真源(ADR-023 两级真源;与 renderer 的 B20 兜底同一字节)。
import { verifyCatalogSnapshot, type DecodedCatalog, type SignedCatalogSnapshot } from "./catalog-channels"
import bundledSnapshot from "../../resources/catalog-v2/snapshot.json"
import type { Catalog } from "../renderer/extensions/catalog-types"
import { assertCodePuppyEnvironmentIdentity, getCodePuppyEnvironment } from "./codepuppy-environment"
import { createInventoryQuery } from "./ext-inventory"
import { uninstallPackageV1 } from "./ext-package-uninstall"
import { decodeSetStateIntent, decodeUninstallIntent, installCatalog, setInstallStateByKey, setPackageStateV1, uninstallByKey } from "./ext-install-planner"


// #408:session-grant 会话级启用(main 内存登记 + 栅栏;生命周期接线在 index.ts)。


import { GATED_WRITE_CHANNELS, HUB_READ_CHANNELS, LOCAL_PACKAGE_READ_CHANNELS } from "./ext-write-channels"
// REQ-234 `#1529`:三档状态的唯一权威 + 重载请求方/记录方 + parentPort `codepuppy.*` 分发(基线 §2.2 / §2.5 / §2.6)。
import { createCodePuppySidecarHost, createHubRequestStages, createHubViewService, type CodePuppySidecarHost } from "./hub-view"
import { createReloadCoordinator } from "./reload-coordinator"
import { bindConnectorWorkspace } from "./connector-workspace-binding"
import type { CatalogPackageViewV1 } from "../shared/catalog-package-view"
import { isHubRequestId, parseReloadScope, type ReloadItem } from "./codepuppy-sidecar-messages"
import { packageVersionFromRecordsV1 } from "./packages-store/queries"

import { projectScopeIdentity } from "./packages-store/queries"
import { createNativeSources } from "./native-sources"
import type { NativeSourceRowsResultV1 } from "../shared/native-source-view"




import { getLogger } from "./logging"

import { readPackageAuthorizationV1, savePackageSecretsV1, type PackageAdmissionDeps } from "./package-admission"

import { createPackageUpdateChecker } from "./package-updates"
import { missingPackagePrograms } from "./package-preflight"
import { createPluginSources, installedPackageIdentity, suggestPluginVersion, type PreparePluginSourceResultV1 } from "./plugin-sources"
import { locateCommandSource } from "./plugin-command-source"
import { locatedFiles } from "./plugin-command-fence"
import { createSourceInstaller, installCatalogFromSource } from "./install-from-source"
import { createPackageDeclarationResolver } from "./package-declarations"
import { createManagedMcpConvergence, managedMcpNamesOf } from "./package-mcp-activation"
import { credentialsPublished } from "./sidecar-credentials"


import { isInstallOutcomeV1, type InstallRequestV1 } from "../shared/plugin-install"




// REQ-076 T2 的探测 PATH(posix 补包管理器目录,GUI 启动 PATH 不全;win32 原样)不变。#1760 R5(design F-02):判定改用启动前
// 同一个谓词 —— 两类运行器的 uv/Node 由随包启动器提供,git 不再以 /usr/bin 下的开发者工具 shim 存在为可用,且从不执行被判定的程序。
function checkRuntime(tool: unknown, command: unknown): Promise<{ ok: boolean }> {
  if (typeof tool !== "string") return Promise.resolve({ ok: false })
  return checkConnectorRuntimeDependencies({ runtimeDep: [tool], runner: Array.isArray(command) ? connectorPackageRunner(command) : undefined, environment: hostProgramEnvironment() }).then((facts) => ({ ok: facts.missing.length === 0 }))
}

const hiddenDirConflictsShown = new Set<string>()

/** registryChannel:冻结环境快照的 registry 通道(REQ-098 #302),由 composition root(index.ts)
 *  注入 —— IPC handler 与 planner 的 catalog 拉取共用同一份,类型必填(无缺省可静默回落 stable)。 */
export function registerExtIpcHandlers(
  userDataPath: string,
  registryChannel: "stable" | "preview" | "dev",
  awaitServer: () => Promise<EngineConnection>,
  homeDir: string = homedir(),
  officialRuntime: { stop(): Promise<void>; refresh(): Promise<boolean> } | undefined,
  projectConfigView: (directory: string) => Promise<ProjectConfigView | undefined>,
  awaitAutomation: () => Promise<EngineConnection> = () => Promise.reject(Error("runtime-unavailable")),
  /** #1897(ADR-055):原生云工具在 main 的执行面与就绪态(cloud-ipc,main/index.ts 接线);缺席 ⇒ not-authenticated / logged-out。 */
  cloud?: Parameters<typeof createCodePuppySidecarHost>[0]["cloud"],
) {
assertCodePuppyEnvironmentIdentity()
  const ledgerReady = Promise.resolve()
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

const runManagedMcp = createManagedMcpConvergence({ root: codepuppyGlobalRoot, awaitServer, directory: codepuppyUserWorkspaceDir, userDataPath: () => userDataPath, log: (line) => getLogger()?.warn(line), credentialsPublished })

const mcpDependencyErrors = new Map<string, string>()

const mcpDependencyKey = (directory: string, name: string) => JSON.stringify([directory, name])

const convergeManagedMcp = async (names: readonly string[]) => {
    const results = await runManagedMcp(names)
    for (const result of results) {
      const key = mcpDependencyKey(result.directory, result.name)
      if (result.detail?.startsWith("dependency-missing:")) mcpDependencyErrors.set(key, result.detail)
      else mcpDependencyErrors.delete(key)
    }
    notifyHubViewChanged()
    return results
  }

const reloads = createReloadCoordinator({
    restartConnectors: () => officialRuntime?.refresh() ?? Promise.resolve(false),
    applyPackageMcp: async (items, phase) => {
      const state = readPackageLedgerStateV1(codepuppyGlobalRoot(), { sideEffectFree: true })
      if (!state.ok) return
      await convergeManagedMcp(state.packageGraphs.filter(graph => {
        const nodes = [graph.root, ...graph.children]
        return nodes.some(node => node.kind === "mcp") && (pluginPackageStoreKey(graph) || (phase === "reload" && (!items.length || items.some(item => item.id === graph.packageId || nodes.some(node => node.componentId === item.id)))))
      }).flatMap(graph => [graph.root, ...graph.children].filter(node => node.kind === "mcp").map(node => node.name)))
    },
    log: (line) => getLogger()?.log(line),
    onChange: notifyHubViewChanged,
  })

const automationReloads = createReloadCoordinator({ log: line => getLogger()?.log(line), onChange: () => {} })

const hostCodeDefinitions = () => packagesStoreForRead(userDataPath)?.read(db => JSON.stringify(db.prepare("SELECT p.pkg,p.manifest_digest,p.desired_state,c.entry_id,c.enabled,c.tripped_at,c.runtime_digest FROM packages p JOIN components c ON c.pkg = p.pkg WHERE c.kind = 'opencode-plugin' ORDER BY p.pkg,c.entry_id").all()))
let previousHostCodeDefinitions = hostCodeDefinitions()

const startupDefinitions = () => JSON.stringify(installedPackages().flatMap(pkg => pkg.entries.filter(item => pkg.enabled && item.enabled && ["cloud", "agent", "command"].includes(item.entry.kind)).map(item => [pkg.scopeKey, pkg.digest, item.entry.id])))
const skillDefinitions = () => JSON.stringify(installedPackages().flatMap(pkg => pkg.entries.filter(item => pkg.enabled && item.enabled && item.entry.kind === "skill").map(item => [pkg.scopeKey, pkg.digest, item.entry.id])))
// Custom connector definitions change the next generation's frozen egress/process fence.
// Their enabled state is applied live, so switches never enter this fingerprint.
const customMcpDefinitions = () => JSON.stringify(installedPackages().filter(pkg => pkg.manifest.source.kind === "created").flatMap(pkg => pkg.entries.filter(item => item.entry.kind === "mcp").map(item => [pkg.scopeKey, pkg.digest, item.entry.id])))
const packageDefinitions = () => JSON.stringify(installedPackages().map(pkg => [pkg.scopeKey, pkg.manifest.id, pkg.digest]))
let previousStartupDefinitions = startupDefinitions()
let previousSkillDefinitions = skillDefinitions()
let previousCustomMcpDefinitions = customMcpDefinitions()
let previousPackageDefinitions = packageDefinitions()
setPackagesReload(scope => {
  const nextHostCode = hostCodeDefinitions()
  const hostCodeChanged = nextHostCode !== previousHostCodeDefinitions
  previousHostCodeDefinitions = nextHostCode
  const nextStartup = startupDefinitions()
  const nextSkills = skillDefinitions()
  const nextCustomMcp = customMcpDefinitions()
  const nextPackages = packageDefinitions()
  const connectorChange = nextStartup !== previousStartupDefinitions || nextCustomMcp !== previousCustomMcpDefinitions
  const skillsChanged = nextSkills !== previousSkillDefinitions
  const force = nextPackages === previousPackageDefinitions
  previousStartupDefinitions = nextStartup
  previousSkillDefinitions = nextSkills
  previousCustomMcpDefinitions = nextCustomMcp
  previousPackageDefinitions = nextPackages
  if (hostCodeChanged) { void officialRuntime?.refresh(); notifyHubViewChanged(); return }
  if (!connectorChange && !skillsChanged) return
  const state = readPackageLedgerStateV1(codepuppyGlobalRoot())
  const graphs = state.ok ? state.packageGraphs.filter(graph => scope === "global" ? !graph.effect : graph.effect?.kind === "project" && graph.effect.projectPath === scope.project) : []
  const items = graphs.flatMap(graph => [graph.packageId, graph.root.componentId, ...graph.children.map(node => node.componentId)]).map(id => ({ id, scope: scope === "global" ? "global" as const : "project" as const }))
  const request = { scope: scope === "global" ? "global" as const : { directory: scope.project }, items, reason: "package ledger committed", connectorChange, force }
  reloads.request(request)
  automationReloads.request({ ...request, connectorChange: false })
})

const hubRequests = createHubRequestStages({ log: (line) => getLogger()?.warn(line), onChange: notifyHubViewChanged })

const nativeSources = createNativeSources({
    root: codepuppyGlobalRoot,
    home: homeDir,
    descriptions: async (directory) => {
      const client = engineClient(await awaitServer())
      const location = { directory }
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
    requestReload: (reason, kind) => { if (kind === "plugin") { void officialRuntime?.refresh(); return }; void reloads.request({ scope: "global", items: [], reason, force: true }) },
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
    return {
      ok: true as const,
      packages: state.packageGraphs.filter(graph => graph.root.kind !== "mcp" || graph.children.length > 0).map((graph) => ({
        packageId: graph.packageId,
        desiredState: packageNodeRecord(graph, graph.root, state.records)?.desiredState ?? null,
        installedGraphDigest: graph.installedGraphDigest,
        // `#784`(owner 裁决):插件作者自己声明的显示名。存量图没有这个字段 ⇒ `null`,
        // 由呈现层回退到 root 组件名。**这一栏只管显示**,任何判定都不许读它。
        displayName: graph.displayName ?? null,
        // 回退用的 root 组件名。它**是**一个技能的名字,不是包名 —— 只在没有显示名时才用。
        rootComponentName: graph.root.name,
        version: packageVersionFromRecordsV1(graph, state.records),
        origin: packageNodeRecord(graph, graph.root, state.records)?.origin ?? null,
        ...(graph.source ? { source: graph.source } : {}),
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

const packageReloadItems = (packageId: string) => {
    const state = readPackageLedgerStateV1(codepuppyGlobalRoot(), { sideEffectFree: true })
    const graph = state.ok ? state.packageGraphs.find((entry) => entry.packageId === packageId) : undefined
    return [packageId, ...(graph ? [graph.root, ...graph.children].map((node) => node.componentId) : [])].map((id) => ({ id, scope: "global" as const }))
  }

const packageNeedsStartupRefresh = (packageId: string) => {
    const state = readPackageLedgerStateV1(codepuppyGlobalRoot(), { sideEffectFree: true })
    const graph = state.ok && state.packageGraphs.find(entry => entry.packageId === packageId)
    return !!graph && [graph.root, ...graph.children].some(node => node.kind === "cloud" || node.kind === "agent" || node.kind === "command")
  }

ipcMain.handle("ext-package-authorization", async (_event: IpcMainInvokeEvent, packageId: unknown) => {
    await ledgerReady
    if (typeof packageId !== "string") return { ok: false, reason: "invalid package identity" }
    return readPackageAuthorizationV1(packageId, packageAdmissionDeps)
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

ipcMain.handle("ext-trust-check", (event: IpcMainInvokeEvent, requestedDirectory: unknown) => projectIpcHandler(
    homeDir,
    (reason, code) => {
      // #1569 AC7:项目里新旧两个隐藏目录并存 —— 不合并、不读旧目录;本会话对同一个项目只说一次
      if (code === "hidden-dir-conflict" && !hiddenDirConflictsShown.has(reason)) {
        hiddenDirConflictsShown.add(reason)
        void dialog.showMessageBox({ type: "warning", message: "这个项目里新旧两个 Code Puppy 目录同时存在", detail: reason })
      }
      return { prompted: false, granted: false, reason }
    },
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
    const rows = [...projectExecutableRows(exec, view.withheld), ...installedPackages().filter(pkg => pkg.scope !== "global" && pkg.scope.project === directory).flatMap(pkg => pkg.entries.filter(item => ["mcp", "hook", "lsp", "monitor", "opencode-plugin"].includes(item.entry.kind)).map(item => item.entry.sourceName))]
    if (!rows.length) return { prompted: false, granted: false }
    const items = rows.join("\n")
    const parent = BrowserWindow.fromWebContents(event.sender) ?? undefined
    const opts = {
      type: "warning" as const,
      title: "项目自带扩展加载确认(首次)",
      message: "此项目自带可执行扩展,是否允许加载?",
      detail:
        `发现以下可执行扩展:\n${items}\n\n` +
        "允许加载 = 在本机运行该项目提供的程序代码。若这不是你信任的项目,请选择「仅文本扩展」——\n" +
        "技能 / Agent / 命令等文本类扩展不受影响,仍正常生效。\n\n" +
        "本决定按项目记录一次,之后不再重复询问。",
      buttons: ["允许加载", "仅文本扩展(不加载)"],
      defaultId: 1,
      cancelId: 1,
      checkboxLabel: "我了解这会在本机运行该项目提供的代码",
      checkboxChecked: false,
    }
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

ipcMain.handle("ext-external-check", async (event: IpcMainInvokeEvent, requestedDirectory: string) => {
    const none = { prompted: false, imported: false, importedSkills: [] as string[], skipped: [] as Array<{ name: string; reason: string }>, claudeMd: "none" as const }
    const project = resolveProjectEntry(requestedDirectory)
    if (!project.ok) return none
    const directory = project.projectDir
    // ADR-030(#372):项目打开位点的残留报告 —— 只读、best-effort、loud;清理只走显式通道
    // (ext-project-residuals-clean),这里零写入零弹窗。

    if (ecosystemInheritEnabled()) return none
    const detected = detectExternal(directory, "project")
    if (detected.skills.length === 0 && !detected.claudeMd) return none
    const prefs = readProjectPrefs(directory)
    if (hasExternalImportDecision(prefs)) return none
    const items = [
      ...detected.skills.map((s) => `· 技能:${s.source === "claude" ? ".claude" : ".agents"}/skills/${s.name}`),
      ...(detected.claudeMd ? [`· 指令文件:${path.relative(directory, detected.claudeMd)}`] : []),
    ].join("\n")
    const parent = BrowserWindow.fromWebContents(event.sender) ?? undefined
    const opts = {
      type: "info" as const,
      title: "检测到其它工具的扩展内容(首次)",
      message: "此项目自带 Claude Code / .agents 生态内容,导入为本项目的 Code Puppy 扩展?",
      detail:
        `Code Puppy 默认不读取其它工具的目录(防止陌生项目的自带内容未经确认进入模型上下文)。\n发现:\n${items}\n\n` +
        `「导入」= 转换为本项目 ${PROJECT_HIDDEN_DIR} 下的原生扩展(快照,与原目录脱钩,原文件不动):技能进 ${PROJECT_HIDDEN_DIR}/skills;` +
        "CLAUDE.md 转为 AGENTS.md(引擎原生约定;已存在 AGENTS.md 时不覆盖、提示手动合并)。\n" +
        `「忽略」= 保持不可见。本决定按项目记录一次(存于本项目 ${PROJECT_HIDDEN_DIR}/prefs.json),之后不再询问;` +
        "以后想导入/更新快照,在会话里说「导入这个项目的外部扩展」即可(integrate-project 技能)。",
      buttons: ["导入", "忽略(保持不可见)"],
      defaultId: 1,
      cancelId: 1,
    }
    const res = parent ? await dialog.showMessageBox(parent, opts) : await dialog.showMessageBox(opts)
    const doImport = res.response === 0
    let importedSkills: string[] = []
    let skipped: Array<{ name: string; reason: string }> = []
    let claudeMd: "agents-md-created" | "agents-md-exists" | "none" = "none"
    if (doImport) {
      // #390:project scope 未策展技能维持 sanctioned flat 路径(ADR-030;不注入 global 安装器)。
      const r = await importExternalSkills(detected.skills, { scope: "project", projectDir: directory })
      importedSkills = r.importedSkills
      skipped = r.skipped
      if (detected.claudeMd) {
        try {
          claudeMd = importProjectClaudeMd(directory, detected.claudeMd)
        } catch (error) {
          skipped.push({ name: "CLAUDE.md", reason: error instanceof Error ? error.message : String(error) })
        }
      }
      for (const s of skipped) getLogger().warn(`[req063] project import skipped ${s.name}: ${s.reason}`)
    }
    const written = writeProjectPrefs(
      directory,
      withExternalImportDecision(readProjectPrefs(directory), doImport ? "imported" : "declined", new Date().toISOString()),
    )
    if (!written.ok) {
      // 写盘失败不静默放行(反 placebo,trust-check 同款):导入产物已落地的照常生效,但决策未留痕 → 下次仍弹
      getLogger().error(`[req063] failed to persist decision: ${written.reason}`)
      return { prompted: true, imported: doImport, importedSkills, skipped, claudeMd, persistError: written.reason }
    }
    getLogger().log(`[req063] ${doImport ? "imported" : "declined"} external content for project: ${directory}`, {
      importedSkills,
      skipped: skipped.length,
      claudeMd,
    })
    return { prompted: true, imported: doImport, importedSkills, skipped, claudeMd }
  })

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
      return evaluated.views.filter(view => view.verdict === "compatible").map(view => ({
        id: view.catalogId, source: "catalog" as const,
        name: loaded.catalog.usable.find(item => item.manifest.id === view.catalogId)!.manifest.name,
        displayName: view.presentation.displayName, description: view.presentation.description,
        kind: (() => {
          const entries = loaded.catalog.usable.find(item => item.manifest.id === view.catalogId)!.manifest.entries
          const kind = entries.length === 1 ? entries[0]!.kind : "plugin"
          return kind === "mcp" || kind === "skill" || kind === "agent" ? kind : "plugin"
        })(), upstream: { version: view.presentation.version },
      }))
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
      return item ? item.manifest.version ?? loaded.catalog.version : undefined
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
      const url = new URL(raw.url)
      if (url.hostname !== "github.com") {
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
      const parts = url.pathname.replace(/\/$/, "").split("/").filter(Boolean)
      if (url.protocol !== "https:" || url.hostname !== "github.com" || url.username || url.password || url.search || url.hash || parts.length < 2 || (parts.length > 2 && (parts[2] !== "tree" || !parts[3])))
        return { ok: false, detail: "This address is not a supported Git repository" }
      const repository = "https://github.com/" + parts.slice(0, 2).join("/").replace(/\.git$/, "")
      const capture = await pluginSources.captureGit(repository, parts[3] ?? "HEAD", parts.slice(4).join("/"))
      return { ok: true, prepared: await pluginSources.prepareCapture(capture) }
    } catch (error) {
      return { ok: false, detail: sourceFailureDetail(error, "Git source preparation failed: the source could not be read as a plugin package or marketplace") }
    }
  }

ipcMain.handle(LOCAL_PACKAGE_READ_CHANNELS.preparePluginSource, (_event: IpcMainInvokeEvent, input: unknown) => preparePluginSource(input))

const activatePackageMcp = (packageId: string) => convergeManagedMcp(managedMcpNamesOf(codepuppyGlobalRoot(), packageId))

const reloadPackageSkills = (packageId: string) => {
  if (reloads.pendingFor(codepuppyUserWorkspaceDir())) return
  reloads.request({ scope: "global", items: packageReloadItems(packageId), reason: `installed package content ${packageId}`, connectorChange: packageNeedsStartupRefresh(packageId) })
}


  const sourceInstaller = createSourceInstaller({ userDataPath, sources: pluginSources, activateMcp: activatePackageMcp, reloadSkills: reloadPackageSkills,
    catalogInstall: (id, request) => installCatalogFromSource(id, request, { admission: packageAdmissionDeps, catalogInstall: intent => installCatalog(intent, plannerDeps()) }) })
  const { persistMcpBody } = { persistMcpBody: (name: string, server: Record<string, unknown>, vars?: string[]) => installCustomMcp(userDataPath, name, server, vars) }
  const removeMcpLegacyBody = (name: unknown) => uninstallByKey({ type: "mcp", name, scope: "global" })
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
      if (!input || typeof input !== "object") return { ok: false, reason: "Invalid reload request" }
      const raw = input as Record<string, unknown>
      const scope = parseReloadScope(raw.scope)
      if (!scope || typeof raw.reason !== "string" || !Array.isArray(raw.items) || raw.items.some(item => !item || typeof item.id !== "string" || !["global", "project"].includes(item.scope))) return { ok: false, reason: "Invalid reload request" }
      if (scope !== "global" && !resolveProjectEntry(scope.directory).ok) return { ok: false, reason: "Project identity cannot be confirmed" }
      return { ok: true, ...reloads.request({ scope, items: raw.items as ReloadItem[], reason: raw.reason, force: raw.force === true }) }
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
  const result = await gatedWrite.installCatalog(intent)
  if (!result.ok || !("kind" in result)) return result
  return { ok: true as const, kind: result.kind, name: result.name, manifestDigest: result.manifestDigest, ...("installedDisabled" in result ? { installedDisabled: result.installedDisabled } : {}) }
}))

ipcMain.handle(GATED_WRITE_CHANNELS.uninstallV2, barrier(async (intent: unknown) => {
    const result = await gatedWrite.uninstallV2(intent)
    const decoded = decodeUninstallIntent(intent)
    if (decoded.ok && decoded.intent.scope === "global" && decoded.intent.type === "mcp") await convergeManagedMcp([decoded.intent.name])
    return result
  }))

ipcMain.handle(GATED_WRITE_CHANNELS.uninstallPackage, barrier(gatedWrite.uninstallPackage))

const hostCodeActions = createHostCodeActions({ userDataPath, sources: pluginSources, catalog: async () => { const result = await packageAdmissionDeps.loadVerifiedCatalog(); if (result.source === "none") throw Error("runtime-unavailable"); return result.catalog } })
const hostCodeWindows = new Set<number>()
ipcMain.handle("ext-host-code-preview", async (event: IpcMainInvokeEvent, request: import("../shared/host-code").HostCodePreviewRequest) => {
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
ipcMain.handle(GATED_WRITE_CHANNELS.hostCodeRecover, async (_event: IpcMainInvokeEvent, request: import("../shared/host-code").HostCodeRecoveryRequest) => {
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
    return installFromSource({ ...request, via: "hub" })
  })

ipcMain.handle(GATED_WRITE_CHANNELS.installPackage, async (_event: IpcMainInvokeEvent, packageId: unknown) => {
    if (typeof packageId !== "string") return { ok: false, reason: "invalid package identity" }
    const result = await installFromSource({ requestId: "hub_" + randomUUID(), source: { kind: "catalog", catalogId: packageId }, effect: { kind: "all-projects" }, via: "hub" })
    return isInstallOutcomeV1(result) && !result.ok ? { ok: false, code: result.code, reason: result.detail } : result
  })

const packageIdOf = (intent: unknown) =>
    intent && typeof intent === "object" && "packageId" in intent && typeof intent.packageId === "string" ? intent.packageId : undefined

ipcMain.handle(GATED_WRITE_CHANNELS.setNativeSourceState, barrier((intent: unknown) => gatedWrite.setNativeSourceState(intent)))

ipcMain.handle(GATED_WRITE_CHANNELS.setPackageState, barrier(async (intent: unknown) => {
    const result = await gatedWrite.setPackageState(intent)
    const packageId = packageIdOf(intent)
    if (packageId) await activatePackageMcp(packageId)
    return result
  }))

ipcMain.handle(GATED_WRITE_CHANNELS.savePackageSecrets, barrier(async (intent: unknown) => {
    try {
      const result = await gatedWrite.savePackageSecrets(intent)
      const packageId = packageIdOf(intent)
      if (!packageId) return result
      const names = managedMcpNamesOf(codepuppyGlobalRoot(), packageId)
      await convergeManagedMcp(names)
      return result
    } finally {
      // secrets 设计 v3.6 §4.3.2 (c):保存返回时新令牌已登记(这一代 sidecar 回执了含它的整表),不论连接器启用、停用
      await credentialsPublished()
    }
  }))

ipcMain.handle(GATED_WRITE_CHANNELS.setInstallState, barrier(async (intent: unknown) => {
    const result = await gatedWrite.setInstallState(intent)
    const decoded = decodeSetStateIntent(intent)
    if (decoded.ok && decoded.intent.scope === "global" && decoded.intent.type === "mcp") await convergeManagedMcp([decoded.intent.name])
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

const hubViewDeps: Parameters<typeof createHubViewService>[0] = {
    resolveCatalog: resolveEffectiveCatalog,
    advisoryBlocked: () => new Set(listAdvisoryBlockedFacts(userDataPath).ids),
    seedDir: null,
    globalRoot: codepuppyGlobalRoot,
    projectEntry: (directory) => resolveProjectEntry(directory),
    defaultDirectory: codepuppyUserWorkspaceDir,
    projectMcpState: (name, projectDir) => projectMcpState(name, projectDir, false),
    mcpDependencyError: (directory, name) => mcpDependencyErrors.get(mcpDependencyKey(directory, name)),
    awaitServer,
    pendingFor: (directory, itemID) => reloads.pendingFor(directory, itemID),
    // #1897:云表单卡片的就绪 = 云能力就绪 ∧ 原生 cloud_dispatch 在已实例化工具表里。
    cloudAccess: () => cloud?.access().state ?? "logged-out",
  }
const hubView = createHubViewService(hubViewDeps)

ipcMain.handle(HUB_READ_CHANNELS.hubView, (_event: IpcMainInvokeEvent, directory?: unknown) =>
    hubView.view(typeof directory === "string" ? directory : undefined),
  )

ipcMain.handle(HUB_READ_CHANNELS.sourcesSearch, (event: IpcMainInvokeEvent, query: unknown, requestId?: unknown) => {
    if (typeof query !== "string") throw Error("Invalid source query")
    return pluginSources.searchSources(query, typeof requestId === "string" ? result => {
      try { if (!event.sender.isDestroyed?.()) event.sender.send("ext-sources-search-progress", requestId, result) }
      catch { getLogger()?.warn("Source search progress target is unavailable") }
    } : undefined)
  })

ipcMain.handle(HUB_READ_CHANNELS.hubRequest, (_event: IpcMainInvokeEvent, requestId: unknown) => isHubRequestId(requestId) ? hubRequests.get(requestId) : null)

let videoDisconnected: (() => Promise<void>) | undefined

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
    packageAuthorization: async (packageId) => {
      await ledgerReady
      const state = readPackageLedgerStateV1(codepuppyGlobalRoot(), { sideEffectFree: true })
      if (!state.ok || !state.packageGraphs.some(graph => graph.packageId === packageId)) return { ok: false, reason: "Unknown installed package" }
      return readPackageAuthorizationV1(packageId, packageAdmissionDeps)
    },
    searchSources: (query) => pluginSources.searchSources(query),
    install: async (request) => {
      const source = request.ref.kind === "created"
        ? { kind: "created" as const, draft: request.ref.draft }
        : await pluginSources.resolveInstallSource(request.ref.id)
      if (!source) return { ok: false, code: "unknown-id", detail: "The ID was not issued by the application" }
      await ledgerReady
      const result = await installFromSource({ requestId: request.requestId, source, effect: request.scope === "all-projects" ? { kind: "all-projects" } : { kind: "project", directory: request.directory }, via: "chat" })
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
const automationSidecar = createCodePuppySidecarHost({ ...sidecarHostDeps,
  view: createHubViewService({ ...hubViewDeps, awaitServer: awaitAutomation, pendingFor: (directory, id) => automationReloads.pendingFor(directory, id), projectMcpState: (name, directory) => probeProjectMcpActivation(name, directory, awaitAutomation) }),
  requests: createHubRequestStages({ log: line => getLogger()?.warn(line), onChange: () => {} }),
  reloads: automationReloads,
  video: async request => {
    const referencePath = request.action === "start" || request.action === "prepare" ? await verifyVideoCall(request, engineClient(await awaitAutomation()), videoCacheRoot("automation")) : undefined
    const { handleVideoCloudRequest } = await import("./cloud-ipc")
    return handleVideoCloudRequest(request, referencePath, "automation")
  },
  videoDisconnected: async () => { const { disconnectVideoCloud } = await import("./cloud-ipc"); await disconnectVideoCloud("automation") },
  languageStatusChanged: () => {},
})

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



const ecosystemPackageInstaller: EcosystemPackageInstaller = async (source) => {
    try {
      const prepared = await pluginSources.prepareCapture("dir" in source ? await pluginSources.captureFolder(source.dir) : source.capture)
      if (prepared.kind !== "package") return { ok: false, reason: "The folder is a marketplace, not a single plugin" }
      const result = await installFromSource({ requestId: "hub_" + randomUUID(), source: { kind: "candidate", candidateId: prepared.candidateId }, effect: { kind: "all-projects" }, via: "hub" })
      if (!isInstallOutcomeV1(result)) return { ok: false, reason: "Installation was refused" }
      return result.ok ? { ok: true, name: result.displayName } : { ok: false, reason: result.detail }
    } catch (error) {
      return { ok: false, reason: error instanceof Error ? error.message : String(error) }
    }
  }

const ecosystemGlobalSkillInstaller = (dir: string) => ecosystemPackageInstaller({ dir })
  const reloadModelCatalog = () => {
    const request = { scope: "global" as const, items: [], reason: "model catalog updated" }
    reloads.request(request)
    automationReloads.request(request)
  }
  return { ledgerReady, ecosystemGlobalSkillInstaller, ecosystemPackageInstaller, codepuppySidecar, automationSidecar, pluginSources, installFromSource, resolvePackageDeclarationsV1, resolveEffectiveCatalog, connectorWorkspace, reloadModelCatalog }
}
