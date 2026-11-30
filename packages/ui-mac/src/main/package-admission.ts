import { pluginEntryRuntimeAvailable } from "../shared/plugin-package-runtime"
import { pluginInstructionDefinition } from "../shared/host-extension-package-contract/plugin-conversion.mjs"
import { pluginOptionAuthorization, pluginVersionAuthorization, savePluginOptions, preparePluginSettings, installedPluginDescription } from "./plugin-package-config"
import { buildPluginPackageTxItems, pluginHostName, pluginComponentId, pluginMcpConfig } from "./plugin-package-install"
import { FACTORY_SKILL_IDS } from "./factory-skills"
import type { PluginPackage, Entry } from "../shared/host-extension-package-contract/plugin-package"
import type { PackageEffectV1, PackageNotRunningV1 } from "../shared/plugin-install"
import { createPackageDeclarationResolver } from "./package-declarations"
import { isOfficialConnector } from "./official-connector-recipes"
import { collectOldOfficialConnectorVersions, officialConnectorPaths, projectOfficialConnector, releaseOfficialConnectorResources, restoreCommittedOfficialConnectors } from "./official-connector-resources"
import { createHash } from "node:crypto"
import { isAbsolute, basename, dirname, join } from "node:path"
import { existsSync } from "node:fs"
import type { AppEnvironment } from "./codepuppy-environment"
import { collectMcpFileRefPaths, mcpSecretVersionedRef, newMcpSecretVersionId } from "./codepuppy-mcp-secrets"
import { agentMdToEntry } from "./agent-md-entry"
import { evaluateBundleAuthorization, evaluateCapabilityDiff, isSafeCapability, type CapabilityDiff } from "./ext-capability-grants"
import { recoveryReceiptInputs } from "./ext-agent-install"
import { nextDesiredState } from "./ext-install-policy"
import { promotePayloadToCas, type PlannerDeps } from "./ext-install-planner"
import { persistMcp, readMcpLeafStrict, releasePreparedMcpSecretVersion, withConfigWriteLock } from "./ext-config"
import { canonicalJson, sha256Hex } from "./ext-manifest-v2"
import { buildAgentTxItems, buildCloudTxItems, buildCommandTxItems, buildPackageInstructionTxItems, buildDepartingChildConfigItemsV1, buildMcpTxItems, buildSkillTxItems } from "./ext-package-tx-builders"
import { computeGrantDigest, readPackageLedgerStateV1, type UpsertInput } from "./ext-receipt-v2"
import { commitTransactionLedger } from "./ext-package-ledger-commit"
import {
  computeInstalledGraphDigest,
  pluginPackageStoreKey,
  type PackageGraphV1,
  type PackageMutationEnvelopeV1,
} from "./ext-package-ledger-v3"
import {
  buildPackageUpdatePreviewV1,
  diffPackageGraphsV1,
  packageChildKindV1,
  packageChildPreviewKeyV1,
  packageChildTxKeyV1,
  packageVersionFromRecordsV1,
  type PackageChildKindV1,
  planPackageChildConflictsV1,
  planPackageChildRemovalsV1,
  planPackageClaimTransferV1,
  type PackageChildConflictV1,
  type PackageChildRemovalVerdictV1,
  type PackageGraphDiffV1,
  type PackageUpdatePreviewV1,
} from "./ext-package-lifecycle"
import type { PackageArtifactRemovalV1 } from "./ext-package-uninstall"
import {
  runExtensionTransaction,
  type TxCommitRecord,
  type TxFileSpec,
  type TxPlan,
  type TxPlanItem,
  type TxPreparedResourceV1,
  type TxResult,
} from "./ext-transaction"
import {
  evaluatePackageForHost,
  validateCatalogPackageShape,
  type PackageAcceptedFactsV1,
  type PackageInstallabilityDeps,
} from "./package-installability"
import type { CatalogPackageViewV1 } from "../shared/catalog-package-view"
import { isLocalPackageId, LOCAL_PACKAGE_ID_PREFIX } from "../shared/local-package-namespace"
import { isRetiredOfficeMcp, retiredCommunityOfficeFor } from "../shared/office-advisories"
import type { MarkdownAssetRefV1, PackageSupportedComponentV1 } from "../shared/host-extension-package-contract/decoder"
import { HOST_EXTENSION_PACKAGE_LIMITS_V1 } from "../shared/host-extension-package-contract/registry"
import type {
  PackageAdmissionAuthorizationV1,
  PackageAdmissionBindingV1,
  PackageAdmissionPlanItemV1,
  PackageAdmissionPreviewV1,
  PackageAuthorizationItemV1,
  PackageAuthorizationResultV1,
  PackageActionResultV1,
} from "../shared/package-admission"
import type { PackageComponentSkipReasonV1 } from "../shared/host-extension-package-contract/decoder"
import type { HealthProbe, HealthVerdict } from "./ext-transaction"
import type { PackageTxBuildResultV1 as PackageTxBuildV1Result, PackageTxBuildV1 } from "./ext-package-tx-builders"
import type { PackageAcceptedComponentV1 } from "./package-installability"
import type { TxStageNonAuthorizeWire } from "../shared/ext-capability-authorization"
import { evaluatePackageSecretSubmissionV1 } from "../shared/package-secret-prerequisite"
import {
  evaluatePackageConnectionPrerequisiteV1,
  packageConnectionReferenceV1,
  type PackageConnectionReferenceV1,
} from "../shared/package-codepuppy-connection"
import { lookupCodePuppyConnectionHandlerV1, CODEPUPPY_CONNECTION_HANDLERS_V1 } from "./codepuppy-connection-handlers"
import { probePackageMcpOauthPrerequisiteV1, type PackageMcpOauthEngineV1 } from "./package-mcp-oauth"
import {
  bindCodePuppyConnectionPackageV1,
  readCodePuppyConnectionRecordsV1,
  type CodePuppyConnectionStoreScope,
} from "./codepuppy-connection-store"

const ATTEMPT_ID = /^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$/
const DIGEST = /^[a-f0-9]{64}$/
const TX_ITEM_KEY = /^[a-zA-Z0-9][a-zA-Z0-9._-]{0,127}$/
const MAX_ATTEMPTS = 64
const INTENT_KEYS = new Set(["catalogId", "scope", "attemptId", "grants", "authorization"])
const GRANT_KEYS = new Set(["secrets", "env", "workspace", "cnMirror"])
const AUTHORIZATION_KEYS = new Set(["confirmed", "binding"])
const BINDING_KEYS = new Set([
  "snapshotDigest",
  "envelopeDigest",
  "graphDigest",
  "itemDigests",
  "capabilityDigest",
])

/**
 * 宿主会**下载**的一份字节的引用 —— 取用这一跳只读这三个字段。
 *
 * `#828` 之前它 `= MarkdownAssetRefV1`,靠 `mediaType` 判别。现在两种引用共用这条取用路径:
 * agent 的 `MarkdownAssetRefV1`(仍带 `mediaType: "text/markdown"`,那道闸原封不动留在
 * `decoder.ts` 的 `decodeAgentPayload` 里)与 skill 的 `SkillAssetFileV1`(带 `path`,无
 * `mediaType` —— 理由见 `decoder.ts` 里 `SkillAssetFileV1` 的注释)。
 * **这不是把 agent 的 mediaType 闸放宽**:它从来不在这一层,这一层只负责「按 url 取回、
 * 按 bytes/sha256 双查」。
 */
type PackageAssetRefV1 = { sha256: string; bytes: number; url: string }

type PackageScope = { scope: "global" } | { scope: "project"; projectDir: string }
type PackageGrants = {
  secrets?: Record<string, string>
  env?: Record<string, string>
  workspace?: string
  cnMirror?: boolean
}

type PackageIntent = {
  catalogId: string
  scope: PackageScope
  attemptId: string
  grants?: PackageGrants
  authorization?: PackageAdmissionAuthorizationV1
}

type VerifiedCatalogLoad =
  | { source: "none"; error: string }
  | {
      source: "remote" | "cache"
      catalog: unknown
      snapshotDigest?: string
    }

export type PackageAdmissionOutcome =
  | {
      ok: true
      /** The **root** component's kind/name. Leaves are enumerated in `installed`. */
      kind: PackageChildKindV1
      name: string
      manifestDigest: string
      /** Every component id this transaction actually installed, root first. */
      installed: string[]
      /** Curated components this host refused to install, with the decoder's own reason token. */
      skipped: Array<{ id: string; reason: PackageComponentSkipReasonV1 }>
      /** MCP component names that landed `enabled` and therefore need one live reload each. */
      activateMcp: string[]
      installedDisabled?: true
      /**
       * Installed, but an optional Code Puppy Connection is not established. Distinct from
       * `installedDisabled`, which is true for every catalog install under the current activation
       * policy: this one says *why* the thing will not work, so the user is told "connect an
       * account" rather than "turn it on".
       */
      connectionUnavailable?: true
      /**
       * Installed, but an optional MCP OAuth prerequisite is not satisfied (the engine holds no
       * valid token for the signed server URL). Same honesty contract as `connectionUnavailable`:
       * the user is told "authorize this service" rather than "turn it on".
       */
      mcpOauthUnavailable?: true
      warning?: string
    }
  | {
      ok: false
      stage: "authorize"
      reason: string
      authorization: CapabilityDiff[]
      packageAuthorization: PackageAdmissionPreviewV1
    }
  | {
      ok: false
      reason: string
      stage?: TxStageNonAuthorizeWire
      package?: CatalogPackageViewV1
    }

export type PackageAdmissionDeps = {
  loadVerifiedCatalog: () => Promise<VerifiedCatalogLoad>
  root: () => string
  userDataPath: string
  dataHome?: () => string
  /**
   * `#828`:验证共享 CAS 的基根(生产 = `getCodePuppyEnvironment().casBaseRoot`)。
   *
   * skill 载荷从这一票起走 `promotePayloadToCas` → generation item → `populateFromCas`,
   * 与 Phase 3 本地导入路径**同一组函数**。必填、无缺省:给一个「猜一个路径」的兜底,
   * 等于让载荷在一次没人预期的位置落盘。
   */
  casBaseRoot: () => string
  environment: () => AppEnvironment
  installability?: PackageInstallabilityDeps
  fetchAsset?: (ref: PackageAssetRefV1) => Promise<Uint8Array>
  transaction?: typeof runExtensionTransaction
  versionSuggestion?: typeof import("./plugin-sources").suggestPluginVersion
  secretVersionId?: () => string
  now?: () => Date
  /**
   * `#698`:update 时**离场 child** 的实物清除接缝(生产接线 = `removePackageChildArtifactsV1`
   * 配同一组 installer)。可选,但**不是可跳过**:真有东西要删而接缝缺席时 admission 响亮拒绝,
   * 绝不让「账本说没了、实物还在跑」这种状态发生。
   */
  removePackageChildArtifacts?: (children: Array<{ kind: string; name: string }>) => Promise<PackageArtifactRemovalV1> | PackageArtifactRemovalV1
  /**
   * `#703`:MCP OAuth readiness 的引擎接缝(生产 = `createPackageMcpOauthEngineV1(awaitServer)`)。
   * 可选,但**不是可跳过**:包声明了 mcp-oauth 前置而接缝缺席时,required 直接拒、optional 落
   * unavailable —— 绝不把「没法问引擎」静默当成「已就绪」。
   */
  mcpOauthEngine?: PackageMcpOauthEngineV1
}

/**
 * One accepted component, resolved down to everything the transaction needs. `#697` replaced the
 * old single-component `PreparedPackage` with a list of these: `envelope.components[0]` (and its
 * one-layer-up twin `facts.components[0]`) turned a producer's array order into a load-bearing
 * invariant, and the type already carries the fact (`role`).
 */
type PreparedComponent = {
  accepted: PackageAcceptedComponentV1
  key: string
  kind: PackageChildKindV1
  name: string
  /** agent:那一份 markdown 的字节(`agentMdToEntry` 与 file item 都读它)。 */
  asset?: Buffer
  /** `#828` skill:已提升进共享 CAS 的整份文件清单(materialize 由 `populateFromCas` 做)。 */
  assetFiles?: TxFileSpec[]
  agentEntry?: Record<string, unknown>
  /** `#840` command:payload 字段 + template asset 字节合成的引擎叶(builder 只落 config)。 */
  commandEntry?: Record<string, unknown>
  pluginPackage?: { notRunning: PackageNotRunningV1[]; description: import("../shared/host-extension-package-contract/plugin-package").CopiedPluginPackage; build: PackageTxBuildV1; names: Map<string, string>; nodes: import("./ext-package-ledger-v3").PackageGraphNodeV1[]; records: UpsertInput[]; mcps: Extract<Entry, { kind: "mcp" }>[] }
  itemDigest: string
}

