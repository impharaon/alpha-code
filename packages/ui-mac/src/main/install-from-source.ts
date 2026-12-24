import type { Capture } from "@codepuppy/kernel"
import { join } from "node:path"
import { sourceOf, sourceIdentity } from "./package-source"
export { sourceOf, pluginContentDigest } from "./package-source"
import { canonicalJson, sha256Hex, type PluginPackageV2 } from "@codepuppy/kernel"
import type { ConnectorDeclarationV1, InstallConnectsV1, InstallOutcomeV1, InstallRequestV1 } from "../../../ext/host/shared/plugin-install"
import { createPluginSources, allPluginSourcesSucceeded, installPlanned, installRefKey, planConvertedInstall, pluginRuntimeIdentity, shownCovers, type InstallRefV1, type PlannedInstallV1, type ResolvedInstallSourceV1 } from "./plugin-sources"
import { catalogPackageDigest } from "./catalog-package-digest"
import { convertCreatedPlugin } from "./created-plugin"
import { installPackage, setPackageState, packageScope, type PackageScope } from "./packages-store/packages"
import { installedPackages } from "./packages-store/queries"
import { packagesStore } from "./packages-store/service"
import { readRuntimeSnapshot } from "../../../ext/host/shared/extension-runtime-snapshot-read"
import { layoutPaths } from "../../../ext/host/main/user-data-layout"
import { isHubRequestId } from "../../../ext/host/main/codepuppy-sidecar-messages"
import type { PackageAdmissionDeps } from "./package-admission"
import { installDesktopPackageV1 } from "./package-admission"
import { prepareHostCode, hostCodeSourceKey } from "./host-code-prepare"
import { diagnosticNotRunning } from "../../../ext/host/shared/plugin-install"

type Dependencies = {
  userDataPath: string
  sources: Pick<
    ReturnType<typeof createPluginSources>,
    "convertCandidate" | "catalogComparisons" | "searchedSources" | "release"
  > &
    Partial<Pick<ReturnType<typeof createPluginSources>, "planInstall" | "plannedPackage" | "pinImage">>
  catalogInstall(catalogId: string, request: InstallRequestV1): Promise<InstallOutcomeV1>
  activateMcp(packageId: string): Promise<unknown>
  /** DESIGN-v033-core-reliability §4.4「已装包的技能内容变更」: a non-forced Location rebuild for the package's own scope. */
  reloadSkills(packageId: string, scope: PackageScope): void
  /** #1994 D-3:批量导入里的单个安装不各自收敛连接器;整批提交后由调用方做至多一次定向收敛。 */
  deferConvergence?(request: InstallRequestV1): boolean
}

