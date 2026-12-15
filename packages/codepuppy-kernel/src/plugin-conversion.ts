import { UNAVAILABLE_PLUGIN_HOOKS } from "./plugin-hook-events"
import { PLUGIN_HOOK_EVENTS, pluginRelativePath, pluginText, renderPluginText, pluginOptionEnvironmentName, pluginTreeDigest, validLinkedNode } from "./plugin-package"
import { sha256Hex } from "./sha256"
import { parseJsonc } from "./parsers"
import { parseMarkdown } from "./markdown"
import { KERNEL_REVISION, requiredKernelRevision, validatePluginStructure, containerCommand, parseImageReference, validOpenCodePluginTarget } from "./plugin-package"
import { entrySecretNeeds } from "./package-path-bindings"
import { decodePluginPackageV2 } from "./decoder"

export type { Sha256, RelPath, Json, JsonTemplate, LanguageServer, Source, Provider, TreeNode, LinkedNode, Capture, Text, ToolRule, ModelHint, ArgumentSyntax, SkillDisplay, McpToolDependency, Invocation, SecretNeed, LoginNeed, HookEvent, Hook, EntryV2, Diagnostic, PluginDefaults, PluginPackageV2, CopiedPluginPackage, CommandPluginSource, MarketplaceEntry, MarketplaceInline } from "./plugin-package"
import type { Sha256, RelPath, Json, JsonTemplate, LanguageServer, Source, TreeNode, LinkedNode, Capture, Text, ToolRule, Invocation, McpToolDependency, SkillDisplay, ArgumentSyntax, SecretNeed, LoginNeed, HookEvent, Hook, EntryV2, Diagnostic, PluginDefaults, PluginPackageV2, MarketplaceEntry, MarketplaceInline } from "./plugin-package"

// #335: npm metadata and distributions share this public registry allowlist.
export const PLUGIN_NPM_REGISTRY = "https://registry.npmjs.org"

export class CaptureError extends Error {
  constructor(readonly code: "invalid-path" | "duplicate-path" | "invalid-node" | "read-failed" | "digest-mismatch", readonly path: string) {
    super("Plugin capture " + code + ": " + path)
  }
}

/** Read Markdown metadata while retaining the original Text nodes for invocation-time binding. */
export function pluginInstructionDefinition(instruction: Text): { body: Text; description?: string } {
  const source = instruction.map(part => typeof part === "string" ? part : "").join("")
  const parsed = parseMarkdown(source)
  let header = parsed ? source.length - parsed.content.length : 0
  const body = instruction.flatMap(part => {
    if (!header) return [part]
    if (typeof part !== "string") return []
    const rest = part.slice(header)
    header = Math.max(0, header - part.length)
    return rest ? [rest] : []
  })
  return { body, ...(typeof parsed?.data.description === "string" ? { description: parsed.data.description } : {}) }
}

export function readMarketplace(bytes: Uint8Array, ecosystem: "claude" | "codex"): { name: string; entries: MarketplaceEntry[]; diagnostics: Diagnostic[] } {
  const document: unknown = JSON.parse(decode(bytes))
  if (!object(document) || !Array.isArray(document.plugins)) throw new Error("invalid marketplace definition")
  const diagnostics: Diagnostic[] = []
  const entries = document.plugins.flatMap((entry, index): MarketplaceEntry[] => {
    if (!object(entry) || typeof entry.name !== "string" || !entry.name) {
      diagnostics.push({ path: ecosystem === "codex" ? ".agents/plugins/marketplace.json" : ".claude-plugin/marketplace.json", field: "plugins/" + index, code: "invalid-definition", message: "Marketplace entry has no name" })
      return []
    }
    const fields = ecosystem === "claude" ? Object.fromEntries(ENTRY_MANIFEST_FIELDS.flatMap(key => entry[key] === undefined ? [] : [[key, entry[key] as Json]])) : {}
    const inline: MarketplaceInline | undefined = Object.keys(fields).length || (ecosystem === "claude" && entry.strict === false) ? { strict: entry.strict !== false, fields } : undefined
    return [{ name: entry.name, description: string(entry.description) ?? "", ...(typeof entry.category === "string" ? { category: entry.category } : {}), ...(inline ? { inline } : {}), source: marketplaceSource(ecosystem === "codex" && object(entry.source) && entry.source.source === "local" ? entry.source.path : entry.source) }]
  })
  return { name: string(document.name) ?? "", entries, diagnostics }
}

/** plugin.json fields a Claude marketplace entry may carry that change what is installed (marketplace-reference "Plugin entries"). */
const ENTRY_MANIFEST_FIELDS = ["version", "commands", "agents", "skills", "hooks", "outputStyles", "mcpServers", "lspServers", "userConfig", "experimental"] as const
/** The six component fields strict mode appends to a present plugin.json (themes is not a Code Puppy component). */
const ENTRY_COMPONENT_FIELDS = ["commands", "agents", "skills", "hooks", "outputStyles", "themes"] as const

export type PluginIdentity = Pick<PluginPackageV2, "id" | "ownership">

export type ConvertedPlugin = { package: PluginPackageV2; replacements: ReadonlyMap<RelPath, Uint8Array>; privateCredentials: ReadonlyMap<string, Uint8Array> }
type PluginDefinitions = { package: Omit<Extract<PluginPackageV2, { materialization: "copy" }>, "materialization" | "tree" | "treeDigest" | "id" | "ownership" | "requires" | "risk">; replacements: Map<RelPath, Uint8Array>; privateCredentials: ReadonlyMap<string, Uint8Array> }

/** Validate the captured bytes before interpreting any definition; only sanitized bytes leave the converter. */
export async function convertPluginTree(input: Capture, identity: PluginIdentity): Promise<ConvertedPlugin> {
  if (input.materialization === "link") return convertLinkedPlugin(input, identity)
  const files = new Map<string, Uint8Array>()
  const seen = new Set<string>()
  for (const node of input.nodes) {
    if (!pluginRelativePath(node.path)) throw new CaptureError("invalid-path", node.path)
    if (seen.has(node.path)) throw new CaptureError("duplicate-path", node.path)
    seen.add(node.path)
    if (node.kind !== "symlink" && (!Number.isInteger(node.mode) || node.mode < 0 || node.mode > 0o7777)) throw new CaptureError("invalid-node", node.path)
    if (node.kind !== "file") continue
    const bytes = await input.readFile(node.path).catch(() => { throw new CaptureError("read-failed", node.path) })
    if (!Number.isInteger(node.bytes) || node.bytes < 0 || bytes.length !== node.bytes || sha256(bytes) !== node.digest) throw new CaptureError("digest-mismatch", node.path)
    files.set(node.path, bytes)
  }
  const converted = pluginDefinitions(files, input.source, input.marketplaceEntry)
  const tree = input.nodes.map((node): TreeNode => {
    const replacement = converted.replacements.get(node.path)
    return node.kind === "file" && replacement ? { ...node, bytes: replacement.length, digest: sha256(replacement) } : { ...node }
  })
  return { ...converted, package: packageRequirement({ ...converted.package, ...identity, requires: { kernelRevision: KERNEL_REVISION }, risk: { hostCode: converted.package.entries.some(entry => entry.kind === "opencode-plugin") }, materialization: "copy", tree, treeDigest: pluginTreeDigest(tree) }) }
}

/** Fixed control-definition files the interpreter below reads; a linked directory is never walked beyond them. */
const LINKED_DEFINITION_FILES = [".codepuppy-plugin/connectors.json", "opencode.json", "opencode.jsonc", ".opencode/opencode.json", ".opencode/opencode.jsonc", "plugin.json", ".claude-plugin/plugin.json", ".codex-plugin/plugin.json", "package.json", "SKILL.md", "mcp.json", ".mcp.json", ".app.json", "hooks/hooks.json", "monitors/monitors.json", ".lsp.json", "settings.json"]

/**
 * DESIGN-local-plugin-install §4.16 link: only top-level entries are enumerated; standard entry directories and manifest-declared
 * paths are listed to find the definitions the interpreter actually reads. Other resources stay reachable through the links and are
 * never read or hashed. Link captures come from Claude/Codex marketplaces only, so OpenCode locations are not looked up.
 */
async function convertLinkedPlugin(input: Extract<Capture, { materialization: "link" }>, identity: PluginIdentity): Promise<ConvertedPlugin> {
  const top = new Map<string, LinkedNode>()
  for (const node of input.topLevel) {
    if (!validLinkedNode(node) || node.path.includes("/")) throw new CaptureError("invalid-node", String(node.path))
    if (top.has(node.path)) throw new CaptureError("duplicate-path", node.path)
    top.set(node.path, node)
  }
  const files = new Map<string, Uint8Array>()
  const attempted = new Set<string>()
  const read = async (path: string) => {
    if (attempted.has(path) || !pluginRelativePath(path) || !top.has(path.split("/")[0]!)) return
    attempted.add(path)
    // An absent declaration stays absent; the interpreter reports it as the definition's missing entry.
    const bytes = await input.readFile(path).catch(() => undefined)
    if (bytes) files.set(path, bytes)
  }
  // A top-level component directory may itself be a link (e.g. into the producing tool's bundle); the capture guards where it resolves.
  const walk = async (directory: string, wanted: (path: string) => boolean, nested = true): Promise<void> => {
    const kind = top.get(directory.split("/")[0]!)?.kind
    if (kind !== "directory" && kind !== "symlink") return
    for (const node of await input.readDirectory(directory).catch(() => [])) {
      if (node.kind === "directory" && nested) await walk(node.path, wanted)
      if (node.kind === "file" && wanted(node.path)) await read(node.path)
    }
  }
  const skill = (path: string) => path.endsWith("/SKILL.md") || path.endsWith("/agents/openai.yaml")
  for (const path of LINKED_DEFINITION_FILES) await read(path)
  for (const node of input.topLevel) if (node.kind === "directory") await read(node.path + "/SKILL.md")
  await walk("skills", skill)
  await walk(".agents/skills", skill)
  await walk("commands", path => path.endsWith(".md"))
  await walk("agents", path => path.endsWith(".md"))
  let styleRoots: string[] | undefined
  const manifests = ["plugin.json", ".claude-plugin/plugin.json", ".codex-plugin/plugin.json"].map(path => (() => { try { return files.has(path) ? parseJson(files.get(path)!, false) : undefined } catch { return undefined } })())
  for (const manifest of [...manifests, input.marketplaceEntry?.fields]) {
    if (!object(manifest)) continue
    for (const root of declaredPaths(manifest.skills, "", "skills", [])) await walk(root, skill)
    for (const field of ["commands", "agents"] as const) for (const root of declaredPaths(manifest[field], "", field, [])) {
      if (root.endsWith(".md")) await read(root)
      else await walk(root, path => path.endsWith(".md"))
    }
    if (manifest.outputStyles !== undefined) (styleRoots ??= []).push(...declaredPaths(manifest.outputStyles, "", "outputStyles", []))
  }
  // Output styles: Markdown files directly inside output-styles/, or inside (or named by) the manifest's outputStyles paths.
  for (const root of styleRoots ?? ["output-styles"]) {
    if (root.endsWith(".md")) await read(root)
    await walk(root, path => path.endsWith(".md"), false)
  }
  // Language server file declarations and the root settings.json agent are read through LINKED_DEFINITION_FILES and missing-entry.
  for (;;) {
    // Same path order as a sorted directory walk, so a linked package's entry order does not depend on lookup order.
    const converted = pluginDefinitions(new Map([...files].sort(([left], [right]) => left < right ? -1 : left > right ? 1 : 0)), input.source, input.marketplaceEntry)
    const missing = converted.package.diagnostics.flatMap(item => item.code === "missing-entry" && !attempted.has(item.path) ? [item.path] : [])
    if (!missing.length) return { ...converted, package: packageRequirement({ ...converted.package, ...identity, requires: { kernelRevision: KERNEL_REVISION }, risk: { hostCode: converted.package.entries.some(entry => entry.kind === "opencode-plugin") }, materialization: "link", link: { bindingId: input.bindingId, topLevel: [...input.topLevel] } }) }
    for (const path of missing) await read(path)
    for (const path of missing) attempted.add(path)
  }
}

