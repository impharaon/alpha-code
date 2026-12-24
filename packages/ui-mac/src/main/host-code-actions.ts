import { EXTENSIONS_CONSENT_VERSION } from "../../../ext/host/main/codepuppy-ext-trust"
import { canonicalJson, KERNEL_REVISION, pluginTreeDigest, sha256Hex, type PluginPackageV2 } from "@codepuppy/kernel"
import { Host } from "@opencode/plugin/host"
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, statSync } from "node:fs"
import { basename, dirname, isAbsolute, join, relative } from "node:path"
import { fileURLToPath } from "node:url"
import type { HostCodePreviewRequest } from "../../../ext/host/shared/host-code"
import { createHostCodeConsent, type HostCodeCandidate } from "./host-code-consent"
import { HostCodeFailure, prepareHostCode, hostCodeSourceKey } from "./host-code-prepare"
import { capturedPluginIdentity, installCapturedPlugin } from "./install-from-source"
import type { createPluginSources } from "./plugin-sources"
import { installPackage, packageScope } from "./packages-store/packages"
import { packagesStore } from "./packages-store/service"
import { installedPackages } from "./packages-store/queries"
import { prepareCatalogPackage } from "./packages-store/catalog"
import { layoutPaths } from "../../../ext/host/main/user-data-layout"