/** Source capture and conversion stay private; a single ledger transaction publishes the entire package. */
export function createSourceInstaller(deps: Dependencies) {
  // DESIGN-v033-core-reliability §4.4 (#1919): new skills, agents and commands hot-load, and a changed manifest reaches the engine
  // through the ledger commit's own delta. `contentReload` is set only for the one install neither covers (see below).
  const publish = (outcome: InstallOutcomeV1, contentReload?: PackageScope, deferred = false) => {
    if (outcome.ok)
      setImmediate(() => {
        if (!deferred)
          void deps
            .activateMcp(outcome.packageId)
            .catch(() => console.warn("[plugin-install] Installed connectors await runtime convergence"))
        if (contentReload) deps.reloadSkills(outcome.packageId, contentReload)
      })
    return outcome
  }
  const requests = new Map<string, { input: string; result: Promise<InstallOutcomeV1> }>()
  const install = async (request: InstallRequestV1): Promise<InstallOutcomeV1> => {
    if (!request || !isHubRequestId(request.requestId) || (request.via !== "chat" && request.via !== "hub"))
      return { ok: false, code: "unknown-id", detail: "Invalid installation request" }
    const input = canonicalJson(request)
    const previous = requests.get(request.requestId)
    if (previous)
      return previous.input === input
        ? previous.result
        : { ok: false, code: "unknown-id", detail: "Installation request ID belongs to a different request" }
    const result = (async (): Promise<InstallOutcomeV1> => {
      const scope = request.effect.kind === "project" ? { project: request.effect.directory } : ("global" as const)
      const changed: InstallOutcomeV1 = { ok: false, code: "source-changed", detail: "What this installs changed after it was shown; ask again" }
      // #2000: an assistant's install that had no plan when its card was approved (`shown`: a command source, a #1994 R-4 card
      // without a subject, a source unreadable then) is planned now by the card's own `installPlan`. It grants no (connector, port)
      // that card did not show — else nothing is installed and the assistant asks again — and it commits exactly that plan.
      const replanned = async (ref: InstallRefV1, shown: readonly InstallConnectsV1[], connector?: ConnectorDeclarationV1): Promise<ResolvedInstallSourceV1 | InstallOutcomeV1> => {
        const plan = await deps.sources.planInstall?.(ref, { ...(connector ? { connector } : {}), scope })
        if (plan?.ok && plan.refused) return { ok: false, code: "invalid-draft", detail: plan.refused }
        if (!plan?.ok || !installPlanned(plan.source)) return { ok: false, code: "transaction-failed", detail: "What this installs could not be read; try again later" }
        return shownCovers(shown, plan.subject.connects ?? []) ? plan.source : changed
      }
      if (request.source.kind === "catalog") {
        const shown = request.source.packageDigest ? undefined : request.source.shown
        const planned = shown ? await replanned(request.source.catalogId, shown) : request.source
        if (!("kind" in planned)) return planned
        if (planned.kind !== "catalog") return changed
        return publish(await deps.catalogInstall(planned.catalogId, { ...request, source: planned }), undefined, deps.deferConvergence?.(request))
      }
      if (request.source.kind !== "candidate" && request.source.kind !== "created")
        return { ok: false, code: "unknown-id", detail: "Source is not an issued candidate" }
      if (
        request.source.kind === "created" &&
        !allPluginSourcesSucceeded(deps.sources.searchedSources(request.source.draft.searchId))
      )
        return {
          ok: false,
          code: "not-searched",
          detail: "Every applicable source must have a successful recorded query",
        }
      // #2000: the one install plan (plugin-sources `planConvertedInstall`). An approved card's plan was re-made and compared by
      // `resolveInstallSource(…, shown)`; an assistant install approved without a plan (`shown`) is planned now by its card's own
      // `installPlan`; an install without a card is planned here, once.
      let given = request.source.plan
      if (!given && request.source.shown) {
        // The user chose this source on the card: it is captured now (a command source's locator runs here, once), and the plan
        // is made from that capture.
        if (request.source.kind === "candidate") {
          const captured = await deps.sources.convertCandidate(request.source.candidateId)
          if (!captured.ok) return captured
        }
        const planned = await replanned(request.source.kind === "created" ? { kind: "created", draft: request.source.draft } : request.source.candidateId, request.source.shown, request.source.connector)
        if (!("kind" in planned)) return planned
        if (planned.kind === "catalog" || !planned.plan) return changed
        given = planned.plan
      }
      const listed = async (catalogId: string, packageDigest?: string) => {
        // A planned listing commits the package the card was read from; one planned here has no card to match.
        const outcome = await deps.catalogInstall(catalogId, given ? { ...request, source: { kind: "catalog" as const, catalogId, ...(packageDigest ? { packageDigest } : {}) } } : request)
        return publish(outcome.ok ? { ...outcome, resolvedToCatalog: catalogId } : outcome, undefined, deps.deferConvergence?.(request))
      }
      const commit = async (declared: PlannedInstallV1) => {
        const outcome = await installCapturedPlugin(deps.userDataPath, declared, scope)
        // A linked package's skills are read in place: reinstalling it unchanged (same manifest, so no ledger delta) is how
        // edited skill content reaches the engine. Scoped to where the package lives (the realpath its ledger graph records).
        const relinked =
          outcome.ok &&
          outcome.alreadyInstalled === true &&
          declared.capture.materialization === "link" &&
          outcome.installed.some((item) => item.kind === "skill")
        const projectPath = relinked ? packageScope(scope).projectPath : undefined
        return publish(outcome, relinked ? (projectPath ? { project: projectPath } : "global") : undefined, deps.deferConvergence?.(request))
      }
      if (given?.kind === "catalog") return listed(given.catalogId, given.packageDigest)
      // DESIGN-connector-local-reach §4.2 (C-4): a card's plan commits the very package it showed — pinned and declared when it
      // was planned, never converted again. Not held any more (the app restarted, or the install ended) ⇒ ask again.
      if (given) {
        const kept = deps.sources.plannedPackage?.(given.packageDigest)
        return kept && catalogPackageDigest(kept.package) === given.packageDigest ? commit(kept) : changed
      }
      const capturedScope = packageScope(scope)
      const converted =
        request.source.kind === "created"
          ? await convertCreatedPlugin(request.source.draft)
          : await deps.sources.convertCandidate(request.source.candidateId)
      if (!converted.ok) return converted
      if (packageScope(scope).scopeKey !== capturedScope.scopeKey)
        return {
          ok: false,
          code: "transaction-failed",
          detail: "Project directory identity changed during source capture",
        }
      const plan = await planConvertedInstall(
        { catalogComparisons: deps.sources.catalogComparisons, installed: (planned, scope) => installedConnectorDeclaration(deps.userDataPath, planned, scope), pinImage: deps.sources.pinImage },
        converted, request.source.connector, scope, request.requestId,
      )
      if (plan.kind === "refused") return { ok: false, code: "invalid-draft", detail: plan.detail }
      if (plan.kind === "catalog") return listed(plan.catalogId)
      return commit(plan.converted)
    })().catch((cause: unknown): InstallOutcomeV1 => {
      console.warn(
        "[plugin-install] Package installation could not be committed",
        cause instanceof Error ? cause.message : "Unknown failure",
      )
      return { ok: false, code: "transaction-failed", detail: "Package installation could not be committed" }
    })
    requests.set(request.requestId, { input, result })
    if (request.source.kind === "candidate" || request.source.kind === "created") {
      const key = installRefKey(request.source.kind === "candidate" ? request.source.candidateId : { kind: "created", draft: request.source.draft })
      // #2000: a refused-as-changed install keeps its capture, so the card that asks again is planned from it (BR-27: a command
      // source's locator runs once per chosen entry). Its held plan (pinned package) goes with it (DESIGN-connector-local-reach §4.2).
      void result.then((outcome) => {
        if (outcome.ok || (outcome.code !== "consent-required" && outcome.code !== "source-changed")) deps.sources.release(key)
      })
    }
    return result
  }
  return install
}