/** The one interpretation of a plugin's control definitions, shared by copied and linked captures. */
function pluginDefinitions(files: ReadonlyMap<string, Uint8Array>, source: Source, entry?: MarketplaceInline): PluginDefinitions {
  const diagnostics: Diagnostic[] = []
  const documents = new Map<string, Record<string, unknown>>()
  const json = (path: string) => {
    const known = documents.get(path)
    if (known) return known
    const bytes = files.get(path)
    if (!bytes) { diagnostics.push({ path, code: "missing-entry", message: "Declared file is missing" }); return }
    const parsed = (() => { try { return parseJson(bytes, path.endsWith(".jsonc")) } catch { diagnostics.push({ path, code: "invalid-definition", message: "JSON definition could not be parsed" }); return undefined } })()
    if (!object(parsed)) { diagnostics.push({ path, code: "invalid-definition", message: "Definition is not a JSON object" }); return }
    documents.set(path, parsed)
    return parsed
  }
  const portable = files.has("plugin.json") ? json("plugin.json") : undefined
  const claude = files.has(".claude-plugin/plugin.json") ? json(".claude-plugin/plugin.json") : undefined
  const codexManifest = files.has(".codex-plugin/plugin.json") ? json(".codex-plugin/plugin.json") : undefined
  const opencode = source.ecosystem === "opencode" || (!source.ecosystem && !portable && !claude && !codexManifest && ([...files.keys()].some(path => /^(?:\.opencode\/|opencode\.jsonc?$)/.test(path)) || files.has("package.json")))
  const codex = !opencode && (source.ecosystem === "codex" || (!source.ecosystem && (!!portable || !claude && !!codexManifest)))
  const manifestPath = opencode ? "package.json" : codex ? portable ? "plugin.json" : ".codex-plugin/plugin.json" : ".claude-plugin/plugin.json"
  // A Claude marketplace entry is the manifest when the plugin has no plugin.json of its own; otherwise strict mode appends its
  // component fields (or reports the conflict) and its mcpServers/lspServers/userConfig do not apply.
  const ENTRY_PATH = ".claude-plugin/marketplace.json"
  const entryAlone = !!entry && !opencode && !codex && !claude && !portable
  const entryComponents = entry && !entryAlone && !opencode && !codex ? Object.fromEntries(ENTRY_COMPONENT_FIELDS.flatMap(key => entry.fields[key] === undefined ? [] : [[key, entry.fields[key]]])) : {}
  if (entry && !entry.strict && Object.keys(entryComponents).length) diagnostics.push({ path: ENTRY_PATH, code: "invalid-definition", message: "Plugin has conflicting manifests: both plugin.json and marketplace entry specify components" })
  const appended = entry?.strict && Object.keys(entryComponents).length ? entryComponents : undefined
  const primary = opencode ? files.has("package.json") ? json("package.json") : undefined : codex ? portable ?? codexManifest : claude ?? (entryAlone ? entry!.fields : undefined)
  const secondary = opencode ? undefined : codex ? portable ? claude : undefined : portable
  const manifest = primary || secondary ? { ...secondary, ...primary } : undefined
  const manifests = [{ path: codex ? ".claude-plugin/plugin.json" : "plugin.json", value: secondary }, { path: entryAlone ? ENTRY_PATH : manifestPath, value: primary }, { path: ENTRY_PATH, value: appended }].filter(item => !!item.value) as { path: string; value: Record<string, unknown> }[]
  if (entryAlone || appended) documents.set(ENTRY_PATH, JSON.parse(JSON.stringify(entryAlone ? entry!.fields : appended)) as Record<string, unknown>)
  const options: Record<string, import("./plugin-package").PluginOption> = Object.create(null)
  const optionNeeds = new Map<string, SecretNeed>()
  const optionCredentials = new Map<string, Uint8Array>()
  const optionChanged = new Set<string>()
  for (const source of manifests) if (object(source.value?.userConfig)) for (const [key, value] of Object.entries(source.value.userConfig)) {
    if (!object(value) || !["string", "number", "boolean"].includes(String(value.type)) || value.default !== undefined && (typeof value.default !== value.type || typeof value.default === "number" && !Number.isFinite(value.default))) {
      diagnostics.push({ path: source.path, field: "/userConfig/" + escapePointer(key), code: "invalid-definition", message: "Invalid plugin option type or default" }); continue
    }
    const secret = value.sensitive === true ? credentialNeed(key, { componentId: "$package", file: source.path, pointer: "/userConfig/" + escapePointer(key) + "/default", sensitive: true, needs: optionNeeds, credentials: optionCredentials, replace: () => {} }, value.default === undefined ? undefined : String(value.default)) : undefined
    options[key] = { type: value.type as "string" | "number" | "boolean", title: string(value.title) ?? key, description: string(value.description) ?? "", required: value.required === true, sensitive: value.sensitive === true, ...(value.default === undefined ? {} : { default: secret ? { secret } : value.default as string | number | boolean }) }
    if (secret && value.default !== undefined) { replacePointer(documents.get(source.path)!, "/userConfig/" + escapePointer(key) + "/default", "{secret:" + secret + "}"); optionChanged.add(source.path) }
  }
  const optionEnvironment = new Map<string, string[]>()
  for (const key of Object.keys(options)) {
    const name = pluginOptionEnvironmentName(key)
    optionEnvironment.set(name, [...(optionEnvironment.get(name) ?? []), key])
  }
  for (const [name, keys] of optionEnvironment) if (keys.length > 1) diagnostics.push({ path: manifestPath, field: "/userConfig", code: "invalid-definition", message: "Plugin option environment name is ambiguous: " + name })
  if (codex && files.has(".app.json")) {
    const apps = json(".app.json")
    if (object(apps?.apps)) for (const [name, app] of Object.entries(apps.apps)) {
      if (object(app) && typeof app.id === "string") diagnostics.push({ path: ".app.json", field: "/apps/" + escapePointer(name), code: "unresolved-app-id", message: "An application identifier is not an MCP definition" })
    }
  }
  const entries: EntryV2[] = []
  const scopedHooks: { path: string; value: unknown; scope: Hook["scope"] }[] = []
  const dependencyDefinitions: { name: string; path: string; pointer: string; value: unknown }[] = []
  // Codex's own skill location is .agents/skills; a manifestless tree may use it too.
  const roots = opencode ? ["skills", "skill", ".opencode/skills", ".opencode/skill"] : ["skills", ...(codex || !manifest ? [".agents/skills"] : []), ...manifests.flatMap(item => declaredPaths(item.value?.skills, item.path, "skills", diagnostics))]
  const loose = !manifest && !opencode ? [...files.keys()].filter(path => /^[^/]+\/SKILL\.md$/.test(path)) : []
  const skillFiles = [...files.keys()].filter((path) => path === "SKILL.md" || (loose.length === 1 && path === loose[0]) || roots.some((root) => path.startsWith(root + "/") && path.endsWith("/SKILL.md")))
  for (const path of skillFiles) {
    const instruction = decode(files.get(path)!)
    const parsed = parseMarkdown(instruction)
    if (!parsed || !object(parsed.data)) { diagnostics.push({ path, code: "invalid-definition", message: "Skill frontmatter is invalid" }); continue }
    const data: Record<string, unknown> = parsed.data
    const directory = path === "SKILL.md" ? "" : path.slice(0, -"/SKILL.md".length)
    const name = string(data.name) ?? directory.split("/").at(-1) ?? source.entryName ?? "skill"
    const sidecarPath = (directory ? directory + "/" : "") + "agents/openai.yaml"
    const sidecar = codex && files.has(sidecarPath) ? parseMarkdown("---\n" + decode(files.get(sidecarPath)!) + "\n---") : undefined
    if (codex && files.has(sidecarPath) && !sidecar) diagnostics.push({ path: sidecarPath, code: "invalid-definition", message: "Skill YAML could not be parsed" })
    const yaml: Record<string, unknown> = sidecar?.data ?? {}
    const policy = object(yaml.policy) ? yaml.policy : {}
    const dependencies: McpToolDependency[] = object(yaml.dependencies) && Array.isArray(yaml.dependencies.tools) ? yaml.dependencies.tools.flatMap((value): McpToolDependency[] => {
      if (!object(value) || value.type !== "mcp" || typeof value.value !== "string") return []
      const transport = value.transport === "sse" ? "sse" : value.transport === "stdio" ? "stdio" : ["http", "streamable_http", "streamable-http"].includes(String(value.transport)) ? "http" : undefined
      if (typeof value.url === "string" && transport !== "stdio") dependencyDefinitions.push({ name: value.value, path: sidecarPath, pointer: "/dependencies/tools", value: { type: transport ?? "http", url: value.url } })
      return [{ type: "mcp", value: value.value, ...(typeof value.description === "string" ? { description: value.description } : {}), ...(transport ? { transport } : {}), ...(typeof value.url === "string" ? { url: pluginText(value.url) } : {}) }]
    }) : []
    const display: SkillDisplay = typeof data.description === "string" ? { shortDescription: data.description } : {}
    if (object(yaml.interface)) for (const [source, target] of [["display_name", "displayName"], ["short_description", "shortDescription"], ["icon_small", "iconSmall"], ["icon_large", "iconLarge"], ["brand_color", "brandColor"], ["default_prompt", "defaultPrompt"]] as const) {
      const value = yaml.interface[source]
      if (typeof value !== "string") continue
      if (source.startsWith("icon_") && !pluginRelativePath(value.replace(/^\.\//, ""))) { diagnostics.push({ path: sidecarPath, field: "interface/" + source, code: "invalid-definition", message: "Skill icon must be relative to its skill directory" }); continue }
      display[target] = source.startsWith("icon_") ? value.replace(/^\.\//, "") : value
    }
    if (data.hooks !== undefined) scopedHooks.push({ path, value: data.hooks, scope: { kind: "skill", entryId: "skill:" + path } })
    entries.push({ kind: "skill", id: "skill:" + path, sourcePath: path, sourceName: name, directory, instruction: pluginText(instruction, "instruction"), invocation: invocation({ ...data, allow_implicit_invocation: data.allow_implicit_invocation === false || policy.allow_implicit_invocation === false ? false : true }, opencode ? "opencode" : codex ? "literal" : "claude", path, diagnostics), display, dependencies, mcpDependencies: [...new Set([...dependencies.map(item => item.value), ...(object(data.dependencies) ? strings(data.dependencies.mcp) : [])])] })
  }
  const definitions: { name: string; path: string; pointer: string; value: unknown }[] = []
  const addServers = (path: string, map: Record<string, unknown>, pointer: string) => {
    const wrapped = object(map.mcpServers)
    const servers = wrapped ? map.mcpServers : map
    if (!object(servers)) return
    for (const [name, value] of Object.entries(servers)) definitions.push({ name, path, pointer: pointer + (wrapped ? "/mcpServers" : "") + "/" + escapePointer(name), value })
  }
  for (const path of ["mcp.json", ".mcp.json"]) if (files.has(path)) { const root = json(path); if (root) addServers(path, root, "") }
  for (const item of manifests) {
    if (object(item.value?.mcpServers)) addServers(item.path, item.value.mcpServers, "/mcpServers")
    const extension = object(item.value?.extensions) && object(item.value.extensions["com.openai"]) ? item.value.extensions["com.openai"] : undefined
    for (const path of [...declaredPaths(item.value?.mcpServers, item.path, "mcpServers", diagnostics, true), ...declaredPaths(extension?.mcpServers, item.path, "extensions/com.openai/mcpServers", diagnostics, true)]) {
      const definition = json(path); if (definition) addServers(path, definition, "")
    }
  }
  if (opencode) {
    for (const path of ["opencode.json", "opencode.jsonc", ".opencode/opencode.json", ".opencode/opencode.jsonc"]) {
      if (!files.has(path)) continue
      const config = json(path)
      // OpenCode 2 nests servers under mcp.servers beside mcp.timeout; the earlier spelling keys servers directly under mcp.
      const mcp = object(config?.mcp) ? config.mcp : undefined
      if (mcp && object(mcp.servers) && mcp.servers.type !== "local" && mcp.servers.type !== "remote") for (const [name, value] of Object.entries(mcp.servers)) definitions.push({ name, path, pointer: "/mcp/servers/" + escapePointer(name), value })
      if (mcp) for (const [name, value] of Object.entries(mcp)) if ((name !== "servers" && name !== "timeout") || object(value) && (value.type === "local" || value.type === "remote")) definitions.push({ name, path, pointer: "/mcp/" + escapePointer(name), value })
    }
    const modules = new Map([...files.keys()].filter((path) => /^(?:\.opencode\/)?plugins?\/.+\.(?:js|mjs|cjs|ts)$/.test(path)).map((path) => [path, path.split("/").at(-1)!.replace(/\.[^.]+$/, "")]))
    const exports = object(manifest?.exports) ? manifest.exports["."] : undefined
    const declared = [manifest?.main, ...(object(exports) ? [exports.import, exports.default] : [exports])]
    for (const entry of declared) {
      if (typeof entry !== "string") continue
      const path = entry.replace(/^\.\//, "")
      if (!pluginRelativePath(path)) { diagnostics.push({ path: "package.json", code: "invalid-definition", message: "Native module entry is not a relative tree path" }); continue }
      if (!files.has(path)) { diagnostics.push({ path, code: "missing-entry", message: "Native module entry is missing" }); continue }
      modules.set(path, string(manifest?.name) ?? path.split("/").at(-1)!.replace(/\.[^.]+$/, ""))
    }
    for (const [path, sourceName] of modules) {
      const target = source.kind === "npm"
        ? { kind: "npm", package: source.locator, version: source.version, integrity: source.integrity }
        : { kind: "file", entry: path }
      if (!validOpenCodePluginTarget(target)) {
        diagnostics.push({ path, code: "invalid-definition", sourceName, message: "OpenCode npm plugin requires an exact version and sha512 integrity" })
        continue
      }
      entries.push({ kind: "opencode-plugin", id: "opencode-plugin:" + path, sourcePath: path, sourceName, target })
    }
  }
  // Manifest commands/agents paths (files or directories) supplement the default commands/ and agents/ directories.
  const componentRoots = (field: "agents" | "commands") => [field, ...manifests.flatMap(item => declaredPaths(item.value?.[field], item.path, field, diagnostics))]
  const declared = opencode ? [] : [...componentRoots("agents").map(root => ["agent", root] as const), ...componentRoots("commands").map(root => ["command", root] as const)]
  for (const [path, bytes] of files) {
    const located = opencode
      ? (() => { const match = path.match(/^(?:\.opencode\/)?(agents?|commands?)\/(.+)\.md$/); return match ? { kind: match[1]!.startsWith("agent") ? "agent" as const : "command" as const, sourceName: match[2]! } : undefined })()
      : declared.flatMap(([kind, root]) => path === root && root.endsWith(".md") ? [{ kind, sourceName: root.split("/").at(-1)!.slice(0, -".md".length) }]
        : path.startsWith(root + "/") && path.endsWith(".md") ? [{ kind, sourceName: path.slice(root.length + 1, -".md".length) }] : [])[0]
    if (!located) continue
    const instruction = decode(bytes)
    const parsed = parseMarkdown(instruction)
    if (!parsed) { diagnostics.push({ path, code: "invalid-definition", message: "Markdown definition is invalid" }); continue }
    const kind = located.kind
    if (kind === "agent" && parsed.data.hooks !== undefined) scopedHooks.push({ path, value: parsed.data.hooks, scope: { kind, entryId: kind + ":" + path } })
    entries.push({ kind, id: kind + ":" + path, sourcePath: path, sourceName: located.sourceName, ...(typeof parsed.data.title === "string" ? { display: { displayName: parsed.data.title } } : {}), instruction: pluginText(instruction, "instruction"), invocation: invocation(parsed.data, kind === "agent" ? "literal" : opencode ? "opencode" : codex ? "codex" : "claude", path, diagnostics) })
  }
  const defaults: PluginDefaults = {}
  const hookFiles = new Set<string>()
  let hookOrder = 0
  const addHooks = (path: string, value: unknown, scope: Hook["scope"], replaced?: ReadonlySet<string>): void => {
    if (path === ENTRY_PATH && !object(value)) { diagnostics.push({ path, field: "/hooks", code: "unsupported-host-capability", message: "Hooks in a marketplace entry must be an inline object" }); return }
    if (typeof value === "string") {
      const file = value.replace(/^\.\//, "")
      if (!pluginRelativePath(file)) { diagnostics.push({ path, code: "invalid-definition", message: "Hook file must be package-relative" }); return }
      const key = JSON.stringify([file, scope])
      if (hookFiles.has(key)) return
      hookFiles.add(key)
      addHooks(file, json(file), scope, replaced)
      return
    }
    if (Array.isArray(value)) { for (const item of value) addHooks(path, item, scope, replaced); return }
    if (!object(value)) { diagnostics.push({ path, code: "invalid-definition", message: "Hook definition must be an object" }); return }
    if (value.modules !== undefined) diagnostics.push({ path, code: "unsupported-host-capability", message: "In-process Claude hook modules require the Claude UI host" })
    const events = object(value.hooks) ? value.hooks : value
    for (const [name, groups] of Object.entries(events)) {
      if (name === "modules" || name === "description" || replaced?.has(name)) continue
      const event = PLUGIN_HOOK_EVENTS.find(event => event === name)
      if (!event || !Array.isArray(groups)) { diagnostics.push({ path, sourceName: name, code: "invalid-definition", message: "Hook event definition is invalid" }); continue }
      for (const [groupIndex, group] of groups.entries()) {
        if (!object(group) || !Array.isArray(group.hooks)) { diagnostics.push({ path, sourceName: name, code: "invalid-definition", message: "Hook group is invalid" }); continue }
        for (const [index, handler] of group.hooks.entries()) {
          const invalid = (message: string) => diagnostics.push({ path, sourceName: name, code: "invalid-definition", message })
          if (!object(handler) || !["command", "prompt"].includes(String(handler.type))) { diagnostics.push({ path, sourceName: name, code: "unsupported-host-capability", message: "Hook handler protocol is unsupported" }); continue }
          if (handler.timeout !== undefined && (typeof handler.timeout !== "number" || !Number.isFinite(handler.timeout) || handler.timeout <= 0)) { invalid("Hook timeout must be positive"); continue }
          const base = { event, ...(typeof group.matcher === "string" ? { matcher: group.matcher } : {}), ...(typeof handler.if === "string" ? { if: handler.if } : {}), timeoutSeconds: typeof handler.timeout === "number" ? handler.timeout : handler.type === "prompt" ? 30 : 600, onFailure: handler.onFailure === "block" ? "block" as const : "continue" as const, order: hookOrder++, scope }
          const id = "hook:" + path + "#" + (scope.kind === "package" ? "" : scope.entryId + "/") + event + "/" + groupIndex + "/" + index
          if (handler.type === "command") {
            if (typeof handler.command !== "string" || handler.args !== undefined && (!Array.isArray(handler.args) || !handler.args.every(arg => typeof arg === "string"))) { invalid("Hook command or arguments are invalid"); continue }
            entries.push({ kind: "hook", id, sourcePath: path, sourceName: event, hook: { ...base, type: "command", command: pluginText(handler.command), ...(Array.isArray(handler.args) ? { args: handler.args.map(arg => pluginText(String(arg))) } : {}), async: handler.async === true, asyncRewake: handler.asyncRewake === true } })
          }
          if (handler.type === "prompt") {
            if (!["PreToolUse", "PermissionRequest", "PostToolUse", "PostToolUseFailure", "PostToolBatch", "UserPromptSubmit", "UserPromptExpansion", "Stop", "SubagentStop", "PermissionDenied", "TaskCreated", "TaskCompleted", "TeammateIdle"].includes(event)) { diagnostics.push({ path, sourceName: name, code: "unsupported-host-capability", message: "Prompt hooks have no source protocol for this event" }); continue }
            if (typeof handler.prompt !== "string") { invalid("Hook prompt is missing"); continue }
            entries.push({ kind: "hook", id, sourcePath: path, sourceName: event, hook: { ...base, type: "prompt", prompt: pluginText(handler.prompt, "instruction"), ...(sourceModel(handler.model) ? { model: sourceModel(handler.model) } : {}), continueOnBlock: handler.continueOnBlock === true } })
          }
          if (Object.hasOwn(UNAVAILABLE_PLUGIN_HOOKS, event)) diagnostics.push({ path, sourceName: name, code: "unavailable-trigger", message: UNAVAILABLE_PLUGIN_HOOKS[event as keyof typeof UNAVAILABLE_PLUGIN_HOOKS] })
        }
      }
    }
  }
  if (!opencode) {
    // A strict entry's hook matchers replace plugin.json's per event (marketplace-reference "Strict mode").
    const entryHooks = object(appended?.hooks) ? appended.hooks : undefined
    const replaced = entryHooks ? new Set(Object.keys(object(entryHooks.hooks) ? entryHooks.hooks : entryHooks)) : undefined
    if (files.has("hooks/hooks.json")) addHooks("hooks/hooks.json", "hooks/hooks.json", { kind: "package" }, replaced)
    for (const item of manifests) if (item.value?.hooks !== undefined) addHooks(item.path, item.value.hooks, { kind: "package" }, item.value === appended ? undefined : replaced)
    for (const source of scopedHooks) addHooks(source.path, source.value, source.scope)
    const monitorSources = manifests.flatMap(item => object(item.value?.experimental) && item.value.experimental.monitors !== undefined ? [{ path: item.path, value: item.value.experimental.monitors }] : [])
    if (!monitorSources.length && files.has("monitors/monitors.json")) monitorSources.push({ path: "monitors/monitors.json", value: "monitors/monitors.json" })
    const monitors = new Map<string, Extract<EntryV2, { kind: "monitor" }>>()
    for (const source of monitorSources) {
      const path = typeof source.value === "string" ? source.value.replace(/^\.\//, "") : source.path
      if (!pluginRelativePath(path)) { diagnostics.push({ path: source.path, code: "invalid-definition", message: "Monitor file must be package-relative" }); continue }
      if (typeof source.value === "string" && !files.has(path)) { diagnostics.push({ path, code: "missing-entry", message: "Declared monitor file is missing" }); continue }
      const values: unknown = typeof source.value === "string" ? (() => { try { return parseJson(files.get(path)!, false) } catch { return undefined } })() : source.value
      if (!Array.isArray(values)) { diagnostics.push({ path, code: "invalid-definition", message: "Monitor definition must be an array" }); continue }
      for (const value of values) {
        if (!object(value) || typeof value.name !== "string" || !value.name || typeof value.description !== "string" || typeof value.command !== "string" || value.when !== undefined && value.when !== "always" && (typeof value.when !== "string" || !/^on-skill-invoke:.+/.test(value.when))) { diagnostics.push({ path, code: "invalid-definition", message: "Monitor name, command, description or trigger is invalid" }); continue }
        monitors.set(value.name, { kind: "monitor", id: "monitor:" + path + "#" + value.name, sourcePath: path, sourceName: value.name, command: pluginText(value.command), description: value.description, when: typeof value.when === "string" && value.when.startsWith("on-skill-invoke:") ? { kind: "skill", sourceName: value.when.slice("on-skill-invoke:".length) } : { kind: "always" } })
      }
    }
    entries.push(...monitors.values())
    // Root .lsp.json first, then each manifest declaration in order; the selected manifest is last and wins a shared name.
    const servers = new Map<string, Extract<EntryV2, { kind: "lsp" }>>()
    const addLanguageServers = (path: string, value: unknown, pointer: string): void => {
      if (typeof value === "string") {
        const file = value.replace(/^\.\//, "")
        if (!pluginRelativePath(file)) { diagnostics.push({ path, field: pointer, code: "invalid-definition", message: "Language server file must be package-relative" }); return }
        const definition = json(file)
        if (definition) addLanguageServers(file, definition, "")
        return
      }
      if (Array.isArray(value)) { value.forEach((item, index) => addLanguageServers(path, item, pointer + "/" + index)); return }
      if (!object(value)) { diagnostics.push({ path, field: pointer, code: "invalid-definition", message: "Language server definition must be an object" }); return }
      for (const [name, definition] of Object.entries(value)) {
        const field = pointer + "/" + escapePointer(name)
        const server = languageServer(definition)
        if (!server) { diagnostics.push({ path, field, sourceName: name, code: "invalid-definition", message: "Language server command, extensions or protocol fields are invalid" }); continue }
        servers.set(name, { kind: "lsp", id: "lsp:" + path + "#" + name, sourcePath: path, sourceName: name, server })
      }
    }
    if (files.has(".lsp.json")) addLanguageServers(".lsp.json", ".lsp.json", "")
    for (const item of manifests) if (item.value?.lspServers !== undefined) addLanguageServers(item.path, item.value.lspServers, "/lspServers")
    entries.push(...servers.values())
    // A declared outputStyles path replaces output-styles/; each Markdown file directly inside it is one style.
    const styleRoots = manifests.some(item => item.value?.outputStyles !== undefined) ? manifests.flatMap(item => declaredPaths(item.value?.outputStyles, item.path, "outputStyles", diagnostics)) : ["output-styles"]
    for (const path of [...files.keys()].filter(path => path.endsWith(".md") && styleRoots.some(root => path === root || path.startsWith(root + "/") && !path.slice(root.length + 1).includes("/")))) {
      const source = decode(files.get(path)!)
      const parsed = parseMarkdown(source)
      if (!parsed || !object(parsed.data)) { diagnostics.push({ path, code: "invalid-definition", message: "Output style frontmatter is invalid" }); continue }
      entries.push({ kind: "output-style", id: "output-style:" + path, sourcePath: path, sourceName: string(parsed.data.name) ?? path.split("/").at(-1)!.slice(0, -".md".length), ...(typeof parsed.data.description === "string" ? { description: parsed.data.description } : {}), instruction: pluginText(source, "instruction"), keepCodingInstructions: parsed.data["keep-coding-instructions"] === true })
    }
    // Only the package root settings.json holds plugin defaults; .claude/settings.json is ordinary project configuration.
    for (const [key, value] of Object.entries(files.has("settings.json") ? json("settings.json") ?? {} : {})) {
      if (key !== "agent") { diagnostics.push({ path: "settings.json", field: "/" + escapePointer(key), code: "unsupported-setting", message: "Plugin setting is not applied by Claude Code" }); continue }
      const target = typeof value === "string" ? entries.find(entry => entry.kind === "agent" && (entry.sourcePath === value.replace(/^\.\//, "") || entry.sourceName === value)) : undefined
      if (target) defaults.agent = target.id
      else diagnostics.push({ path: "settings.json", field: "/agent", code: "missing-entry", message: "Default agent is not an agent of this package" })
    }
  }
  definitions.push(...dependencyDefinitions.filter(item => !definitions.some(existing => existing.name === item.name)))
  const unique = [...new Map(definitions.map((definition) => [definition.path + "#" + definition.pointer, definition])).values()]
  const winners = new Map(unique.map((definition) => [definition.name, definition]))
  const sidecarPath = ".codepuppy-plugin/connectors.json"
  const sidecar = files.has(sidecarPath) ? json(sidecarPath) : undefined
  if (sidecar && (sidecar.schemaVersion !== 1 || !object(sidecar.connectors))) diagnostics.push({ path: sidecarPath, code: "invalid-definition", message: "Invalid connector metadata" })
  const connectorMetadata = sidecar?.schemaVersion === 1 && object(sidecar.connectors) ? sidecar.connectors : {}
  const needs = optionNeeds
  const credentials = optionCredentials
  const changed = optionChanged
  for (const definition of unique) {
    const winner = winners.get(definition.name)!
    const id = "mcp:" + definition.name
    const metadata = connectorMetadata[definition.name]
    const auth = object(metadata) && validConnectorMetadata(metadata) && object(metadata.auth) ? metadata.auth : undefined
    if (object(definition.value) && auth) {
      if (auth.mode === "none" || auth.mode === "secret") definition.value.oauth = false
      if (auth.mode === "oauth") definition.value.oauth = object(definition.value.oauth) ? definition.value.oauth : {}
      if (auth.mode === "secret") {
        const field = typeof auth.header === "string" ? "headers" : definition.value.type === "local" ? "environment" : "env"
        const key = typeof auth.header === "string" ? auth.header : auth.env
        if (typeof key === "string") {
          if (!object(definition.value[field])) definition.value[field] = {}
          const values = definition.value[field] as Record<string, unknown>
          if (values[key] === undefined) values[key] = "${" + key + "}"
        }
      }
    }
    const text = (value: string, pointer: string, sensitive = false) => credentialText(value, {
      componentId: id, file: definition.path, pointer, sensitive: sensitive || Boolean(auth?.mode === "secret" && [typeof auth.header === "string" ? auth.header : auth.env].some(key => typeof key === "string" && pointer.endsWith("/" + escapePointer(key)))), needs, credentials,
      replace: (replacement) => { replacePointer(documents.get(definition.path)!, pointer, replacement); changed.add(definition.path) },
    })
    const entry = mcpEntry(definition, id, text)
    if (!entry) { diagnostics.push({ path: definition.path, field: definition.pointer, code: "invalid-definition", message: "MCP definition has invalid connection fields" }); continue }
    if (winner === definition) entries.push(entry)
  }
  for (const [file, document] of documents) {
    const visit = (value: unknown, pointer: string) => {
      if (typeof value === "string") for (const part of pluginText(value)) {
        if (typeof part === "string" || !("option" in part) || !options[part.option]?.sensitive) continue
        credentialNeed(part.option, { componentId: "$package", file, pointer, sensitive: true, needs, credentials, replace: () => {} })
      }
      if (Array.isArray(value)) value.forEach((child, index) => visit(child, pointer + "/" + index))
      else if (object(value)) for (const [key, child] of Object.entries(value)) visit(child, pointer + "/" + escapePointer(key))
    }
    visit(document, "")
  }
  for (const entry of entries) {
    if (entry.kind !== "mcp") continue
    const metadata = connectorMetadata[entry.sourceName]
    if (metadata === undefined) continue
    try {
      if (!object(metadata) || !validConnectorMetadata(metadata)) throw Error("Invalid connector metadata")
      const candidate = structuredClone(entry)
      applyConnectorMetadata(candidate, metadata, needs, options)
      if (!validatePluginStructure(candidate, "entry").valid) throw Error("Invalid connector metadata")
      Object.assign(entry, candidate)
    } catch { diagnostics.push({ path: sidecarPath, field: "/connectors/" + escapePointer(entry.sourceName), code: "invalid-definition", message: "Invalid connector metadata" }) }
  }
  const replacements = new Map<string, Uint8Array>([...changed].filter(path => files.has(path)).map((path) => [path, new TextEncoder().encode(JSON.stringify(documents.get(path), null, 2) + "\n")]))
  return {
    package: {
      schema: "codepuppy.plugin-package.v2", provider: opencode ? "opencode" : codex ? "codex" : !manifest && files.has("SKILL.md") ? "skill" : "claude-code",
      name: packageName(string(manifest?.name) ?? source.entryName ?? entries.find((entry) => entry.kind === "skill")?.sourceName ?? source.pluginPath?.split("/").at(-1) ?? "plugin"),
      ...(typeof (manifest?.version ?? source.version) === "string" ? { version: String(manifest?.version ?? source.version) } : {}), ...(typeof manifest?.description === "string" ? { description: manifest.description } : {}),
      source, entries, secrets: [...needs.values()], options, defaults, diagnostics,
    },
    replacements, privateCredentials: credentials,
  }
}

function packageName(value: string): string {
  return value.replace(/[^a-zA-Z0-9._-]/g, "-").replace(/^[^a-zA-Z0-9]+/, "").slice(0, 64) || "plugin"
}

/** Registry definitions are sanitized before their exact server.json bytes are materialized. */
export function convertMcpServerDefinition(input: Json, source: Source, identity: PluginIdentity): ConvertedPlugin {
  const server = structuredClone(input)
  const name = (object(server) ? string(server.name) : undefined) ?? source.serverName ?? "mcp"
  const sourceName = name.split("/").at(-1)!
  const id = "mcp:server.json#" + sourceName
  const needs = new Map<string, SecretNeed>()
  const credentials = new Map<string, Uint8Array>()
  const entries: EntryV2[] = []
  const diagnostics: Diagnostic[] = []
  const fieldText = (field: Record<string, unknown>, pointer: string, label: string): Text => {
    const context: CredentialContext = { componentId: id, file: "server.json", pointer, sensitive: field.isSecret === true, needs, credentials, replace: value => { field.value = value; delete field.default } }
    const value = field.value ?? field.default
    if (typeof value !== "string") {
      const secret = credentialNeed(label, context)
      context.replace("{secret:" + secret + "}")
      return [{ secret }]
    }
    if (!object(field.variables)) return credentialText(value, context)
    const parts: Text[number][] = []
    const sanitized: string[] = []
    let offset = 0
    for (const match of value.matchAll(/\{([^{}]+)\}/g)) {
      if (match.index > offset) parts.push(...pluginText(value.slice(offset, match.index)))
      sanitized.push(value.slice(offset, match.index))
      const variable = field.variables[match[1]!]
      const fallback = object(variable) ? string(variable.value ?? variable.default) : undefined
      let replacement = match[0]
      if (fallback !== undefined && object(variable)) parts.push(...credentialText(fallback, { ...context, sensitive: context.sensitive || variable.isSecret === true, replace: value => {
        replacement = value
        variable.value = value
        delete variable.default
      } }))
      if (fallback === undefined) {
        const secret = credentialNeed(match[1]!, context)
        parts.push({ secret })
        replacement = "{secret:" + secret + "}"
      }
      sanitized.push(replacement)
      offset = match.index + match[0].length
    }
    if (!offset) return credentialText(value, context)
    if (offset < value.length) parts.push(...pluginText(value.slice(offset)))
    sanitized.push(value.slice(offset))
    context.replace(sanitized.join(""))
    return parts
  }
  /**
   * DESIGN-connector-local-reach §4.1: an `oci` package becomes a container entry (unpinned; the install plan pins it). Whether it
   * can be expressed is decided from the record's shape before any `fieldText`, so a skipped package leaves no secret need and no
   * rewritten byte. Runtime arguments may only set container variables (`-e`/`--env`) or repeat what the fixed container spec
   * already does (`-i`, `--interactive`, `--rm`, `--init`); anything else (`-p`, `-v`, `--network`, `--privileged`, positional) is
   * not expressible.
   */
  const ociEntry = (pkg: Record<string, Json>, index: number): EntryV2 | undefined => {
    const identifier = String(pkg.identifier)
    const written = parseImageReference(identifier)
    const image = written && written.tag === undefined && written.digest === undefined && typeof pkg.version === "string" ? identifier + ":" + pkg.version : identifier
    if (!parseImageReference(image)) return
    const runtime = Array.isArray(pkg.runtimeArguments) ? pkg.runtimeArguments as Record<string, Json>[] : []
    const valueOf = (arg: Record<string, Json>) => arg.value ?? arg.default
    const variableName = (name: string) => /^[^=\s\u0000-\u001f{]{1,256}$/.test(name)
    const settings: { name: string; arg?: Record<string, Json>; argIndex: number }[] = []
    for (const [argIndex, arg] of runtime.entries()) {
      if (arg.type !== "named" || typeof arg.name !== "string") return
      const bare = valueOf(arg) === undefined && !object(arg.variables)
      if (["-i", "--interactive", "--rm", "--init"].includes(arg.name) && bare) continue
      if (arg.name !== "-e" && arg.name !== "--env") return
      const raw = valueOf(arg)
      if (typeof raw !== "string") return
      const split = raw.indexOf("=")
      const name = split < 0 ? raw : raw.slice(0, split)
      if (!variableName(name)) return
      settings.push({ name, argIndex, ...(split < 0 ? {} : { arg }) })
    }
    const variables = Array.isArray(pkg.environmentVariables) ? pkg.environmentVariables as Record<string, Json>[] : []
    if (variables.some((env) => !variableName(String(env.name)))) return
    const positional = Array.isArray(pkg.packageArguments) ? pkg.packageArguments : pkg.packageArguments === undefined ? [] : undefined
    if (!positional || positional.some((arg) => !object(arg) || (arg.type !== "positional" && !(arg.type === "named" && typeof arg.name === "string")))) return
    // Expressible: only now do fields become text (and secrets).
    const given = new Set(settings.filter((setting) => setting.arg).map((setting) => setting.name))
    const environment: Record<string, Text> = Object.fromEntries(variables.flatMap((env, envIndex) => given.has(String(env.name)) ? [] :
      [[String(env.name), fieldText(env, "/packages/" + index + "/environmentVariables/" + envIndex + "/value", String(env.name))]]))
    for (const setting of settings) {
      const arg = setting.arg
      if (!arg) continue
      // Only the value after `NAME=` is a field: a secret covers the value, and the sanitized definition keeps `NAME=`.
      const prefix = setting.name + "="
      const field: Record<string, unknown> = { ...arg, value: String(valueOf(arg)).slice(prefix.length) }
      delete field.default
      environment[setting.name] = fieldText(field, "/packages/" + index + "/runtimeArguments/" + setting.argIndex + "/value", setting.name)
      if (field.value !== String(valueOf(arg)).slice(prefix.length)) {
        arg.value = prefix + String(field.value)
        delete arg.default
      }
    }
    const args = (positional as Record<string, Json>[]).flatMap((arg, argIndex): Text[] => [
      ...(arg.type === "named" ? [[String(arg.name)]] : []),
      ...(valueOf(arg) !== undefined || object(arg.variables) ? [fieldText(arg, "/packages/" + index + "/packageArguments/" + argIndex + "/value", string(arg.name) ?? "argument")] : []),
    ])
    return { kind: "mcp", id, sourcePath: "server.json", sourceName, transport: "stdio", container: { image }, command: containerCommand({ image }, args), environment }
  }
  if (object(server)) {
    for (const [index, remote] of (Array.isArray(server.remotes) ? server.remotes : []).entries()) {
      if (!object(remote) || (remote.type !== "streamable-http" && remote.type !== "sse") || typeof remote.url !== "string" || /\{[^}]+\}/.test(remote.url)) continue
      if (!URL.canParse(remote.url) || !["http:", "https:"].includes(new URL(remote.url).protocol)) continue
      if (remote.headers !== undefined && (!Array.isArray(remote.headers) || remote.headers.some((header) => !object(header) || typeof header.name !== "string"))) continue
      const headers = Object.fromEntries((Array.isArray(remote.headers) ? remote.headers as Record<string, Json>[] : []).map((header, headerIndex) => {
        const bearer = header.isSecret === true && String(header.name).toLowerCase() === "authorization" && header.value === undefined
        const value = fieldText(header, "/remotes/" + index + "/headers/" + headerIndex + "/value", String(header.name))
        return [header.name, bearer ? ["Bearer ", ...value] : value]
      }))
      // #2000 C5: an app's own server on this Mac's loopback address has no account to sign in to.
      const loopback = ["localhost", "127.0.0.1", "[::1]"].includes(new URL(remote.url).hostname)
      entries.push({ kind: "mcp", id, sourcePath: "server.json", sourceName, transport: remote.type === "sse" ? "sse" : "http", url: [remote.url], headers,
        ...(!loopback && !Object.keys(headers).some((key) => /authorization|token|secret|api[_-]?key|cookie/i.test(key)) && needs.size === 0 ? { oauth: mcpLogin(id, sourceName, remote.url) } : {}) })
      break
    }
    if (!entries.length) for (const [index, pkg] of (Array.isArray(server.packages) ? server.packages : []).entries()) {
      if (!object(pkg) || !["npm", "pypi", "oci"].includes(String(pkg.registryType)) || typeof pkg.identifier !== "string" || !pkg.identifier) continue
      if (!object(pkg.transport) || pkg.transport.type !== "stdio") continue
      if (pkg.registryType !== "oci" && typeof pkg.version !== "string") continue
      const listed = (field: "runtimeArguments" | "packageArguments") => pkg[field] === undefined || Array.isArray(pkg[field]) && pkg[field].every((arg) => object(arg))
      if (!listed("runtimeArguments") || !listed("packageArguments")) continue
      if (pkg.environmentVariables !== undefined && (!Array.isArray(pkg.environmentVariables) || pkg.environmentVariables.some((env) => !object(env) || typeof env.name !== "string"))) continue
      if (pkg.registryType === "oci") {
        const entry = ociEntry(pkg, index)
        if (!entry) continue
        entries.push(entry)
        break
      }
      // The runner's arguments go before the package, the package's own (e.g. `--stdio`) after it, as the Registry schema defines.
      const argumentsOf = (field: "runtimeArguments" | "packageArguments") => (Array.isArray(pkg[field]) ? pkg[field] as Record<string, Json>[] : []).flatMap((arg, argIndex): Text[] => [
        ...(arg.type === "named" && typeof arg.name === "string" ? [[arg.name]] : []),
        ...(arg.value !== undefined || object(arg.variables) ? [fieldText(arg, "/packages/" + index + "/" + field + "/" + argIndex + "/value", string(arg.name) ?? "argument")] : []),
      ])
      const args = argumentsOf("runtimeArguments"), own = argumentsOf("packageArguments")
      const command: Text[] = pkg.registryType === "npm" ? [["npx"], ["-y"], ...args, [pkg.identifier + "@" + pkg.version], ...own] : [["uvx"], ...args, [pkg.identifier + "==" + pkg.version], ...own]
      const environment = Object.fromEntries((Array.isArray(pkg.environmentVariables) ? pkg.environmentVariables as Record<string, Json>[] : []).map((env, envIndex) => [env.name, fieldText(env, "/packages/" + index + "/environmentVariables/" + envIndex + "/value", String(env.name))]))
      entries.push({ kind: "mcp", id, sourcePath: "server.json", sourceName, transport: "stdio", command, environment })
      break
    }
  }
  if (!entries.length) diagnostics.push({ path: "server.json", code: "invalid-definition", message: "Registry definition has no expressible MCP connection" })
  const bytes = new TextEncoder().encode(JSON.stringify(server))
  const tree: TreeNode[] = [{ kind: "file", path: "server.json", mode: 0o644, bytes: bytes.length, digest: sha256(bytes) }]
  return { package: packageRequirement({ schema: "codepuppy.plugin-package.v2", ...identity, requires: { kernelRevision: KERNEL_REVISION }, risk: { hostCode: false }, provider: "mcp-registry", name: packageName(sourceName),
    ...(object(server) && typeof server.version === "string" ? { version: server.version } : {}),
    ...(object(server) && typeof server.description === "string" ? { description: server.description } : {}),
    source, materialization: "copy", tree, treeDigest: pluginTreeDigest(tree), entries, secrets: [...needs.values()], diagnostics }), replacements: new Map([["server.json", bytes]]), privateCredentials: credentials }
}

function marketplaceSource(value: unknown): MarketplaceEntry["source"] {
  if (typeof value === "string") {
    const path = value === "." || value === "./" ? "." : value.replace(/^\.\//, "").replace(/\/$/, "")
    return path === "." || pluginRelativePath(path) ? { kind: "path", path } : { kind: "unsupported", detail: "Invalid marketplace path" }
  }
  if (object(value) && value.source === "command") {
    if (typeof value.command !== "string" || !value.command.trim()) return { kind: "unsupported", detail: "Command source has no command" }
    if (value.mode !== undefined && value.mode !== "copy" && value.mode !== "link") return { kind: "unsupported", detail: "Command source mode is unknown" }
    // Official defaults: copy, 60 seconds; an explicit positive whole number of seconds wins.
    return { kind: "command", command: value.command, timeoutSeconds: Number.isSafeInteger(value.timeout) && Number(value.timeout) > 0 ? Number(value.timeout) : 60, mode: value.mode === "link" ? "link" : "copy" }
  }
  if (object(value) && value.source === "npm") {
    // Marketplace npm sources name packages on the public registry; arbitrary URLs are not package identities.
    if (typeof value.package !== "string" || !/^(?:@[a-z0-9][a-z0-9._-]*\/)?[a-z0-9][a-z0-9._-]*(?:@[^\s/:]+)?$/i.test(value.package) || value.package.includes("..")) return { kind: "unsupported", detail: "npm source must name a public registry package" }
    if (value.registry !== undefined && value.registry !== PLUGIN_NPM_REGISTRY && value.registry !== PLUGIN_NPM_REGISTRY + "/") return { kind: "unsupported", detail: "npm registry is not allowlisted" }
    return { kind: "npm", package: value.package, ...(typeof value.version === "string" ? { version: value.version } : {}), ...(typeof value.registry === "string" ? { registry: value.registry.replace(/\/$/, "") } : {}) }
  }
  const github = object(value) && value.source === "github"
  if (github && (typeof value.repo !== "string" || !GITHUB_SHORTHAND.test(value.repo))) return { kind: "unsupported", detail: "GitHub source must name owner/repo" }
  if (!object(value) || (!github && value.source !== "url" && value.source !== "git-subdir") || (!github && typeof value.url !== "string")) return { kind: "unsupported", detail: "Source is not a Git repository or local path" }
  const path = typeof value.path === "string" && !github ? value.path.replace(/^\.\//, "").replace(/\/$/, "") : undefined
  if (path !== undefined && !pluginRelativePath(path)) return { kind: "unsupported", detail: "Invalid Git subdirectory" }
  // github takes owner/repo; git-subdir also accepts that shorthand; any GitHub SSH address names the same public repository.
  const url = github ? "https://github.com/" + String(value.repo).replace(/\.git$/, "") : value.source === "git-subdir" && GITHUB_SHORTHAND.test(String(value.url)) ? "https://github.com/" + String(value.url).replace(/\.git$/, "") : githubSsh(String(value.url))
  return { kind: "git", url, ...(typeof value.sha === "string" ? { commit: value.sha } : {}), ...(typeof value.ref === "string" ? { ref: value.ref } : {}), ...(path === undefined ? {} : { path }) }
}

const GITHUB_SHORTHAND = /^[\w.-]+\/[\w.-]+$/
function githubSsh(url: string): string {
  const ssh = url.match(/^(?:ssh:\/\/)?git@github\.com[:/]([\w.-]+\/[\w.-]+?)(?:\.git)?\/?$/)
  return ssh ? "https://github.com/" + ssh[1] : url
}

function declaredPaths(value: unknown, path: string, field: string, diagnostics: Diagnostic[], allowObject = false): string[] {
  if (value === undefined || (allowObject && object(value))) return []
  return (typeof value === "string" ? [value] : Array.isArray(value) ? value : [value]).flatMap((value): string[] => {
    const normalized = typeof value === "string" ? value.replace(/^\.\//, "").replace(/\/$/, "") : ""
    if (pluginRelativePath(normalized)) return [normalized]
    diagnostics.push({ path, field, code: "invalid-definition", message: "Declared path is not a relative tree path" })
    return []
  })
}

function mcpEntry(definition: { name: string; path: string; pointer: string; value: unknown }, id: string, text: (value: string, pointer: string, sensitive?: boolean) => Text): EntryV2 | undefined {
  const value = definition.value
  if (!object(value)) return
  const base = { kind: "mcp" as const, id, ...((typeof value.title === "string" || typeof (value.description ?? value.note) === "string") ? { display: { ...(typeof value.title === "string" ? { displayName: value.title } : {}), ...(typeof (value.description ?? value.note) === "string" ? { shortDescription: String(value.description ?? value.note) } : {}) } } : {}), sourcePath: definition.path, sourceName: definition.name, ...(typeof value.timeout === "number" && value.timeout > 0 ? { timeoutMs: value.timeout } : {}), ...((typeof value.startup_timeout_sec === "number" || typeof value.tool_timeout_sec === "number") ? { timeouts: { ...(typeof value.startup_timeout_sec === "number" ? { startupMs: value.startup_timeout_sec * 1000 } : {}), ...(typeof value.tool_timeout_sec === "number" ? { executionMs: value.tool_timeout_sec * 1000 } : {}) } } : {}), ...(object(value.timeout) ? { timeouts: { ...(typeof value.timeout.startup === "number" ? { startupMs: value.timeout.startup } : {}), ...(typeof value.timeout.execution === "number" ? { executionMs: value.timeout.execution } : {}) } } : {}) }
  if ((value.type === "local" && Array.isArray(value.command)) || (typeof value.command === "string" && value.command && (value.type === undefined || value.type === "stdio"))) {
    if (Array.isArray(value.command) && (!value.command.length || !value.command.every((arg) => typeof arg === "string"))) return
    if (value.args !== undefined && (!Array.isArray(value.args) || !value.args.every((arg) => typeof arg === "string"))) return
    const environment = value.type === "local" ? value.environment : value.env
    if (environment !== undefined && !stringMap(environment)) return
    if (value.cwd !== undefined && typeof value.cwd !== "string") return
    const command = Array.isArray(value.command) ? strings(value.command) : [String(value.command), ...strings(value.args)]
    const commandIndex = ["npx", "uvx"].includes(command[0]!) ? command.findIndex((arg, index) => index > 0 && !arg.startsWith("-")) : -1
    const token = command[commandIndex]
    return {
      ...base, transport: "stdio", command: command.map((part, index) => text(part, definition.pointer + (Array.isArray(value.command) ? "/command/" + index : index === 0 ? "/command" : "/args/" + (index - 1)))),
      environment: Object.fromEntries(Object.entries(stringMap(environment) ? environment : {}).map(([key, part]) => [key, text(part, definition.pointer + (value.type === "local" ? "/environment/" : "/env/") + escapePointer(key), /token|secret|password|api[_-]?key/i.test(key))])),
      forwardEnvironment: Array.isArray(value.env_vars) ? value.env_vars.flatMap(item => typeof item === "string" ? [{ name: item, source: "local" as const }] : object(item) && typeof item.name === "string" && (item.source === "local" || item.source === "remote") ? [{ name: item.name, source: item.source }] : []) : [],
      ...(typeof value.cwd === "string" ? { cwd: pluginText(value.cwd) } : {}),
      ...(token && !/@\d/.test(token) ? { floatingVersion: { commandIndex, token } } : {}),
    }
  }
  if (typeof value.url !== "string" || !value.url || (value.type !== undefined && value.type !== "http" && value.type !== "sse" && value.type !== "remote" && value.type !== "streamable-http" && value.type !== "streamable_http")) return
  // Codex config.toml names the static header table http_headers.
  const headerField = value.headers === undefined && value.http_headers !== undefined ? "http_headers" : "headers"
  const staticHeaders = value[headerField]
  if (staticHeaders !== undefined && !stringMap(staticHeaders)) return
  const headers = Object.fromEntries(Object.entries(stringMap(staticHeaders) ? staticHeaders : {}).map(([key, part]) => [key, text(part, definition.pointer + "/" + headerField + "/" + escapePointer(key), /authorization|token|secret|api[_-]?key|cookie/i.test(key))]))
  if (stringMap(value.env_http_headers)) for (const [header, name] of Object.entries(value.env_http_headers)) headers[header] = [{ environment: { name } }]
  if (typeof value.bearer_token_env_var === "string" && !Object.keys(headers).some(key => key.toLowerCase() === "authorization")) headers.Authorization = ["Bearer ", { environment: { name: value.bearer_token_env_var } }]
  const oauth = object(value.oauth) ? value.oauth : undefined
  const login: LoginNeed = {
    ...mcpLogin(id, definition.name, value.url),
    ...(oauth || typeof value.oauth_resource === "string" ? { oauth: {
      ...(typeof (oauth?.clientId ?? oauth?.client_id) === "string" ? { clientId: String(oauth?.clientId ?? oauth?.client_id) } : {}),
      ...(typeof (oauth?.clientSecret ?? oauth?.client_secret) === "string" ? { clientSecret: text(String(oauth?.clientSecret ?? oauth?.client_secret), definition.pointer + (typeof oauth?.clientSecret === "string" ? "/oauth/clientSecret" : "/oauth/client_secret"), true) } : {}),
      ...(typeof oauth?.scope === "string" || Array.isArray(oauth?.scopes ?? value.scopes) ? { scopes: strings(oauth?.scope ?? oauth?.scopes ?? value.scopes) } : {}),
      ...(typeof (oauth?.resource ?? value.oauth_resource) === "string" ? { resource: String(oauth?.resource ?? value.oauth_resource) } : {}),
      ...(typeof oauth?.authorizationServerUrl === "string" ? { authorizationServerUrl: oauth.authorizationServerUrl } : {}),
      ...(typeof (oauth?.redirectUri ?? oauth?.redirect_uri) === "string" ? { redirectUri: String(oauth?.redirectUri ?? oauth?.redirect_uri) } : {}),
    } } : {}),
  }
  return { ...base, transport: value.type === "sse" || (value.type === "remote" && value.transport === "sse") ? "sse" : "http", url: text(value.url, definition.pointer + "/url"), headers, ...(value.oauth === false ? { oauth: false } : !Object.keys(headers).some((key) => /authorization|token|secret|api[_-]?key|cookie/i.test(key)) || oauth ? { oauth: login } : {}) }
}

/** Source protocol shape; absent fields stay absent except the documented protocol defaults. */
function languageServer(value: unknown): LanguageServer | undefined {
  if (!object(value) || typeof value.command !== "string" || !value.command) return
  if (value.args !== undefined && (!Array.isArray(value.args) || !value.args.every(arg => typeof arg === "string"))) return
  if (!object(value.extensionToLanguage) || !Object.keys(value.extensionToLanguage).length || !Object.entries(value.extensionToLanguage).every(([extension, language]) => extension.length > 1 && extension.startsWith(".") && typeof language === "string" && !!language)) return
  if (value.transport !== undefined && value.transport !== "stdio" && value.transport !== "socket") return
  if (value.env !== undefined && !stringMap(value.env)) return
  if (value.workspaceFolder !== undefined && typeof value.workspaceFolder !== "string") return
  const positive = (field: string) => value[field] === undefined || Number.isSafeInteger(value[field]) && Number(value[field]) > 0
  if (!["startupTimeout", "shutdownTimeout", "requestTimeout"].every(positive)) return
  if (value.maxRestarts !== undefined && (!Number.isSafeInteger(value.maxRestarts) || Number(value.maxRestarts) < 0)) return
  if (value.restartOnCrash !== undefined && typeof value.restartOnCrash !== "boolean") return
  if (value.diagnostics !== undefined && typeof value.diagnostics !== "boolean") return
  const template = (source: unknown): JsonTemplate | undefined => {
    if (source === undefined) return
    const bindings: Record<string, Text> = {}
    const visit = (item: unknown, pointer: string) => {
      if (typeof item === "string") { const text = pluginText(item); if (text.some(part => typeof part !== "string")) bindings[pointer] = text }
      else if (Array.isArray(item)) item.forEach((child, index) => visit(child, pointer + "/" + index))
      else if (object(item)) for (const [key, child] of Object.entries(item)) visit(child, pointer + "/" + escapePointer(key))
    }
    visit(source, "")
    return { value: JSON.parse(JSON.stringify(source)) as Json, bindings }
  }
  const initializationOptions = template(value.initializationOptions)
  const settings = template(value.settings)
  return {
    command: pluginText(value.command), args: strings(value.args).map(arg => pluginText(arg)),
    extensionToLanguage: { ...(value.extensionToLanguage as Record<string, string>) },
    transport: value.transport === "socket" ? "socket" : "stdio",
    env: Object.fromEntries(Object.entries(stringMap(value.env) ? value.env : {}).map(([key, part]) => [key, pluginText(part)])),
    ...(initializationOptions ? { initializationOptions } : {}), ...(settings ? { settings } : {}),
    ...(typeof value.workspaceFolder === "string" ? { workspaceFolder: pluginText(value.workspaceFolder) } : {}),
    ...Object.fromEntries((["startupTimeout", "shutdownTimeout", "requestTimeout"] as const).flatMap(field => value[field] === undefined ? [] : [[field, Number(value[field])]])),
    restartOnCrash: value.restartOnCrash !== false,
    ...(value.maxRestarts === undefined ? {} : { maxRestarts: Number(value.maxRestarts) }),
    diagnostics: value.diagnostics !== false,
  }
}

function mcpLogin(componentId: string, serviceId: string, serverUrl: string): LoginNeed {
  return { id: "login_" + sha256(new TextEncoder().encode(componentId)).slice(7, 23), componentId, kind: "mcp-oauth", required: false, serviceId, serverUrl }
}

type CredentialContext = { componentId: string; file: string; pointer: string; sensitive: boolean; needs: Map<string, SecretNeed>; credentials: Map<string, Uint8Array>; replace(value: string): void }

function credentialNeed(label: string, context: CredentialContext, literal?: string): string {
  const id = "need_" + sha256(new TextEncoder().encode(context.componentId + "\0" + label)).slice(7, 23)
  const existing = context.needs.get(id) ?? { id, componentId: context.componentId, label, targets: [] }
  if (!existing.targets.some((target) => target.file === context.file && target.pointer === context.pointer)) existing.targets.push({ file: context.file, pointer: context.pointer })
  context.needs.set(id, existing)
  if (literal !== undefined) context.credentials.set(id, new TextEncoder().encode(literal))
  return id
}

function credentialText(value: string, context: CredentialContext): Text {
  const structured = pluginText(value)
  if (structured.some(part => typeof part !== "string")) {
    if (!context.sensitive) return structured
    const protect = (part: Text[number], label?: string): Text[number] => {
      if (typeof part === "string") return label && part ? { secret: credentialNeed(label, context, part) } : part
      if (!("environment" in part)) return part
      const environment = part.environment
      const fallback = environment.default
      if (fallback && !fallback.every(part => typeof part === "string")) return { environment: { ...environment, default: fallback.map((child, index) => protect(child, environment.name + ":" + index)) } }
      const id = credentialNeed(environment.name, context, fallback ? fallback.join("") : undefined)
      return { environment: { ...environment, default: [{ secret: id }] } }
    }
    const result = structured.map(part => protect(part))
    const placeholder = (parts: Text): string => parts.map(part => typeof part === "string" ? part
      : "environment" in part ? "${" + part.environment.name + (part.environment.default ? ":-" + placeholder(part.environment.default) : "") + "}"
      : "option" in part ? "${user_config." + part.option + "}"
      : "binding" in part || "executable" in part ? renderPluginText([part], { pluginRoot: "${CLAUDE_PLUGIN_ROOT}", projectDir: "${CLAUDE_PROJECT_DIR}" })
      : "{secret:" + part.secret + "}").join("")
    context.replace(placeholder(result))
    return result
  }
  if (!context.sensitive || !value || /^\{secret:[^}]+\}$/.test(value)) return structured
  const parts: Text[number][] = []
  let offset = 0
  // These placeholders occur in recorded credential fields, never in arbitrary prose or shell source.
  for (const match of value.matchAll(/\$([A-Za-z_][\w]*)|\{(?:env:)?([A-Za-z_][\w]*)\}|<([A-Za-z_][\w]*)>/g)) {
    if (match.index! > offset) parts.push(value.slice(offset, match.index))
    parts.push({ secret: credentialNeed(match[1] ?? match[2] ?? match[3]!, context) })
    offset = match.index! + match[0].length
  }
  if (parts.length) {
    if (offset < value.length) parts.push(value.slice(offset))
    context.replace(parts.map(part => typeof part === "string" ? part : "secret" in part ? "{secret:" + part.secret + "}" : "").join(""))
    return parts
  }
  const prefix = value.match(/^(Bearer |Basic )/i)?.[0] ?? ""
  const id = credentialNeed(context.pointer.split("/").at(-1)!, context, value.slice(prefix.length))
  context.replace(prefix + "{secret:" + id + "}")
  return [...(prefix ? [prefix] : []), { secret: id }]
}

function invocation(data: Record<string, unknown>, syntax: ArgumentSyntax, path: string, diagnostics: Diagnostic[]): Invocation {
  const rules = (field: string) => pluginToolRules(data[field], () => diagnostics.push({ path, field, code: "invalid-definition", message: "Tool rule has unbalanced syntax" }))
  const effort = ["low", "medium", "high", "xhigh", "max"].find(value => data.effort === value) as Invocation["effort"]
  const memory = ["user", "project", "local"].find(value => data.memory === value) as Invocation["memory"]
  return {
    fork: data.context === "fork", userInvocable: data["user-invocable"] !== false, implicitInvocation: data["disable-model-invocation"] !== true && data.allow_implicit_invocation !== false,
    allowedTools: rules("allowed-tools"), deniedTools: rules("disallowed-tools"),
    ...(data.tools === undefined ? {} : { availableTools: rules("tools") }),
    ...(sourceModel(data.model) ? { model: sourceModel(data.model) } : {}),
    ...(typeof data.agent === "string" ? { agent: data.agent } : {}),
    ...(typeof data["argument-hint"] === "string" ? { argumentHint: data["argument-hint"] } : {}),
    arguments: strings(data.arguments), argumentSyntax: syntax, paths: strings(data.paths), preloadSkills: strings(data.skills),
    ...(effort ? { effort } : {}), ...(memory ? { memory } : {}),
    ...(Number.isSafeInteger(data.maxTurns) && Number(data.maxTurns) > 0 ? { maxTurns: Number(data.maxTurns) } : {}),
    ...(typeof data.background === "boolean" ? { background: data.background } : {}),
  }
}

export function pluginToolRules(value: unknown, invalid: () => void): ToolRule[] {
  const result: ToolRule[] = []
  for (const source of typeof value === "string" ? [value] : Array.isArray(value) ? value.filter((item): item is string => typeof item === "string") : []) {
    let start = 0
    while (start < source.length) {
      if (/[\s,]/.test(source[start]!)) { start++; continue }
      let depth = 0
      let quote = ""
      let escaped = false
      let end = start
      for (; end < source.length; end++) {
        const character = source[end]!
        if (escaped) { escaped = false; continue }
        if (character === "\\") { escaped = true; continue }
        if (quote) { if (character === quote) quote = ""; continue }
        if (character === "'" || character === '"') { quote = character; continue }
        if (character === "(") depth++
        if (character === ")") depth--
        if (depth === 0 && /[\s,]/.test(character)) break
        if (depth < 0) break
      }
      if (depth !== 0 || quote || escaped) {
        invalid()
        const next = source.indexOf(",", start)
        start = next < 0 ? source.length : next + 1
        continue
      }
      const rule = source.slice(start, end).match(/^([^()\s]+)(?:\(([\s\S]*)\))?$/)
      if (rule) result.push({ tool: rule[1]!, ...(rule[2] === undefined ? {} : { pattern: rule[2] }) })
      else invalid()
      start = end + 1
    }
  }
  return result
}
function strings(value: unknown): string[] { return typeof value === "string" ? value.split(/,\s*|\s+/).filter(Boolean) : Array.isArray(value) ? value.filter((part): part is string => typeof part === "string") : [] }
function object(value: unknown): value is Record<string, unknown> { return typeof value === "object" && value !== null && !Array.isArray(value) }
function string(value: unknown): string | undefined { return typeof value === "string" ? value : undefined }
function stringMap(value: unknown): value is Record<string, string> { return object(value) && Object.values(value).every((part) => typeof part === "string") }
function decode(bytes: Uint8Array): string { return new TextDecoder("utf-8", { fatal: true }).decode(bytes).replace(/^\uFEFF/, "") }
function parseJson(bytes: Uint8Array, jsonc = false): unknown {
  try {
    if (!jsonc) return JSON.parse(decode(bytes))
    return parseJsonc(decode(bytes))
  } catch { return undefined }
}
function jsonRecord(value: Record<string, unknown>): Record<string, Json> { return JSON.parse(JSON.stringify(value)) as Record<string, Json> }
function sha256(bytes: Uint8Array): Sha256 { return ("sha256:" + sha256Hex(bytes)) as Sha256 }
function escapePointer(value: string): string { return value.replaceAll("~", "~0").replaceAll("/", "~1") }
function replacePointer(root: Record<string, unknown>, pointer: string, replacement: string): void {
  const keys = pointer.slice(1).split("/").map((key) => key.replaceAll("~1", "/").replaceAll("~0", "~"))
  const target = keys.slice(0, -1).reduce<unknown>((node, key) => object(node) ? node[key] : undefined, root)
  if (object(target)) target[keys.at(-1)!] = replacement
}

/** Materialize only the installed copy; discovery and frontmatter field meanings remain converter-owned. */
export function renderInstalledSkill(entry: Extract<EntryV2, { kind: "skill" }>, bytes: Uint8Array, hosts: ReadonlyMap<string, string>): Uint8Array {
  const text = decode(bytes)
  const hostName = hosts.get(entry.id) ?? hosts.get(entry.sourceName) ?? entry.sourceName
  const rendered = text.replace(/^(---\r?\n)([\s\S]*?)(\r?\n---)/, (_match, start: string, frontmatter: string, end: string) => {
    const named = /^name:/.test(frontmatter) || /\nname:/.test(frontmatter)
      ? frontmatter.replace(/^name:[^\r\n]*$/m, "name: " + hostName)
      : "name: " + hostName + "\n" + frontmatter
    const rules = [["allowed-tools", entry.invocation.allowedTools], ["disallowed-tools", entry.invocation.deniedTools], ["tools", entry.invocation.availableTools ?? []]] as const
    const withRules = rules.reduce((value, [field, rules]) => {
      const rewritten = rules.map((rule) => {
        const tool = [...hosts].reduce((tool, [source, host]) => tool.startsWith("mcp__" + source + "__") ? "mcp__" + host + "__" + tool.slice(("mcp__" + source + "__").length) : tool, rule.tool)
        return tool + (rule.pattern === undefined ? "" : "(" + rule.pattern + ")")
      })
      if (rules.every((rule, index) => rule.tool + (rule.pattern === undefined ? "" : "(" + rule.pattern + ")") === rewritten[index])) return value
      return value.replace(new RegExp("^" + field + ":[^\\r\\n]*(?:\\r?\\n[ \\t]+[^\\r\\n]*)*", "m"), field + ": " + JSON.stringify(rewritten))
    }, named)
    const dependencies = withRules.replace(/^dependencies:[^\r\n]*(?:\r?\n[ \t]+[^\r\n]*)*/m, (block) => block.replace(/\bmcp:[^\r\n]*(?:\r?\n[ \t]+-[^\r\n]*)*/, (mcp) => entry.mcpDependencies.reduce((value, source) => {
      const host = hosts.get(source)
      if (!host || host === source) return value
      const escaped = source.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")
      return value.replace(new RegExp("(?<=[\\s\\[,'\"])" + escaped + "(?=[\\s\\],'\"]|$)", "g"), host)
    }, mcp)))
    return start + dependencies + end
  })
  return new TextEncoder().encode(rendered)
}

function sourceModel(value: unknown): import("./plugin-package").ModelHint | undefined {
  if (typeof value !== "string" || value === "inherit") return
  return value.includes("/") ? { providerID: value.slice(0, value.indexOf("/")), modelID: value.slice(value.indexOf("/") + 1) } : { alias: value }
}

/** Bundled capture contains the appResources declaration, already read by the host. */
export async function convertBundledPlugin(input: Capture): Promise<ConvertedPlugin> {
  const manifest: unknown = JSON.parse(decode(await input.readFile("codepuppy-package.json")))
  const result = decodePluginPackageV2(manifest)
  if (!result.ok) throw new Error(result.errors.map(error => error.path + ": " + error.code).join("; "))
  if (result.value.provider !== "bundled" || result.value.source.kind !== "bundled") throw new Error("Expected a bundled package")
  return { package: result.value, replacements: new Map(), privateCredentials: new Map() }
}


function packageRequirement(pkg: PluginPackageV2): PluginPackageV2 {
  return { ...pkg, requires: { ...pkg.requires, kernelRevision: Math.max(7, requiredKernelRevision(pkg)) } }
}

function applyConnectorMetadata(entry: Extract<EntryV2, { kind: "mcp" }>, metadata: Record<string, unknown>, needs: Map<string, SecretNeed>, options: Record<string, import("./plugin-package").PluginOption>) {
  if (metadata.displayName !== undefined || metadata.shortDescription !== undefined) entry.display = {
    ...entry.display,
    ...(metadata.displayName === undefined ? {} : { displayName: metadata.displayName as string }),
    ...(metadata.shortDescription === undefined ? {} : { shortDescription: metadata.shortDescription as string }),
  }
  if (metadata.defaultEnabled !== undefined) entry.defaultEnabled = metadata.defaultEnabled as boolean
  if (metadata.declaredTools !== undefined) entry.declaredTools = metadata.declaredTools as import("./plugin-package").DeclaredToolV2[]
  if (object(metadata.localApp)) {
    entry.localApp = { name: metadata.localApp.name as string, ...(metadata.localApp.bundleId === undefined ? {} : { bundleId: metadata.localApp.bundleId as string }) }
    if (entry.transport === "stdio") {
      if (metadata.localApp.loopbackPorts !== undefined) entry.loopbackPorts = metadata.localApp.loopbackPorts as number[]
      if (metadata.localApp.setup !== undefined) entry.setup = metadata.localApp.setup as import("./plugin-package").ConnectorSetup
    }
  }
  if (!validatePluginStructure(entry, "entry").valid) throw Error("Invalid connector metadata")
  if (!object(metadata.auth)) return
  const auth = metadata.auth
  if (auth.mode === "none" && entry.transport !== "stdio") entry.oauth = false
  if (auth.mode === "oauth" && entry.transport !== "stdio") entry.oauth = entry.oauth ? { ...entry.oauth, required: Boolean(auth.required) } : mcpLogin(entry.id, entry.sourceName, entry.url.filter((part): part is string => typeof part === "string").join(""))
  if (auth.mode !== "secret") return
  if (entry.transport !== "stdio") entry.oauth = false
  const referenced = entrySecretNeeds({ secrets: [...needs.values()], options }, entry)
  const key = typeof auth.header === "string" ? auth.header : auth.env
  const matching = typeof key === "string" ? referenced.filter(need => need.targets.some(target => target.file === entry.sourcePath && target.pointer.endsWith("/" + escapePointer(key)))) : referenced
  const existing = matching.length === 1 ? matching[0] : referenced.length === 1 ? referenced[0] : undefined
  if (!existing) throw Error("Secret authentication must reference one declared credential")
  const id = existing.id
  const need = needs.get(id)!
  if (auth.label !== undefined) need.label = auth.label as string
  if (auth.description !== undefined) need.description = auth.description as string
  if (auth.helpUrl !== undefined) need.helpUrl = auth.helpUrl as string
  if (auth.optional !== undefined) need.optional = auth.optional as boolean
}


function validConnectorMetadata(value: Record<string, unknown>): boolean {
  if (Object.keys(value).some(key => !["displayName", "shortDescription", "defaultEnabled", "auth", "localApp", "declaredTools"].includes(key))) return false
  if ([value.displayName, value.shortDescription].some(part => part !== undefined && typeof part !== "string") || value.defaultEnabled !== undefined && typeof value.defaultEnabled !== "boolean") return false
  if (value.localApp !== undefined && (!object(value.localApp) || Object.keys(value.localApp).some(key => !["name", "bundleId", "loopbackPorts", "setup"].includes(key)))) return false
  if (value.auth === undefined) return true
  if (!object(value.auth)) return false
  const auth = value.auth
  if (auth.mode === "none") return Object.keys(auth).every(key => key === "mode")
  if (auth.mode === "oauth") return Object.keys(auth).every(key => ["mode", "required"].includes(key)) && (auth.required === undefined || typeof auth.required === "boolean")
  return auth.mode === "secret" && Object.keys(auth).every(key => ["mode", "env", "header", "label", "description", "helpUrl", "optional"].includes(key)) &&
    [auth.env, auth.header, auth.label, auth.description, auth.helpUrl].every(part => part === undefined || typeof part === "string") && (auth.optional === undefined || typeof auth.optional === "boolean")
}
