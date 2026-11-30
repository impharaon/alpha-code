import { setPackagesReload } from "./packages-store/service"
import { verifyVideoCall } from "./codepuppy-video-call"
import { videoCacheRoot } from "./codepuppy-video-environment"
import { checkConnectorRuntimeDependencies, hostProgramEnvironment } from "./connector-runtime-dependencies"
import { connectorPackageRunner } from "@opencode/util/codepuppy-command-head"
import { engineClient } from "./engine-client"
import { pluginPackageStoreKey } from "./ext-package-ledger-v3"
import type { ProjectConfigView } from "@opencode/schema/codepuppy-project-config"
import { projectExecutableRows } from "./codepuppy-ext-trust"
import { isCloudMcpWithheld } from "./codepuppy-config-injection"
import { isOfficialConnector } from "./official-connector-recipes"
import { removeOfficialConnector, releaseOfficialConnectorResources } from "./official-connector-resources"
// Extension Hub IPC handlers (main process). Mirrors ipc.ts's ipcMain.handle pattern. Three thin
// privileged operations the renderer can't do itself: persist/remove an MCP server in the user
// config (ext-config.ts), and a runtime which-check so the UI can warn before adding a local MCP
// whose binary (uv/node/…) is missing. All validation lives in ext-config / here — see ADR-014 §8.