/** A curated component this host will not install, carrying the decoder's own token verbatim. */
type SkippedComponent = { componentId: string; skipReasonCode: PackageComponentSkipReasonV1 }

type PreparedPackage = {
  facts: PackageAcceptedFactsV1
  /** Root first, then every included leaf **sorted by component id**. */
  components: PreparedComponent[]
  root: PreparedComponent
  /** Sorted by component id. */
  skipped: SkippedComponent[]
  binding: PackageAdmissionBindingV1
}

const byComponentId = <T extends { id: string }>(left: T, right: T) =>
  left.id < right.id ? -1 : left.id > right.id ? 1 : 0

/**
 * REQ-235 I10:**安装授权能力**的唯一派生点。宿主支持 token(`derivePayloadCapabilitiesV1`,组件的
 * `capabilities`)回答「这台宿主认不认识它要的东西」;授权能力回答「装上之后用户放行了它做什么」——
 * 两个集合。cloud 载荷没有密钥、没有连接,支持 token 恒为空集,照搬就会让确认框、预览与事务都是
 * 「零能力」;所以按**已验证的档案**派生 `cloud:dispatch`(与 legacy `capabilitiesForCatalogEntry`
 * 对云条目是同一事实),不由载荷自报。其它档案原样返回,既有行为一字不变。
 *
 * 确认框 diff、预览行、binding 的 capabilityDigest、事务 item(→ `grants.json`)四处都只消费它,
 * 于是用户确认的、事务写下的、卸载要清的是同一个集合。
 */
export function packageAuthorizationCapabilitiesV1(component: PackageSupportedComponentV1): string[] {
  return component.profileId === "cloud" ? ["cloud:dispatch"] : component.capabilities
}

/**
 * The transaction key a skipped component gets inside the journal / authorization receipt. The
 * engine's `skippedOptional.key` must be fs-safe (`SAFE_KEY`) and component ids carry a colon, so
 * identity travels as a digest of the id rather than as a hand-rolled re-spelling of it. The
 * *reason* is never re-spelled: it is the decoder's token, byte for byte.
 */
export function packageSkippedTxKeyV1(componentId: string): string {
  return `skipped--${sha256Hex(componentId).slice(0, 24)}`
}

type Attempt = {
  catalogId: string
  scope: PackageScope
  binding: PackageAdmissionBindingV1
  authorization: CapabilityDiff[]
}

export function createPackageAdmissionCoordinator(deps: PackageAdmissionDeps) {
  const attempts = new Map<string, Attempt>()
  const issuedAttempts = new Set<string>()

  return async (rawIntent: unknown): Promise<PackageAdmissionOutcome> => {
    const decoded = decodePackageAdmissionIntent(rawIntent)
    if (!decoded.ok) return decoded
    const intent = decoded.intent
    if (intent.scope.scope !== "global")
      return { ok: false, reason: "package admission: project-scoped installation is unsupported" }

    if (!intent.authorization) {
      if (intent.grants?.secrets && Object.keys(intent.grants.secrets).length > 0)
        return {
          ok: false,
          reason: "package admission: secret values are accepted only after the authorization preview",
        }
      if (issuedAttempts.has(intent.attemptId))
        return { ok: false, reason: "package admission: attemptId was already issued or replayed" }
      const resolved = await resolvePreparedPackage(intent.catalogId, deps)
      if (!resolved.ok) return resolved
      // `#698`:计划期判决 —— 与执行期调用同一个函数,所以确认屏与真正提交的 mutation 同源。
      const lifecycle = resolvePackageLifecyclePlan(deps.root(), resolved.prepared)
      if (!lifecycle.ok) return { ok: false, reason: `package admission: ${lifecycle.reason}` }
      if (lifecycle.plan.conflicts.length > 0) return { ok: false, reason: conflictReason(lifecycle.plan.conflicts) }
      // 一次展示、一次授权:Bundle 的每个**将被安装**的组件各出一条 diff。被跳过的组件不出现
      // (§4.3:不该要用户为一个不会安装的东西授权),但它仍在 plan 里如实可见。
      const authorization = evaluateBundleAuthorization(
        deps.root(),
        resolved.prepared.components.map((component) => ({
          key: component.key,
          capabilities: packageAuthorizationCapabilitiesV1(component.accepted.component),
        })),
      ).items
      attempts.set(intent.attemptId, {
        catalogId: intent.catalogId,
        scope: intent.scope,
        binding: resolved.prepared.binding,
        authorization,
      })
      issuedAttempts.add(intent.attemptId)
      if (attempts.size > MAX_ATTEMPTS) attempts.delete(attempts.keys().next().value!)
      if (issuedAttempts.size > MAX_ATTEMPTS) issuedAttempts.delete(issuedAttempts.values().next().value!)
      return {
        ok: false,
        stage: "authorize",
        reason: "package admission: exact package plan requires confirmation",
        authorization,
        packageAuthorization: {
          attemptId: intent.attemptId,
          binding: resolved.prepared.binding,
          plan: packagePlanPreview(resolved.prepared),
          items: authorization,
          update: packageUpdatePreview(deps.root(), resolved.prepared, lifecycle.plan, authorization),
        },
      }
    }

    const attempt = attempts.get(intent.attemptId)
    attempts.delete(intent.attemptId)
    if (!attempt) return { ok: false, reason: "package admission: stale or replayed attempt" }
    if (
      attempt.catalogId !== intent.catalogId ||
      canonicalJson(attempt.scope) !== canonicalJson(intent.scope) ||
      canonicalJson(attempt.binding) !== canonicalJson(intent.authorization.binding)
    )
      return { ok: false, reason: "package admission: authorization binding was tampered or is stale" }
    if (!confirmationMatches(attempt.authorization, intent.authorization.confirmed))
      return { ok: false, reason: "package admission: confirmed capability set does not exactly match the preview" }

    const revalidated = await resolvePreparedPackage(intent.catalogId, deps)
    if (!revalidated.ok) return revalidated
    if (canonicalJson(revalidated.prepared.binding) !== canonicalJson(attempt.binding))
      return { ok: false, reason: "package admission: signed package facts changed; preview is stale" }

    // 密钥面按**组件**分区。prerequisiteId 自带 componentId 前缀,所以一张扁平的 secrets map
    // 分区是无歧义的;每个组件用**它自己的** profile 判定(store server 是逐组件的)。
    // 「提交集恰等于声明集」的整包断言留在分区之前 —— 否则一个多余的、属于任何组件的 id
    // 都可以躲进「不属于我」的缝里。
    const profiles = revalidated.prepared.components.map((component) => component.accepted.prerequisite)
    const expectedSecretKeys = profiles
      .flatMap((profile) => profile.items.map((item) => item.prerequisiteId))
      .sort()
    const submittedSecretKeys = Object.keys(intent.grants?.secrets ?? {}).sort()
    if (intent.grants?.secrets && canonicalJson(expectedSecretKeys) !== canonicalJson(submittedSecretKeys))
      return { ok: false, reason: "package admission: secret-undeclared" }
    for (const profile of profiles) {
      const submitted =
        profile.items.length === 0
          ? { decision: "submit", secrets: [] }
          : intent.grants?.secrets
            ? {
                decision: "submit",
                secrets: profile.items.map((item) => ({
                  prerequisiteId: item.prerequisiteId,
                  value: intent.grants?.secrets?.[item.prerequisiteId],
                })),
              }
            : { decision: "cancel" }
      const prerequisite = evaluatePackageSecretSubmissionV1(profile, submitted)
      if (prerequisite.state !== "ready") return { ok: false, reason: `package admission: ${prerequisite.reasonCode}` }
    }
    if (
      intent.grants &&
      (intent.grants.env !== undefined || intent.grants.workspace !== undefined || intent.grants.cnMirror !== undefined)
    )
      return { ok: false, reason: "package admission: only signed secret prerequisites accept grants in Phase 1" }

    // §2.7 puts "required Code Puppy Connection ready" between capability authorization and the local
    // transaction, and this is that step. It runs on the *revalidated* facts and reads the
    // main-owned store directly — the renderer cannot name a connection at all, so there is no
    // supplied value to distrust, and re-resolving here (rather than remembering what the preview
    // decided) is what makes "main re-verifies on every bind" true rather than aspirational.
    //
    // A required connection that is not ready ends the attempt here, with zero transaction calls.
    const connection = resolveConnectionBinding(revalidated.prepared, deps)
    if (!connection.ok) return { ok: false, reason: `package admission: ${connection.reasonCode}` }

    // §2.7's "required MCP OAuth ready" is the same step for the other authorization kind, with
    // one structural difference: readiness is asked of the *engine* (its token store is the only
    // durable record, and its URL binding is the fail-closed check), never of a main-side cache.
    // The probe runs on the revalidated signed facts, so the URL it asks about is the envelope's.
    //
    // A required OAuth prerequisite that is not ready ends the attempt here, with zero transaction
    // calls; an optional one installs disabled and says why.
    const oauth = await resolveMcpOauthBinding(revalidated.prepared, deps)
    if (!oauth.ok) return { ok: false, reason: `package admission: ${oauth.reasonCode}` }

    // `#698`:判决在**执行期重算**,不吃 preview 时那份。两次之间账本可能被别的操作改过
    // (另一个包装了同一个 child、用户单装了它、另一版本落了地),而这里算错的后果是删错东西。
    const lifecycle = resolvePackageLifecyclePlan(deps.root(), revalidated.prepared)
    if (!lifecycle.ok) return { ok: false, reason: `package admission: ${lifecycle.reason}` }
    if (lifecycle.plan.conflicts.length > 0) return { ok: false, reason: conflictReason(lifecycle.plan.conflicts) }

    return executePreparedPackage(revalidated.prepared, intent, deps, connection, oauth, lifecycle.plan, "manual")
  }
}

/** Desktop '+' commits content first. Runtime activation and account authorization are separate. */
export async function installDesktopPackageV1(
  catalogId: unknown,
  deps: PackageAdmissionDeps & Pick<PlannerDeps, "advisoryGate" | "resolvePackage"> & { effect?: PackageEffectV1 },
): Promise<PackageAdmissionOutcome> {
  if (typeof catalogId !== "string") return { ok: false, reason: "invalid package identity" }
  const resolved = await resolvePreparedPackage(catalogId, deps)
  if (!resolved.ok) return resolved
  const prepared = resolved.prepared
  const lifecycle = resolvePackageLifecyclePlan(deps.root(), prepared, deps.effect)
  if (!lifecycle.ok) return lifecycle
  if (lifecycle.plan.conflicts.length) return { ok: false, reason: conflictReason(lifecycle.plan.conflicts) }
  const connection = resolveConnectionBinding(prepared, deps, false)
  if (!connection.ok) return { ok: false, reason: connection.reasonCode }
  const result = await executePreparedPackage(prepared, {
    catalogId, scope: { scope: "global" }, attemptId: "desktop-package-install",
    authorization: {
      binding: prepared.binding,
      confirmed: Object.fromEntries(prepared.components.map((component) => [component.key, packageAuthorizationCapabilitiesV1(component.accepted.component)])),
    },
  }, deps, connection, { ok: true, unavailable: false }, lifecycle.plan, "automatic")
  return result
}

/** Re-read the installed identity and signed declarations; this path never materializes assets. */
async function resolveInstalledPackage(packageId: unknown, deps: PackageAdmissionDeps) {
  if (typeof packageId !== "string") return { ok: false as const, reason: "invalid package identity" }
  const state = readPackageLedgerStateV1(deps.root(), { sideEffectFree: true })
  if (!state.ok) return { ok: false as const, reason: "package installation state is unreadable" }
  const graph = state.packageGraphs.find((entry) => entry.packageId === packageId)
  if (!graph) return { ok: false as const, reason: "package is not installed" }
  const record = state.records.find((entry) => entry.kind === graph.root.kind && entry.name === graph.root.name)!
  const loaded = record.origin === "catalog" ? await deps.loadVerifiedCatalog() : undefined
  const declaration = createPackageDeclarationResolver({ root: deps.root, catalog: () => loaded && loaded.source !== "none" ? loaded.catalog : undefined })(packageId)
  if (!declaration.ok) return { ok: false as const, reason: declaration.reason }
  if (declaration.origin === "installed") return { ok: true as const, facts: undefined, declarations: declaration.declarations, graph, records: state.records }
  const resolved = await resolveAcceptedPackage(packageId, { ...deps, loadVerifiedCatalog: async () => loaded! }, record.version)
  if (!resolved.ok) return resolved
  if (`sha256:${sha256Hex(canonicalJson(resolved.facts.envelope))}` !== graph.envelopeDigest)
    return { ok: false as const, reason: "installed package does not match its signed declaration" }
  return { ok: true as const, facts: resolved.facts, declarations: [], graph, records: state.records }
}