/**
 * #2000 (owner 2026-12-08): the ports and setup the installed package an install replaces (same identity, same scope) declared for its
 * one local connector — what an update or a rebuilt own plugin inherits, field by field, in the install plan.
 */
export function installedConnectorDeclaration(userDataPath: string, converted: Parameters<typeof capturedPluginIdentity>[1], scope: PackageScope): ConnectorDeclarationV1 | undefined {
  const local = capturedPluginIdentity(userDataPath, converted, scope).sameScope?.manifest.entries.filter((entry) => entry.kind === "mcp" && entry.transport === "stdio") ?? []
  const entry = local.length === 1 ? local[0] : undefined
  if (entry?.kind !== "mcp" || entry.transport !== "stdio" || (!entry.loopbackPorts && !entry.setup && !entry.appEndpoints)) return
  return { ...(entry.loopbackPorts ? { loopbackPorts: [...entry.loopbackPorts] } : {}), ...(entry.setup ? { setup: entry.setup } : {}), ...(entry.appEndpoints ? { appEndpoints: { bundleId: entry.appEndpoints.bundleId } } : {}) }
}

/** Catalog installation uses the same canonical package transaction as captured sources. */
export async function installCatalogFromSource(catalogId: string, request: InstallRequestV1, deps: { admission: PackageAdmissionDeps; catalogInstall?: (input: unknown) => Promise<import("./ext-install-planner").CatalogInstallOutcome> }): Promise<InstallOutcomeV1> {
  const scope = request.effect.kind === "project" ? { project: request.effect.directory } : "global" as const
  const result = await installDesktopPackageV1(catalogId, deps.admission, scope, request.source.kind === "catalog" ? request.source.packageDigest : undefined)
  if (!result.ok) return { ok: false, code: "code" in result && result.code === "source-changed" ? "source-changed" : "transaction-failed", detail: result.reason }
  const scopeKey = packageScope(scope).scopeKey
  const pkg = readRuntimeSnapshot(layoutPaths(deps.admission.userDataPath).engine)?.packages.find(
    (pkg) =>
      pkg.packageId === catalogId &&
      (scope === "global" ? pkg.scope === "global" : pkg.scope !== "global" && pkg.scope.scopeKey === scopeKey),
  )
  if (!pkg) return { ok: false, code: "transaction-failed", detail: "Installed package projection is unavailable" }
  return {
    ok: true,
    packageId: catalogId,
    displayName:
      installedPackages().find((item) => item.manifest.id === catalogId && item.scopeKey === scopeKey)?.manifest
        .presentation?.displayName ?? pkg.name,
    source: { kind: "catalog" },
    installed: pkg.entries.flatMap((item) =>
      item.hostName &&
      (item.entry.kind === "skill" ||
        item.entry.kind === "mcp" ||
        item.entry.kind === "agent" ||
        item.entry.kind === "command")
        ? [{ kind: item.entry.kind, hostName: item.hostName, sourceName: item.entry.sourceName }]
        : [],
    ),
    notRunning: [],
  }
}