export function createHostCodeActions(deps: {
  userDataPath: string
  sources: ReturnType<typeof createPluginSources>
  catalog(): Promise<import("./catalog-channels").DecodedCatalog>
}) {
  return createHostCodeConsent(async (request) => {
    if (
      !request ||
      !["install", "enable", "update"].includes(request.action) ||
      !request.ref ||
      !request.scope ||
      !["global", "project"].includes(request.scope.kind)
    )
      throw new HostCodeFailure("unknown-preview")
    const scope = request.scope.kind === "global" ? "global" : { project: request.scope.directory }
    const identity = packageScope(scope)
    if (
      identity.scopeKey &&
      !packagesStore().read((db) =>
        db
          .prepare("SELECT 1 FROM project_trust WHERE scope_key = ? AND project_path = ? AND decision = 'trusted' AND prompt_version = ?")
          .get(identity.scopeKey, identity.projectPath!, EXTENSIONS_CONSENT_VERSION),
      )
    )
      throw new HostCodeFailure("project-untrusted")
    const project = identity.projectPath
      ? canonicalJson([identity.projectPath, statSync(identity.projectPath, { bigint: true }).ino.toString()])
      : "global"
    if (request.ref.kind === "candidate") {
      const converted = await deps.sources.convertCandidate(request.ref.candidateId)
      if (!converted.ok) throw new HostCodeFailure("source-changed")
      if (converted.capture.source.kind === "folder" && converted.capture.materialization === "copy") {
        const live = await deps.sources.captureFolder(realpathSync(converted.capture.source.locator))
        if (canonicalJson(live.nodes) !== canonicalJson(converted.capture.nodes))
          throw new HostCodeFailure("source-changed")
      }
      const plan = capturedPluginIdentity(deps.userDataPath, converted, scope)
      const prepared = await candidate(plan.manifest, project, plan.sameScope?.generation ?? 0, async (hostCode) => {
        const result = await installCapturedPlugin(deps.userDataPath, converted, scope, {
          sourceKey: hostCodeSourceKey(plan.manifest),
          generation: plan.sameScope?.generation ?? 0,
          hostCode,
        })
        if (!result.ok)
          throw new HostCodeFailure(result.code === "consent-required" ? result.code : "transaction-failed")
        return { packageId: result.packageId, enabled: true }
      })
      return prepared
    }
    if (request.ref.kind === "catalog") {
      const prepared = await prepareCatalogPackage({ catalog: await deps.catalog(), packageId: request.ref.catalogId })
      const manifest = {
        ...prepared.manifest,
        risk: { hostCode: prepared.manifest.entries.some((entry) => entry.kind === "opencode-plugin") },
      }
      const previous = installedPackages(deps.userDataPath).find(
        (pkg) => pkg.manifest.id === manifest.id && pkg.scopeKey === identity.scopeKey,
      )
      return candidate(
        manifest,
        project,
        previous?.generation ?? 0,
        async (hostCode) => {
          await installPackage(packagesStore(), deps.userDataPath, {
            manifest,
            scope,
            readFile: async (file) => prepared.files.get(file)!,
            hostCode,
            grants: ["host-code"],
            expectedGeneration: previous?.generation ?? 0,
          })
          return { packageId: manifest.id, enabled: true }
        },
        async (file) => prepared.files.get(file)!,
      )
    }
    if (request.ref.kind === "installed") {
      const ref = request.ref
      const pkg = installedPackages(deps.userDataPath).find(
        (pkg) =>
          pkg.manifest.id === ref.packageId && pkg.scopeKey === ref.scopeKey && pkg.scopeKey === identity.scopeKey,
      )
      if (!pkg) throw new HostCodeFailure("source-changed")
      if (
        packagesStore().read((db) =>
          db.prepare("SELECT 1 FROM components WHERE pkg = ? AND tripped_at IS NOT NULL").get(pkg.pkg),
        )
      )
        throw new HostCodeFailure("quarantined")
      return candidate(
        pkg.manifest,
        project,
        pkg.generation,
        async (hostCode) => {
          await installPackage(packagesStore(), deps.userDataPath, {
            manifest: pkg.manifest,
            scope,
            readFile: async (file) => readFileSync(join(pkg.root, file)),
            linkRoot: pkg.root,
            hostCode,
            grants: ["host-code"],
            desiredState: "enabled",
            expectedGeneration: pkg.generation,
          })
          return { packageId: pkg.manifest.id, enabled: true }
        },
        async (file) => readFileSync(join(pkg.root, file)),
      )
    }
    if (request.ref.kind !== "native") throw new HostCodeFailure("unknown-preview")
    const ref = request.ref
    const binding = packagesStore().read((db) =>
      db
        .prepare(
          "SELECT * FROM native_source_bindings WHERE scope_key = ? AND file = ? AND kind = 'plugin' AND entry = ?",
        )
        .get(identity.scopeKey, ref.file, ref.entry),
    )
    if (!binding) throw new HostCodeFailure("source-changed")
    if (typeof binding.target !== "string" || !isAbsolute(binding.target))
      throw new HostCodeFailure("managed-install-required")
    const target = realpathSync(binding.target)
    const root = statSync(target).isDirectory() ? target : dirname(target)
    const entry = statSync(target).isDirectory() ? Host.resolve({ directory: target }).server : target
    if (!entry) throw new HostCodeFailure("abi-incompatible")
    const server = entry.startsWith("file:") ? fileURLToPath(entry) : entry
    const manifest: PluginPackageV2 = {
      schema: "codepuppy.plugin-package.v2",
      id: "local:native-" + sha256Hex(new TextEncoder().encode(target)).slice(0, 32),
      provider: "opencode",
      name: "native-" + sha256Hex(new TextEncoder().encode(target)).slice(0, 32),
      presentation: { displayName: basename(target) },
      source: { kind: "folder", locator: target },
      entries: [
        {
          kind: "opencode-plugin",
          id: "runtime",
          sourceName: ref.entry,
          sourcePath: relative(root, server),
          target: { kind: "file", entry: relative(root, server) },
        },
      ],
      secrets: [],
      diagnostics: [],
      ownership: { authored: "user", curated: false, distributed: "third-party", supportTier: "community" },
      requires: { kernelRevision: KERNEL_REVISION },
      risk: { hostCode: true },
      materialization: "link",
      link: {
        bindingId: `sha256:${sha256Hex(new TextEncoder().encode(target))}`,
        topLevel: [{ kind: "file", path: relative(root, server), mode: 0o444 }],
      },
    }
    const previous = installedPackages(deps.userDataPath).find(
      (pkg) => pkg.manifest.id === manifest.id && pkg.scopeKey === identity.scopeKey,
    )
    return candidate(manifest, project, previous?.generation ?? 0, async (hostCode) => {
      await installPackage(packagesStore(), deps.userDataPath, {
        manifest,
        scope,
        linkRoot: root,
        readFile: async () => new Uint8Array(),
        hostCode: { ...hostCode, policyResources: new Map([["runtime", [target, String(binding.target), ref.file]]]) },
        grants: ["host-code"],
        expectedGeneration: previous?.generation ?? 0,
        nativeSource: { file: ref.file, entry: ref.entry, target: String(binding.target) },
      })
      return { packageId: manifest.id, enabled: true }
    })

    async function candidate(
      manifest: PluginPackageV2,
      project: string,
      generation: number,
      commit: (
        hostCode: NonNullable<import("./packages-store/packages").PackageInstall["hostCode"]>,
      ) => Promise<{ packageId: string; enabled: boolean }>,
      readFile?: (path: string) => Promise<Uint8Array>,
    ): Promise<HostCodeCandidate> {
      if (!manifest.risk.hostCode) throw new HostCodeFailure("abi-incompatible")
      mkdirSync(layoutPaths(deps.userDataPath).staging, { recursive: true, mode: 0o700 })
      const dir = mkdtempSync(join(layoutPaths(deps.userDataPath).staging, "host-code-preview-"))
      try {
        const converted =
          request.ref.kind === "candidate" ? await deps.sources.convertCandidate(request.ref.candidateId) : undefined
        const hostCode = await prepareHostCode(
          {
            manifest,
            readFile:
              readFile ??
              (async (file) =>
                converted?.ok
                  ? (converted.replacements.get(file) ?? converted.capture.readFile(file))
                  : Promise.reject(new HostCodeFailure("source-changed"))),
          },
          join(dir, "runtime"),
        )
        const existing = installedPackages(deps.userDataPath).find(
          (pkg) => pkg.manifest.id === manifest.id && pkg.scopeKey === identity.scopeKey,
        )
        return {
          name: manifest.presentation?.displayName ?? manifest.name,
          sourceLabel: manifest.source.locator,
          revisionLabel:
            ("commit" in manifest.source ? manifest.source.commit : undefined) ??
            ("version" in manifest.source ? manifest.source.version : undefined) ??
            manifest.version ??
            manifest.source.locator,
          sourceKey: hostCode.sourceKey,
          revision: canonicalJson([manifest, hostCode.runtime ? pluginTreeDigest(hostCode.runtime.tree) : null]),
          project,
          generation,
          consentRequired:
            !existing?.grants.includes("host-code") ||
            packagesStore().read((db) => db.prepare("SELECT source_key FROM packages WHERE pkg = ?").get(existing.pkg)?.source_key) !== hostCode.sourceKey,
          commit: () => commit(hostCode),
          release: () => {
            rmSync(dir, { recursive: true, force: true })
            if (request.ref.kind === "candidate") deps.sources.release(request.ref.candidateId)
          },
        }
      } catch (cause) {
        rmSync(dir, { recursive: true, force: true })
        throw cause
      }
    }
  })
}