export async function readPackageAuthorizationV1(packageId: unknown, deps: PackageAdmissionDeps): Promise<PackageAuthorizationResultV1> {
  const resolved = await resolveInstalledPackage(packageId, deps)
  if (!resolved.ok) return { ok: false, reason: resolved.reason }
  const items: PackageAuthorizationItemV1[] = [...pluginOptionAuthorization(deps.root(), resolved.graph), ...await pluginVersionAuthorization(deps.root(), resolved.graph, deps.versionSuggestion)]
  if (!resolved.facts) {
    for (const entry of resolved.declarations) {
      const leaf = entry.kind === "mcp" ? readMcpLeafStrict(entry.hostName) : undefined
      if (leaf && !leaf.ok) return { ok: false, reason: "package connector configuration is unreadable" }
      const files = leaf?.ok ? collectMcpFileRefPaths(leaf.value) : []
      for (const need of entry.secretNeeds) items.push({ kind: "secret", componentId: entry.componentId, prerequisiteId: need.needId, serviceName: entry.hostName, label: need.label, saved: files.some(file => basename(file) === need.needId && existsSync(file)) })
      if (entry.login) {
        const current = await deps.mcpOauthEngine?.read?.(entry.hostName)
        items.push({ kind: "mcp-oauth", componentId: entry.componentId, prerequisiteId: entry.componentId + "#oauth", serviceName: entry.hostName, label: entry.sourceName, authenticated: current?.ok === true && current.authenticated, status: current?.ok ? current.status : "unavailable" })
      }
    }
    return { ok: true, packageId: resolved.graph.packageId, items }
  }
  for (const component of resolved.facts.components) {
    const name = component.component.id.slice(component.component.id.indexOf(":") + 1)
    if (component.prerequisite.items.length) {
      const leaf = readMcpLeafStrict(name)
      if (!leaf.ok) return { ok: false, reason: "package connector configuration is unreadable" }
      const files = collectMcpFileRefPaths(leaf.value)
      for (const item of component.prerequisite.items) items.push({
        kind: "secret", componentId: item.componentId, prerequisiteId: item.prerequisiteId, serviceName: name, label: item.label,
        saved: files.some((file) => {
          if (!isOfficialConnector(name)) return basename(file) === item.target.variable && existsSync(file)
          try {
            return existsSync(join(officialConnectorPaths(deps.root(), name, basename(dirname(file))).secret, "secret.enc"))
          } catch {
            return false
          }
        }),
      })
    }
    for (const item of component.oauth.items) {
      const current = await deps.mcpOauthEngine?.read?.(item.serviceId)
      items.push({ kind: "mcp-oauth", componentId: item.componentId, prerequisiteId: item.prerequisiteId, serviceName: item.serviceId, label: item.label,
        authenticated: current?.ok === true && current.authenticated, status: current?.ok ? current.status : "unavailable" })
    }
    for (const item of component.connection.items) {
      const scope = connectionScope(deps)
      const stored = readCodePuppyConnectionRecordsV1(scope)
      const known = lookupCodePuppyConnectionHandlerV1(item.handlerId, deps.installability?.connectionHandlers ?? CODEPUPPY_CONNECTION_HANDLERS_V1).ok
      const evaluated = stored.ok && evaluatePackageConnectionPrerequisiteV1(item, stored.records, known, deps.now?.() ?? new Date())
      items.push({ kind: "connection", componentId: component.component.id, prerequisiteId: item.prerequisiteId, serviceName: name, label: item.label, ready: !!evaluated && evaluated.state === "ready" })
    }
  }
  return { ok: true, packageId: resolved.graph.packageId, items }
}

export async function savePackageSecretsV1(input: unknown, deps: PackageAdmissionDeps): Promise<PackageActionResultV1> {
  if (!input || typeof input !== "object" || Array.isArray(input)) return { ok: false, reason: "invalid package credential action" }
  const raw = input as Record<string, unknown>
  if (Object.keys(raw).some((key) => key !== "packageId" && key !== "secrets" && key !== "options" && key !== "mcpVersions")) return { ok: false, reason: "invalid package credential action" }
  if (raw.options !== undefined || raw.mcpVersions !== undefined) {
    // One save from the package's settings dialog carries every kind it shows: service settings first, then connector credentials.
    const credentials = raw.secrets === undefined ? {} : decodeStringMap(raw.secrets)
    if (!credentials) return { ok: false, reason: "invalid plugin settings action" }
    const resolved = await resolveInstalledPackage(raw.packageId, deps)
    if (!resolved.ok) return { ok: false, reason: resolved.reason }
    const settings = await savePluginOptions(resolved.graph, raw.options ?? {}, deps, raw.mcpVersions)
    if (!settings.ok || !Object.keys(credentials).length) return settings
    const saved = await savePackageSecretsV1({ packageId: raw.packageId, secrets: credentials }, deps)
    return saved.ok && settings.warning && !saved.warning ? { ...saved, warning: settings.warning } : saved
  }
  const secrets = decodeStringMap(raw.secrets)
  if (!secrets || Object.values(secrets).some((value) => !value.length)) return { ok: false, reason: "invalid package credentials" }
  const resolved = await resolveInstalledPackage(raw.packageId, deps)
  if (!resolved.ok) return { ok: false, reason: resolved.reason }
  const components = resolved.facts
    ? resolved.facts.components.map(component => ({
        componentId: component.component.id,
        needs: component.prerequisite.items.map(item => item.prerequisiteId),
        definition: { payload: component.payload, prerequisite: component.prerequisite, capabilities: packageAuthorizationCapabilitiesV1(component.component) },
      }))
    : resolved.declarations.flatMap(entry => entry.kind === "mcp" && entry.mcp ? [{
        componentId: entry.componentId, needs: entry.secretNeeds.map(need => need.needId),
        definition: { leaf: entry.mcp, secretNeeds: entry.secretNeeds, capabilities: [] },
      }] : [])
  const declared = components.flatMap(component => component.needs)
  if (Object.keys(secrets).some((key) => !declared.includes(key))) return { ok: false, reason: "undeclared package credential" }
  const builds: PackageTxBuildV1[] = []
  const superseded: TxPreparedResourceV1[] = []
  for (const component of components) {
    if (!component.needs.some(id => secrets[id] !== undefined)) continue
    const record = resolved.records.find(entry => entry.id === component.componentId)
    if (!record) return { ok: false, reason: "package credential component is not installed" }
    const leaf = readMcpLeafStrict(record.name)
    if (!leaf.ok) return { ok: false, reason: "package credential configuration could not be read" }
    for (const file of collectMcpFileRefPaths(leaf.value)) {
      const version = basename(dirname(file))
      if (isOfficialConnector(record.name) || mcpSecretVersionedRef(deps.userDataPath, record.name, version, basename(file)) === `{file:${file}}`)
        superseded.push({ kind: "mcp-secret-version", store: isOfficialConnector(record.name) ? "official-connectors" : "codepuppy-mcp-secrets", server: record.name, version })
    }
    const built = buildMcpTxItems({
      effect: resolved.graph.effect,
      root: deps.root(), key: packageChildTxKeyV1("mcp", record.name), name: record.name,
      source: pluginPackageStoreKey(resolved.graph) ? "plugin" : "connector",
      ...component.definition, manifestDigest: record.manifestDigest!, receipt: { ...record },
      userDataPath: deps.userDataPath,
      secretValues: secrets, newSecretVersionId: deps.secretVersionId ?? newMcpSecretVersionId,
    })
    if (!built.ok) return { ok: false, reason: "package credential configuration could not be prepared" }
    // Saving an account does not turn on a disabled global projection (including a project-only
    // package). Its logical desiredState remains owned by the existing package state action.
    if (resolved.graph.effect) {
      const edit = built.build.items[0]!.config!.edits[0]!
      edit.value = { ...(edit.value as Record<string, unknown>), enabled: false }
    }
    builds.push(built.build)
  }
  if (!builds.length) return { ok: true }
  const resources = builds.flatMap((build) => build.prepared ? [build.prepared] : [])
  const result = await (deps.transaction ?? runExtensionTransaction)(deps.root(), {
    items: builds.flatMap((build) => build.items).map((item, index) => index === 0 ? { ...item, packageMutation: {
      operation: "update", graphBeforeDigest: resolved.graph.installedGraphDigest, graphAfter: resolved.graph, claimMutations: [], childRemovals: [],
    } satisfies PackageMutationEnvelopeV1 } : item),
    prepared: resources.map((resource) => resource.descriptor),
    authorization: { confirmed: Object.fromEntries(builds.flatMap((build) => build.items.map((item) => [item.key, item.capabilities ?? []]))), decidedAt: (deps.now?.() ?? new Date()).toISOString() },
  }, {
    populate: () => {},
    populatePrepared: () => { for (const resource of resources) resource.populate() },
    probePrepared: () => resources.map((resource) => resource.probe()).find((verdict) => !verdict.healthy) ?? { healthy: true },
    releasePrepared: (prepared) => releaseOfficialConnectorResources(deps.userDataPath, prepared),
    precondition: () => {
      const current = readPackageLedgerStateV1(deps.root(), { sideEffectFree: true })
      if (!current.ok || current.packageGraphs.find((graph) => graph.packageId === raw.packageId)?.installedGraphDigest !== resolved.graph.installedGraphDigest)
        return { ok: false, reason: "package changed while saving credentials" }
      for (const build of builds) {
        const record = current.records.find((entry) => entry.kind === build.receipt.kind && entry.name === build.receipt.name)
        if (canonicalJson(record) !== canonicalJson(resolved.records.find((entry) => entry.kind === build.receipt.kind && entry.name === build.receipt.name)))
          return { ok: false, reason: "package changed while saving credentials" }
        const checked = build.precondition()
        if (!checked.ok) return checked
      }
      return { ok: true }
    },
    probe: builds[0]!.probe,
    commitReceipt: (records) => commitTransactionLedger(deps.root(), records),
  })
  if (!result.ok) return { ok: false, reason: "package credentials could not be saved" }
  const published = publishPackageMcp(builds)
  const warnings = published.ok ? [] : [published.reason]
  if (published.ok) try {
    for (const build of builds) if (isOfficialConnector(build.receipt.name))
      projectOfficialConnector(build.receipt.name, build.items[0]!.config!.edits[0]!.value as Record<string, unknown>)
    // I-11(v9-R2):凭据物化只在按名的最终状态步骤里;保存之后由调用方请求 convergeManagedMcp。
    const cleaned = withConfigWriteLock(() => {
      for (const resource of superseded) {
        if (resource.store === "official-connectors") {
          releaseOfficialConnectorResources(deps.userDataPath, [resource])
          continue
        }
        // A partial submission intentionally keeps other variables' old versions live. The
        // existing reference-aware release owner retains those without treating it as a failure.
        const released = releasePreparedMcpSecretVersion(deps.userDataPath, resource.server, resource.version)
        if (!released.ok) throw new Error(released.reason)
      }
      return { ok: true as const }
    })
    if (!cleaned.ok) warnings.push("package superseded credential cleanup failed")
  } catch {
    warnings.push("package superseded credential cleanup failed")
  }
  return { ok: true, ...(warnings.length ? { warning: warnings.join("; ") } : {}) }
}

// The transaction owns content/config. After commit the existing main-only MCP writer publishes
// remote definitions to its truth file; neither the renderer nor the engine owns this write.
function publishPackageMcp(builds: PackageTxBuildV1[]): PackageActionResultV1 {
  for (const build of builds) {
    if (isOfficialConnector(build.receipt.name)) continue
    const config = build.items[0]!.config!.edits[0]!.value as Record<string, unknown>
    if (config.type !== "remote") continue
    const definition = { ...config }
    delete definition.enabled
    const written = persistMcp(build.receipt.name, definition)
    if (!written.ok) return { ok: false, reason: "package connector configuration could not be applied" }
  }
  return { ok: true }
}

export type ResolvedPackageMcpOauthV1 = {
  ok: true
  /** An optional OAuth prerequisite that is not ready: install, but land disabled and say so. */
  unavailable: boolean
}

/**
 * Answer the MCP OAuth question for one prepared package from signed facts plus the engine's own
 * token authority. Required and optional diverge on exactly one point, same as connections: a
 * required prerequisite that is not ready refuses the install, an optional one lets it land in the
 * "installed, not authorized" state — visible, honest, and authorizable without reinstalling.
 */
async function resolveMcpOauthBinding(
  prepared: PreparedPackage,
  deps: PackageAdmissionDeps,
): Promise<ResolvedPackageMcpOauthV1 | { ok: false; reasonCode: string }> {
  const items = prepared.components.flatMap((component) => component.accepted.oauth.items)
  if (items.length === 0) return { ok: true, unavailable: false }
  let unavailable = false
  for (const item of items) {
    // No engine seam wired is answered per-item, not globally: an optional prerequisite degrades
    // to unavailable exactly as an unreachable engine would, a required one refuses. "Cannot ask"
    // must never be softer than "asked and told no".
    const evaluated = deps.mcpOauthEngine
      ? await probePackageMcpOauthPrerequisiteV1(deps.mcpOauthEngine, item)
      : ({ state: "blocked", reasonCode: "mcp-oauth-engine-unavailable" } as const)
    if (evaluated.state !== "ready") {
      if (item.required) return { ok: false, reasonCode: evaluated.reasonCode }
      unavailable = true
    }
  }
  return { ok: true, unavailable }
}