export async function installCapturedPlugin(
  userDataPath: string,
  converted: import("@codepuppy/kernel").ConvertedPlugin & {
    capture: Capture
    runtimeIdentity?: string
    commandSource?: Omit<import("../../../ext/host/shared/installed-plugin-package").CommandSourceBinding, "identity">
    publisher?: import("./plugin-sources").CandidateV1["publisher"]
  },
  scope: import("./packages-store/packages").PackageScope,
  consent?: {
    sourceKey: string
    generation: number
    hostCode: NonNullable<import("./packages-store/packages").PackageInstall["hostCode"]>
  },
): Promise<InstallOutcomeV1> {
  const source = sourceOf(converted.capture, converted.publisher)
  const { manifest, sameScope, hostCode, sourceKey, authorized } = capturedPluginAdmission(userDataPath, converted, scope)
  const packageId = manifest.id
  if (hostCode && !authorized && consent?.sourceKey !== sourceKey)
    return { ok: false, code: "consent-required", detail: "请前往定制中心允许此插件运行代码" }
  if (!manifest.entries.length)
    return {
      ok: false,
      code: "nothing-runnable",
      detail: "No runnable components in this source",
      notRunning: [
        ...diagnosticNotRunning(manifest.diagnostics),
        ...manifest.entries
          .filter((entry) => entry.kind === "opencode-plugin")
          .map((entry) => ({
            kind: "plugin" as const,
            sourceName: entry.sourceName,
            reason: "native-js-plugin" as const,
          })),
      ],
    }
  const secretValues = new Map(
    [...converted.privateCredentials].map(([id, value]) => [id, new TextDecoder().decode(value)]),
  )
  await installPackage(packagesStore(), userDataPath, {
    manifest,
    scope,
    readFile: async (file) => converted.replacements.get(file) ?? converted.capture.readFile(file),
    ...(hostCode
      ? {
          ...(consent
            ? { hostCode: consent.hostCode }
            : {
                prepareHostCode: (tx) =>
                  prepareHostCode(
                    {
                      manifest,
                      readFile: async (file) => converted.replacements.get(file) ?? converted.capture.readFile(file),
                    },
                    join(tx.dir, "runtime-source"),
                  ),
              }),
          ...(consent ? { grants: ["host-code"], expectedGeneration: consent.generation } : {}),
        }
      : {}),
    ...(converted.capture.materialization === "link"
      ? {
          linkRoot:
            "commandSource" in converted && converted.commandSource
              ? converted.commandSource.resolvedRoot
              : converted.capture.source.locator,
        }
      : {}),
    secrets: secretValues,
    installMetadata: {
      installChannel: { kind: "source", source }, // DESIGN-v033-plugins-preview-office §4.7
      ...(sameScope?.metadata.mcpVersions ? { mcpVersions: sameScope.metadata.mcpVersions } : {}),
      ...("commandSource" in converted && converted.commandSource
        ? {
            commandSource: {
              ...converted.commandSource,
              identity: manifest.materialization === "copy" ? manifest.treeDigest : manifest.link.bindingId,
            },
          }
        : {}),
      ...(converted.capture.materialization === "link"
        ? {
            linkView: converted.capture.topLevel.map((node) => ({
              kind: "symlink" as const,
              path: node.path,
              target: join(
                "commandSource" in converted && converted.commandSource
                  ? converted.commandSource.resolvedRoot
                  : converted.capture.source.locator,
                node.path,
              ),
            })),
          }
        : {}),
    },
  })
  const snapshot = readRuntimeSnapshot(layoutPaths(userDataPath).engine)
  const scopeKey = packageScope(scope).scopeKey
  const pkg = snapshot?.packages.find(
    (item) =>
      item.packageId === packageId &&
      (scope === "global" ? item.scope === "global" : item.scope !== "global" && item.scope.scopeKey === scopeKey),
  )
  const installed = (pkg?.entries ?? []).flatMap((item) =>
    item.hostName &&
    (item.entry.kind === "skill" ||
      item.entry.kind === "mcp" ||
      item.entry.kind === "command" ||
      item.entry.kind === "agent")
      ? [{ kind: item.entry.kind, hostName: item.hostName, sourceName: item.entry.sourceName }]
      : [],
  )
  return {
    ok: true,
    packageId,
    displayName: manifest.presentation?.displayName ?? manifest.name,
    source,
    installed,
    notRunning: diagnosticNotRunning(manifest.diagnostics),
    ...(sameScope && canonicalJson(sameScope.manifest) === canonicalJson(manifest) ? { alreadyInstalled: true } : {}),
  }
}

