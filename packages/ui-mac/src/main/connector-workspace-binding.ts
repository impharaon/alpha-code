import { existsSync, readFileSync } from "node:fs"
import { applyEdits, modify, parse, type ParseError } from "jsonc-parser"
import type { LaunchIdentity } from "@opencode/util/codepuppy-connector-launch"
import { projectDirectoryIdentity, withProjectDirectoryIdentity } from "../../../ext/host/shared/project-directory-identity"
import { mcpPluginTargetPath, readMcpLeafStrict, writeConfigTextAtomic } from "./ext-config"
import { safeResolveInCodePuppy } from "./codepuppy-workdir"
import type { ReloadRequestInput } from "./reload-coordinator"

export type ConnectorWorkspaceBinding = { kind: "cwd" } | { kind: "location" } | { kind: "failed"; detail: string }
const explicit = (leaf: Record<string, unknown> | undefined): leaf is Record<string, unknown> & { cwd: string } =>
  !!leaf && leaf.type !== "remote" && typeof leaf.cwd === "string" && !leaf.cwd.includes("{workspace}")

/** An explicit folder edit belongs to the user layer; package manifests and the ledger remain immutable. */
export function bindConnectorWorkspace(input: { identity: Pick<LaunchIdentity, "directory" | "server">; folder: string }, reload: (request: ReloadRequestInput) => unknown): ConnectorWorkspaceBinding {
  const server = input.identity.server
  const global = readMcpLeafStrict(server)
  if (!global.ok) return { kind: "failed", detail: global.reason }
  if (global.value) {
    if (!explicit(global.value)) return { kind: "location" }
    const written = writeWorkspace(mcpPluginTargetPath(), server, { ...global.value, cwd: input.folder })
    if (!written.ok) return { kind: "failed", detail: written.reason }
    reload({ origin: "connector-workspace", scope: "global", items: [{ id: `mcp:${server}`, scope: "global" }], reason: `connector ${server} working directory changed` })
    return { kind: "cwd" }
  }
  const project = projectDirectoryIdentity(input.identity.directory)
  if (project.status !== "project") return { kind: "location" }
  const result = withProjectDirectoryIdentity(project, () => {
    const file = safeResolveInCodePuppy(project.directory, "codepuppy.jsonc")
    if (!file) return { kind: "failed" as const, detail: "Project configuration identity cannot be confirmed" }
    const leaf = readMcpLeafStrict(server, file)
    if (!leaf.ok) return { kind: "failed" as const, detail: leaf.reason }
    if (!explicit(leaf.value)) return { kind: "location" as const }
    const written = writeWorkspace(file, server, { ...leaf.value, cwd: input.folder })
    return written.ok ? { kind: "cwd" as const } : { kind: "failed" as const, detail: written.reason }
  })
  if (!result.ok) return { kind: "failed", detail: result.reason }
  if (result.value.kind === "cwd") reload({ origin: "connector-workspace", scope: { directory: project.directory }, items: [{ id: `mcp:${server}`, scope: "project" }], reason: `connector ${server} working directory changed` })
  return result.value
}

function writeWorkspace(file: string, server: string, leaf: Record<string, unknown>) {
  const before = existsSync(file) ? readFileSync(file, "utf8") : "{}"
  const errors: ParseError[] = []
  parse(before, errors, { allowTrailingComma: true })
  if (errors.length) return { ok: false as const, reason: "Configuration is not valid JSONC" }
  // This explicit edit takes ownership of the project leaf from the generated projection.
  const owned = before.match(/^\/\/ codepuppy-packages:([^\r\n]*)\r?\n/m)
  const text = owned ? before.replace(owned[0], `// codepuppy-packages:${JSON.stringify((JSON.parse(owned[1]!) as string[]).filter(name => name !== server))}\n`) : before
  return writeConfigTextAtomic(file, before, applyEdits(text, modify(text, ["mcp", "servers", server], leaf, { formattingOptions: { tabSize: 2, insertSpaces: true } })))
}