export type ResolvedPackageConnectionV1 = {
  ok: true
  references: PackageConnectionReferenceV1[]
  /** An optional connection that is not ready: install, but land disabled and say so. */
  unavailable: boolean
}

/**
 * Answer the connection question for one prepared package from signed facts plus the main-owned
 * store. Required and optional diverge on exactly one point: a required prerequisite that is not
 * ready refuses the install, an optional one lets it land in the "installed, not connected" state
 * the baseline asks for — visible, honest, and reconnectable without reinstalling.
 */
function resolveConnectionBinding(
  prepared: PreparedPackage,
  deps: PackageAdmissionDeps,
  requireReady = true,
): ResolvedPackageConnectionV1 | { ok: false; reasonCode: string } {
  // 逐组件:Bundle 里任何一个将被安装的组件都可能声明连接前置。required 未就绪 = 整包拒
  // (全有或全无),optional 未就绪 = 整包落 disabled 并如实说明。
  const items = prepared.components.flatMap((component) => component.accepted.connection.items)
  if (items.length === 0) return { ok: true, references: [], unavailable: false }
  const scope = connectionScope(deps)
  const stored = readCodePuppyConnectionRecordsV1(scope)
  if (!stored.ok) return { ok: false, reasonCode: `connection store unreadable (${stored.reason})` }
  const now = deps.now?.() ?? new Date()
  const table = deps.installability?.connectionHandlers ?? CODEPUPPY_CONNECTION_HANDLERS_V1

  const references: PackageConnectionReferenceV1[] = []
  let unavailable = false
  for (const item of items) {
    const known = lookupCodePuppyConnectionHandlerV1(item.handlerId, table).ok
    const evaluated = evaluatePackageConnectionPrerequisiteV1(item, stored.records, known, now)
    if (evaluated.state !== "ready") {
      if (requireReady && item.required) return { ok: false, reasonCode: evaluated.reasonCode }
      unavailable = true
      continue
    }
    const record = stored.records.find((candidate) => candidate.connectionId === evaluated.connectionId)
    const reference = record ? packageConnectionReferenceV1(item, record) : undefined
    if (!reference) return { ok: false, reasonCode: "connection-result-invalid" }
    references.push(reference)
  }
  return { ok: true, references, unavailable }
}

/**
 * The store scope is derived, never injected: `extensionRoot` has to be the *real* transaction root
 * for the independence guard to mean anything, and a caller-supplied one could be made to agree
 * with a bad layout.
 */
function connectionScope(deps: PackageAdmissionDeps): CodePuppyConnectionStoreScope {
  return { userDataPath: deps.userDataPath, extensionRoot: deps.root() }
}

function componentOperations(component: PreparedComponent) {
  switch (component.kind) {
    case "bundle":
    case "skill":
      return ["write-generation", "write-install-record", "write-capability-grant"] as const
    case "agent":
      return ["write-file", "update-config", "write-install-record", "write-capability-grant"] as const
    // REQ-235 cloud:receipts-only —— 只有账本记录与授权账。
    case "cloud":
      return ["write-install-record", "write-capability-grant"] as const
    // `#840` command:纯 config 叶,无盘上文件、无密钥 —— 与无密钥 MCP 同一组操作种类。
    case "command":
      return ["update-config", "write-install-record", "write-capability-grant"] as const
    // managed plugin 与 agent 一样是「写文件 + 改配置」,只是文件有两个(wrapper + 第三方字节),
    // 而这一栏说的是**种类**不是条数。
    case "plugin":
      return ["write-file", "update-config", "write-install-record", "write-capability-grant"] as const
    case "mcp":
      return component.accepted.prerequisite.items.length > 0
        ? (["write-secret-version", "update-config", "write-install-record", "write-capability-grant"] as const)
        : (["update-config", "write-install-record", "write-capability-grant"] as const)
  }
}

/**
 * The **authorization screen** is a preview too, and it is the one the user actually presses
 * "confirm" on. It therefore lists every signed component, not just the ones being installed:
 * without the skipped rows the user confirms an install while being told nothing about the part of
 * the package that will silently not arrive.
 */
function packagePlanPreview(prepared: PreparedPackage): PackageAdmissionPreviewV1["plan"] {
  const installed: PackageAdmissionPlanItemV1[] = prepared.components.map((component) => ({
    included: true,
    componentId: component.accepted.component.id,
    role: component.accepted.role,
    required: component.accepted.component.required,
    key: component.key,
    kind: component.kind,
    name: component.name,
    manifestDigest: `sha256:${component.itemDigest}`,
    payloadDigest: `sha256:${component.accepted.component.payloadRef.sha256}`,
    capabilities: [...packageAuthorizationCapabilitiesV1(component.accepted.component)].sort(),
    prerequisites: component.accepted.prerequisite.items.map((item) => ({
      prerequisiteId: item.prerequisiteId,
      label: item.label,
      required: item.required,
    })),
    operations: [...componentOperations(component)],
  }))
  for (const component of prepared.components) {
    for (const node of component.pluginPackage?.nodes ?? []) installed.push({
      included: true, componentId: node.componentId, role: "leaf", required: node.required,
      key: packageChildTxKeyV1(node.kind as "skill" | "mcp", node.name), kind: node.kind as "skill" | "mcp", name: node.name,
      manifestDigest: `sha256:${component.itemDigest}`, payloadDigest: "sha256:" + component.accepted.component.payloadRef.sha256,
      capabilities: [], prerequisites: [], operations: node.kind === "skill" ? ["write-install-record", "write-capability-grant"] : ["update-config", "write-install-record", "write-capability-grant"],
    })
  }
  const skipped: PackageAdmissionPlanItemV1[] = prepared.skipped.map((entry) => ({
    included: false,
    componentId: entry.componentId,
    role: "leaf",
    required: false,
    // 逐字来自 decoder(经安全视图透传),不是在这里重新措辞。
    skipReasonCode: entry.skipReasonCode,
  }))
  return {
    packageId: prepared.facts.envelope.prelude.packageId,
    version: prepared.facts.envelope.prelude.version,
    scope: { scope: "global" },
    items: [...installed, ...skipped],
  }
}

async function resolveAcceptedPackage(
  catalogId: string,
  deps: PackageAdmissionDeps,
  version?: string,
): Promise<{ ok: true; facts: PackageAcceptedFactsV1; view: CatalogPackageViewV1; snapshotDigest: string } | Extract<PackageAdmissionOutcome, { ok: false; reason: string }>> {
  const loaded = await deps.loadVerifiedCatalog()
  if (loaded.source === "none")
    return { ok: false, reason: `package admission: verified Catalog unavailable (${loaded.error})` }
  if (!loaded.snapshotDigest || !DIGEST.test(loaded.snapshotDigest))
    return { ok: false, reason: "package admission: verified Catalog snapshot digest unavailable" }
  const validated = validateCatalogPackageShape(loaded.catalog)
  if (!validated.ok) return { ok: false, reason: `package admission: ${validated.error}` }
  const selected = validated.packages.find((item) => item.prelude.packageId === catalogId && (version === undefined || item.prelude.version === version))
  if (!selected) return { ok: false, reason: "package admission: catalogId not found in verified Catalog" }
  // REQ-128 Phase 3 `#782` G8②:`local:` 是**本地导入**保留的 packageId 命名空间(基线 §5
  // 显式让给本票的**唯一一处** admission 改动)。这是一条**更严的拒绝**,不是在 admission 上
  // 开本地入口 —— 方向与 admission 的既有姿态一致。
  //
  // **为什么只做铸造侧的单向闸等于没做**:本机「这个包装没装」的唯一判据是
  // `ext-package-installed`(`ext-ipc.ts`),它**纯按字符串查 V3 图、不问来源**。一个 packageId
  // 为 `local:x` 的已验签信封装上之后,远程 catalog 详情页会命中本地包的图,当场长出
  // 「移除此扩展包」——用户在一个远程包的页面上,一键卸掉自己手动导入的插件。
  //
  // 可达性(第零问):envelope decoder 的 `PACKAGE_ID_RE` 与账本的那条**逐字相同**
  // (`^[a-z][a-z0-9-]{0,31}:[a-z0-9][a-z0-9._-]{0,127}$`),两侧都接受 `local:x` ⇒ 这个状态
  // 走我们自己的解码链到得了,不是合成夹具里才成立的。
  if (isLocalPackageId(selected.prelude.packageId))
    return {
      ok: false,
      reason: `package admission: packageId namespace "${LOCAL_PACKAGE_ID_PREFIX}" is reserved for locally imported packages and must not appear in a verified Catalog`,
    }

  let accepted: PackageAcceptedFactsV1 | undefined
  const view = await evaluatePackageForHost(selected.envelope, {
    ...deps.installability,
    accepted: (facts) => {
      accepted = facts
    },
  })
  if (!accepted || view.verdict !== "compatible") return { ok: false, reason: view.action.reasonCode, package: view }

  return { ok: true, facts: accepted, view, snapshotDigest: loaded.snapshotDigest }
}

