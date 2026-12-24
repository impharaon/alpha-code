import { isOfficialConnector } from "../official-connector-names"
import { applyMcpWritePolicy } from "../ext-mcp-policy"
import { canonicalJson, KERNEL_REVISION, pluginText, pluginTreeDigest, sha256Hex, type EntryV2, type PluginPackageV2, type SecretNeed, type Text } from "@codepuppy/kernel"
import { isExtensionName } from "../../shared/extension-name"
import { validMcpConfigLeaf } from "../../../../ext/host/shared/plugin-install"
import { validateServer } from "../ext-config"
import { installPackage } from "./packages"
import { packagesStore } from "./service"

/** User-authored MCP definitions are canonical package entries; installer actions never edit user config. */
export async function installCustomMcp(userDataPath: string, name: unknown, leaf: unknown, secretVars: unknown) {
  if (typeof name !== "string" || !isExtensionName(name) || !validMcpConfigLeaf(leaf)) return { ok: false as const, reason: "Invalid connector definition" }
  if (isOfficialConnector(name)) return { ok: false as const, reason: `server name "${name}" is reserved by an official connector recipe` }
  const policy = applyMcpWritePolicy(name, leaf)
  if (!policy.ok) return policy
  const checked = validateServer(leaf)
  if (!checked.ok) return checked
  const id = "mcp:" + name
  const secrets: SecretNeed[] = []
  const values = new Map<string, string>()
  const text = (value: string, label: string, pointer: string, secret: boolean): Text => {
    if (!secret || !value) return pluginText(value)
    const secretId = "secret:" + sha256Hex(new TextEncoder().encode(pointer))
    secrets.push({ id: secretId, componentId: id, label, targets: [] })
    values.set(secretId, value)
    return [{ secret: secretId }]
  }
  const vars = new Set(Array.isArray(secretVars) ? secretVars.filter((value): value is string => typeof value === "string") : [])
  const entry: EntryV2 = leaf.type === "local" ? { id, kind: "mcp", sourceName: name, sourcePath: "connector.json", transport: "stdio", command: leaf.command.map(value => pluginText(value)), environment: Object.fromEntries(Object.entries(leaf.environment ?? {}).map(([key, value]) => [key, text(value, key, "/environment/" + key, vars.has(key))])), ...(leaf.cwd ? { cwd: pluginText(leaf.cwd) } : {}), ...(leaf.timeout ? { timeoutMs: leaf.timeout } : {}), ...(leaf.timeouts ? { timeouts: leaf.timeouts } : {}), ...(leaf.forwardEnvironment ? { forwardEnvironment: leaf.forwardEnvironment } : {}) }
    : { id, kind: "mcp", sourceName: name, sourcePath: "connector.json", transport: leaf.transport ?? "http", url: pluginText(leaf.url), headers: Object.fromEntries(Object.entries(leaf.headers ?? {}).map(([key, value]) => [key, text(value, key, "/headers/" + key, true)])), ...(leaf.oauth === false ? { oauth: false as const } : leaf.oauth ? { oauth: { id: "login:" + id, componentId: id, kind: "mcp-oauth" as const, required: true, serviceId: name, serverUrl: leaf.url, oauth: { ...(leaf.oauth.clientId ? { clientId: leaf.oauth.clientId } : {}), ...(leaf.oauth.clientSecret ? { clientSecret: text(leaf.oauth.clientSecret, "Client secret", "/oauth/clientSecret", true) } : {}), ...(leaf.oauth.scope ? { scopes: leaf.oauth.scope.split(" ") } : {}), ...(leaf.oauth.redirectUri ? { redirectUri: leaf.oauth.redirectUri } : {}) } } } : {}), ...(leaf.timeout ? { timeoutMs: leaf.timeout } : {}), ...(leaf.timeouts ? { timeouts: leaf.timeouts } : {}) }
  const bytes = new TextEncoder().encode(canonicalJson(entry))
  const tree = [{ kind: "file" as const, path: "connector.json", mode: 0o644, bytes: bytes.length, digest: `sha256:${sha256Hex(bytes)}` as const }]
  const manifest: PluginPackageV2 = { schema: "codepuppy.plugin-package.v2", id: "user:" + sha256Hex(new TextEncoder().encode(name)).slice(0, 32), provider: "bundled", name, source: { kind: "created", locator: name }, entries: [entry], secrets, diagnostics: [], ownership: { authored: "user", curated: false, distributed: "third-party", supportTier: "community" }, requires: { kernelRevision: KERNEL_REVISION }, risk: { hostCode: false }, materialization: "copy", tree, treeDigest: pluginTreeDigest(tree) }
  try {
    await installPackage(packagesStore(), userDataPath, { manifest, scope: "global", readFile: async () => bytes, secrets: values, componentNames: new Map([[entry.id, name]]) })
    return { ok: true as const, name }
  } catch (cause) { return { ok: false as const, reason: cause instanceof Error ? cause.message : "Connector could not be saved" } }
}

export async function installCustomAgent(userDataPath: string, name: string, content: string) {
  const entry: EntryV2 = { id: "agent:" + name, kind: "agent", sourceName: name, sourcePath: "agent.md", instruction: pluginText(content, "instruction"), invocation: { fork: false, userInvocable: true, implicitInvocation: true, allowedTools: [], deniedTools: [], arguments: [], argumentSyntax: "literal", paths: [], preloadSkills: [] } }
  const bytes = new TextEncoder().encode(content)
  const tree = [{ kind: "file" as const, path: "agent.md", mode: 0o644, bytes: bytes.length, digest: `sha256:${sha256Hex(bytes)}` as const }]
  const manifest: PluginPackageV2 = { schema: "codepuppy.plugin-package.v2", id: "user:" + sha256Hex(new TextEncoder().encode("agent:" + name)).slice(0, 32), provider: "claude-code", name, source: { kind: "created", locator: name }, entries: [entry], secrets: [], diagnostics: [], ownership: { authored: "user", curated: false, distributed: "third-party", supportTier: "community" }, requires: { kernelRevision: KERNEL_REVISION }, risk: { hostCode: false }, materialization: "copy", tree, treeDigest: pluginTreeDigest(tree) }
  try { await installPackage(packagesStore(), userDataPath, { manifest, scope: "global", readFile: async () => bytes, componentNames: new Map([[entry.id, name]]) }); return { ok: true as const, name } }
  catch (cause) { return { ok: false as const, reason: cause instanceof Error ? cause.message : "Agent could not be installed" } }
}