/**
 * 不经交互授权能不能装这个来源:含运行代码而本作用域没有对同一来源的现存授权 ⇒ 需要授权框。
 * installCapturedPlugin 与 #1994 的批量导入预检共用这一份判定(R1 #7:预检不过就一个都不提交)。
 */
export function capturedPluginAdmission(
  userDataPath: string,
  converted: Parameters<typeof capturedPluginIdentity>[1],
  scope: PackageScope,
) {
  const identity = capturedPluginIdentity(userDataPath, converted, scope)
  const hostCode = identity.manifest.risk.hostCode
  const sourceKey = hostCode ? hostCodeSourceKey(identity.manifest) : undefined
  const authorized =
    hostCode &&
    !!identity.sameScope?.grants.includes("host-code") &&
    packagesStore().read(
      (db) => db.prepare("SELECT source_key FROM packages WHERE pkg = ?").get(identity.sameScope!.pkg)?.source_key,
    ) === sourceKey
  return {
    ...identity,
    hostCode,
    sourceKey,
    authorized,
    verdict: hostCode && !authorized ? ("consent-required" as const) : !identity.manifest.entries.length ? ("nothing-runnable" as const) : ("ok" as const),
  }
}

export function capturedPluginIdentity(
  userDataPath: string,
  converted: {
    package: PluginPackageV2
    capture: Capture
    runtimeIdentity?: string
    publisher?: import("./plugin-sources").CandidateV1["publisher"]
  },
  scope: import("./packages-store/packages").PackageScope,
) {
  const source = sourceOf(converted.capture, converted.publisher)
  const before = installedPackages(userDataPath)
  const slug =
    converted.package.name
      .toLowerCase()
      .replace(/[^a-z0-9._-]/g, "-")
      .replace(/^[^a-z0-9]+/, "")
      .slice(0, 119) || "plugin"
  const namespace =
    source.kind === "created"
      ? "mine"
      : source.kind === "marketplace"
        ? source.ecosystem
        : source.kind === "npm"
          ? "opencode"
          : source.kind === "mcp-registry"
            ? "mcpreg"
            : "local"
  const proposed = namespace + ":" + slug
  const identity = sourceIdentity(source)
  const same =
    before.find(
      (item) =>
        item.manifest.source.kind !== "created" &&
        converted.runtimeIdentity !== undefined &&
        pluginRuntimeIdentity(item.manifest) === converted.runtimeIdentity,
    ) ??
    before.find(
      (item) =>
        sourceIdentity(sourceOf({ source: item.manifest.source })) === identity &&
        ((source.kind !== "created" && source.kind !== "local-folder") || item.manifest.id === proposed),
    )
  const packageId =
    same?.manifest.id ??
    (before.some((item) => item.manifest.id === proposed)
      ? proposed + "-" + sha256Hex(new TextEncoder().encode(identity)).slice(0, 8)
      : proposed)
  const manifest = { ...converted.package, id: packageId }
  const sameScope = before.find((pkg) => pkg.manifest.id === packageId && pkg.scopeKey === packageScope(scope).scopeKey)
  return { manifest, sameScope }
}
