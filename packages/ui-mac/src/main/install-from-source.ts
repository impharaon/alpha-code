import type { Capture } from "@codepuppy/kernel"
import { join } from "node:path"
import { sourceOf, sourceIdentity } from "./package-source"
export { sourceOf, pluginContentDigest } from "./package-source"
import { canonicalJson, sha256Hex, type PluginPackageV2 } from "@codepuppy/kernel"
import { ONE_LOCAL_CONNECTOR_NEEDED, type ConnectorDeclarationV1, type InstallOutcomeV1, type InstallRequestV1 } from "../shared/plugin-install"
import { createPluginSources, allPluginSourcesSucceeded, pluginRuntimeIdentity } from "./plugin-sources"
import { convertCreatedPlugin } from "./created-plugin"
import { installPackage, setPackageState, packageScope, type PackageScope } from "./packages-store/packages"
import { installedPackages } from "./packages-store/queries"
import { packagesStore } from "./packages-store/service"
import { readRuntimeSnapshot } from "../shared/extension-runtime-snapshot-read"
import { layoutPaths } from "./user-data-layout"
import { isHubRequestId } from "./codepuppy-sidecar-messages"
import type { PackageAdmissionDeps } from "./package-admission"
import { installDesktopPackageV1 } from "./package-admission"
import { prepareHostCode, hostCodeSourceKey } from "./host-code-prepare"
import { diagnosticNotRunning } from "../shared/plugin-install"

type PluginPackage = PluginPackageV2

type Dependencies = {
  userDataPath: string
  sources: Pick<
    ReturnType<typeof createPluginSources>,
    "convertCandidate" | "catalogComparisons" | "searchedSources" | "release"
  >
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
      if (request.source.kind === "catalog")
        return publish(await deps.catalogInstall(request.source.catalogId, request), undefined, deps.deferConvergence?.(request))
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
      const scope = request.effect.kind === "project" ? { project: request.effect.directory } : ("global" as const)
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
      const catalog = converted.runtimeIdentity
        ? (await deps.sources.catalogComparisons(converted.package.name, request.requestId)).find(
            (item) => item.runtimeIdentity === converted.runtimeIdentity,
          )?.catalogId
        : undefined
      if (catalog) {
        const outcome = await deps.catalogInstall(catalog, request)
        return publish(outcome.ok ? { ...outcome, resolvedToCatalog: catalog } : outcome, undefined, deps.deferConvergence?.(request))
      }
      const connector = request.source.connector
      // #2000: an update (or a rebuilt own plugin) declares nothing itself and keeps what the installed package declared.
      const kept = connector ? undefined : installedDeclaration(deps.userDataPath, converted, scope)
      const declared = connector ? declareConnector(converted, connector) : kept ? (declareConnector(converted, kept) ?? converted) : converted
      if (!declared) return { ok: false, code: "invalid-draft", detail: ONE_LOCAL_CONNECTOR_NEEDED }
      const outcome = await installCapturedPlugin(deps.userDataPath, declared, scope)
      // A linked package's skills are read in place: reinstalling it unchanged (same manifest, so no ledger delta) is how
      // edited skill content reaches the engine. Scoped to where the package lives (the realpath its ledger graph records).
      const relinked =
        outcome.ok &&
        outcome.alreadyInstalled === true &&
        converted.capture.materialization === "link" &&
        outcome.installed.some((item) => item.kind === "skill")
      return publish(outcome, relinked ? (capturedScope.projectPath ? { project: capturedScope.projectPath } : "global") : undefined, deps.deferConvergence?.(request))
    })().catch((cause: unknown): InstallOutcomeV1 => {
      console.warn(
        "[plugin-install] Package installation could not be committed",
        cause instanceof Error ? cause.message : "Unknown failure",
      )
      return { ok: false, code: "transaction-failed", detail: "Package installation could not be committed" }
    })
    requests.set(request.requestId, { input, result })
    if (request.source.kind === "candidate") {
      const candidateId = request.source.candidateId
      void result.then((outcome) => {
        if (outcome.ok || outcome.code !== "consent-required") deps.sources.release(candidateId)
      })
    }
    return result
  }
  return install
}

/**
 * #2000 (owner 2026-12-08): a local connector from a source, or the user's own plugin, may declare the loopback ports on this Mac
 * it needs (an app add-on's server) and the app, add-on and last user step. They go on the package's one local connector entry,
 * so the installed launch — and only that launch — is granted those ports. Undefined when the package has no single local connector.
 */
export function declareConnector<T extends { package: PluginPackage }>(converted: T, connector: ConnectorDeclarationV1): T | undefined {
  const local = converted.package.entries.filter((entry) => entry.kind === "mcp" && entry.transport === "stdio")
  if (local.length !== 1) return
  const entries = converted.package.entries.map((entry) => entry !== local[0] ? entry : {
    ...entry,
    ...(connector.loopbackPorts ? { loopbackPorts: [...connector.loopbackPorts] } : {}),
    ...(connector.setup ? { setup: connector.setup } : {}),
  })
  return { ...converted, package: { ...converted.package, entries } }
}

/** #2000: the ports and setup the installed package this install replaces (same identity, same scope) declared for its one local connector. */
function installedDeclaration(userDataPath: string, converted: Parameters<typeof capturedPluginIdentity>[1], scope: PackageScope): ConnectorDeclarationV1 | undefined {
  const local = capturedPluginIdentity(userDataPath, converted, scope).sameScope?.manifest.entries.filter((entry) => entry.kind === "mcp" && entry.transport === "stdio") ?? []
  const entry = local.length === 1 ? local[0] : undefined
  if (entry?.kind !== "mcp" || entry.transport !== "stdio" || (!entry.loopbackPorts && !entry.setup)) return
  return { ...(entry.loopbackPorts ? { loopbackPorts: [...entry.loopbackPorts] } : {}), ...(entry.setup ? { setup: entry.setup } : {}) }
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
    commandSource?: Omit<import("../shared/installed-plugin-package").CommandSourceBinding, "identity">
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
    displayName: manifest.name,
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