async function resolvePreparedPackage(
  catalogId: string,
  deps: PackageAdmissionDeps,
): Promise<{ ok: true; prepared: PreparedPackage } | Extract<PackageAdmissionOutcome, { ok: false; reason: string }>> {
  const resolved = await resolveAcceptedPackage(catalogId, deps)
  if (!resolved.ok) return resolved
  const view = resolved.view
  const facts = resolved.facts
  // 固定顺序:root 先,其余按**组件 id** 排序。生产者重排 `components[]` 不得改变 admission
  // 的任何一步 —— 顺序是排版约定,不是不变量。
  const rootAccepted = facts.components.find((entry) => entry.role === "root")!
  const ordered = [
    rootAccepted,
    ...facts.components
      .filter((entry) => entry.role === "leaf")
      .sort((left, right) => byComponentId(left.component, right.component)),
  ]

  const components: PreparedComponent[] = []
  for (const entry of ordered) {
    const component = entry.component
    const name = component.profileId === "plugin-package" ? "plugin-" + sha256Hex(facts.envelope.prelude.packageId).slice(0, 24) : component.id.slice(component.id.indexOf(":") + 1)
    // `#809`(基线 §5 第 7 类):kind 只此**一张表**派生。此前这里是 `else → "mcp"` 的兜底三元
    // ⇒ 一个只在合同侧登记、宿主表没跟上的 profile 会被**静默当成 MCP** 装进 `codepuppy.jsonc` 的
    // `mcp` 段,而卸载侧是 fail-closed 的 ⇒ 装得上、卸不掉。未登记 ⇒ 整个组件具名拒绝。
    const routed = packageChildKindV1(component.profileId)
    if (!routed.ok) return { ok: false, reason: `package admission: ${routed.reason}`, package: view }
    const kind = routed.kind
    // Signed packages build config transaction items directly, so they never traverse the
    // single-entry MCP write policy. Retire the exact old identity/command before preview or plan.
    if (
      kind === "mcp" &&
      (retiredCommunityOfficeFor({ id: facts.envelope.prelude.packageId }) ||
        retiredCommunityOfficeFor({ id: component.id, name }) ||
        (entry.payload.schema === "codepuppy.host-extension-package.payload.mcp-local.v1" &&
          isRetiredOfficeMcp(name, { type: "local", command: entry.payload.behavior.command })))
    )
      return {
        ok: false,
        reason: "package admission: community excel-mcp-server is retired; use mcp:codepuppy-excel (REQ-135)",
        package: view,
      }
    // ADR-040(`#825` 第 5 条):带可执行 plugin 组件的包**整包拒绝**,拒在资产下载之前 ——
    // 那份字节的唯一用途就是被写进引擎 `plugin[]` 以同等权限执行。
    // **整包拒而不是跳过这一个组件**:跳过会让用户拿到一个「装上了但少一半」的包,而包的
    // required 语义本来就是全有或全无;ADR-040 §决策三也明确要求 fail-closed 而非静默跳过。
    //
    // `#830` 之后这一支**在 package 通道上到不了**:合同层撤回了 `opencode-plugin` profile,
    // 于是拒绝提前到解码 —— required 的 plugin 组件让整包 blocked(`unsupported profile`),
    // optional 的被 skip 且根本不进这个循环。这一支因此是 `PackageChildKindV1` 上的
    // **穷举兜底**:哪天有第二个 profile 被映到 `plugin`,它在写盘之前就被这里挡住,
    // 而不是靠「注册表里没有它」这条外部前提。删掉它 = 把 fail-closed 换成默认放行。
    if (kind === "plugin")
      return {
        ok: false,
        reason: `package admission: component "${component.id}" installs an engine plugin — Code Puppy no longer installs executable plugins into the engine (ADR-040); refusing the whole package`,
        package: view,
      }
    // `#840` R1-1(owner 2026-08-05):command 组件的保留名闸。三个名字各是一个已实证的碰撞面:
    //   · `init` / `review` —— 引擎 builtin 命令。真机实测:config 同名条目**整条静默替换** builtin
    //     且 `source` 同为 "command",renderer 只按名字短路判 builtin ⇒ 一个叫 init 的包命令会
    //     无痕接管 /init;
    //   · `customize-opencode` —— 出厂治理占位名(FACTORY_DENIED_SKILLS),boot reconcile 的
    //     `stripFactoryBuiltinPolicyLeaves` 会按「名 ∈ 出厂清单 ∧ description 前缀指纹」删它的
    //     command 叶 —— 同名包命令会撞进这台机器的键空间。
    // 拒在资产下载之前、整包拒(required 语义本就是全有或全无)。
    if (kind === "command" && (name === "init" || name === "review" || name === "customize-opencode"))
      return {
        ok: false,
        reason: `package admission: command name "${name}" is reserved (engine builtin or factory governance name) — refusing the whole package (R1-1)`,
        package: view,
      }
    // 事务 key 只此一处派生(`packageChildTxKeyV1`)—— 卸载时清授权账用的是同一个函数。
    // 两处各写一遍 ternary,偏差只会在「装得上但卸载后 grants.json 还在」时现身。
    const key = packageChildTxKeyV1(kind, name)
    const fetchAsset = deps.fetchAsset ?? ((ref: PackageAssetRefV1) => fetchPackageAsset(ref, component.profileId))
    /** 取一份字节并**逐份**双查(长度 + sha256)。任一不符 ⇒ 整包具名拒绝,零副作用。 */
    const fetchVerified = async (ref: PackageAssetRefV1): Promise<Buffer | undefined> => {
      // 取回失败必须与「成功取回 0 字节」分开:0 字节是合法条目,而它的 sha256 就是空串的
      // sha256 ⇒ 把 reject 兜成 `new Uint8Array()` 会让一次传输失败正好通过下面的双查。
      let fetched: Buffer
      try {
        fetched = Buffer.from(await fetchAsset(ref))
      } catch {
        return undefined
      }
      if (fetched.byteLength !== ref.bytes) return undefined
      if (createHash("sha256").update(fetched).digest("hex") !== ref.sha256) return undefined
      return fetched
    }

    // ── agent:一份 markdown,形状与 `#828` 之前逐字相同 ────────────────────────────────
    const agentRef =
      entry.payload.schema === "codepuppy.host-extension-package.payload.agent.v1"
        ? entry.payload.behavior.asset
        : undefined
    const asset = agentRef ? await fetchVerified(agentRef) : undefined
    if (agentRef && !asset)
      return { ok: false, reason: "package admission: package asset unavailable or failed integrity", package: view }
    const agentEntry = asset ? agentMdToEntry(asset.toString("utf8")) : undefined
    if (agentEntry && !agentEntry.ok)
      return { ok: false, reason: `package admission: agent payload invalid (${agentEntry.reason})`, package: view }

    // ── `#840` command:template asset 字节 + payload 字段合成引擎叶 ─────────────────────
    // **不解析任何 frontmatter**:provider 语义映射唯一真源在发布端(alpha-web),到达这里的
    // template 已是 provider-neutral 的纯模板字节。取用与双查走 agent 同一条 fetchVerified。
    const commandBehavior =
      entry.payload.schema === "codepuppy.host-extension-package.payload.command.v1"
        ? entry.payload.behavior
        : undefined
    const commandTemplate = commandBehavior ? await fetchVerified(commandBehavior.template) : undefined
    if (commandBehavior && !commandTemplate)
      return { ok: false, reason: "package admission: package asset unavailable or failed integrity", package: view }
    let commandTemplateText: string | undefined
    if (commandTemplate) {
      try {
        // `text/markdown` is a text contract, not an arbitrary byte bag. Buffer.toString("utf8")
        // silently replaces malformed sequences with U+FFFD; that would make the live command
        // differ from the signed asset while every digest check stayed green. Refuse instead.
        commandTemplateText = new TextDecoder("utf-8", { fatal: true }).decode(commandTemplate)
      } catch {
        return { ok: false, reason: "package admission: command template is not valid UTF-8", package: view }
      }
    }
    const commandEntry =
      commandBehavior && commandTemplateText !== undefined
        ? {
            template: commandTemplateText,
            ...(commandBehavior.description !== undefined ? { description: commandBehavior.description } : {}),
            ...(commandBehavior.agent !== undefined ? { agent: commandBehavior.agent } : {}),
            ...(commandBehavior.model !== undefined ? { model: commandBehavior.model } : {}),
            ...(commandBehavior.subtask !== undefined ? { subtask: commandBehavior.subtask } : {}),
          }
        : undefined

    // ── `#828` skill:整份文件清单逐份取回 → 提升进验证共享 CAS ─────────────────────────
    //
    // CAS 提升不是「顺手换个存法」:`promotePayloadToCas` 的第一遍是本仓路径文法的**唯一所有者**
    // (路径安全 / 大小写·Unicode 折叠碰撞 / Windows 保留名 / 重复 / bytes 精确),且校验失败时
    // CAS 零写入。少了它而自己往 staging 写,`../` 这类路径在 `verifyStagedItem` 走目录**之前**
    // 就已经写到 staging 之外去了 —— 那道结构闸看不见已经逃出去的东西。
    const skillRefs =
      entry.payload.schema === "codepuppy.host-extension-package.payload.skill.v1"
        ? entry.payload.behavior.files
        : undefined
    let assetFiles: TxFileSpec[] | undefined
    if (skillRefs) {
      const payloadFiles: Array<{ path: string; data: Buffer }> = []
      for (const ref of skillRefs) {
        const bytes = await fetchVerified(ref)
        if (!bytes)
          return { ok: false, reason: "package admission: package asset unavailable or failed integrity", package: view }
        payloadFiles.push({ path: ref.path, data: bytes })
      }
      const promoted = promotePayloadToCas(
        deps.casBaseRoot(),
        payloadFiles,
        skillRefs.map((ref) => ({ path: ref.path, sha256: ref.sha256, bytes: ref.bytes })),
      )
      if (!promoted.ok)
        return { ok: false, reason: `package admission: ${promoted.reason}`, package: view }
      // warning 收集了不往上报就是静默吞掉 —— 这个形态在本仓已栽三次(`#765`/`#771`)。
      // 这条路上没有把 warning 带回 renderer 的通道,所以至少 loud log,与单装路径同形。
      if (promoted.warnings.length)
        console.error(
          `[req128-828] package skill ${name}: CAS promotion warnings: ${promoted.warnings.join("; ")}`,
        )
      assetFiles = promoted.specs
    }

    let pluginPackage: PreparedComponent["pluginPackage"]
    if (entry.payload.schema === "codepuppy.host-extension-package.payload.plugin-package.v1") {
      const payload = entry.payload
      const packageId = facts.envelope.prelude.packageId
      const state = readPackageLedgerStateV1(deps.root(), { sideEffectFree: true })
      if (!state.ok || entry.role !== "root") return { ok: false, reason: "package admission: plugin package root or installation state is invalid", package: view }
      const before = state.packageGraphs.find(graph => graph.packageId === packageId)
      const occupied = new Set(state.records.filter(record => !before || ![before.root, ...before.children].some(node => node.kind === record.kind && node.name === record.name)).map(record => record.kind + ":" + record.name))
      for (const name of FACTORY_SKILL_IDS) occupied.add("skill:" + name)
      const notRunning: PackageNotRunningV1[] = []
      const runnable = payload.description.entries.filter((entry): entry is Extract<Entry, { kind: "skill" | "mcp" | "command" | "agent" }> => {
        if (entry.kind === "skill" || entry.kind === "mcp" || entry.kind === "command" || entry.kind === "agent") return true
        if (!pluginEntryRuntimeAvailable(entry)) notRunning.push({ kind: entry.kind, sourceName: entry.sourceName, reason: "kind-not-supported-yet" })
        return false
      })
      const previous = before && installedPluginDescription(deps.root(), before)
      const names = new Map(runnable.map(entry => {
        const existing = previous?.description.entries.find(item => item.kind === entry.kind && item.sourceName === entry.sourceName)
        return [entry.id, existing ? previous!.hostNames[existing.id]! : pluginHostName(entry, packageId, occupied, () => true)]
      }))
      const blobs = new Map<string, Buffer>()
      for (const ref of payload.blobs) {
        const bytes = await fetchVerified(ref)
        if (!bytes) return { ok: false, reason: "package admission: plugin blob integrity failed", package: view }
        blobs.set(ref.sha256, bytes)
      }
      const mcps = runnable.filter((entry): entry is Extract<Entry, { kind: "mcp" }> => entry.kind === "mcp")
      const nodes = runnable.map(entry => ({ componentId: pluginComponentId(packageId, entry, names.get(entry.id)!, "catalog"), kind: entry.kind, name: names.get(entry.id)!, required: true, manifestDigest: "sha256:" + component.payloadRef.sha256 }))
      const base = { environment: deps.environment(), scope: { kind: "global" as const }, origin: "catalog" as const, version: facts.envelope.prelude.version, desiredState: "disabled" as const, installedAt: new Date().toISOString(), payloadDigest: "sha256:" + component.payloadRef.sha256 }
      const skills = nodes.filter(node => node.kind === "skill").map(node => ({ ...base, id: node.componentId, kind: node.kind, name: node.name }))
      const built = await buildPluginPackageTxItems({ root: deps.root(), casBaseRoot: deps.casBaseRoot(), key, receipt: { ...base, id: "bundle:" + name, kind: "bundle", name }, description: payload.description, hostNames: names, skillReceipts: skills, readFile: async path => { const node = payload.description.tree.find(node => node.path === path); if (node?.kind !== "file") throw Error("Missing plugin file"); return node.bytes === 0 ? new Uint8Array() : blobs.get(node.digest.slice(7))! } })
      if (!built.ok) return { ok: false, reason: built.reason, package: view }
      const records = [...skills]
      for (const entry of runnable) {
        if (entry.kind !== "command" && entry.kind !== "agent") continue
        const hostName = names.get(entry.id)!
        const receipt = { ...base, id: pluginComponentId(packageId, entry, hostName, "catalog"), kind: entry.kind, name: hostName }
        const instruction = buildPackageInstructionTxItems({ root: deps.root(), key: entry.kind + "--" + hostName, name: hostName, kind: entry.kind, receipt, capabilities: [], manifestDigest: "sha256:" + component.payloadRef.sha256, description: pluginInstructionDefinition(entry.instruction).description })
        built.build.items.push(...instruction.items)
        records.push(receipt)
      }
      pluginPackage = { notRunning, description: built.description, build: built.build, names, nodes, records, mcps }
    }

    components.push({
      accepted: entry,
      ...(pluginPackage ? { pluginPackage } : {}),
      key,
      kind,
      name,
      ...(asset ? { asset } : {}),
      ...(assetFiles ? { assetFiles } : {}),
      ...(agentEntry?.ok ? { agentEntry: agentEntry.entry } : {}),
      ...(commandEntry ? { commandEntry } : {}),
      itemDigest: sha256Hex(
        canonicalJson({
          component,
          payload: entry.payload,
          ...(pluginPackage ? { hostNames: [...pluginPackage.names], installedTreeDigest: pluginPackage.description.treeDigest } : {}),
          ...(agentRef ? { asset: { sha256: agentRef.sha256, bytes: agentRef.bytes } } : {}),
          // `#828`:**冗余纵深,不是唯一屏障** —— 如实登记(审计实测:把这块收窄成只取第一条,
          // 3738 条全绿)。真正兜住「换掉一份参考资料 ⇒ itemDigest 必变」的是上面那条
          // `payload: entry.payload`:解码后的载荷本身就带每条的 path/sha256/bytes。
          // 这块与既有 agent 的 `asset` 块同形,留着是为了让 binding 的**意图**在这一处读得出来
          // (「摘要覆盖每一个文件」),而不是靠读者自己去推 payload 里有什么。
          ...(skillRefs
            ? {
                assetFiles: skillRefs.map((ref) => ({
                  path: ref.path,
                  sha256: ref.sha256,
                  bytes: ref.bytes,
                })),
              }
            : {}),
        }),
      ),
    })
  }

  // 一个 Bundle 里两个组件解析到同一条 fs 记录(同 kind 同名)= 两条 item 争同一个 live 叶。
  // 引擎的 duplicate-key 闸只看 item key,而 skill 与 agent 的 key 前缀不同 —— 所以这一条要在
  // 这里判,且判的是 (kind,name),即账本与 claim 的真身份。
  const identities = new Set<string>()
  for (const component of components) {
    const identity = `${component.kind}:${component.name}`
    if (identities.has(identity))
      return {
        ok: false,
        reason: `package admission: package installs ${identity} twice — refusing (one child, one owner)`,
        package: view,
      }
    identities.add(identity)
  }

  // 被跳过的组件**不重新推导**:直接消费安全视图那一份,于是详情页、确认屏、收据拿到的是
  // 同一个字符串,而不是三处各算一遍的三个答案(§4.3 闸 ③)。
  const skipped: SkippedComponent[] = view.components
    .filter((entry): entry is typeof entry & { skipReasonCode: PackageComponentSkipReasonV1 } =>
      !entry.included && entry.skipReasonCode !== null,
    )
    .map((entry) => ({ componentId: entry.componentId, skipReasonCode: entry.skipReasonCode }))
    .sort((left, right) => (left.componentId < right.componentId ? -1 : left.componentId > right.componentId ? 1 : 0))

  return {
    ok: true,
    prepared: {
      facts,
      components,
      root: components[0]!,
      skipped,
      binding: {
        snapshotDigest: resolved.snapshotDigest,
        envelopeDigest: sha256Hex(canonicalJson(facts.envelope)),
        graphDigest: sha256Hex(canonicalJson(facts.graph)),
        itemDigests: Object.fromEntries(
          components.map((component) => [component.accepted.component.id, component.itemDigest]),
        ),
        capabilityDigest: sha256Hex(
          canonicalJson(
            Object.fromEntries(
              components.map((component) => [component.key, packageAuthorizationCapabilitiesV1(component.accepted.component)]),
            ),
          ),
        ),
      },
    },
  }
}

