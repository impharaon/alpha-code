import { canonicalJson, sha256Hex, renderPluginText, type PluginPackageV2, type SourceV2, type Text } from "@codepuppy/kernel"
import type { PackageSourceV1 } from "../../../ext/host/shared/plugin-install"
type PluginPackage = PluginPackageV2

export function pluginContentDigest(pkg: PluginPackage): string {
  return pkg.materialization === "copy" ? pkg.treeDigest : "sha256:" + sha256Hex(new TextEncoder().encode(canonicalJson(pkg)))
}

function renderText(text: Text): string {
  return renderPluginText(text, { pluginRoot: "${CLAUDE_PLUGIN_ROOT}", projectDir: "." })
}

export function sourceOf(capture: { source: SourceV2 }, publisher?: import("./plugin-sources").CandidateV1["publisher"]): PackageSourceV1 {
  const source = capture.source
  if (source.kind === "bundled") return { kind: "catalog" }
  if (source.kind === "created") return { kind: "created" }
  if (source.kind === "folder") return { kind: "local-folder", path: source.locator }
  // The branch/tag the user named rides on the locator (`<repository>#<ref>`); a bare commit or HEAD names none.
  const ref = URL.canParse(source.locator) && new URL(source.locator).hash ? decodeURIComponent(new URL(source.locator).hash.slice(1)) : undefined
  if (source.kind === "git") return { kind: "git", repository: source.repository ?? source.locator, ...(ref ? { ref } : {}), commit: source.commit!, path: source.pluginPath ?? "" }
  if (source.kind === "mcp-registry")
    return { kind: "mcp-registry", serverName: source.serverName!, version: source.version!, publisher: publisher! }
  if (source.kind === "npm")
    return {
      kind: "npm",
      ecosystem: "opencode",
      name: source.locator,
      version: source.version!,
      integrity: source.integrity!,
    }
  return {
    kind: "marketplace",
    ecosystem: source.ecosystem === "codex" ? "codex" : "claude",
    repository: source.repository!,
    ...(ref ? { ref } : {}),
    commit: source.commit!,
    path: source.pluginPath ?? "",
    entryName: source.entryName ?? source.pluginPath?.split("/").at(-1) ?? "plugin",
  }
}

export function sourceIdentity(source: PackageSourceV1): string {
  return canonicalJson(
    source.kind === "marketplace"
      ? { ...source, commit: undefined }
      : source.kind === "git"
        ? { kind: source.kind, repository: source.repository, path: source.path }
        : source.kind === "local-folder"
          ? { kind: source.kind }
          : source.kind === "npm"
            ? { kind: source.kind, name: source.name }
            : source.kind === "mcp-registry"
              ? { kind: source.kind, serverName: source.serverName }
              : source,
  )
}