import { listAdvisoryBlockedFacts, makeAdvisoryGate } from "./ext-advisory-gate"
import { BrowserWindow, dialog, ipcMain, type IpcMainInvokeEvent } from "electron"
import { devSwitch } from "./env-injection-guard"
import * as fs from "node:fs"
import { homedir, tmpdir } from "node:os"
import { sanitizeTransportError } from "./codepuppy-artifact-download"
import * as path from "node:path"
import { extensionsGranted, hasExtensionsDecision, listProjectExecutables } from "./codepuppy-ext-trust"
import { readProjectPrefs, writeProjectPrefs } from "./codepuppy-workdir"
import { projectTrustIdentity, readProjectTrustEntry } from "./project-trust-truth"
import { recordProjectTrustDecision } from "./project-trust-truth-write"
import { projectIpcHandler, resolveProjectIpcEntry, withProjectIpcEntryIdentity } from "./ext-project-entry"
import type { InstalledPackagesResultV1, ProjectMcpState } from "../preload/types"
import type { EngineConnection } from "./engine-authorization"
import { isExtensionName } from "../shared/extension-name"
import { codepuppyGlobalRoot, findReceipt, listInstalls } from "./codepuppy-installs"
import { claimMcpSecretVersionDir, collectMcpFileRefPaths, mcpSecretVersionedRef, removeMcpSecretVersionDir, removeMcpServerSecrets, removeMcpServerSecretsStrict, writeMcpSecretVersioned } from "./codepuppy-mcp-secrets"
import { isMigrationEnabled, removeLegacy, scanLegacy, verifyLegacyProvenance, type ProvenanceRequest } from "./codepuppy-migrate"
import { assertProjectMcpTransactionRootIdentity, assertProjectRecoveryJournalAlgebra, collectLegacyMcpRefPathsStrict, configHealth, findPluginBaseConflictStrict, gcMcpSecretsAgainstConfig, listConfiguredMcpServerNamesStrict, mcpConfigTruthPath, readLegacyPluginArrayStrict, readMcpLeafStrict, readPluginArrayStrict, removeCommandEntry, removeMcp, removeMcpConfigInLock, removePlugin, removePluginPath, removeProjectMcpConfigInLock, withConfigWriteLock } from "./ext-config"
import { makeUncuratedInstallBodies } from "./ext-uncurated-bodies"
import { applyMcpWritePolicy, officeRuntimeReadiness } from "./ext-mcp-policy"
import { probeProjectMcpActivation } from "./ext-mcp-activation"
import { codepuppyUserWorkspaceDir, ensureUserWorkspaceDir } from "./codepuppy-user-workspace"
import { cloneSkillGitToTmp, agentInstallPresent, collectBuiltinAgentPayload, collectVendoredPluginPayload, stageVendoredPluginVersioned, installBuiltinSkill, installRemoteSkill, readBuiltinSkill, removeFsInstall, removeFsInstallFilesOnly, resourcesRoot } from "./ext-fs-installer"
import { validGitUrl, parseAgentImport } from "./ext-import-validate"
import { cleanProjectCatalogResiduals, detectProjectCatalogResiduals } from "./ext-project-residuals"
import { listRetainedJournals, retireTransactionJournal, type JournalRootRef } from "./ext-journal-retire"
import { collectSkillPayloadFromDir } from "./ext-skill-generations"
import { recoveryReceiptInputs } from "./ext-agent-install"
import { extensionHealthProbeRouter } from "./ext-health-probe-router"
import { randomUUID } from "node:crypto"
import { pickedFiles } from "./ipc"
import { factorySkillIds } from "./factory-skills"
import { downloadRemoteAsset, readCachedCatalog, refreshRemoteCatalog, registerPackageCatalogReadIpcHandlers } from "./remote-catalog"
import { applyBuiltinPolicy, normalizeBuiltinPolicy, protectionInfo, readBuiltinPolicy, resetBuiltinPolicy } from "./codepuppy-builtin-policy"
import { factoryDeniedSkills } from "../../../ext/src/factory-deny"
import {
  detectExternal,
  ecosystemInheritEnabled,
  hasExternalImportDecision,
  importExternalSkills,
  importProjectClaudeMd,
  withExternalImportDecision,
  type EcosystemPackageInstaller,
} from "./ecosystem-import"
// REQ-099(ADR-028):main-only 安装计划 + v2 账本。随包 catalog 快照 = 验签远端/缓存不可用时的
// 兜底真源(ADR-023 两级真源;与 renderer 的 B20 兜底同一字节)。
import bundledCatalogJson from "../renderer/extensions/codepuppy-catalog.json"
import type { BundledCatalogSnapshotV1, Catalog } from "../renderer/extensions/catalog-types"
import { assertCodePuppyEnvironmentIdentity, environmentMutableRoot, getCodePuppyEnvironment } from "./codepuppy-environment"
import { createInventoryQuery } from "./ext-inventory"
import {
  removePackageChildArtifactsV1,
  uninstallPackageV1,
  type PackageArtifactInstallersV1,
  type PackageArtifactRemovalV1,
} from "./ext-package-uninstall"
import { decodeCatalogInstallIntent, decodeSetStateIntent, decodeUninstallIntent, installCatalog, installUncuratedAgentImport, installUncuratedSkillImport, listGenerationsByKey, removeInstallGrants, resolveCatalogInstallWriteRoot, rollbackGenerationByKey, setInstallStateByKey, setPackageStateV1, uninstallByKey, type PlannerDeps } from "./ext-install-planner"
import { fetchCurationBlob } from "./curation-blobs"
import { makeRecoveryGate, runVerifiedMutation } from "./ext-recovery-gate"
// #408:session-grant 会话级启用(main 内存登记 + 栅栏;生命周期接线在 index.ts)。
import { grantSessionGrant, revokeSessionGrant, sessionGrantRegistry } from "./ext-session-grants"
import { adoptProjectLedger } from "./ext-project-adopt"
import { buildGatedWriteChannels, buildJournalAdminChannels, GATED_WRITE_CHANNELS, HUB_READ_CHANNELS, JOURNAL_ADMIN_CHANNELS, LOCAL_PACKAGE_READ_CHANNELS } from "./ext-write-channels"
// REQ-234 `#1529`:三档状态的唯一权威 + 重载请求方/记录方 + parentPort `codepuppy.*` 分发(基线 §2.2 / §2.5 / §2.6)。
import { createCodePuppySidecarHost, createHubRequestStages, createHubViewService, type CodePuppySidecarHost } from "./hub-view"
import { createReloadCoordinator } from "./reload-coordinator"
import { bindConnectorWorkspace } from "./connector-workspace-binding"
import type { CatalogPackageViewV1 } from "../shared/catalog-package-view"
import { isHubRequestId, parseReloadScope, type ReloadItem } from "./codepuppy-sidecar-messages"
import { packageVersionFromRecordsV1 } from "./ext-package-lifecycle"
import { tryAcquireBundleLock } from "./ext-bundle-lock"
import { lookupForUninstall, migrateV1Ledger, parseUninstallLedgerKey, readLedgerV2, readPackageLedgerStateV1, removeRecordV2, projectScopeIdentity } from "./ext-receipt-v2"
import { createNativeSources } from "./native-sources"
import type { NativeSourceRowsResultV1 } from "../shared/native-source-view"
import { commitTransactionLedger } from "./ext-package-ledger-commit"
import { packagedSeedBrowseView, readPackagedSeed } from "./ext-seed"
import { releaseCodePuppyConnectionBindingsV1 } from "./codepuppy-connection-store"
import { listTransactionJournals, recoverExtensionTransactions, recoverExtensionTransactionsInHeldLock, recoveryClean, type RecoverOptions } from "./ext-transaction"
import { getLogger } from "./logging"
import { resolveVerifiedPackageV1, runCatalogInstallWithPackagePreflight } from "./package-installability"
import { readPackageAuthorizationV1, savePackageSecretsV1, type PackageAdmissionDeps, createPackageAdmissionCoordinator } from "./package-admission"
import { createPackageMcpOauthEngineV1 } from "./package-mcp-oauth"
import { createPackageUpdateChecker } from "./package-updates"
import { missingPackagePrograms } from "./package-preflight"
import { createPluginSources, installedPackageIdentity, suggestPluginVersion, type PreparePluginSourceResultV1 } from "./plugin-sources"
import { locateCommandSource } from "./plugin-command-source"
import { locatedFiles } from "./plugin-command-fence"
import { createSourceInstaller, installCatalogFromSource } from "./install-from-source"
import { createPackageDeclarationResolver } from "./package-declarations"
import { createManagedMcpConvergence, managedMcpNamesOf } from "./package-mcp-activation"
import { credentialsPublished } from "./sidecar-credentials"
import { generationMcpServerNames } from "./mcp-server-records"
import { findMcpServerRecord } from "./mcp-server-lifecycle"
import { isInstallOutcomeV1, type InstallRequestV1 } from "../shared/plugin-install"
import type { PackageAcceptedFactsV1 } from "./package-installability"
import { evaluatePackageForHost, validateCatalogPackageShape } from "./package-installability"
import { PROJECT_HIDDEN_DIR } from "../shared/project-hidden-dir"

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
) {
  assertCodePuppyEnvironmentIdentity()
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
  // ── REQ-234 `#1529`:重载的**请求方与记录方**(执行者是 ext 调度器,C3)。任何会改变「待重载」原因的事件
  // ⇒ 通知 renderer 重读视图(index.ts 把它接到 `ext-hub-view-changed`)。
  const hubViewChangedListeners = new Set<() => void>()
  const notifyHubViewChanged = () => {
    for (const listener of hubViewChangedListeners) {
      try { listener() } catch (error) { getLogger()?.warn(`ext-hub-view-changed listener failed: ${error instanceof Error ? error.message : String(error)}`) }
    }
  }
  // I-11(design v9 §4.4「运行时收敛」):受管全局 MCP 的一切运行时操作只经这一个实例(按名串行,执行时读最终投影)。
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
  setPackagesReload(scope => { reloads.request({ scope: scope === "global" ? "global" : { directory: scope.project }, items: [], reason: "package ledger committed" }) })
  const hubRequests = createHubRequestStages({ log: (line) => getLogger()?.warn(line), onChange: notifyHubViewChanged })
  // D6 片 6b:本机文件条目(sync 落账、定制中心列表与开关 / 移除 / 重新加入)。项目同意沿 projectMcpState 的同一份 #1709 记录。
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
    requestReload: (reason) => void reloads.request({ scope: "global", items: [], reason, force: true }),
    log: (line) => getLogger()?.warn(line),
  })
  /** 安装体提交成功之后:请 ext 重载,不再 dispose(基线 §2.6)。cloud 只动账本、没有重载环节。
   *  作用域:项目 MCP = 该项目目录;其余(含 package / seed / bundle)= global。 */
  const requestReloadAfterInstall = (intent: unknown, result: { kind: string; name: string }) => {
    if (result.kind === "cloud") return
    const raw = (intent && typeof intent === "object" ? intent : {}) as { catalogId?: unknown; assetId?: unknown }
    const id = typeof raw.catalogId === "string" ? raw.catalogId : typeof raw.assetId === "string" ? raw.assetId : `${result.kind}:${result.name}`
    const decoded = decodeCatalogInstallIntent(intent)
    const project = decoded.ok && decoded.intent.scope.scope === "project" ? decoded.intent.scope.projectDir : undefined
    const items: ReloadItem[] = [{ id, scope: project ? "project" : "global" }]
    reloads.request({
      scope: project ? { directory: project } : "global",
      items,
      reason: `installed ${result.kind} ${result.name}`,
    })
  }
  // REQ-099 #305:未策展自定义 MCP 专用通道(catalog MCP 走 ext-install-catalog)与未策展 npm
  // plugin 导入的 body —— #336(残留4)抽至 electron-free 的 ext-uncurated-bodies(账本写失败的
  // fail-closed 返回 + 精确补偿可注入测试);此处只接线,注册仍经写通道表(文件尾),过恢复
  // gate + ledgerReady(#347,review #376 B1)。
  const { persistMcpBody } = makeUncuratedInstallBodies({
    userDataPath,
    globalRoot: codepuppyGlobalRoot,
    environment: () => getCodePuppyEnvironment().environment,
  })
  // Codex review #351:先删配置(锁内)、成功才吊销密钥 —— busy 时不得留下「配置还在、密钥已毁」。
  // #346(Codex 裁决旁路封堵):本通道只服务**无账 live MCP**;有账(v2/v1/损坏)一律拒 ——
  // ledger-backed 卸载必须走 journaled 的 ext-uninstall-v2,否则这里就是绕开 journal 的活旁路。
  const removeMcpLegacyBody = async (name: unknown) => {
    const nm = typeof name === "string" ? name : ""
    const lk = lookupForUninstall(codepuppyGlobalRoot(), "mcp", nm)
    if (lk.status !== "absent")
      return { ok: false, reason: `ledger-backed MCP (${lk.status}) — use the journaled uninstall channel (ext-uninstall-v2)` }
    const r = removeMcp(nm)
    if (r.ok) {
      // r8:best-effort 面 —— 在册名读不出时把全部候选当活体(跳过备份删除),绝不误删。
      const live = listConfiguredMcpServerNamesStrict()
      const names = live.ok ? new Set(live.names) : null
      removeMcpServerSecrets(userDataPath, nm, (cand) => (names ? names.has(cand) : true))
    }
    return r
  }
  // B11/B23:全局配置健康探测(语法错/未知顶键 → 引擎会整份清零)
  ipcMain.handle("ext-config-health", async () => {
    const { checkEngineConfigDocument } = await import("virtual:opencode-server")
    return configHealth(checkEngineConfigDocument)
  })
  // `#1687`:云服务是否被 kill-switch 扣下 —— 只读最近一次注入写配置时的判决,不另算。
  ipcMain.handle("ext-cloud-withheld", () => isCloudMcpWithheld())
  ipcMain.handle("ext-check-runtime", (_event: IpcMainInvokeEvent, tool: unknown, command?: unknown) => checkRuntime(tool, command))
  // #1564 AC3:四个第一方 Office 条目的准备检查读这条随包运行时事实,不读卡片 runtimeDep(uv)。
  ipcMain.handle("ext-office-runtime", () => officeRuntimeReadiness())
  // REQ-036:创建表单已移除(创建走技能:skill-creator/agent-creator 出厂注入),原
  // ext-write-skill / ext-write-agent 渲染层通道随之下线。#390 起未策展导入(folder/git 技能 +
  // imported agent)也改走 planner 的 CAS 事务(installUncuratedSkillImport/installUncuratedAgentImport);
  // main 的 flat writeSkill/writeAgent 已无生产调用方,仅作既有测试覆盖的 flat 原语保留。
  ipcMain.handle("ext-factory-skill-ids", () => factorySkillIds())

  // REQ-037 上游能力治理:真源 <current-environment-root>/governance.json,物化 home jsonc 受控叶子。
  // apply 后由 renderer 调 refreshEngine()(dispose)热生效 —— 与安装链路同节奏。
  // REQ-067:factoryDenied = 出厂默认禁的有效名单(出厂清单 − 用户解禁)—— 菜单过滤与治理面板共用
  ipcMain.handle("builtin-read", () => {
    const gov = readBuiltinPolicy()
    return { gov, protection: protectionInfo(), factoryDenied: factoryDeniedSkills() }
  })
  ipcMain.handle("builtin-apply", (_event: IpcMainInvokeEvent, gov: unknown, visibleAgents: unknown, confirmBuildDisable?: boolean) => {
    const agents = Array.isArray(visibleAgents) ? visibleAgents.filter((a): a is string => typeof a === "string") : []
    return applyBuiltinPolicy(normalizeBuiltinPolicy(gov), agents, confirmBuildDisable === true)
  })
  ipcMain.handle("builtin-reset", () => resetBuiltinPolicy())

  // REQ-032:远程 catalog(ETag+验签+缓存,回退链 远端→缓存→内置由 renderer 兜底)与远程技能安装
  // (下载+sha256 校验在 main,写盘走当前环境 root + 账本同一管线)。
  // REQ-033:agent 导入两段式,codex 审计后收紧两条信任边界:
  //  H1 — preview 读文件必须经 openFilePicker 的授权 token(pickedFiles 注册表:sender 绑定 + 单次
  //       消费),renderer 无法拿任意路径当读 oracle;
  //  M1 — confirm 只收 previewId,写入内容取自 main 侧留存的 preview 产物 —— renderer 全程不能
  //       提供写入内容(任意 agent md/permission 直写面关死)。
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
  const importAgentConfirmBody = async (previewId: unknown) => {
    const issued = typeof previewId === "string" ? issuedAgentImports.get(previewId) : undefined
    if (!issued) return { ok: false, reason: "预览已失效,请重新选择文件" }
    // Codex review #351:写成功才消费 preview —— 配置写锁 busy 等可重试失败后,用户重点确认
    // 不该只能得到「预览已失效」(单次消费语义只对成功写入成立)。
    // #390:imported agent 走 CAS + file/config 单事务(取代 flat writeAgent 的 active-无账本 fail-open)。
    const r = await installUncuratedAgentImport(issued.name, issued.composed, plannerDeps(), { origin: "imported" })
    if (r.ok) issuedAgentImports.delete(previewId as string)
    return r
  }

  // 本机已装扩展包的**只读**投影。今天 renderer 结构上看不见任何已装包:唯一入口
  // `extension-detail.tsx` 的 `kind === "package"` 分支只由远程 catalog 进得去,而 main 侧
  // `ext-package-installed` 是**按单个 packageId 查**,没有「列出全部」。
  //
  // 两条纪律,逐条对齐既有面:
  //   · 安全投影 —— 无绝对路径、无 owner token(claims 的 owner 里带着别的包的 id,
  //     那不是这个面该说的事,`ext-package-installed` 已确立);
  //   · 「账本读不出来」与「没装」**不许折叠** —— 折叠会让用户在一本损坏的账本上看到
  //     「什么都没装」,而「移除」入口随之消失(`ext-package-installed` 同款语义)。
  //   · 来源一律从 child record 的 `origin` 读,**绝不从 packageId 前缀读**(基线 §8 纪律 2,`#737`)。
  //
  // 返回值**按 wire 类型标注**(`#784`):main 的投影与 renderer 的读法是同一份契约,
  // 少一栏 / 改一个名字必须是一条类型错误,而不是「Hub 那边少画一个开关」这种静默退化。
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
      // reader 的失败理由里**内嵌着 `installs.json` 的绝对路径**(`ext-receipt-v2.ts` 的
      // `readPackageLedgerStateV1`)。原样过线就违反本面自己那条安全投影 AC —— 而
      // 「读不出」这个**事实**必须过线(不许折叠成「没装」)。两者不冲突:
      // 过线的是**稳定原因码 + 一句人话**,路径只写 main 日志。
      getLogger().error(`[req128-local-packages] package ledger unreadable: ${state.reason}`)
      return {
        ok: false as const,
        reasonCode: "ledger-unreadable" as const,
        reason: "本机的已安装清单这次读不出来,所以这里暂时列不出已装的扩展包 —— 这不代表没装。",
      }
    }
    const recordOf = (kind: string, name: string) =>
      state.records.find((record) => record.kind === kind && record.name === name)
    // Design v3.4 R-l: the sidecar host keeps the latest state for this package's current tree only.
    const languageServersOf = (graph: (typeof state.packageGraphs)[number]) => {
      const languageServers = codepuppySidecarHost.languageServers(graph.packageId, graph.pluginTree?.treeDigest ?? graph.pluginLink?.bindingId)
      return languageServers.length ? { languageServers } : {}
    }
    return {
      ok: true as const,
      packages: state.packageGraphs.map((graph) => ({
        packageId: graph.packageId,
        desiredState: recordOf(graph.root.kind, graph.root.name)?.desiredState ?? null,
        installedGraphDigest: graph.installedGraphDigest,
        // `#784`(owner 裁决):插件作者自己声明的显示名。存量图没有这个字段 ⇒ `null`,
        // 由呈现层回退到 root 组件名。**这一栏只管显示**,任何判定都不许读它。
        displayName: graph.displayName ?? null,
        // 回退用的 root 组件名。它**是**一个技能的名字,不是包名 —— 只在没有显示名时才用。
        rootComponentName: graph.root.name,
        version: packageVersionFromRecordsV1(graph, state.records),
        origin: recordOf(graph.root.kind, graph.root.name)?.origin ?? null,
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
          desiredState: recordOf(node.kind, node.name)?.desiredState ?? null,
        })),
      })),
    }
  })

  registerPackageCatalogReadIpcHandlers(
    (channel, handler) => ipcMain.handle(channel, handler),
    () => refreshRemoteCatalog(userDataPath, registryChannel),
  )
  let verifiedDeclarationCatalog: unknown
  const packageAdmissionDeps: PackageAdmissionDeps = {
    versionSuggestion: async entry => {
      const version = await suggestPluginVersion(entry)
      if (version !== undefined) setImmediate(notifyHubViewChanged)
      return version
    },
    loadVerifiedCatalog: async () => {
      const loaded = await refreshRemoteCatalog(userDataPath, registryChannel)
      verifiedDeclarationCatalog = loaded.source === "none" ? undefined : loaded.catalog
      return loaded.source === "none"
        ? { source: "none", error: loaded.error }
        : {
            source: loaded.source,
            catalog: loaded.catalog,
            snapshotDigest: loaded.snapshotDigest,
          }
    },
    root: codepuppyGlobalRoot,
    userDataPath,
    // `#828`:skill 载荷经验证共享 CAS 落 generation —— 与单装/本地导入路径同一个基根。
    casBaseRoot: () => getCodePuppyEnvironment().casBaseRoot,
    environment: () => getCodePuppyEnvironment().environment,
    // `#698`:update 把 child 踢出图时,那个 child 的实物由这条接缝删 —— 与整包卸载**同一份**
    // 实现。接缝缺席时 admission 响亮拒绝该次更新(见 executePreparedPackage),不会留下
    // 「账本说没了、MCP server 还在跑」。
    removePackageChildArtifacts: (children) => packageChildFileCleanup(children),
    // `#703`:required MCP OAuth 的就绪判据问引擎(authenticated typed route)。接缝缺席时
    // admission 对声明了 mcp-oauth 的包 fail-closed,所以这里必须真接,不是可选优化。
    mcpOauthEngine: createPackageMcpOauthEngineV1(awaitServer),
  }
  const admitPackage = createPackageAdmissionCoordinator(packageAdmissionDeps)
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
  // REQ-128 `#698`:某个 package 在本机装没装(**只读**,不进写通道注册表)。详情页据此决定
  // 要不要显示「移除此扩展包」。只回安全投影:componentId / kind / name / required 与图摘要 ——
  // 绝无路径、绝无 owner token(owner 里带着别的包的 id,那不是这个面该说的事)。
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
  // REQ-102 #316:packaged seed 浏览面 —— 纯读安全投影(零绝对路径/blob 布局/url;seedDir 由
  // main 派生,renderer 无输入)。选装走 ext-install-catalog 的 seed 意图(#317);UI 归 REQ-103。
  ipcMain.handle("ext-seed-browse", () => {
    const dir = path.join(resourcesRoot(), "extension-seed")
    return packagedSeedBrowseView(fs.existsSync(dir) ? dir : null)
  })
  // REQ-100 #313:旧 ext-install-remote-skill / ext-install-builtin-skill 通道已下线 —— catalog skill
  // 安装只走 ext-install-catalog(planner 从已验签 catalog 派生事实,落 generation 事务);保留
  // renderer 可伪造 assetKey/name/meta 的旧面就是保留技能身份伪装通道(Codex review #345)。
  // REQ-099 #305:旧 catalog 事实通道全部下线 —— ext-install-remote-agent / ext-install-builtin-agent /
  // ext-install-vendored-plugin / ext-enable-cloud 均并入 ext-install-catalog(planner 从已验签 catalog
  // 派生全部事实);ext-install-plugin 仅保留给未策展 npm 导入,且不再收 renderer meta(未策展安装
  // 无 catalog 身份,防伪造 catalog 来源,ADR-028 §5)。
  // REQ-019 T3:详情页 SKILL.md 预览(只读,资产键校验 + 体积帽)
  ipcMain.handle("ext-read-builtin-skill", (_event: IpcMainInvokeEvent, builtinAssetKey: string) =>
    readBuiltinSkill(builtinAssetKey),
  )
  // REQ-019 T6 / REQ-098 #255:folder 导入 = main 自弹目录选择器,用户实选目录即来源 —— renderer
  // 不再传入任意绝对 srcDir(此前被攻陷 renderer 可直接调 bridge 读任意目录并复制入当前根,picker
  // 非安全边界)。合并「弹窗+导入」为一个 IPC,renderer 全程拿不到可回传的授权路径。
  // #347:目录选择对话框在 gate 之外(mutex 决不能横跨用户交互);持久化阶段经写通道表过 gate。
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
  // REQ-018 安装账本:合并只读视图(current-environment global + 可选 project .codepuppy)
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
  // REQ-100 #313:旧 receipt-based ext-uninstall 通道已下线 —— renderer 提供的 receipt.files/configKey
  // 直达 rmSync/removePluginPath 是任意路径删除通道(startsWith 前缀挡不住 `..`,Codex review #345
  // critical);卸载只走 ext-uninstall-v2(key-based,receipt 事实由 main 账本自查,ADR-028 §1)。
  // REQ-018 T3:存量迁移(旧 XDG 根 → .codepuppy)。scan 报告 + removeLegacy 删旧位;新位由 renderer
  // 复用既有 installer 重装(顺带 A2 钉版 + secret file 化)。用户面触发受 CODEPUPPY_MIGRATE_ENABLE 门控
  // (A6 真机验证后开,S12 T8)。
  // REQ-060 信任门 UI:renderer 打开项目时调用。项目 `.codepuppy` 含受信任门管的内容(mcp / plugins / agent 的控制字段)且无当前
  // 版本决策 → 弹 per-project 原生确认(B16/ADR-021 同款);granted/denied 都记进 main 写、引擎写不到的
  // `<casBaseRoot>/project-trust/<env>.json`(`#1709`,按规范项目目录 + inode;@codepuppy/ext 信任门读同一条)。项目目录里的
  // 任何文件都不算 —— 旧的 `.codepuppy/prefs.json` extensionsConsent 不读、不写、不删。granted 后由 renderer 请 ext 重载生效。
  // 写盘失败不静默放行(反 placebo):不落决策 + 返回 denied,下次仍会弹。本 handler 是这份记录唯一的写入点,且只在用户于
  // 模态确认框里做出决定之后写。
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
    try {
      await ledgerReady
      const adopted = await adoptProjectLedger(directory, { environment: getCodePuppyEnvironment().environment, gate: recoveryGate })
      if (!adopted.ok)
        getLogger().log(`[req099-adopt] project ledger adoption refused (${adopted.transient ? "transient — will retry" : "final"}): ${adopted.reason}`)
      else if (adopted.migrated > 0 || adopted.warnings.length > 0)
        getLogger().log(`[req099-adopt] project ledger adopted: ${adopted.migrated} migrated, ${adopted.retained} retained${adopted.warnings.length ? `; ${adopted.warnings.join("; ")}` : ""}`)
    } catch (error) {
      getLogger().log(`[req099-adopt] adoption error (ledger untouched): ${error instanceof Error ? error.message : String(error)}`)
    }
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
    const rows = projectExecutableRows(exec, view.withheld)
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

  // REQ-063(ADR-024):外部生态 consent 导入门(项目级)。default-deny 后引擎不再读项目自带的
  // `.claude`/`.agents` skills 与 CLAUDE.md;首次进入检测到外来内容 → 原生确认 → 「导入」= 安装期
  // 转换为本项目 `.codepuppy` 原生扩展(快照、脱钩,ADR-023);两种决策都记 `.codepuppy/prefs.json` 不再弹。
  // 逃生 CODEPUPPY_ECOSYSTEM_INHERIT=1 → 全程静默(上游继承已恢复,alpha 不检测不弹窗,ADR-024 §5)。
  ipcMain.handle("ext-external-check", async (event: IpcMainInvokeEvent, requestedDirectory: string) => {
    const none = { prompted: false, imported: false, importedSkills: [] as string[], skipped: [] as Array<{ name: string; reason: string }>, claudeMd: "none" as const }
    const project = resolveProjectEntry(requestedDirectory)
    if (!project.ok) return none
    const directory = project.projectDir
    // ADR-030(#372):项目打开位点的残留报告 —— 只读、best-effort、loud;清理只走显式通道
    // (ext-project-residuals-clean),这里零写入零弹窗。
    if (typeof directory === "string" && directory) {
      try {
        const res = detectProjectCatalogResiduals(directory)
        if (
          res.ok &&
          (res.catalogRecords.length > 0 || res.ghostStoreKeys.length > 0 || res.openJournals.length > 0 ||
            res.unknownStoreEntries.length > 0 || res.orphanAgentFiles.length > 0 ||
            res.orphanAgentConfigEntries.length > 0 || res.cleanBlockers.length > 0)
        )
          getLogger().warn(
            `[req098-372] recalled project-managed install residuals in ${directory}: ` +
              `${res.catalogRecords.length} catalog record(s), ${res.ghostStoreKeys.length} ghost store(s), ` +
              `${res.openJournals.length} open journal(s), ${res.unknownStoreEntries.length} unknown store entr(ies), ` +
              `${res.orphanAgentFiles.length + res.orphanAgentConfigEntries.length} orphan agent surface(s), ` +
              `${res.cleanBlockers.length} clean blocker(s) — inspect via ext-project-residuals-check`,
          )
      } catch {
        /* 报告面绝不影响项目打开 */
      }
    }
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

  ipcMain.handle("ext-migrate-scan", () => ({ enabled: isMigrationEnabled(), inventory: scanLegacy() }))
  // REQ-044:名字匹配只定位候选;这里做 provenance 终审(打包资产逐字节 / catalog 形状)——
  // 只放行 alpha 自装,同名用户自建被排除并留痕(fail-closed,ADR-019 §4)。
  ipcMain.handle("ext-migrate-verify", (_event: IpcMainInvokeEvent, requests: unknown) => {
    if (!Array.isArray(requests) || requests.length === 0 || requests.length > 100) return []
    const verdicts = verifyLegacyProvenance(requests as ProvenanceRequest[], resourcesRoot())
    for (const v of verdicts) {
      if (!v.verified) getLogger().log(`[req044-provenance] excluded ${v.type} "${v.name}" from migration: ${v.reason}`)
    }
    return verdicts
  })
  ipcMain.handle(
    "ext-migrate-remove-legacy",
    (_event: IpcMainInvokeEvent, type: "skill" | "agent" | "mcp" | "plugin", name: string) => removeLegacy(type, name),
  )

  // REQ-099(ADR-028 §1):catalog 安装唯一通道。renderer 意图收窄为 { catalogId, scope, grants },
  // 全部安装事实(name/config/包名/资产键/owned paths)由 main 从已验 catalog 重新派生
  // (ext-install-planner);未知意图键 loud 拒绝 —— 伪造 renderer 事实没有通道。卸载/禁用同构:
  // 只收 { type, name, scope(, projectDir) },receipt 从 main 自己的账本读,项目 identity fail-closed。
  // 既有 renderer 事实通道(ext-persist-mcp / ext-install-builtin-* / …)的下线随 renderer 切换到
  // 本通道时收口(同包发布,无跨版本兼容窗口)。
  // REQ-100:启动期事务恢复,且严格先于任何新事务(旧 switched journal 后到会把替代它的
  // generation 误移隔离区)。REQ-100 #312:注入类型化 probe + commitReceipt —— switched-未提交的
  // 事务在恢复期用同一 probe 重验健康(而非 health-by-assumption),健康则从 journal 的 receipt 模板
  // 前滚落账,不健康/账本写失败则 fail-closed 全回滚(账本零漂移)。journal 目录不存在时为 no-op。
  // #347:恢复参数按 root 构造 —— startup 与写方 gate 三处共用;commitReceipt/commitUninstall
  // 全部写**传入的 root**(此前硬编码全局根,Codex 裁决点名)。REQ-136 的 project MCP
  // artifact seam 只删已验证 D 的 leaf+grant；global seam 保留 legacy/secret cleanup。
  // REQ-102 #358(review Blocker 1):恢复接线必须支持 file(agent)事务 —— 探针 = skill
  // generation + agent file 组合(未知 file item 由 agentFileProbe fail-closed 拒),receipt
  // 前滚经 recoveryReceiptInputs 过滤无 receipt 的副 item(与安装路径同一过滤;裸 map 会让
  // config 副 item 缺 kind/name 导致重放永久失败 → 回滚却留下已写 receipt 的双真源分叉)。
  const recoveryOpts = (root: string): RecoverOptions => ({
    // #705:probe 组合只此一份 —— extensionHealthProbeRouter(安装路径消费同一个)。file item
    // 按 key 路由到各自类型化探针(#358 agent / #359 plugin payload);两者对各自方案外的 key
    // 均 fail-closed —— 未知 file item 绝不静默放行。组合有第二份 = 恢复与安装的健康判据会漂移。
    probe: extensionHealthProbeRouter(root),
    // REQ-128 `#706`:前滚与主提交共用 `commitTransactionLedger` —— journal 里带着 package
    // mutation 的事务在恢复期也必须重建**同一份** V3 mutation,否则前滚会写出一本没有
    // graph/claims 的账本(而 child records 已 durable),owner 集合从此失据。
    commitReceipt: (recs) => {
      if (root !== codepuppyGlobalRoot()) assertProjectMcpTransactionRootIdentity(root)
      return commitTransactionLedger(root, recs)
    },
    // #336 r3(r2 Major 1):receipt durable 证伪 —— 恢复进入任何回滚分支前读账本判定。
    // valid + 同 txId = durable(**任一** item 在账即禁回滚,防半批分叉);absent/v1/异 txId =
    // 确证未落(允许回滚);corrupt/ledger-corrupt = 无法证伪 → 抛错(引擎 fail-closed 保留
    // 非终态,绝不在失据账本上回滚)。与 commitReceipt 同一 record→input 映射,同一真源。
    receiptCommitted: (recs) => {
      const inputs = recoveryReceiptInputs(recs)
      let anyDurable = false
      for (const input of inputs) {
        const lk = lookupForUninstall(root, input.kind, input.name)
        if (lk.status === "corrupt-match" || lk.status === "ledger-corrupt")
          throw new Error(`ledger state for ${input.kind}:${input.name} is corrupt — receipt durability unverifiable`)
        if (lk.status === "valid" && lk.record.transaction?.id === input.transaction?.id) anyDurable = true
      }
      return anyDurable
    },
    // REQ-100 #313:卸载恢复的账本删除(幂等去账;去账失败抛错 → 保持 uninstalling 供下次前滚)。
    // review #374 Major:非法/未知 key 必须抛错(journal 保持非终态待诊断),绝不静默假终态。
    commitUninstall: (key) => {
      if (root !== codepuppyGlobalRoot()) assertProjectMcpTransactionRootIdentity(root)
      const parsed = parseUninstallLedgerKey(key)
      if (!parsed) throw new Error(`unrecognized uninstall ledger key "${key}" — retained for diagnosis`)
      const rm = removeRecordV2(root, parsed.kind, parsed.name)
      if (!rm.ok) throw new Error(`recovery uninstall ledger removal failed: ${rm.reason}`)
    },
    // #346:config 卸载恢复的 artifact seam(恢复锁内 —— 只用 in-lock/strict 原语,绝不重取锁)。
    uninstallArtifacts: (key) => {
      if (!key.startsWith("mcp--")) throw new Error(`no artifact seam for uninstall key: ${key}`)
      const name = key.slice("mcp--".length)
      if (root !== codepuppyGlobalRoot()) {
        // A non-current environment root must not be guessed to be a project. Revalidate the
        // exact D/.codepuppy identity before choosing the project-only cleanup algebra.
        assertProjectMcpTransactionRootIdentity(root)
        const cfg = removeProjectMcpConfigInLock(root, name)
        if (!cfg.ok) throw new Error(cfg.reason)
        assertProjectMcpTransactionRootIdentity(root)
        const grants = removeInstallGrants(root, [key])
        if (!grants.ok) throw new Error(grants.reason)
        return
      }
      const cfg = removeMcpConfigInLock(name)
      if (!cfg.ok) throw new Error(cfg.reason)
      // r8 Major:恢复 seam 同款活体排除 —— 在册名读不出 = 吊销失败(journal 保持非终态前滚)。
      const live = listConfiguredMcpServerNamesStrict()
      if (!live.ok) throw new Error(`secret revocation blocked: ${live.reason}`)
      const liveNames = new Set(live.names)
      const sec = removeMcpServerSecretsStrict(userDataPath, name, (cand) => liveNames.has(cand))
      if (!sec.ok) throw new Error(sec.reason)
      // #359:与主卸载路径同语义 —— 授权账随 artifact 清,失败保持非终态前滚。
      const grants = removeInstallGrants(root, [key])
      if (!grants.ok) throw new Error(grants.reason)
    },
    // #712:崩溃在 populatePrepared 之后、提交之前 —— 受限密钥版本已在盘上而 live config 从未
    // 指向它。恢复把 journal 收敛成 aborted/rolled-back 时按 journal 里的类型化身份释放它,
    // 与安装路径同一份实现(合并引用视图复核:仍被引用/来源不可读/身份不可判一律不删)。
    // REQ-136 C3/C6:prepared identities name the process-global MCP secret store. Project plans
    // never produce them, and a D journal must never gain a global cleanup capability.
    ...(root === codepuppyGlobalRoot()
      ? { releasePrepared: (resources) => releaseOfficialConnectorResources(userDataPath, resources) }
      : {}),
    log: (event, detail) => getLogger().log(`[req100-tx-recovery] ${event} ${JSON.stringify(detail)}`),
  })
  assertCodePuppyEnvironmentIdentity()
  const txRecovery = recoverExtensionTransactions(codepuppyGlobalRoot(), recoveryOpts(codepuppyGlobalRoot()))
  // #347:写方事务准入 gate —— 每次写操作前恢复收敛 + 终态探测放行(进程内 per-root mutex
  // 把恢复→探测→操作链成一条所有权链;拒绝语义与 busy 一致,如实返回 reason)。
  const verifyRecoveryRoot = (root: string) => {
    const environment = getCodePuppyEnvironment()
    if (root === environment.mutableRoot) {
      assertCodePuppyEnvironmentIdentity()
      return
    }
    assertProjectMcpTransactionRootIdentity(root)
    assertProjectRecoveryJournalAlgebra(root, listTransactionJournals(root))
  }
  const recoveryGate = makeRecoveryGate(recoveryOpts, (m) => getLogger().log(m), verifyRecoveryRoot)
  // #390(review r1 Blocker):启动期全局生态导入必须过恢复 gate,不能只靠 ledgerReady barrier ——
  // 启动恢复失败/仍有非终态 journal 时 barrier 只 loud 记录后正常 resolve,若直接 installUncurated…
  // 就会在未收敛 journal 的 root 上创建新事务写同一本账。经 withRecoveredWrite 包装:恢复→终态探测→
  // 操作成一条 per-root 所有权链,拒则返回 GateRefusal({ok:false})不写盘。gate refusal 与安装失败
  // 对 ecosystem 调用方同形(both {ok:false;reason}),as-skipped 处置。
  const ecosystemGlobalSkillInstaller = (dir: string, origin: "imported-claude" | "imported-agents") =>
    recoveryGate.withRecoveredWrite(codepuppyGlobalRoot(), () => installUncuratedSkillImport(dir, plannerDeps(), { origin }))
  // REQ-099 #309:统一账本就绪 barrier —— recovery(结果不吞)→ 仅在恢复干净时跑 v1→v2 迁移。
  // recovery 不干净(锁被占/journal 未收敛)或迁移被拒:loud 记录但 barrier 正常结束,不阻断启动
  // (v2 消费面对结构有效的 v1-only 有 fallback;文件级损坏本就被 lookup fail-closed)。
  // 所有读写全局账本的 v2 IPC 与启动期 ecosystem 导入(index.ts)都 await 本 barrier。
  const ledgerReady: Promise<void> = txRecovery
    .then((r) => {
      if (!r.ok) {
        getLogger().log(`[req100-tx-recovery] not clean: ${r.reason} — skipping v1→v2 migration this launch`)
        return
      }
      if (r.reports.length) getLogger().log(`[req100-tx-recovery] converged ${r.reports.length} journal(s)`)
      // Codex review #357 major:ok:true ≠ 干净(aborted/rolled-back/待重试非终态也 ok)——
      // 账本本次启动动过手术或仍有在途 journal 就不迁,下次干净的启动再迁。
      if (!recoveryClean(r)) {
        getLogger().log(`[req099-migrate] recovery not clean (${r.reports.map((x) => `${x.txId}:${x.state}/${x.action}`).join(", ")}) — skipping migration this launch`)
        return
      }
      const env = getCodePuppyEnvironment()
      // recovery/probe 收敛后、migration 写盘紧前再次夹逼冻结全局根身份。
      const m = runVerifiedMutation(env.mutableRoot, verifyRecoveryRoot, () =>
        migrateV1Ledger(env.mutableRoot, env.environment),
      )
      if (!m.ok) {
        getLogger().log(`[req099-migrate] refused: ${m.reason}`)
        return
      }
      if (m.migrated || m.retained) getLogger().log(`[req099-migrate] adopted ${m.migrated}, retained ${m.retained} v1-only`)
      for (const w of m.warnings) getLogger().log(`[req099-migrate] ${w}`)
    })
    .catch((err) => getLogger().log(`[req100-tx-recovery] failed: ${String(err)} — skipping v1→v2 migration this launch`))
  // REQ-102(#194):packaged seed 启动期消费 = **纯读** —— 严格解码 + 平台门 + 摘要日志。
  // 不安装、不启用、零配置写入、零进程、零网络(可获得性 bundled 与激活态正交,parent AC1/AC3);
  // 浏览面 IPC(#316 ext-seed-browse)与安装编排(#317 installCatalog seed 意图)已落;Hub UI 归 REQ-103(#195)。
  try {
    const seedDir = path.join(resourcesRoot(), "extension-seed")
    if (fs.existsSync(seedDir)) {
      const seed = readPackagedSeed(seedDir)
      if (seed.ok)
        getLogger().log(
          `[req102-seed] bundled seed ${seed.seed.lock.catalogVersion}: ${seed.seed.assets.length} assets, ${seed.seed.lock.totalBytes}B (browse-only, not installed)`,
        )
      else getLogger().log(`[req102-seed] bundled seed REJECTED (fail closed): ${seed.error}`)
    }
  } catch (err) {
    getLogger().log(`[req102-seed] seed probe failed: ${String(err)}`)
  }
  // effective catalog 解析(remote/cache 验签 → bundled 快照兜底)—— 只读 inventory 面专用;
  // 激活面用 plannerDeps 内带 #314/#315 security browse-only 语义的 effectiveCatalog(浏览允许
  // bundled 兜底,激活不允许 —— 两面职责不同,不合流)。#302:channel 必填。
  const resolveEffectiveCatalog = async (): Promise<{
    entries: Catalog["entries"]
    channel: "remote" | "cache" | "bundled"
    version: string
    packages?: CatalogPackageViewV1[]
  }> => {
    const rc = await refreshRemoteCatalog(userDataPath, registryChannel)
    if (rc.source !== "none") {
      const cat = rc.catalog as Catalog
      // REQ-234 `#1531`(审计 R1 Major 2):同一次刷新里 main 评估过的签名包视图,三档视图据此把包列给 agent。
      return { entries: cat.entries ?? [], channel: rc.source, version: String(cat.version ?? rc.version), ...(rc.packageViews ? { packages: rc.packageViews } : {}) }
    }
    const bundled = bundledCatalogJson as unknown as BundledCatalogSnapshotV1
    return { entries: bundled.entries, channel: "bundled" as const, version: bundled.version }
  }
  /**
   * `#698`:整包卸载 / update 离场 child 的实物删除接缝。
   *
   * 与 `plannerDeps().installers` 用的是**同一批实现** —— 「在 Bundle 里装的」和「单装的」删的
   * 必须是同一堆东西,两套实现的偏差只会在卸载之后现身。唯一的差别是 MCP 配置那一条:整包卸载
   * 不在引擎的 bundle 锁内跑(agent/MCP 的配置写自己要取那把非重入的锁),所以这里用
   * `withConfigWriteLock(removeMcpConfigInLock)` —— 零账本副作用的那个原语,外面自己包一把锁。
   */
  const packageArtifactInstallers = (): PackageArtifactInstallersV1 => ({
    removeFsInstall,
    removeMcpConfig: (name) => withConfigWriteLock(() => removeMcpConfigInLock(name)),
    // `#840`:command 叶删除。`removeCommandEntry` 内部经 `writeKey` 自取 config 写锁 ——
    // 本 installers 只在锁外路径(整包卸载 / skipConfig 的 update 清理,后者不触 config)被调。
    removeCommandConfig: (name) => removeCommandEntry(name),
    removeMcpSecretsStrict: (name) => {
      if (isOfficialConnector(name)) {
        try {
          removeOfficialConnector(codepuppyGlobalRoot(), name)
          return { ok: true as const }
        } catch {
          return { ok: false as const, reason: "official connector cleanup failed; retry removal" }
        }
      }
      const live = listConfiguredMcpServerNamesStrict()
      if (!live.ok) return { ok: false as const, reason: `secret revocation blocked: ${live.reason}` }
      const names = new Set(live.names)
      return removeMcpServerSecretsStrict(userDataPath, name, (cand) => names.has(cand))
    },
    releaseCodePuppyConnectionBindings: (componentId) =>
      releaseCodePuppyConnectionBindingsV1({ userDataPath, extensionRoot: codepuppyGlobalRoot() }, componentId, new Date().toISOString()),
    removeInstallGrants,
    // `#809`:managed plugin 的 `plugin[]` 摘除。与 `plannerDeps().installers.removePluginPath`
    // 是**同一个函数**——单装卸载与整包卸载摘的是同一个东西。
    removePluginPath,
  })
  /**
   * `#698`(review R2):**update** 的离场 child 清理 —— 只清内容文件 / generation store / 授权账。
   * 它们的 config 键由事务自己的 config item 删掉(在引擎的锁与 before-image 回滚里),所以这条
   * 路径按构造不碰配置,**不可能**重入 `withConfigWriteLock`(R2 Blocker 1 正是那次重入)。
   */
  const packageChildFileCleanup = (children: Array<{ kind: string; name: string }>): Promise<PackageArtifactRemovalV1> =>
    removePackageChildArtifactsV1(codepuppyGlobalRoot(), children, { ...packageArtifactInstallers(), removeFsInstall: removeFsInstallFilesOnly }, {
      skipConfig: true,
    })

  const plannerDeps = (): PlannerDeps => {
    // 每次调用解析一次 effective catalog(bundle 会对逐子条目调 resolveEntry —— 不重复打网络)。
    // `#817`:raw 随行保留 —— 签名 package child 启停要从**同一份**已验 catalog 的 `packages[]`
    // 解析。`ac#1136` 勘破更新前提:随包快照自 2026-08-25.2 起**携带** raw package envelope ——
    // 失败是 availability 类(security 类在下方 resolvePackage 里先行拒绝,不触 bundled)、又无
    // LKG 时,resolvePackage 从 bundled 解析到 **found**,不再是 missing。收编理由:与 entries 的
    // bundled 兜底同一信任根(随 app 签名分发),且 enable 侧还要 envelopeDigest / payloadDigest
    // 与准入期 V3 图逐项相等(ext-install-planner.verifyPackageCandidate)—— bundled 永远启不动
    // 一份不是逐字节同一 envelope 的安装。行为钉在 ext-set-state-tx.test.ts 的 `#1136` describe。
    let effective: Promise<{ entries: Catalog["entries"]; raw: unknown; channel: "remote" | "cache" | "bundled"; version: string }> | null = null
    const effectiveCatalog = () =>
      (effective ??= (async () => {
        const rc = await refreshRemoteCatalog(userDataPath, registryChannel)
        if (rc.source !== "none") {
          const cat = rc.catalog as Catalog
          return { entries: cat.entries ?? [], raw: rc.catalog as unknown, channel: rc.source, version: String(cat.version ?? rc.version) }
        }
        // #314/#315:security 类失败落到 bundled 只用于**浏览**;激活解析拒绝(review B2)。
        if (rc.reasonClass === "security") {
          securityBlocked = true
          console.error(`[ext-ipc] catalog SECURITY failure (${rc.error}) — bundled catalog is browse-only; activation resolution REFUSED`)
        }
        const bundled = bundledCatalogJson as unknown as BundledCatalogSnapshotV1
        return { entries: bundled.entries, raw: bundledCatalogJson as unknown, channel: "bundled" as const, version: bundled.version }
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
      environment: () => getCodePuppyEnvironment().environment,
      platform: () => process.platform,
      globalRoot: codepuppyGlobalRoot,
      installers: {
        // #378:MCP 策略闸口(REQ-135 退役拒绝 + REQ-133 Code Puppy Office 路径收敛,
        // 引擎 config action 落盘)
        // + 版本化密钥原语(裁决 Q1:只增不覆盖;引用纯推导与落盘同参)。
        applyMcpWritePolicy,
        mcpSecretRefFor: (name, verId, varName) => mcpSecretVersionedRef(userDataPath, name, verId, varName),
        claimMcpSecretVersionDir: (name, verId) => claimMcpSecretVersionDir(userDataPath, name, verId),
        writeMcpSecretVersioned: (name, verId, varName, value) => writeMcpSecretVersioned(userDataPath, name, verId, varName, value),
        removeMcpSecretVersionDir: (name, verId) => removeMcpSecretVersionDir(userDataPath, name, verId),
        gcMcpSecrets: (name) => gcMcpSecretsAgainstConfig(userDataPath, name),
        legacyMcpRefPaths: (name) => collectLegacyMcpRefPathsStrict(name),
        // #346:journaled MCP 卸载的两个 in-lock/strict 原语(引擎事务锁内调用)。
        removeMcpConfigInLock,
        removeProjectMcpConfigInLock,
        removeMcpSecretsStrict: (name) => {
          if (isOfficialConnector(name)) {
            try {
              removeOfficialConnector(codepuppyGlobalRoot(), name)
              return { ok: true as const }
            } catch {
              return { ok: false as const, reason: "official connector cleanup failed; retry removal" }
            }
          }
          // r8 Major:兄弟备份删除的活体排除种子 —— 在册名集合读不出 = 吊销失败(可观察),
          // 绝不冒险把可能是另一在册 server 的目录当备份删。
          const live = listConfiguredMcpServerNamesStrict()
          if (!live.ok) return { ok: false as const, reason: `secret revocation blocked: ${live.reason}` }
          const names = new Set(live.names)
          return removeMcpServerSecretsStrict(userDataPath, name, (cand) => names.has(cand))
        },
        // #704:卸载只释放 Code Puppy Connection 绑定,不 disconnect —— store 在 userData 下,
        // 与事务根互斥(独立性由 store 自己的守卫强制,不靠这里记得)。
        releaseCodePuppyConnectionBindings: (componentId) =>
          releaseCodePuppyConnectionBindingsV1(
            { userDataPath, extensionRoot: codepuppyGlobalRoot() },
            componentId,
            new Date().toISOString(),
          ),
        // #354:写前 strict 前像读(产品早拒 + 锁内 precondition 重验)。
        readMcpLeafStrict,
        // #378(裁决 Q5):npm plugin 跨源(主 + legacy XDG)同 base 严格检查。
        findPluginBaseConflictStrict,
        readPluginArrayStrict,
        // #378 r6/r7:全部 legacy 配置源 plugin[] strict 读(同名路径冲突/旧目录 GC 覆盖合并视图)。
        readLegacyPluginArrayStrict,
        // #378 r7:引擎配置真源路径(escape-hatch 路由门)。
        mcpConfigTruthPath,
        stageVendoredPluginVersioned,
        agentPresent: (name, target) => agentInstallPresent(name, target),
        removePlugin,
        // #378:vendored plugin 载荷采集(CAS 摄取源;flat 写入器 installVendoredPlugin 已删)。
        collectVendoredPluginPayload,
        removePluginPath,
        installBuiltinSkill,
        installRemoteSkill,
        removeFsInstall,
        // #361:builtin agent 原始载荷收集(随包 md → CAS 摄取 → 事务安装;不再有 flat 写通道)。
        collectBuiltinAgentPayload,
        downloadRemoteAsset,
        // REQ-100 #310:builtin skill 载荷收集(随包目录 → generation 事务 populate;不落 flat 目录)。
        collectBuiltinSkillPayload: (builtinAssetKey: string, name: string) => {
          if (!isExtensionName(name)) return { ok: false as const, reason: "invalid skill name" }
          if (!/^[a-zA-Z0-9][a-zA-Z0-9._/-]{0,127}$/.test(builtinAssetKey)) return { ok: false as const, reason: "invalid asset key" }
          const srcDir = path.join(resourcesRoot(), builtinAssetKey)
          if (!fs.existsSync(path.join(srcDir, "SKILL.md"))) return { ok: false as const, reason: "技能内容未随此版本打包" }
          return collectSkillPayloadFromDir(srcDir)
        },
      },
      // REQ-098 #303:共享 CAS 基根 = main 冻结环境快照(renderer 无路径通道);skill 内容一律
      // 先提升进验证 CAS 再由事务物化。
      casBaseRoot: () => getCodePuppyEnvironment().casBaseRoot,
      // REQ-102 #317:seed 安装通道 —— seedDir/回表 catalog 全部 main-owned。回表只用随包
      // bundled catalog 快照(绝不 effective remote/cache:远端更新会让 seed 字节配错安装语义)。
      seed: {
        seedDir: () => {
          const dir = path.join(resourcesRoot(), "extension-seed")
          return fs.existsSync(dir) ? dir : null
        },
        resolveBundledEntry: (catalogId) => {
          const bundled = bundledCatalogJson as unknown as BundledCatalogSnapshotV1
          const entry = (bundled.entries ?? []).find((e) => e.id === catalogId)
          return entry ? { entry, channel: "bundled" as const, catalogVersion: String(bundled.version) } : null
        },
      },
    }
  }
  const catalogPackageFacts = async (id: string, version?: string) => {
    const loaded = await packageAdmissionDeps.loadVerifiedCatalog()
    if (loaded.source === "none") return
    const decoded = validateCatalogPackageShape(loaded.catalog)
    if (!decoded.ok) return
    const selected = decoded.packages.find((item) => item.prelude.packageId === id && (version === undefined || item.prelude.version === version))
    if (!selected) return
    let accepted: PackageAcceptedFactsV1 | undefined
    await evaluatePackageForHost(selected.envelope, { ...packageAdmissionDeps.installability, accepted: (facts) => { accepted = facts } })
    return accepted
  }
  const pluginSources = createPluginSources({
    locateCommand: locateCommandSource,
    locatedFiles,
    installed: () => {
      const state = readPackageLedgerStateV1(codepuppyGlobalRoot(), { sideEffectFree: true })
      if (!state.ok) return []
      return [
        ...state.packageGraphs.map(graph => ({ packageId: graph.packageId, ...installedPackageIdentity(graph), enabled: state.records.find(record => record.kind === graph.root.kind && record.name === graph.root.name)?.desiredState === "enabled" })),
        ...state.records.map(record => ({ packageId: record.id, name: record.name, enabled: record.desiredState === "enabled" })),
      ]
    },
    catalog: async () => {
      const catalog = await resolveEffectiveCatalog()
      return [...catalog.entries.map((entry) => ({ id: entry.id, source: "catalog" as const, name: entry.name, displayName: entry.displayName, description: entry.description, kind: entry.type === "mcp" ? "mcp" as const : "plugin" as const, upstream: { version: entry.version } })), ...(catalog.packages ?? []).map((entry) => ({ id: entry.catalogId, source: "catalog" as const, name: entry.presentation.displayName, displayName: entry.presentation.displayName, description: entry.presentation.description, kind: "plugin" as const, upstream: { version: entry.presentation.version } }))]
    },
    catalogPackage: (id, version) => catalogPackageFacts(id, version),
  })
  const packageUpdates = createPackageUpdateChecker({
    installed: () => {
      const state = readPackageLedgerStateV1(codepuppyGlobalRoot(), { sideEffectFree: true })
      return state.ok ? state.packageGraphs.map(graph => ({
        graph: !graph.source && state.records.find(record => record.kind === graph.root.kind && record.name === graph.root.name)?.origin === "catalog" ? { ...graph, source: { kind: "catalog" as const } } : graph,
        version: packageVersionFromRecordsV1(graph, state.records),
      })) : []
    },
    sources: pluginSources,
    catalogVersion: async id => {
      const facts = await catalogPackageFacts(id)
      if (facts) return facts.envelope.prelude.version
      const catalog = await resolveEffectiveCatalog()
      const entry = catalog.entries.find(entry => entry.id === id)
      return entry ? entry.version || catalog.version : undefined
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
  /** The commit a fresh `git clone` checked out, read from its own metadata (a loose ref, or packed-refs after a clone). */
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
  /** The reason a source could not be read, as the source reported it (one short line), or the fallback when it gave none. */
  const sourceFailureDetail = (error: unknown, fallback: string, paths: readonly string[] = []) => {
    const detail = error instanceof Error ? error.message
      .replace(/Cloning into '[^']*'\.{0,3}\s*/gi, "")
      .replace(/:\/\/[^\s/@]+@/g, "://[redacted]@")
      .replace(/[^\s"'<>]*codepuppy-import-git-[^\s"'<>]*/g, "[redacted]") : ""
    const line = sanitizeTransportError(detail, [...paths, tmpdir()]).split("\n")[0]!.replace(/\s+/g, " ").trim().slice(0, 200)
    return line || fallback
  }
  // Preparation never holds the recovery mutex, writes package state or exposes the picked path.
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
        if (!cloned.ok) return { ok: false, detail: sourceFailureDetail(new Error(cloned.reason), "The Git source could not be read as a plugin package or marketplace") }
        try {
          const folder = await pluginSources.captureFolder(cloned.srcDir)
          // The clone directory is temporary: the package's provenance is the address and the commit it resolved to.
          const commit = readClonedCommit(cloned.srcDir)
          if (!commit) return { ok: false, detail: "The Git source could not be read as a plugin package or marketplace" }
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
      return { ok: false, detail: sourceFailureDetail(error, "The Git source could not be read as a plugin package or marketplace") }
    }
  }
  ipcMain.handle(LOCAL_PACKAGE_READ_CHANNELS.preparePluginSource, (_event: IpcMainInvokeEvent, input: unknown) => preparePluginSource(input))
  const activatePackageMcp = (packageId: string) => convergeManagedMcp(managedMcpNamesOf(codepuppyGlobalRoot(), packageId))
  const reloadPackageSkills = (packageId: string) => reloads.request({ scope: "global", items: packageReloadItems(packageId), reason: `installed package content ${packageId}`, connectorChange: packageNeedsStartupRefresh(packageId) })
  const removeDepartingPackageComponents = async (children: Array<{ kind: string; name: string }>) => {
    const removed = await packageChildFileCleanup(children)
    if (!removed.ok) getLogger().warn("Package departing content cleanup is pending")
    await convergeManagedMcp(children.filter((child) => child.kind === "mcp").map((child) => child.name)).catch(() => undefined)
  }
  // The installer schedules the existing state writer/runtime after its content result has returned.
  const sourceInstaller = createSourceInstaller({
    globalRoot: codepuppyGlobalRoot, casBaseRoot: () => getCodePuppyEnvironment().casBaseRoot, environment: () => getCodePuppyEnvironment().environment, userDataPath, sources: pluginSources,
    advisoryGate: (input) => plannerDeps().advisoryGate(input), resolvePackage: (id, version) => plannerDeps().resolvePackage(id, version), resolveEntry: (id) => plannerDeps().resolveEntry(id),
    activateMcp: activatePackageMcp, reloadSkills: reloadPackageSkills, removeDeparting: removeDepartingPackageComponents,
    catalogInstall: (catalogId, request) => installCatalogFromSource(catalogId, request, {
      planner: plannerDeps(), admission: packageAdmissionDeps, activateMcp: async () => [],
      reloadSkills: () => {}, removeDeparting: removeDepartingPackageComponents,
    }),
  })
  const resolvePackageDeclarationsV1 = createPackageDeclarationResolver({ root: codepuppyGlobalRoot, catalog: () => verifiedDeclarationCatalog })

  // #347 root 解析:global 写方恒全局根;uninstall/set-state 由严格 intent 解码定根(project
  // identity fail-closed,与 planner 同口径);解析失败原样返回、零副作用、不进 gate。
  const globalWriteRoot = (..._args: unknown[]) => ({ ok: true as const, root: codepuppyGlobalRoot() })
  const projectRootOf = (projectDir: string): { ok: true; root: string } | { ok: false; reason: string } => {
    const resolved = resolveProjectEntry(projectDir)
    return resolved.ok ? { ok: true, root: resolved.root } : resolved
  }
  const uninstallIntentRoot = (rawIntent: unknown): { ok: true; root: string } | { ok: false; reason: string } => {
    const d = decodeUninstallIntent(rawIntent)
    if (!d.ok) return d
    return d.intent.scope === "project" ? projectRootOf(d.intent.projectDir) : globalWriteRoot()
  }
  const setStateIntentRoot = (rawIntent: unknown): { ok: true; root: string } | { ok: false; reason: string } => {
    const d = decodeSetStateIntent(rawIntent)
    if (!d.ok) return d
    return d.intent.scope === "project" ? projectRootOf(d.intent.projectDir) : globalWriteRoot()
  }

  // REQ-100 #313:generation 历史读 + 两版离线回滚(key-based,同卸载信任边界;先等崩溃恢复收敛)。
  ipcMain.handle("ext-list-generations", async (_event: IpcMainInvokeEvent, intent: unknown) => {
    await ledgerReady
    return listGenerationsByKey(intent, { globalRoot: codepuppyGlobalRoot })
  })
  // #397:SBOM / 来源溯源 blob 按需拉取(合同 §7.3 采信前置全在 main;renderer 只给
  // (catalogId, kind),entry/BlobRef/URL 全由 main 从已验 catalog 派生 —— 只读通道,零写面。
  // 失败不影响货架/启用判定(摘要已内联),详情面如实报错 + 重试即重拉。
  ipcMain.handle("ext-curation-blob", async (_event: IpcMainInvokeEvent, catalogId: unknown, kind: unknown) =>
    fetchCurationBlob({ resolveEntry: plannerDeps().resolveEntry }, catalogId, kind),
  )
  // #397 PR-B:浏览/推荐面的公示阻断事实(main 派生已验公示 LKG + 随包基线;只读)——
  // 货架排除消费此面,renderer 不得用静态表自判(Codex 裁决必改④)。
  ipcMain.handle("ext-advisory-active", () => listAdvisoryBlockedFacts(userDataPath))
  // ── #408:session-grant 三通道(labs 条目的会话级启用;Codex 方案裁决 2026-07-18)──────────
  // grant = main 内存登记(sidecar 代际栅栏,ext-session-grants.ts;生命周期接线在 index.ts),
  // **零持久面**:不写账本、不写 codepuppy.jsonc、不进注入 env —— #397「注入面对 session-grant 恒
  // disabled」不变量原样。生效 = renderer 在 ok 后对**同 directory** 调引擎 /mcp/:name/connect
  // (原生热连);引擎 global.disposed 后 renderer 经本通道 re-assert(重校验失败 = 旧 grant 已
  // 就地撤下,开关回落)。校验复用 plannerDeps(resolveEntry 已验 catalog + 每操作冻结 advisory
  // 视图),权威序同 enable 闸:kind 面 → advisory → 身份四元组 → curation → 复审过期确认。
  // 刻意不进 GATED_WRITE_CHANNELS(非账本写通道),但读账本故过 ledgerReady(恢复收敛先行)。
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
  // #347(Codex 裁决 d)+ #395:set-state 过 gate;锁由 planner 内部管理(自持 Bundle 锁)——
  // mcp/agent/plugin 在锁内做**持久化 config 投影普通原子写 + 账本翻转**(非事务;disable config 先、
  // enable 账本先,失败回滚,见 setInstallStateByKey),skill 纯账本翻转(投影经引擎注入门)。
  // 此处不得预持锁(会与 planner 内锁互斥死锁)。
  // #397:enable 方向的 curation 闸需要 resolveEntry(已验 effective catalog)—— 直接用
  // plannerDeps(自带 #314/#315 security browse-only 语义与懒冻结 advisory 视图)。
  // I-11:官方 / 第一方连接器同样只做持久写;运行时由写闸外的 convergeManagedMcp 收敛,不重载、不换代。
  const setInstallStateBody = (intent: unknown) => setInstallStateByKey(intent, plannerDeps())
  // ADR-030(#372):收回路径的残留检测(只读)与显式清理(journal 在场 fail-closed;
  // generation-aware —— 删受控 ext-store + 对应账本,绝不落 flat 删除)。
  ipcMain.handle("ext-project-residuals-check", async (_event: IpcMainInvokeEvent, projectDir: unknown) => {
    const resolved = resolveProjectEntry(projectDir)
    if (!resolved.ok) return resolved
    await ledgerReady
    const checked = withProjectIpcEntryIdentity(resolved, homeDir, (current) =>
      detectProjectCatalogResiduals(current.projectDir),
    )
    return checked.ok ? checked.value : checked
  })
  // ── #375:journal 管理面(诊断只读 + 显式 retire)。**刻意不进 GATED_WRITE_CHANNELS**
  // (恢复 gate 拒非终态 journal 是其本职,与 retire 对象语义相反;不写 ledger/config/store),
  // 经 JOURNAL_ADMIN_CHANNELS 独立注册表 + 构造器接入;互斥 = retire 自持 root Bundle 锁。
  const journalGlobalRoots = (): JournalRootRef[] => {
    assertCodePuppyEnvironmentIdentity()
    const base = getCodePuppyEnvironment().casBaseRoot
    return [
      { identity: "dev", root: environmentMutableRoot("dev", base) },
      { identity: "prod", root: environmentMutableRoot("prod", base) },
      { identity: "beta", root: environmentMutableRoot("beta", base) },
    ]
  }
  const journalAdmin = buildJournalAdminChannels({
    globalRoots: journalGlobalRoots,
    projectRoot: (projectDir) => projectRootOf(projectDir),
    list: (roots) => listRetainedJournals(roots),
    retire: (ref, req) =>
      retireTransactionJournal(ref, req, {
        // 裁决 Q1:锁内最后收敛必须用 InHeldLock 核心(文件锁非重入,公共入口必然 busy-skip)。
        recoverInHeldLock: (root, onProgress) => {
          if (ref.identity.startsWith("project:")) {
            try {
              assertProjectRecoveryJournalAlgebra(root, listTransactionJournals(root))
            } catch {
              return Promise.resolve({
                ok: false,
                reason: "project recovery journal is outside the admitted transaction algebra",
                reports: [],
              })
            }
          }
          return recoverExtensionTransactionsInHeldLock(root, { ...recoveryOpts(root), onProgress })
        },
      }),
  })
  ipcMain.handle(JOURNAL_ADMIN_CHANNELS.retainedList, async (_event: IpcMainInvokeEvent, intent: unknown) => {
    await ledgerReady // 诊断读也等启动收敛(避免把启动期正在收敛的 journal 误报为保留态)
    return journalAdmin.retainedList(intent)
  })
  ipcMain.handle(JOURNAL_ADMIN_CHANNELS.retire, async (_event: IpcMainInvokeEvent, intent: unknown) => {
    await ledgerReady
    return journalAdmin.retire(intent)
  })
  // ── #347(review #376 B1/M3):**全部生产写通道**经写通道表(ext-write-channels.ts 唯一真源)
  // 统一构造:恢复准入 gate + 按操作 root 解析;此处只做 ledgerReady barrier + ipc 注册。
  // 新写通道必须先进表登记,不得直接 ipcMain.handle。
  // #390:target 是否 project scope —— global 未策展导入走事务,project 维持 sanctioned flat 路径。
  const gatedWrite = buildGatedWriteChannels({
    gate: recoveryGate,
    roots: {
      global: globalWriteRoot,
      catalogIntent: (intent) => resolveCatalogInstallWriteRoot(intent, plannerDeps()),
      uninstallIntent: uninstallIntentRoot,
      setStateIntent: setStateIntentRoot,
      projectDir: (projectDir: unknown) => resolveProjectEntry(projectDir),
    },
    bodies: {
      installFromSource: (request) => sourceInstaller(request as InstallRequestV1),
      installPackage: async (packageId) => {
        if (typeof packageId !== "string") return { ok: false, reason: "invalid package identity" }
        const result = await sourceInstaller({ requestId: "hub_" + randomUUID(), source: { kind: "catalog", catalogId: packageId }, effect: { kind: "all-projects" }, via: "hub" })
        return result.ok ? result : { ok: false, reason: result.detail }
      },
      setNativeSourceState: (intent) => nativeSources.setState(intent),
      setPackageState: async (intent) => {
        const result = await setPackageStateV1(intent, plannerDeps())
        if (!result.ok) return result
        const packageId = (intent as { packageId: string }).packageId
        sourceInstaller.cancelActivation(packageId)
        const state = readPackageLedgerStateV1(codepuppyGlobalRoot(), { sideEffectFree: true })
        const graph = state.ok && state.packageGraphs.find((entry) => entry.packageId === packageId)
        return graph && [graph.root, ...graph.children].some((node) => node.kind !== "mcp") ? { ...result, ...reloads.request({ scope: "global", items: packageReloadItems(packageId), reason: `set package state ${packageId}`, force: true, connectorChange: packageNeedsStartupRefresh(packageId) }) } : result
      },
      savePackageSecrets: async (intent) => {
        const result = await savePackageSecretsV1(intent, packageAdmissionDeps)
        if (!result.ok) return result
        const packageId = (intent as { packageId: string }).packageId
        notifyHubViewChanged()
        return result
      },
      installCatalog: async (intent) => {
        const official = !!intent && typeof intent === "object" && "catalogId" in intent &&
          (intent.catalogId === "package:github-official" || intent.catalogId === "package:dbhub-readonly") && "authorization" in intent
        if (official && !officialRuntime) return { ok: false, reason: "official connector runtime unavailable" }
        if (official) await officialRuntime!.stop()
        let restarted = false
        try {
          const result = await runCatalogInstallWithPackagePreflight(intent, {
            loadVerifiedCatalog: async () => {
              const loaded = await refreshRemoteCatalog(userDataPath, registryChannel)
              return loaded.source === "none"
                ? { source: "none", error: loaded.error }
                : { source: loaded.source, catalog: loaded.catalog }
            },
            installLegacy: (legacyIntent) => installCatalog(legacyIntent, plannerDeps()),
            installPackage: admitPackage,
          })
          if (official) {
            restarted = true
            if (!(await officialRuntime!.refresh()))
              return { ok: false, reason: "official-connector-needs-reentry: runtime refresh failed" }
          }
          if (!result.ok) return result
          // REQ-234 `#1529`:提交成功 ⇒ 请 ext 调度器重载(等同一引擎实例上所有会话空闲),**不再**在这里
          // dispose + 读一次 status。连接 / 加载是否成功由 hub-view 按目录即时核验,经 `ext-hub-view` 呈现;
          // 这里的返回值因此不再带连接快照(那是一次在当前回答里等重载的结果,约束 5 不允许)。
          requestReloadAfterInstall(intent, result)
          // `activateMcp` 是 main 内部指令(package 图里落了 enabled 的 MCP 组件),不是 renderer 事实:剥掉再过线。
          if ("activateMcp" in result) {
            const { activateMcp: _activateMcp, ...wire } = result
            return wire
          }
          return result
        } finally {
          if (official && !restarted) await officialRuntime!.refresh()
        }
      },
      uninstallV2: (intent) => uninstallByKey(intent, plannerDeps()),
      // `#698`:整包卸载。renderer 只运输 packageId —— 删什么、能不能删,全部由 main 从自己的
      // 账本图重算(与 `uninstallV2` 同一信任边界)。
      uninstallPackage: async (packageId) => {
        const official = packageId === "package:github-official" || packageId === "package:dbhub-readonly"
        if (official && !officialRuntime) return { ok: false, reason: "official connector runtime unavailable" }
        if (official) await officialRuntime!.stop()
        try {
          const state = readPackageLedgerStateV1(codepuppyGlobalRoot(), { sideEffectFree: true })
          const graph = state.ok && state.packageGraphs.find((entry) => entry.packageId === packageId)
          // `#1724`:远程连接器的记录被注入进引擎的启动配置,进程内重载会按它把连接器拉回 —— 只有换一代引擎才会放下。
          const launchConfigured = !official && !!graph && [graph.root, ...graph.children].some((node) => {
            if (node.kind !== "mcp") return false
            const found = findMcpServerRecord(node.name)
            return !found.ok || found.record !== undefined
          })
          const reloadItems = graph ? packageReloadItems(graph.packageId) : []
          const result = await uninstallPackageV1(packageId, { globalRoot: codepuppyGlobalRoot, installers: packageArtifactInstallers() })
          if (result.ok && graph) await convergeManagedMcp([graph.root, ...graph.children].filter((node) => node.kind === "mcp").map((node) => node.name)).catch(() => undefined)
          if (result.ok && launchConfigured)
            reloads.request({ scope: "global", items: reloadItems, reason: `uninstalled package ${String(packageId)}`, connectorChange: true })
          return result
        } finally {
          if (official && !(await officialRuntime!.refresh()))
            return { ok: false, reason: "official-connector-needs-reentry: runtime refresh failed" }
        }
      },
      rollback: async (intent, genId) => rollbackGenerationByKey(intent, genId, { globalRoot: codepuppyGlobalRoot, advisoryGate: makeAdvisoryGate(userDataPath) }),
      setInstallState: setInstallStateBody,
      // #347:清理前先经 gate 对项目根做显式恢复收敛(ADR-030「先显式恢复再清理」);clean 自身
      // 的 openJournals fail-closed 仍在(纵深)。
      projectResidualsClean: (projectDir) => cleanProjectCatalogResiduals(projectDir, plannerDeps()),
      removeMcpLegacy: removeMcpLegacyBody,
      persistMcp: async (name, server, secretVars) => {
        const result = await persistMcpBody(name as string, server as Record<string, unknown>, secretVars as string[] | undefined)
        if (result.ok) reloads.request({
          scope: "global", items: [{ id: findReceipt(codepuppyGlobalRoot(), "mcp", name as string)!.id, scope: "global" }],
          reason: `installed mcp ${name}`, connectorChange: true,
        })
        return result
      },
      importAgentConfirm: importAgentConfirmBody,
      // REQ-234 `#1529`:renderer 的重载入口(原 22 处 `refreshEngine()` / `refreshProjectEngine`、信任门、
      // 「现在重载」)。只记一笔并转给 ext 调度器,立即返回 generation —— 不在这里等重载。
      reloadRequest: async (input) => {
        const raw = (input && typeof input === "object" ? input : {}) as Record<string, unknown>
        for (const key of Object.keys(raw))
          if (key !== "scope" && key !== "items" && key !== "reason" && key !== "force")
            return { ok: false, reason: `reload request: unknown key "${key}"` }
        const scope = parseReloadScope(raw.scope)
        if (!scope) return { ok: false, reason: "reload request: scope must be \"global\" or { directory }" }
        const items: ReloadItem[] = []
        if (raw.items !== undefined) {
          if (!Array.isArray(raw.items) || raw.items.length > 256) return { ok: false, reason: "reload request: items must be an array" }
          for (const item of raw.items) {
            const it = (item && typeof item === "object" ? item : {}) as Record<string, unknown>
            if (typeof it.id !== "string" || !it.id || it.id.length > 256 || (it.scope !== "global" && it.scope !== "project"))
              return { ok: false, reason: "reload request: item must be { id, scope }" }
            items.push({ id: it.id, scope: it.scope })
          }
        }
        if (typeof raw.reason !== "string" || !raw.reason || raw.reason.length > 200)
          return { ok: false, reason: "reload request: reason required" }
        if (raw.force !== undefined && typeof raw.force !== "boolean") return { ok: false, reason: "reload request: force must be a boolean" }
        return { ok: true, ...reloads.request({ scope, items, reason: raw.reason, force: raw.force === true }) }
      },
    },
  })
  const barrier = <A extends unknown[], R>(fn: (...a: A) => Promise<R>) =>
    async (_event: IpcMainInvokeEvent, ...a: A): Promise<R> => {
      await ledgerReady // #309:账本写方等 recovery+迁移收敛
      return fn(...a)
    }
  ipcMain.handle(GATED_WRITE_CHANNELS.installCatalog, barrier(gatedWrite.installCatalog))
  ipcMain.handle(GATED_WRITE_CHANNELS.uninstallV2, barrier(async (intent: unknown) => {
    const result = await gatedWrite.uninstallV2(intent)
    const decoded = decodeUninstallIntent(intent)
    if (decoded.ok && decoded.intent.scope === "global" && decoded.intent.type === "mcp") await convergeManagedMcp([decoded.intent.name])
    return result
  }))
  ipcMain.handle(GATED_WRITE_CHANNELS.uninstallPackage, barrier(gatedWrite.uninstallPackage))
  // A folder request keeps its captured candidate across retries. Only the picker/capture runs outside
  // the gate; the ordinary candidate install still passes through the same ledger barrier/write entry.
  const folderSelections = new Map<string, Promise<PreparePluginSourceResultV1>>()
  const installFromSource = async (request: InstallRequestV1) => {
    await ledgerReady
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
    return isInstallOutcomeV1(result) && !result.ok ? { ok: false, reason: result.detail } : result
  })
  // I-11(design v9 §5「MCP 组件开关」第 3 步):凡可能发布过允许集的写,结束后(成功或失败)为涉及的名字请求一次收敛。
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
      // v9-9:换掉本代启动时已在内联层里的远程定义(凭据引用带版本)⇒ 换代;本代中途新装的只收敛。
      if (result && typeof result === "object" && "ok" in result && result.ok && names.some((name) => generationMcpServerNames().has(name)))
        reloads.request({ scope: "global", items: packageReloadItems(packageId), reason: `saved package credentials ${packageId}`, connectorChange: true })
      return result
    } finally {
      // secrets 设计 v3.6 §4.3.2 (c):保存返回时新令牌已登记(这一代 sidecar 回执了含它的整表),不论连接器启用、停用
      await credentialsPublished()
    }
  }))
  ipcMain.handle(GATED_WRITE_CHANNELS.rollback, barrier(gatedWrite.rollback))
  ipcMain.handle(GATED_WRITE_CHANNELS.setInstallState, barrier(async (intent: unknown) => {
    const result = await gatedWrite.setInstallState(intent)
    const decoded = decodeSetStateIntent(intent)
    if (decoded.ok && decoded.intent.scope === "global" && decoded.intent.type === "mcp") await convergeManagedMcp([decoded.intent.name])
    return result
  }))
  ipcMain.handle(GATED_WRITE_CHANNELS.projectResidualsClean, barrier(gatedWrite.projectResidualsClean))
  ipcMain.handle(GATED_WRITE_CHANNELS.removeMcpLegacy, barrier(gatedWrite.removeMcpLegacy))
  ipcMain.handle(GATED_WRITE_CHANNELS.persistMcp, barrier(gatedWrite.persistMcp))
  ipcMain.handle(GATED_WRITE_CHANNELS.importAgentConfirm, barrier(gatedWrite.importAgentConfirm))
  ipcMain.handle(GATED_WRITE_CHANNELS.reloadRequest, barrier(gatedWrite.reloadRequest))
  // Governance keeps its existing read-only inventory service and verified catalog resolver.
  const inventorySeedDir = path.join(resourcesRoot(), "extension-seed")
  const inventoryQuery = createInventoryQuery({
    resolveCatalog: resolveEffectiveCatalog,
    seedDir: fs.existsSync(inventorySeedDir) ? inventorySeedDir : null,
    globalRoot: codepuppyGlobalRoot,
  })
  // ── REQ-234 `#1529`:三档状态面。定制中心(本 IPC)与 agent 工具(parentPort,下面的 codepuppySidecar)读同一个服务。
  const hubView = createHubViewService({
    resolveCatalog: resolveEffectiveCatalog,
    advisoryBlocked: () => new Set(listAdvisoryBlockedFacts(userDataPath).ids),
    seedDir: fs.existsSync(inventorySeedDir) ? inventorySeedDir : null,
    globalRoot: codepuppyGlobalRoot,
    projectEntry: (directory) => resolveProjectEntry(directory),
    defaultDirectory: codepuppyUserWorkspaceDir,
    projectMcpState: (name, projectDir) => projectMcpState(name, projectDir, false),
    mcpDependencyError: (directory, name) => mcpDependencyErrors.get(mcpDependencyKey(directory, name)),
    awaitServer,
    pendingFor: (directory, itemID) => reloads.pendingFor(directory, itemID),
  })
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
  const codepuppySidecarHost: CodePuppySidecarHost = createCodePuppySidecarHost({
    videoDisconnected: async () => { await videoDisconnected?.() },
    video: async request=>{
      const referencePath=request.action === "start" || request.action === "prepare" ? await verifyVideoCall(request,engineClient(await awaitServer()),videoCacheRoot()) : undefined
      const { handleVideoCloudRequest, videoCloudService } = await import("./cloud-ipc")
      videoDisconnected = () => videoCloudService.disconnect()
      return handleVideoCloudRequest(request,referencePath)
    },
    view: hubView,
    requests: hubRequests,
    installName: ref => ref.kind === "created" ? ref.draft.name : pluginSources.displayNameForId(ref.id)
      ?? bundledCatalogJson.entries.find(entry => entry.id === ref.id)?.displayName
      ?? bundledCatalogJson.packages.find(entry => entry.prelude.packageId === ref.id)?.presentation.displayName,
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
  // #309:启动期账本消费方(index.ts 的 global ecosystem gate)await 此 barrier 后再写账本。
  // #390:同时交出恢复-gate 包装的 global 技能安装器,供 ecosystem gate 走事务安装(不绕恢复准入)。
  // REQ-234 `#1529`:codepuppySidecar 交给 composition root —— spawnLocalServer 在 `child.on("message")` 旁挂它的 receive,
  // ready 时 attach;onViewChanged 接 `ext-hub-view-changed` 推送。
  // #1760: the pre-spawn dependency read resolves installed declarations from this same effective catalog;
  // R8 rebinds an explicit connector cwd through the existing writer and this coordinator's reload.
  const connectorWorkspace = (identity: { directory: string; server: string }, folder: string) => bindConnectorWorkspace({ identity, folder }, reloads.request)
  // Connector starts read dependency facts from local catalogs only (signed cache, bundled snapshot), never refreshing.
  const connectorCatalogs = () => {
    const cached = readCachedCatalog(userDataPath)
    const bundled = bundledCatalogJson as unknown as BundledCatalogSnapshotV1
    return [...(cached ? [{ entries: (cached.catalog as Catalog).entries ?? [], version: cached.version }] : []), { entries: bundled.entries, version: bundled.version }]
  }
  // I-05/I-06:首启迁移门把 Claude Code 已装插件与 MCP 配置经同一条来源安装管线装上(全局、所有项目,同一账本闸)。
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
  return { ledgerReady, ecosystemGlobalSkillInstaller, ecosystemPackageInstaller, codepuppySidecar, pluginSources, installFromSource, resolvePackageDeclarationsV1, resolveEffectiveCatalog, connectorWorkspace, connectorCatalogs }
}
