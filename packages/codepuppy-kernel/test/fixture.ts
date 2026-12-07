import sample from "./plugin-package-description.v1.json"
import { KERNEL_REVISION, pluginTreeDigest } from "../src/plugin-package"
import type { CopiedPluginPackage, PluginPackageV2 } from "../src/plugin-package"
import { sha256Hex } from "../src/sha256"

// Copied unchanged from the v1 host contract at f720fe24ce; only our V2 metadata is added.
export function manifest(): PluginPackageV2 {
  return { ...structuredClone(sample), schema: "codepuppy.plugin-package.v2", id: "claude-code:superpowers",
    ownership: { authored: "obra", curated: true, distributed: "codepuppy", supportTier: "curated" },
    requires: { kernelRevision: KERNEL_REVISION }, risk: { hostCode: false } } as PluginPackageV2
}

const nativeFile = (path: string, mode = 0o755) => {
  const bytes = new TextEncoder().encode("native:" + path)
  return { kind: "file" as const, path, mode, bytes: bytes.length, digest: `sha256:${sha256Hex(bytes)}` as const }
}
const overlay = (path: string) => {
  const tree = [nativeFile(path)]
  return { tree, treeDigest: pluginTreeDigest(tree), executables: { dbtool: path } }
}
/** KR 5: a first-party package whose stdio connector is a per-platform native executable. */
export function nativeManifest(): CopiedPluginPackage {
  const value = manifest() as CopiedPluginPackage
  return { ...value, ownership: { authored: "codepuppy", curated: true, distributed: "codepuppy", supportTier: "first-party" }, requires: { kernelRevision: 5 },
    entries: [...value.entries, { id: "dbtool", sourceName: "dbtool", sourcePath: value.entries[0]!.sourcePath, kind: "mcp", transport: "stdio",
      command: [[{ executable: "dbtool" }], ["--transport"], ["stdio"]], environment: {} }],
    platformTrees: { "darwin-arm64": overlay("bin/darwin-arm64/dbtool"), "win32-x64": overlay("bin/win32-x64/dbtool.exe") } }
}
export { nativeFile }