/**
 * Build every component's plan, then run **one** transaction over all of it. The whole point of the
 * Bundle is that there is no per-child commit: required children are all-or-nothing, and the ledger
 * sees exactly one `PackageLedgerMutationV1` carried on the root item.
 */
async function executePreparedPackage(
  prepared: PreparedPackage,
  intent: PackageIntent,
  deps: PackageAdmissionDeps,
  connection: ResolvedPackageConnectionV1,
  oauth: ResolvedPackageMcpOauthV1,
  lifecycle: PackageLifecyclePlanV1,
  activation: "automatic" | "manual",
): Promise<PackageAdmissionOutcome> {
  const root = deps.root()
  const now = (deps.now?.() ?? new Date()).toISOString()

  // `#698`(review R2):离场 child 的清除**一分为二**,依据是「它还能不能跑」。
  //
  //   · **能跑的那一半 = config 键**(`agent.<name>` / `mcp.<name>`)⇒ 普通的事务 config item,
  //     与安装侧的 config 编辑在同一次事务、同一把锁、同一套 before-image 回滚里。不需要第二把锁
  //     (R1 那版把删除搬进 commitReceipt,而引擎正持着 root bundle 锁,配置写要取同一把
  //     非重入锁 ⇒ Agent/MCP 清理必然失败);skill 的启用面是账本派生允许集,随同一次
  //     `applyPackageMutation` 一起变,所以它不出 config item。
  //   · **不能跑的那一半 = 内容文件 / generation store / 授权账**⇒ 事务**返回之后**清理。
  //     那时锁已释放,而且这条路径按构造不碰任何配置(`removeFsInstallFilesOnly`),重入不可能发生。
  //
  // 事务失败时:config 由 before-image 回旧,文件清理根本没跑 ⇒ 全旧。事务成功后文件清理失败:
  // 离场 child 已经**不可能被加载**(config 键没了、record 没了、不在允许集里),剩下的是惰性
  // 磁盘残留 —— 如实报 warning。**不声称可恢复**:journal 此时已终态,没有任何东西会重试它。
  const doomed = lifecycle.verdicts.filter((verdict) => verdict.decision === "delete")
  if (doomed.length > 0 && !deps.removePackageChildArtifacts)
    return {
      ok: false,
      reason: `package admission: this update removes ${doomed
        .map((verdict) => `${verdict.kind}:${verdict.name}`)
        .join(", ")}, but no artifact-removal seam is wired — refusing (fail closed)`,
    }
  const builds: Array<{ component: PreparedComponent; build: PackageTxBuildV1; desiredState: "enabled" | "disabled" }> = []
  const pluginDataPreparations: ReturnType<typeof preparePluginSettings>[] = []

  for (const component of prepared.components) {
    const manifestDigest = `sha256:${component.itemDigest}`
    const receipt: UpsertInput = {
      id: component.kind === "bundle" ? "bundle:" + component.name : component.accepted.component.id,
      name: component.name,
      kind: component.kind,
      environment: deps.environment(),
      scope: { kind: "global" },
      version: prepared.facts.envelope.prelude.version,
      manifestDigest,
      payloadDigest: `sha256:${component.accepted.component.payloadRef.sha256}`,
      grantDigest: computeGrantDigest(intent.grants),
      desiredState: activation === "automatic" ? "disabled" : nextDesiredState(root, component.kind, component.name, { origin: "catalog" }),
      origin: "catalog",
      installedAt: now,
    }
    // "Installed but unavailable" is not a new state — it is the existing disabled desired-state,
    // reached for one more reason, so the runtime, the detail page and the enable toggle already
    // know what to do with it. It is a real override, not a coincidence with today's default: a
    // package with a prior `enabled` record would otherwise come back enabled with no connection
    // behind it. A Bundle's connection prerequisite belongs to the package, so it lands on every
    // component: half a package running against a connection that is not there is worse than none.
    //
    // It has to stay *above* `common`: since #705 the ledger template is handed to the builders, so
    // this is the last point at which one write reaches every builder and every item they emit.
    if (connection.unavailable || oauth.unavailable) receipt.desiredState = "disabled"
    // #705:计划构造归 builders(Bundle 与单装同一真源),本函数只负责执行与结果映射。
    const common = {
      root,
      key: component.key,
      name: component.name,
      capabilities: packageAuthorizationCapabilitiesV1(component.accepted.component),
      manifestDigest,
      receipt,
    }
    // `#809`:分派**穷举** `PackageChildKindV1`,没有 else —— 表里多一个 kind 而这里没跟上是
    // 编译期红,不是运行期静默走 MCP。四条腿各自路由到一个具名 builder。
    const pluginMcpBuilds: PackageTxBuildV1[] = []
    const pluginSettings = component.pluginPackage ? preparePluginSettings({ root, storeKey: component.key, packageId: prepared.facts.envelope.prelude.packageId, server: component.name, description: component.pluginPackage.description, userDataPath: deps.userDataPath, dataHome: deps.dataHome }) : undefined
    if (pluginSettings) pluginDataPreparations.push(pluginSettings)
    const pluginBuild = component.pluginPackage && pluginSettings ? { ...component.pluginPackage.build,
      items: [...component.pluginPackage.build.items, pluginSettings.item],
      populate: (item: TxPlanItem, directory: string) => { component.pluginPackage!.build.populate(item, directory); pluginSettings.populateData() },
      ...(pluginSettings.prepared ? { prepared: pluginSettings.prepared } : {}),
    } : undefined
    if (component.pluginPackage) {
      const plugin = component.pluginPackage
      Object.assign(plugin.build.receipt, receipt)
      for (const item of plugin.build.items) item.manifestDigest = manifestDigest
      plugin.build.items[0]!.capabilities = common.capabilities
      for (const skill of plugin.records) Object.assign(skill, { desiredState: receipt.desiredState, manifestDigest: receipt.manifestDigest, grantDigest: receipt.grantDigest, installedAt: now })
      for (const entry of plugin.mcps) {
        const hostName = plugin.names.get(entry.id)!
        const needs = plugin.description.secrets.filter(need => need.componentId === entry.id && JSON.stringify(entry).includes('"secret":"' + need.id + '"'))
        const leaf = pluginMcpConfig(entry)
        const mcp = buildMcpTxItems({ source: "plugin", root, key: "mcp--" + hostName, name: hostName, receipt: { ...receipt, id: pluginComponentId(prepared.facts.envelope.prelude.packageId, entry, hostName, "catalog"), name: hostName, kind: "mcp" }, capabilities: [], manifestDigest, userDataPath: deps.userDataPath, effect: lifecycle.graph.effect, newSecretVersionId: deps.secretVersionId ?? newMcpSecretVersionId, leaf, secretNeeds: needs.map(need => ({ needId: need.id })), secretValues: Object.fromEntries(needs.map(need => [need.id, intent.grants?.secrets?.[component.accepted.component.id + "#" + need.id] ?? ""])) })
        if (!mcp.ok) return { ok: false, reason: mcp.reason }
        pluginMcpBuilds.push(mcp.build)
      }
    }
    const built = ((): PackageTxBuildV1Result => {
      switch (component.kind) {
        case "bundle":
          return pluginBuild ? { ok: true, build: pluginBuild } : { ok: false, reason: "Plugin package tree is missing" }
        case "skill":
          return buildSkillTxItems({
            ...common,
            ...(component.assetFiles ? { assetFiles: component.assetFiles } : {}),
            casBaseRoot: deps.casBaseRoot(),
          })
        case "agent":
          return buildAgentTxItems({
            ...common,
            ...(component.asset ? { asset: component.asset } : {}),
            ...(component.agentEntry ? { agentEntry: component.agentEntry } : {}),
          })
        case "cloud":
          return buildCloudTxItems(common)
        case "command":
          // `#840`:单 config item;R4-1 的 disabled 拒绝在 builder 首段(connection.unavailable
          // 压制的 receipt 会在那里让整包 fail-closed,而不是装出「账本关、命令活」的假态)。
          return buildCommandTxItems({
            ...common,
            ...(component.commandEntry ? { commandEntry: component.commandEntry } : {}),
          })
        case "plugin":
          // ADR-040:到不了这里 —— `resolvePreparedPackage` 已经整包拒过一次。这一条是纵深:
          // 分派表保持穷举(新增 kind 仍是编译期红),而 plugin 这条腿没有 builder 可去。
          return {
            ok: false,
            reason: `component "${component.accepted.component.id}" installs an engine plugin — Code Puppy no longer installs executable plugins into the engine (ADR-040); refusing`,
          }
        case "mcp":
          return buildMcpTxItems({
            ...common,
            effect: lifecycle.graph.effect,
            userDataPath: deps.userDataPath,
            payload: component.accepted.payload,
            prerequisite: component.accepted.prerequisite,
            secretValues: intent.grants?.secrets ?? {},
            newSecretVersionId: deps.secretVersionId ?? newMcpSecretVersionId,
          })
      }
    })()
    if (!built.ok) return { ok: false, reason: `package admission: ${built.reason}` }
    builds.push({ component, build: built.build, desiredState: receipt.desiredState }, ...pluginMcpBuilds.map(build => ({ component, build, desiredState: receipt.desiredState })))
  }

  const rootManifestDigest = lifecycle.rootManifestDigest
  const planned = builds.flatMap((entry) => entry.build.items)
  // REQ-128 `#706`:V3 mutation 只挂在 **root** package item 上。挂错 item 或挂多份都会被
  // `validatePlan` / `commitTransactionLedger` 在写盘前拒掉。
  const rootItemIndex = planned.findIndex((item) => item.key === prepared.root.key)
  if (rootItemIndex < 0)
    return {
      ok: false,
      reason: `package admission: planning builder produced no root item for "${prepared.root.key}" — refusing (no ledger mutation carrier)`,
    }
  const items = [
    ...planned.map((item, index) =>
      index === rootItemIndex ? { ...item, packageMutation: packageMutationEnvelope(lifecycle) } : item,
    ),
    // 离场 child 的 config 清除排在最后:同一 target 上的 image 按 item 顺序链式累积
    // (`prepareConfigTx(target, edits, accumulatedText)`),放在安装项之后语义最直白。
    ...buildDepartingChildConfigItemsV1({ root, children: doomed.map((verdict) => ({ kind: verdict.kind, name: verdict.name })) }),
  ]

  // 每条 item 路由回**产它的那个 builder** 的 populate/probe。不共用一个「反正三种都返回同一个
  // router」的巧合:那是把一条今天成立的等式当成不变量。未登记的 key 一律 fail-closed。
  const populateByKey = new Map<string, PackageTxBuildV1["populate"]>()
  const probeByKey = new Map<string, HealthProbe>()
  for (const entry of builds)
    for (const item of entry.build.items) {
      populateByKey.set(item.key, entry.build.populate)
      probeByKey.set(item.key, entry.build.probe)
    }

  const preparedResources = builds.flatMap((entry) => (entry.build.prepared ? [entry.build.prepared] : []))

  // #712:受限密钥版本以**类型化 descriptor** 进计划(→ journal),不再只是一对匿名闭包。
  // 释放归引擎调度(abort/rollback 前),恢复期对同一条 journal 做同一件事 —— 单一真源。
  const result = await (deps.transaction ?? runExtensionTransaction)(
    root,
    packagePlan(items, prepared, intent, now, preparedResources.map((entry) => entry.descriptor)),
    {
      populate: (item, stagingDir) => {
        const populate = populateByKey.get(item.key)
        if (!populate) throw new Error(`no populate seam for transaction item "${item.key}" — refusing (fail closed)`)
        return populate(item, stagingDir)
      },
      ...(preparedResources.length
        ? {
            populatePrepared: () => {
              for (const entry of preparedResources) entry.populate()
            },
            // 逐个探,第一个不健康即返回。健康时**原样透传**最后一个裁决对象而不是重造一个
            // `{healthy:true}` —— 单资源时与 `#705` 抽取前逐字同形(parity 用例冻结了这一点)。
            probePrepared: (): HealthVerdict => {
              let verdict: HealthVerdict = { healthy: true }
              for (const entry of preparedResources) {
                verdict = entry.probe()
                if (!verdict.healthy) return verdict
              }
              return verdict
            },
            releasePrepared: (resources) => releaseOfficialConnectorResources(deps.userDataPath, resources),
          }
        : {}),
      probe: async (input) => {
        const probe = probeByKey.get(input.key)
        if (!probe)
          return { healthy: false, reason: `no health probe for transaction item "${input.key}" — refusing (fail closed)` }
        return probe(input)
      },
      precondition: () => {
        for (const entry of builds) {
          const verdict = entry.build.precondition()
          if (!verdict.ok) return verdict
        }
        return { ok: true }
      },
      commitReceipt: (records) => commitPackageReceipts(root, records),
    },
  )
  if (!result.ok) for (const preparation of pluginDataPreparations) preparation.discardData()
  // 事务返回之后 = 锁已释放。惰性残留在这里清,失败只报不改结果(离场 child 此刻已不可能被加载)。
  const cleanupWarnings: string[] = []
  if (result.ok && activation === "automatic") {
    const published = publishPackageMcp(builds.filter((entry) => entry.build.receipt.kind === "mcp").map((entry) => entry.build))
    if (!published.ok) cleanupWarnings.push(published.reason)
  }
  if (result.ok) for (const resource of preparedResources) {
    if (resource.descriptor.store !== "official-connectors" || !isOfficialConnector(resource.descriptor.server)) continue
    try {
      const build = builds.find((entry) => entry.build.receipt.name === resource.descriptor.server)!.build
      projectOfficialConnector(resource.descriptor.server, build.items[0]!.config!.edits[0]!.value as Record<string, unknown>)
      restoreCommittedOfficialConnectors()
      collectOldOfficialConnectorVersions(root, resource.descriptor.server, resource.descriptor.version)
    } catch {
      cleanupWarnings.push("official-connector-needs-reentry: committed projection or old resource cleanup failed")
    }
  }
  if (result.ok && doomed.length > 0 && deps.removePackageChildArtifacts) {
    const removal = await deps.removePackageChildArtifacts(doomed.map((verdict) => ({ kind: verdict.kind, name: verdict.name })))
    if (!removal.ok)
      cleanupWarnings.push(
        `removed package components are no longer active, but their leftover files could not be deleted: ${removal.reason} — they are inert; nothing retries this automatically`,
      )
  }
  return transactionOutcome(
    result,
    prepared,
    rootManifestDigest,
    builds,
    connection,
    oauth,
    [await bindConnectionsAfterCommit(result, connection, deps), ...cleanupWarnings].filter((entry): entry is string => !!entry).join("; ") || undefined,
  )
}

function packagePlan(
  items: TxPlanItem[],
  prepared: PreparedPackage,
  intent: PackageIntent,
  decidedAt: string,
  preparedResources: TxPreparedResourceV1[],
): TxPlan {
  return {
    items,
    authorization: {
      confirmed: intent.authorization!.confirmed,
      decidedAt,
    },
    // §4.3 闸 ③ 的第三个面:被跳过的组件进 journal,并由引擎落进 Bundle 授权收据。
    // `reason` 是 decoder 的 token 本身 —— 与安全视图、确认屏逐字相同。
    ...(prepared.skipped.length
      ? {
          skippedOptional: prepared.skipped.map((entry) => ({
            key: packageSkippedTxKeyV1(entry.componentId),
            reason: entry.skipReasonCode,
          })),
        }
      : {}),
    ...(preparedResources.length ? { prepared: preparedResources } : {}),
  }
}

const graphNodeOf = (component: PreparedComponent) => ({
  componentId: component.accepted.component.id,
  kind: component.kind,
  name: component.name,
  required: component.accepted.component.required,
  manifestDigest: `sha256:${component.itemDigest}`,
})

/**
 * REQ-128 `#698`:一次 package 操作在**账本层面**的完整判决。install / update 共用一份 ——
 * 「这是第一次装」只是 `before === null` 的那一格,不是另一条代码路径。
 */
type PackageLifecyclePlanV1 = {
  rootManifestDigest: string
  graph: PackageGraphV1
  before: PackageGraphV1 | null
  diff: PackageGraphDiffV1
  /** 离场 child 的逐个判决(claim-aware)。`before === null` 时恒空。 */
  verdicts: PackageChildRemovalVerdictV1[]
  conflicts: PackageChildConflictV1[]
}

/**
 * 判决在**动任何东西之前**算完,而且 preview 与执行调用的是同一个函数 —— 用户确认屏上看到的
 * 「谁会被删、谁会留下」与真正提交的那份 mutation 因此不可能分叉。
 */
function resolvePackageLifecyclePlan(
  root: string,
  prepared: PreparedPackage,
  effect?: PackageEffectV1,
): { ok: true; plan: PackageLifecyclePlanV1 } | { ok: false; reason: string } {
  const rootManifestDigest = `sha256:${prepared.root.itemDigest}`
  const graph = packageGraphOf(prepared, rootManifestDigest, effect)
  const state = readPackageLedgerStateV1(root)
  if (!state.ok) return { ok: false, reason: state.reason }
  const before = state.packageGraphs.find((candidate) => candidate.packageId === graph.packageId) ?? null
  // `#764`:「当前版本」取自上一代 root 组件的 v2 record —— 与图、claim 同一次账本读。账本没有
  // package 级记录,所以这里也不去问一个不存在的东西;之前这一栏根本没被填,preview 恒 null。
  const diffed = diffPackageGraphsV1(before, graph, {
    before: before ? packageVersionFromRecordsV1(before, state.records) : null,
    after: prepared.facts.envelope.prelude.version,
  })
  if (!diffed.ok) return diffed
  const departing = diffed.diff.changes
    .filter((change) => change.change === "removed")
    .map((change) => ({ kind: change.kind, name: change.name }))
  return {
    ok: true,
    plan: {
      rootManifestDigest,
      graph,
      before,
      diff: diffed.diff,
      verdicts: diffed.diff.ownerBefore
        ? planPackageChildRemovalsV1({
            departing,
            ownerBefore: diffed.diff.ownerBefore,
            claims: state.claims,
            recordKeys: state.recordKeys,
          })
        : [],
      // 别的 package 已经拥有同名 child 且 digest 不同 ⇒ 装下去会覆盖它的内容,而它的图仍指着
      // 旧 digest。这必须在**计划期**拒(票面 Development plan 6),不是等写盘时被一句
      // 「graph mismatch」拦下 —— 那时用户已经点过确认了。
      conflicts: planPackageChildConflictsV1({ graphs: state.packageGraphs, candidate: graph }),
    },
  }
}

/**
 * `#698` 的 update preview(票面 Development plan 2:显示 capability / prerequisite / claim 变化)。
 *
 * 三栏各有各的真源,一栏都不许重新推导:
 *   · **capability** ← 已提交的授权账(`grants.json`)与本次请求集的 diff。`requiresConfirmation`
 *     为真就必须重新确认 —— 「扩大能力必须重授权」因此不是新开关,而是把既有的授权账 diff 摆进
 *     update 语境。**离场组件**也出现在这里(请求集为空集 ⇒ `removed` = 它此前被授过的全部能力),
 *     否则用户在一次更新里看不到自己正在放弃什么。
 *   · **prerequisite** ← 本次将被采集的前置 id(after 侧)。`unchanged` 组件的 manifestDigest 逐字
 *     未变 ⇒ 它声明的前置按构造也未变,所以「变了没有」由 `change` 那一栏回答,不另编一套。
 *   · **claim** ← 离场 child 的逐个判决(删 / 留 + 具名理由)。
 */
function packageUpdatePreview(
  root: string,
  prepared: PreparedPackage,
  plan: PackageLifecyclePlanV1,
  authorization: CapabilityDiff[],
): PackageUpdatePreviewV1 {
  const capabilityDiffByKey = new Map(authorization.map((diff) => [diff.key, diff]))
  // 离场组件不在本次授权集里(它不会被安装),但它**有**一份已提交的授权账。空请求集与那份账
  // 的 diff 就是「这次会放弃哪些能力」。
  for (const change of plan.diff.changes) {
    if (change.change !== "removed") continue
    const key = packageChildPreviewKeyV1(change.kind, change.name)
    if (!capabilityDiffByKey.has(key)) capabilityDiffByKey.set(key, evaluateCapabilityDiff(root, key, []))
  }
  const prerequisiteIdsByKey = new Map(
    prepared.components.map((component) => [
      component.key,
      component.accepted.prerequisite.items.map((item) => item.prerequisiteId),
    ]),
  )
  return buildPackageUpdatePreviewV1({
    diff: plan.diff,
    graphBeforeDigest: plan.before?.installedGraphDigest ?? null,
    graphAfterDigest: plan.graph.installedGraphDigest,
    claims: plan.verdicts,
    prerequisiteIdsByKey,
    capabilityDiffByKey,
  })
}

const conflictReason = (conflicts: PackageChildConflictV1[]): string =>
  `package admission: package-child-conflict — ${conflicts
    .map(
      (conflict) =>
        `${conflict.kind}:${conflict.name} is already installed by "${conflict.holderPackageId}" at ${conflict.holderDigest}, this package wants ${conflict.candidateDigest}`,
    )
    .join("; ")}`

/**
 * REQ-128 `#706`:package 安装的**有效安装图** —— root 加上每一个真的会被装的 leaf。被跳过的
 * 组件按构造不在图里(§4.3),所以两台宿主对同一个签名信封可以合法地得到不同的图。
 *
 * root 走**声明的 `role`**,不是 `components[0]` —— 后者是生产者随手排的顺序,把它当 root 就是
 * 把一个排版约定升级成承重不变量。这个 componentId 直接进 owner token 的派生链,认错了 =
 * claim 归属认错人。
 */
function packageGraphOf(prepared: PreparedPackage, rootManifestDigest: string, effect?: PackageEffectV1): PackageGraphV1 {
  const withoutDigest = {
    packageId: prepared.facts.envelope.prelude.packageId,
    ...(effect ? { effect } : {}),
    ...(prepared.root.kind === "cloud" ? { displayName: prepared.facts.envelope.presentation.displayName } : {}),
    envelopeDigest: `sha256:${prepared.binding.envelopeDigest}`,
    root: { ...graphNodeOf(prepared.root), required: true, manifestDigest: rootManifestDigest },
    children: [...prepared.components.slice(1).map(graphNodeOf), ...(prepared.root.pluginPackage?.nodes ?? [])],
    ...(prepared.root.pluginPackage ? { pluginTree: { storeKey: prepared.root.key, treeDigest: prepared.root.pluginPackage.description.treeDigest }, source: { kind: "catalog" as const }, notRunning: prepared.root.pluginPackage.notRunning } : {}),
  }
  return { ...withoutDigest, installedGraphDigest: computeInstalledGraphDigest(withoutDigest) }
}

/** 挂在 root package item 上的静态半场:图、package 记录、claim mutation 与 child 删除集。
 *  child record 的 **upsert** 半场在提交时由 commit records 派生(`commitTransactionLedger`),
 *  所以主提交与崩溃前滚算出的是同一份 mutation。
 *
 *  `#698`:claim mutation 不再是「给每个组件 acquire 一次」。update 时 root 的 manifestDigest 一变,
 *  owner token 就跟着变 —— 旧 owner 若不释放,账本里每一条旧 claim 都会成为「孤儿 owner」
 *  (`validateV3State`:claim 指名一张这本账里没有的图),整次写盘被拒。换句话说,`#697` 之后
 *  「装第二个版本」在结构上是**装不上**的,而这正是本票要修的第一件事。 */
function packageMutationEnvelope(plan: PackageLifecyclePlanV1): PackageMutationEnvelopeV1 {
  const graph = plan.graph
  return {
    operation: plan.before ? "update" : "install",
    graphBeforeDigest: plan.before?.installedGraphDigest ?? null,
    graphAfter: graph,
    // 释放全部旧 owner 在前、获取全部新 owner 在后(集合代数按序施加,反过来会把刚获取的抹掉)。
    claimMutations: planPackageClaimTransferV1(plan.diff),
    // 只有判决为 `delete` 的离场 child 才去账。judgment 为 `retain` 的(还有别的包在用 / 用户自己
    // 也装过 / legacy 存量 / 不受管)一件都不动 —— 账本的 `validatePackageMutationScopeV1` 与
    // dangling-claim 闸会在写盘前把算错的那种拦下。
    childRemovals: plan.verdicts
      .filter((verdict) => verdict.decision === "delete")
      .map((verdict) => ({ kind: verdict.kind, name: verdict.name })),
  }
}

function commitPackageReceipts(root: string, records: TxCommitRecord[]) {
  commitTransactionLedger(root, records)
}

function transactionOutcome(
  result: TxResult,
  prepared: PreparedPackage,
  rootManifestDigest: string,
  builds: Array<{ component: PreparedComponent; build: PackageTxBuildV1; desiredState: "enabled" | "disabled" }>,
  connection: ResolvedPackageConnectionV1,
  oauth: ResolvedPackageMcpOauthV1,
  connectionWarning?: string,
): PackageAdmissionOutcome {
  if (!result.ok) {
    if (result.stage === "authorize")
      return { ok: false, reason: "package admission: transaction authorization changed; start a new attempt" }
    return { ok: false, reason: result.reason, stage: result.stage }
  }
  const warnings = [...result.warnings, ...(connectionWarning ? [connectionWarning] : [])]
  const rootBuild = builds[0]!
  return {
    ok: true,
    kind: prepared.root.kind,
    name: prepared.root.name,
    manifestDigest: rootManifestDigest,
    installed: prepared.components.map((component) => component.accepted.component.id),
    skipped: prepared.skipped.map((entry) => ({ id: entry.componentId, reason: entry.skipReasonCode })),
    // 每个落 `enabled` 的 MCP 组件报**一次**,去重后排序 —— 调用方据此各重载一次,不多不少。
    activateMcp: [
      ...new Set(
        builds
          .filter((entry) => entry.build.receipt.kind === "mcp" && entry.desiredState === "enabled")
          .map((entry) => entry.build.receipt.name),
      ),
    ].sort(),
    ...(rootBuild.component.kind === "mcp" && rootBuild.desiredState === "disabled"
      ? { installedDisabled: true as const }
      : {}),
    ...(connection.unavailable ? { connectionUnavailable: true as const } : {}),
    ...(oauth.unavailable ? { mcpOauthUnavailable: true as const } : {}),
    ...(warnings.length ? { warning: warnings.join("; ") } : {}),
  }
}

/**
 * Record the package→connection edge after the transaction is durable, never before. A failure here
 * is reported, not fatal: the install really did happen, and an unrecorded binding only makes the
 * connection look less used than it is — which errs toward keeping it, the safe direction.
 */
async function bindConnectionsAfterCommit(
  result: TxResult,
  connection: ResolvedPackageConnectionV1,
  deps: PackageAdmissionDeps,
): Promise<string | undefined> {
  if (!result.ok || connection.references.length === 0) return
  const scope = connectionScope(deps)
  const now = (deps.now?.() ?? new Date()).toISOString()
  const failures: string[] = []
  for (const reference of connection.references) {
    const bound = await bindCodePuppyConnectionPackageV1(scope, reference.connectionId, reference.componentId, now)
    if (!bound.ok) failures.push(bound.reason)
  }
  return failures.length ? `connection binding not recorded: ${failures.join("; ")}` : undefined
}


function confirmationMatches(diffs: CapabilityDiff[], confirmed: Record<string, string[]>) {
  const requested = Object.fromEntries(diffs.map((diff) => [diff.key, [...diff.requested].sort()]))
  const normalized = Object.fromEntries(
    Object.entries(confirmed).map(([key, capabilities]) => [key, [...capabilities].sort()]),
  )
  return canonicalJson(requested) === canonicalJson(normalized)
}

/**
 * `#808`(基线 §5 第 2 类):宿主取回资产这一跳的两道保护,与 payload 那条路
 * (`package-installability.ts:37/539/543/546-550`)逐条对称。此前这里只有 `redirect:"error"`
 * 与字节双查 —— 两条不对称:
 *
 * ① **无期限**。服务端只要保持连接不发 EOF,`await fetch(...)` 就永不落地,整个 admission
 *    停在这里(没有超时、没有拒绝、没有错误)—— 用户看到的是安装按钮永远转圈。
 * ② **不复查终态 URL**。`redirect:"error"` 只管住我们自己这份 fetch 实现的重定向语义;
 *    `response.url` 是运行时给出的**终态**地址,payload 路径已经在读它,资产路径没有。
 *    这一条是纵深保护(与 payload 侧同因同形),不是「今天已知有条路能绕过 redirect:"error"」——
 *    如实登记成这样,不夸大成一个可复现的攻击。
 *
 * 两道都失败即抛,抛出物被调用点(`:540`)吞成空字节 ⇒ 撞上 bytes/sha256 双查 ⇒ **整包具名拒绝**。
 */
const ASSET_TIMEOUT_MS = 8000

async function fetchPackageAsset(ref: PackageAssetRefV1, profile: import("../shared/host-extension-package-contract/registry").PackageProfileIdV1): Promise<Uint8Array> {
  if (profile !== "plugin-package" && ref.bytes > HOST_EXTENSION_PACKAGE_LIMITS_V1.maxMarkdownAssetBytes)
    throw new Error("package asset exceeds host limit")
  const controller = new AbortController()
  const timer = setTimeout(() => controller.abort(), ASSET_TIMEOUT_MS)
  try {
    const response = await fetch(ref.url, { signal: controller.signal, redirect: "error" })
    if (!response.ok) throw new Error(`package asset HTTP ${response.status}`)
    if (response.url) {
      const final = new URL(response.url)
      if (final.protocol !== "https:" || final.username !== "" || final.password !== "")
        throw new Error("package asset redirected outside HTTPS")
    }
    const bytes = new Uint8Array(await response.arrayBuffer())
    if (profile !== "plugin-package" && bytes.byteLength > HOST_EXTENSION_PACKAGE_LIMITS_V1.maxMarkdownAssetBytes)
      throw new Error("package asset exceeds host limit")
    return bytes
  } finally {
    clearTimeout(timer)
  }
}

function decodePackageAdmissionIntent(
  input: unknown,
): { ok: true; intent: PackageIntent } | { ok: false; reason: string } {
  if (!isObject(input)) return { ok: false, reason: "package admission: intent must be an object" }
  const unknown = Object.keys(input).find((key) => !INTENT_KEYS.has(key))
  if (unknown) return { ok: false, reason: `package admission: renderer-supplied key "${unknown}" is refused` }
  // 长度界消费契约的值(decoder 对 packageId 的 max 是 160),不是重写文法。
  // 没有它,被攻陷的 renderer 可以把任意长度字符串塞进有界的 attempts Map。
  if (typeof input.catalogId !== "string" || input.catalogId.length > 160)
    return { ok: false, reason: "package admission: invalid catalogId" }
  const scope = decodeScope(input.scope)
  if (!scope.ok) return scope
  if (typeof input.attemptId !== "string" || !ATTEMPT_ID.test(input.attemptId))
    return { ok: false, reason: "package admission: invalid attemptId" }
  const grants = input.grants === undefined ? undefined : decodeGrants(input.grants)
  if (grants && !grants.ok) return grants
  const authorization = input.authorization === undefined ? undefined : decodePackageAuthorization(input.authorization)
  if (authorization && !authorization.ok) return authorization
  return {
    ok: true,
    intent: {
      catalogId: input.catalogId,
      scope: scope.scope,
      attemptId: input.attemptId,
      ...(grants?.ok ? { grants: grants.grants } : {}),
      ...(authorization?.ok ? { authorization: authorization.authorization } : {}),
    },
  }
}

function decodeScope(input: unknown): { ok: true; scope: PackageScope } | { ok: false; reason: string } {
  if (!isObject(input)) return { ok: false, reason: "package admission: invalid scope" }
  if (input.scope === "global" && Object.keys(input).every((key) => key === "scope"))
    return { ok: true, scope: { scope: "global" } }
  if (
    input.scope === "project" &&
    Object.keys(input).every((key) => key === "scope" || key === "projectDir") &&
    typeof input.projectDir === "string" &&
    isAbsolute(input.projectDir)
  )
    return { ok: true, scope: { scope: "project", projectDir: input.projectDir } }
  return { ok: false, reason: "package admission: invalid scope" }
}

function decodeGrants(input: unknown): { ok: true; grants: PackageGrants } | { ok: false; reason: string } {
  if (!isObject(input) || Object.keys(input).some((key) => !GRANT_KEYS.has(key)))
    return { ok: false, reason: "package admission: invalid grants" }
  const grants: PackageGrants = {}
  if (input.secrets !== undefined) {
    const secrets = decodeStringMap(input.secrets)
    if (!secrets) return { ok: false, reason: "package admission: invalid grants" }
    grants.secrets = secrets
  }
  if (input.env !== undefined) {
    const env = decodeStringMap(input.env)
    if (!env) return { ok: false, reason: "package admission: invalid grants" }
    grants.env = env
  }
  if (input.workspace !== undefined) {
    if (typeof input.workspace !== "string" || !isAbsolute(input.workspace))
      return { ok: false, reason: "package admission: invalid grants" }
    grants.workspace = input.workspace
  }
  if (input.cnMirror !== undefined) {
    if (typeof input.cnMirror !== "boolean") return { ok: false, reason: "package admission: invalid grants" }
    grants.cnMirror = input.cnMirror
  }
  return { ok: true, grants }
}

function decodePackageAuthorization(
  input: unknown,
): { ok: true; authorization: PackageAdmissionAuthorizationV1 } | { ok: false; reason: string } {
  if (!isObject(input) || Object.keys(input).some((key) => !AUTHORIZATION_KEYS.has(key)))
    return { ok: false, reason: "package admission: invalid authorization" }
  if (!isObject(input.confirmed)) return { ok: false, reason: "package admission: invalid authorization" }
  const confirmed: Record<string, string[]> = {}
  for (const [key, capabilities] of Object.entries(input.confirmed)) {
    if (!TX_ITEM_KEY.test(key) || !Array.isArray(capabilities) || capabilities.length > 32)
      return { ok: false, reason: "package admission: invalid authorization" }
    if (!capabilities.every(isSafeCapability) || new Set(capabilities).size !== capabilities.length)
      return { ok: false, reason: "package admission: invalid authorization" }
    confirmed[key] = [...capabilities]
  }
  const binding = decodeBinding(input.binding)
  if (!binding) return { ok: false, reason: "package admission: invalid authorization binding" }
  return { ok: true, authorization: { confirmed, binding } }
}

function decodeBinding(input: unknown): PackageAdmissionBindingV1 | undefined {
  if (!isObject(input) || Object.keys(input).some((key) => !BINDING_KEYS.has(key))) return
  if (
    typeof input.snapshotDigest !== "string" ||
    !DIGEST.test(input.snapshotDigest) ||
    typeof input.envelopeDigest !== "string" ||
    !DIGEST.test(input.envelopeDigest) ||
    typeof input.capabilityDigest !== "string" ||
    !DIGEST.test(input.capabilityDigest) ||
    typeof input.graphDigest !== "string" ||
    !DIGEST.test(input.graphDigest) ||
    !isObject(input.itemDigests)
  )
    return
  const itemDigests: Record<string, string> = {}
  for (const [key, digest] of Object.entries(input.itemDigests)) {
    if (key.length === 0 || key.length > 200 || typeof digest !== "string" || !DIGEST.test(digest)) return
    itemDigests[key] = digest
  }
  if (Object.keys(itemDigests).length === 0) return
  return {
    snapshotDigest: input.snapshotDigest,
    envelopeDigest: input.envelopeDigest,
    graphDigest: input.graphDigest,
    itemDigests,
    capabilityDigest: input.capabilityDigest,
  }
}

function decodeStringMap(input: unknown): Record<string, string> | undefined {
  if (!isObject(input) || Object.keys(input).length > 32) return
  const entries = Object.entries(input)
  if (
    entries.some(
      ([key, value]) =>
        key.length === 0 ||
        key.length > 200 ||
        typeof value !== "string" ||
        value.length === 0 ||
        value.length > 64 * 1024,
    )
  )
    return
  return Object.fromEntries(entries) as Record<string, string>
}

function isObject(value: unknown): value is Record<string, unknown> {
  return !!value && typeof value === "object" && !Array.isArray(value)
}
