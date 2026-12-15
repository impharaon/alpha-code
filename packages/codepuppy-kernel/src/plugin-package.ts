export { PLUGIN_HOOK_EVENTS } from "./plugin-hook-events"
import { sha256Hex } from "./sha256"
import { canonicalJsonBytes } from "./canonical-json"
import { privilegedEntryBindings } from "./package-path-bindings"

export type Sha256 = `sha256:${string}`
export type RelPath = string
export type Json = null | boolean | number | string | Json[] | { [key: string]: Json }
export type Source = {
  kind: "folder" | "git" | "listing" | "marketplace" | "mcp-registry" | "npm" | "created"
  locator: string
  repository?: string
  commit?: string
  pluginPath?: string
  ecosystem?: "claude" | "codex" | "opencode"
  entryName?: string
  serverName?: string
  version?: string
  integrity?: string
}
export type Provider = "claude-code" | "codex" | "skill" | "mcp-registry" | "opencode"
export type TreeNode =
  | { kind: "directory"; path: RelPath; mode: number }
  | { kind: "file"; path: RelPath; mode: number; bytes: number; digest: Sha256 }
  | { kind: "symlink"; path: RelPath; target: string }
/** A node of a link-mode directory; ordinary file contents are never read or hashed for it. */
export type LinkedNode = { path: RelPath; mode: number } & ({ kind: "directory" | "file" } | { kind: "symlink"; target: string })
/**
 * A Claude marketplace entry's own plugin.json fields (marketplace-reference "How an entry combines with plugin.json"):
 * with no plugin.json the entry is the manifest; with one, `strict` decides whether its component fields are appended.
 */
export type MarketplaceInline = { strict: boolean; fields: { [key: string]: Json } }
export type Capture = { source: Source; marketplaceEntry?: MarketplaceInline; readFile(path: RelPath): Promise<Uint8Array> } & (
  | { materialization: "copy"; nodes: readonly TreeNode[] }
  | { materialization: "link"; bindingId: Sha256; topLevel: readonly LinkedNode[]; readDirectory(path: RelPath): Promise<readonly LinkedNode[]> }
)
export type PackagePathBinding = "pluginRoot" | "skillDir" | "projectDir" | "pluginData" | "bundledNode" | "bundledOfficePython" | "appResources" | "firstPartyCacheRoot"
/** `{ executable }` (KR 5) names this package's native executable on the current platform; only an stdio MCP command item may hold it. */
export type Text = readonly (string | { binding: PackagePathBinding } | { secret: string } | { option: string } | { environment: { name: string; default?: Text } } | { executable: string })[]
export type PluginOption = { type: "string" | "number" | "boolean"; title: string; description: string; required: boolean; sensitive: boolean; default?: string | number | boolean | { secret: string } }
export type EnvironmentForward = { name: string; source: "local" | "remote" }
export type McpTimeouts = { startupMs?: number; catalogMs?: number; executionMs?: number }
/**
 * Revision 6: what a local connector needs on this Mac besides its own process. After installing the connector the assistant
 * installs `app` when it is missing, runs `addon`, then tells the user `finalStep`; software installs go through the app's
 * ordinary approval card.
 */
export type ConnectorSetup = {
  /** The Mac app the connector drives: present when `bundle` is in /Applications or ~/Applications, else `brew install --cask <brewCask>`. */
  app?: { name: string; bundle: string; brewCask: string }
  /** The command (argument list) that installs the app's add-on, the bridge between the app and this connector. */
  addon?: { command: string[] }
  /** The one step left to the user, as one plain sentence in the user's language. */
  finalStep?: string
}
/**
 * Revision 7: an app on this Mac, known only by its bundle identifier (CFBundleIdentifier). The name on the install card is read
 * by the host from the installed bundle; a package carries no name for it.
 */
export type ConnectorApp = { bundleId: string }
/** Revision 7: this connector is this one container image. `image` is a digest-pinned OCI reference `<repository>[:<tag>]@sha256:<64 hex>`. */
export type ConnectorContainer = { image: string }
export type PackageTextBindings = { pluginRoot: string; skillDir?: string; projectDir: string; pluginData: string; bundledNode?: string; bundledOfficePython?: string; appResources?: string; firstPartyCacheRoot?: string; resolveOption(key: string): string | number | boolean | undefined; resolveEnvironment(name: string): string | undefined; resolveSecret(id: string): string | undefined; resolveExecutable?(name: string): string | undefined }
export type ToolRule = { tool: string; pattern?: string }
export type ModelHint = { alias: string } | { providerID: string; modelID: string }
export type ArgumentSyntax = "claude" | "codex" | "opencode" | "literal"
export type ComponentDisplayV2 = { displayName?: string; shortDescription?: string }
export type DeclaredToolV2 = { name: string; title?: string; description?: string; readOnlyHint?: boolean; destructiveHint?: boolean }
export type SkillDisplay = ComponentDisplayV2 & { iconSmall?: RelPath; iconLarge?: RelPath; brandColor?: string; defaultPrompt?: string }
export type McpToolDependency = { type: "mcp"; value: string; description?: string; transport?: "stdio" | "http" | "sse"; url?: Text }
export type Invocation = {
  argumentHint?: string
  model?: ModelHint
  agent?: string
  fork: boolean
  userInvocable: boolean
  implicitInvocation: boolean
  allowedTools: ToolRule[]
  deniedTools: ToolRule[]
  availableTools?: ToolRule[]
  arguments: string[]
  argumentSyntax: ArgumentSyntax
  effort?: "low" | "medium" | "high" | "xhigh" | "max"
  paths: string[]
  preloadSkills: string[]
  memory?: "user" | "project" | "local"
  maxTurns?: number
  background?: boolean
}
export type SecretNeed = {
  id: string
  componentId: string
  label: string
  description?: string
  helpUrl?: string
  optional?: boolean
  targets: { file: RelPath; pointer: string }[]
}
export type LoginNeed = {
  id: string
  componentId: string
  kind: "mcp-oauth"
  required: boolean
  serviceId: string
  serverUrl: string
  oauth?: {
    clientId?: string
    clientSecret?: Text
    scopes?: string[]
    resource?: string
    authorizationServerUrl?: string
    redirectUri?: string
  }
}
export type HookEvent = string
export type Hook = {
  event: HookEvent
  matcher?: string
  if?: string
  timeoutSeconds: number
  onFailure: "continue" | "block"
  order: number
  scope: { kind: "package" } | { kind: "skill" | "agent"; entryId: string }
} & (
  | { type: "command"; command: Text; args?: Text[]; async: boolean; asyncRewake: boolean }
  | { type: "prompt"; prompt: Text; model?: ModelHint; continueOnBlock: boolean }
)
/** Source JSON with RFC 6901 pointers to the string leaves that carry package values. */
export type JsonTemplate = { value: Json; bindings: Record<string, Text> }
export type LanguageServer = {
  command: Text
  args: Text[]
  extensionToLanguage: Record<string, string>
  transport: "stdio" | "socket"
  env: Record<string, Text>
  initializationOptions?: JsonTemplate
  settings?: JsonTemplate
  workspaceFolder?: Text
  startupTimeout?: number
  shutdownTimeout?: number
  requestTimeout?: number
  restartOnCrash: boolean
  maxRestarts?: number
  diagnostics: boolean
}
export type EntryBase = { id: string; sourcePath: RelPath; sourceName: string; display?: ComponentDisplayV2 }
export type Entry = EntryBase &
  (
    | {
        kind: "skill"
        directory: RelPath
        instruction: Text
        invocation: Invocation
        display: SkillDisplay
        dependencies: McpToolDependency[]
        mcpDependencies: string[]
      }
    | { kind: "command" | "agent"; instruction: Text; invocation: Invocation }
    | {
        kind: "mcp"
        defaultEnabled?: boolean
        declaredTools?: readonly DeclaredToolV2[]
        localApp?: { name: string; bundleId?: string }
        transport: "stdio"
        officialRecipe?: "dbhub-readonly-v1" | "dbhub-readonly-v2"
        command: Text[]
        environment: Record<string, Text>
        forwardEnvironment?: EnvironmentForward[]
        timeouts?: McpTimeouts
        cwd?: Text
        timeoutMs?: number
        floatingVersion?: { commandIndex: number; token: string }
        /**
         * Revision 6: ports on this Mac's loopback the connector's own process may connect to (an app's local add-on server).
         * Only that process and its children gain them; other commands keep the fence as it is.
         */
        loopbackPorts?: number[]
        /** Revision 6: the app, add-on and last user step this connector needs (see `ConnectorSetup`). */
        setup?: ConnectorSetup
        /**
         * Revision 7: the connector's own process may reach the loopback ports and local sockets this app has open right now
         * (read when it starts and again before each use).
         */
        appEndpoints?: ConnectorApp
        /** Revision 7: see `ConnectorContainer`. With it, command = containerCommand(container, image arguments) and is never executed. */
        container?: ConnectorContainer
      }
    | {
        kind: "mcp"
        defaultEnabled?: boolean
        declaredTools?: readonly DeclaredToolV2[]
        localApp?: { name: string; bundleId?: string }
        transport: "http" | "sse"
        officialRecipe?: "github-remote-v1"
        url: Text
        headers: Record<string, Text>
        timeouts?: McpTimeouts
        timeoutMs?: number
        oauth?: false | LoginNeed
      }
    | { kind: "hook"; hook: Hook }
    | { kind: "monitor"; command: Text; description: string; when: { kind: "always" } | { kind: "skill"; sourceName: string } }
    | { kind: "lsp"; server: LanguageServer }
    | { kind: "output-style"; instruction: Text; description?: string; keepCodingInstructions: boolean }
  )
/** Normalized package defaults; `agent` is this package's agent entry.id. */
export type PluginDefaults = { agent?: string }
export type Diagnostic = {
  path: RelPath
  field?: string
  code: "invalid-definition" | "missing-entry" | "unresolved-app-id" | "native-js-plugin" | "unavailable-trigger" | "unsupported-host-capability" | "unsupported-setting"
  sourceName?: string
  message: string
}
export const KERNEL_REVISION = 9
/**
 * KR 9 (DESIGN-computer-use §4.1): the lowest kernel revision whose desktop app ships each bundled locator in its resources.
 * A bundled package needs at least its locator's revision; a locator the table does not name needs this kernel's own revision.
 */
export const BUNDLED_LOCATOR_KERNEL_REVISION: Readonly<Record<string, number>> = {
  "core-skills": 4,
  "dev-kit": 4,
  "office-mcp": 4,
  "video-mcp": 4,
  "cua-mcp": 9,
}
/** Desktop targets for native code (I-37: no darwin-x64). */
export const TARGET_PLATFORMS = ["darwin-arm64", "win32-x64", "win32-arm64"] as const
export type TargetPlatform = (typeof TARGET_PLATFORMS)[number]
/** (process.platform, process.arch) → target platform; any other host is undefined. Pure: the caller supplies both values. */
export function targetPlatformOf(platform: string, arch: string): TargetPlatform | undefined {
  return TARGET_PLATFORMS.find(target => target === platform + "-" + arch)
}
/** KR 5: the files one target platform adds over the common tree, and where its executables are. */
export type PlatformTree = { tree: TreeNode[]; treeDigest: Sha256; executables: Record<string, RelPath> }
export function pluginExecutableName(value: unknown): value is string { return typeof value === "string" && /^[a-z][a-z0-9-]{0,62}$/.test(value) }
export type PackageId = string
export type Sri = `sha512-${string}`
export type SourceV2 = Source | { kind: "bundled"; locator: string }
export type OpenCodePluginTarget =
  | { kind: "file"; entry: RelPath }
  | { kind: "npm"; package: string; version: string; integrity: Sri }
export type CloudFieldV1 = {
  name: string
  required: boolean
  label: string
  help?: string
} & (
  | { control: "text" | "textarea"; minChars?: number; maxChars: number }
  | { control: "select"; options: { value: string; label: string }[]; default?: string }
)
/** REQ-235 cloud@1 presentation; the service owns dispatch policy and pricing. */
export type CloudBehaviorV1 = {
  pipelineKind: string
  fields: CloudFieldV1[]
  fixed: { name: string; value: string }[]
  holdUsd: number
  upstreamData: string[]
}
/** Live catalog cloud pipeline definitions, carried without converting their input contracts. */
export type CloudPipelineBehavior = {
  pipelineKind: "research" | "code-review" | "docs" | "office-report"
  inputContract: { field: string; description: string; required?: boolean }[]
  budgetDefaults: { max_iter: number; max_tokens: number; max_wall_clock_sec: number }
  budgetLimits: { max_iter: number; max_tokens: number; max_wall_clock_sec: number }
  tier: string
  upstreamData: string[]
}
export type EntryV2 = Entry
  | (EntryBase & { kind: "opencode-plugin"; target: OpenCodePluginTarget; options?: Json })
  | (EntryBase & { kind: "cloud"; behavior: CloudBehaviorV1 | CloudPipelineBehavior })

export type PresentationLocale = "zh" | "en"
export type LocalizedPackageCopy = { displayName: string; description: string; toolDescriptions?: Record<string, string> }
export type PackagePresentation = {
  displayName?: string
  category?: string
  license?: string
  tools?: string[]
  runtimeDep?: string
  locales?: Partial<Record<PresentationLocale, LocalizedPackageCopy>>
}

export type PluginPackageV2 = {
  schema: "codepuppy.plugin-package.v2"
  id: PackageId
  provider: Provider | "bundled"
  name: string
  version?: string
  description?: string
  presentation?: PackagePresentation
  source: SourceV2
  entries: EntryV2[]
  secrets: SecretNeed[]
  options?: Record<string, PluginOption>
  defaults?: PluginDefaults
  diagnostics: Diagnostic[]
  ownership: { authored: string; curated: boolean; distributed: "codepuppy" | "third-party"; supportTier: "first-party" | "curated" | "community" }
  requires: { kernelRevision: number; platforms?: ("darwin" | "win32")[] }
  risk: { hostCode: boolean }
} & (
  | { materialization: "copy"; tree: TreeNode[]; treeDigest: Sha256; platformTrees?: Partial<Record<TargetPlatform, PlatformTree>> }
  | { materialization: "link"; link: { bindingId: Sha256; topLevel: LinkedNode[] } }
)
/** Minimum grammar revision used by this package, independent of its declared requirement. */
export function requiredKernelRevision(pkg: PluginPackageV2): number {
  const bundled = pkg.source.kind === "bundled" ? (Object.hasOwn(BUNDLED_LOCATOR_KERNEL_REVISION, pkg.source.locator) ? BUNDLED_LOCATOR_KERNEL_REVISION[pkg.source.locator]! : KERNEL_REVISION) : 1
  return Math.max(bundled, featureKernelRevision(pkg))
}

function featureKernelRevision(pkg: PluginPackageV2): number {
  if (pkg.secrets.some(need => need.description !== undefined || need.helpUrl !== undefined || need.optional !== undefined) || pkg.entries.some(entry =>
    entry.kind !== "skill" && entry.display !== undefined || entry.kind === "mcp" && (entry.defaultEnabled !== undefined || entry.declaredTools !== undefined || entry.localApp !== undefined))) return 8
  if (pkg.entries.some(entry => entry.kind === "mcp" && entry.transport === "stdio" && (entry.appEndpoints !== undefined || entry.container !== undefined))) return 7
  if (pkg.entries.some(entry => entry.kind === "mcp" && entry.transport === "stdio" && (entry.loopbackPorts !== undefined || entry.setup !== undefined))) return 6
  // `{ executable }` is valid only beside platformTrees, so platformTrees is the sole trigger.
  if (pkg.materialization === "copy" && pkg.platformTrees !== undefined) return 5
  if (pkg.presentation?.locales !== undefined || pkg.entries.some(entry =>
    entry.kind === "mcp" && entry.officialRecipe === "dbhub-readonly-v2" || privilegedEntryBindings(entry).length > 0)) return 4
  if (pkg.presentation !== undefined) return 3
  if (pkg.entries.some(entry => entry.kind === "cloud" || entry.kind === "mcp" && entry.officialRecipe !== undefined)) return 2
  return 1
}

export type CopiedPluginPackage = Extract<PluginPackageV2, { materialization: "copy" }>
/**
 * The only platform merge: the tree installed on `platform`. Without platformTrees it is always `tree`; with them it is
 * `tree` plus that platform's overlay, and undefined when the package has no build for it.
 */
export function installedPackageTree(pkg: CopiedPluginPackage, platform: TargetPlatform | undefined): TreeNode[] | undefined {
  if (pkg.platformTrees === undefined) return pkg.tree
  const overlay = platform === undefined ? undefined : pkg.platformTrees[platform]
  return overlay && [...pkg.tree, ...overlay.tree]
}
/** That platform's executable table; empty without platformTrees or without a build for it. */
export function installedExecutables(pkg: CopiedPluginPackage, platform: TargetPlatform | undefined): Readonly<Record<string, RelPath>> {
  return (platform !== undefined && pkg.platformTrees?.[platform]?.executables) || {}
}
/** A marketplace `source: command` entry: the command locates the plugin directory on this machine. */
export type CommandPluginSource = { kind: "command"; command: string; timeoutSeconds: number; mode: "copy" | "link" }
export type MarketplaceEntry = {
  name: string
  description: string
  category?: string
  inline?: MarketplaceInline
  source:
    | { kind: "path"; path: RelPath }
    | { kind: "git"; url: string; commit?: string; ref?: string; path?: RelPath }
    | { kind: "npm"; package: string; version?: string; registry?: string }
    | CommandPluginSource
    | { kind: "unsupported"; detail: string }
}

export function pluginTreeDigest(tree: readonly TreeNode[]): Sha256 {
  // Keep the existing tree ordering and canonical bytes unchanged.
  return `sha256:${sha256Hex(canonicalJsonBytes([...tree].sort((a, b) => a.path.localeCompare(b.path))))}`
}

export function pluginRelativePath(value: unknown): value is string {
  return (
    typeof value === "string" &&
    !!value &&
    !value.includes("\0") &&
    !value.includes("\\") &&
    !value.startsWith("/") &&
    !/^[A-Za-z]:/.test(value) &&
    value.split("/").every((part) => !!part && part !== "." && part !== "..")
  )
}

/** The tree contract is shared by capture, profile decoding and transaction validation. */
function validPluginTreeShape(value: unknown): value is TreeNode[] {
  if (!Array.isArray(value)) return false
  const nodes = new Map<string, TreeNode>()
  for (const node of value) {
    if (!object(node) || !pluginRelativePath(node.path) || nodes.has(node.path)) return false
    if (node.kind === "symlink") {
      if (!keys(node, ["kind", "path", "target"]) || typeof node.target !== "string" || node.target.includes("\0"))
        return false
    } else {
      if (!Number.isInteger(node.mode) || Number(node.mode) < 0 || Number(node.mode) > 0o7777) return false
      if (node.kind === "directory") {
        if (!keys(node, ["kind", "path", "mode"])) return false
      } else if (
        node.kind !== "file" ||
        !keys(node, ["kind", "path", "mode", "bytes", "digest"]) ||
        !Number.isSafeInteger(node.bytes) ||
        Number(node.bytes) < 0 ||
        !digest(node.digest)
      )
        return false
    }
    nodes.set(node.path, node as TreeNode)
  }
  // A link/file cannot be an ancestor of a declared destination, regardless of node order.
  return [...nodes.values()].every((node) =>
    node.path
      .split("/")
      .slice(0, -1)
      .every((_, index, parts) => {
        const parent = nodes.get(parts.slice(0, index + 1).join("/"))
        return !parent || parent.kind === "directory"
      }),
  )
}

/** One link node as captured with lstat; symlinks keep their target text and are never followed. */
function validLinkedNodeShape(value: unknown): value is LinkedNode {
  if (!object(value) || !pluginRelativePath(value.path) || !Number.isInteger(value.mode) || Number(value.mode) < 0 || Number(value.mode) > 0o7777) return false
  if (value.kind === "symlink") return keys(value, ["kind", "path", "mode", "target"]) && typeof value.target === "string" && !value.target.includes("\0")
  return (value.kind === "directory" || value.kind === "file") && keys(value, ["kind", "path", "mode"])
}

function validPluginLinkShape(value: unknown): value is { bindingId: Sha256; topLevel: LinkedNode[] } {
  return (
    object(value) &&
    keys(value, ["bindingId", "topLevel"]) &&
    digest(value.bindingId) &&
    Array.isArray(value.topLevel) &&
    value.topLevel.every((node) => validLinkedNodeShape(node) && !node.path.includes("/")) &&
    new Set(value.topLevel.map((node: LinkedNode) => node.path)).size === value.topLevel.length
  )
}

function validPluginOptionShape(value: unknown): value is PluginOption {
  return object(value) && keys(value, ["type", "title", "description", "required", "sensitive", "default"]) && ["string", "number", "boolean"].includes(String(value.type)) && typeof value.title === "string" && typeof value.description === "string" && typeof value.required === "boolean" && typeof value.sensitive === "boolean" && (value.default === undefined || typeof value.default === value.type && (typeof value.default !== "number" || Number.isFinite(value.default)) || value.sensitive === true && object(value.default) && keys(value.default, ["secret"]) && typeof value.default.secret === "string")
}

export function pluginOptionEnvironmentName(key: string): string { return "CLAUDE_PLUGIN_OPTION_" + key.toUpperCase() }

export function renderPluginText(text: Text, paths: Pick<PackageTextBindings, "pluginRoot" | "projectDir"> & Partial<PackageTextBindings>): string {
  return text.map(part => {
    if (typeof part === "string") return part
    if ("secret" in part) return paths.resolveSecret?.(part.secret) ?? "{secret:" + part.secret + "}"
    if ("option" in part) return String(paths.resolveOption?.(part.option) ?? "${user_config." + part.option + "}")
    if ("environment" in part) return paths.resolveEnvironment?.(part.environment.name) ?? (part.environment.default ? renderPluginText(part.environment.default, paths) : "${" + part.environment.name + "}")
    // Display only: a caller that spawns the command checks for a missing executable first.
    if ("executable" in part) return paths.resolveExecutable?.(part.executable) ?? "${executable:" + part.executable + "}"
    return paths[part.binding] ?? "${" + (part.binding === "pluginData" ? "CLAUDE_PLUGIN_DATA" :
      ["pluginRoot", "skillDir", "projectDir"].includes(part.binding) ? "CLAUDE_SKILL_DIR" : part.binding) + "}"
  }).join("")
}

function validEntryShape(value: unknown): value is EntryV2 {
  if (
    !object(value) ||
    typeof value.id !== "string" ||
    !pluginRelativePath(value.sourcePath) ||
    typeof value.sourceName !== "string"
  )
    return false
  const base = ["id", "kind", "sourcePath", "sourceName", "display"]
  if (value.kind !== "skill" && value.display !== undefined && (!object(value.display) || !keys(value.display, ["displayName", "shortDescription"]) || !Object.values(value.display).every(item => typeof item === "string"))) return false
  if (value.kind === "cloud") return keys(value, [...base, "behavior"]) && cloudBehavior(value.behavior)
  if (value.kind === "opencode-plugin") return keys(value, [...base, "target", "options"]) && openCodePluginTarget(value.target) &&
    (value.options === undefined || json(value.options))
  if (value.kind === "skill" || value.kind === "command" || value.kind === "agent") {
    if (!text(value.instruction) || !invocation(value.invocation)) return false
    if (value.kind !== "skill") return keys(value, [...base, "instruction", "invocation"])
    return (
      keys(value, [...base, "directory", "instruction", "invocation", "display", "dependencies", "mcpDependencies"]) &&
      (value.directory === "" || pluginRelativePath(value.directory)) &&
      value.sourcePath === (value.directory ? value.directory + "/" : "") + "SKILL.md" &&
      object(value.display) && keys(value.display, ["displayName", "shortDescription", "iconSmall", "iconLarge", "brandColor", "defaultPrompt"]) && Object.values(value.display).every(item => typeof item === "string") &&
      [value.display.iconSmall, value.display.iconLarge].every(item => item === undefined || pluginRelativePath(item)) &&
      Array.isArray(value.dependencies) && value.dependencies.every(item => object(item) && keys(item, ["type", "value", "description", "transport", "url"]) && item.type === "mcp" && typeof item.value === "string" && optionalString(item.description) && (item.transport === undefined || ["stdio", "http", "sse"].includes(String(item.transport))) && (item.url === undefined || text(item.url))) &&
      strings(value.mcpDependencies)
    )
  }
  if (value.kind === "mcp") {
    base.push("defaultEnabled", "declaredTools", "localApp")
    if (value.defaultEnabled !== undefined && typeof value.defaultEnabled !== "boolean") return false
    if (value.localApp !== undefined && (!object(value.localApp) || !keys(value.localApp, ["name", "bundleId"]) || typeof value.localApp.name !== "string" || !value.localApp.name || !optionalString(value.localApp.bundleId))) return false
    if (value.declaredTools !== undefined && (!Array.isArray(value.declaredTools) || !value.declaredTools.every(tool => object(tool) && keys(tool, ["name", "title", "description", "readOnlyHint", "destructiveHint"]) && typeof tool.name === "string" && !!tool.name && optionalString(tool.title) && optionalString(tool.description) && (tool.readOnlyHint === undefined || typeof tool.readOnlyHint === "boolean") && (tool.destructiveHint === undefined || typeof tool.destructiveHint === "boolean")) || new Set(value.declaredTools.map(tool => tool.name)).size !== value.declaredTools.length)) return false
    if (value.timeouts !== undefined && (!object(value.timeouts) || !keys(value.timeouts, ["startupMs", "catalogMs", "executionMs"]) || !Object.values(value.timeouts).every(value => typeof value === "number" && Number.isFinite(value) && value >= 0))) return false
    if (value.forwardEnvironment !== undefined && (!Array.isArray(value.forwardEnvironment) || !value.forwardEnvironment.every(item => object(item) && keys(item, ["name", "source"]) && typeof item.name === "string" && (item.source === "local" || item.source === "remote")))) return false
    if (value.timeoutMs !== undefined && (!Number.isSafeInteger(value.timeoutMs) || Number(value.timeoutMs) < 0))
      return false
    if (value.transport === "stdio")
      return (
        keys(value, [...base, "transport", "officialRecipe", "command", "environment", "cwd", "timeoutMs", "floatingVersion", "forwardEnvironment", "timeouts", "loopbackPorts", "setup", "appEndpoints", "container"]) &&
        Array.isArray(value.command) &&
        value.command.every(text) &&
        textMap(value.environment) &&
        (value.cwd === undefined || text(value.cwd)) &&
        (value.floatingVersion === undefined ||
          (object(value.floatingVersion) &&
            keys(value.floatingVersion, ["commandIndex", "token"]) &&
            Number.isSafeInteger(value.floatingVersion.commandIndex) &&
            Number(value.floatingVersion.commandIndex) >= 0 &&
            Number(value.floatingVersion.commandIndex) < value.command.length &&
            typeof value.floatingVersion.token === "string")) &&
        (value.loopbackPorts === undefined ||
          (Array.isArray(value.loopbackPorts) && value.loopbackPorts.length > 0 &&
            value.loopbackPorts.every(port => Number.isSafeInteger(port) && Number(port) >= 1 && Number(port) <= 65535) &&
            new Set(value.loopbackPorts).size === value.loopbackPorts.length)) &&
        (value.setup === undefined || connectorSetup(value.setup)) &&
        (value.appEndpoints === undefined || connectorApp(value.appEndpoints)) &&
        (value.container === undefined || containerEntry(value)) &&
        officialMcpRecipe(value)
      )
    return (
      keys(value, [...base, "transport", "officialRecipe", "url", "headers", "timeoutMs", "oauth", "timeouts"]) &&
      (value.transport === "http" || value.transport === "sse") &&
      text(value.url) &&
      textMap(value.headers) &&
      (value.oauth === undefined ||
        value.oauth === false ||
        (object(value.oauth) &&
          keys(value.oauth, ["id", "componentId", "kind", "required", "serviceId", "serverUrl", "oauth"]) &&
          value.oauth.kind === "mcp-oauth" &&
          typeof value.oauth.id === "string" &&
          typeof value.oauth.componentId === "string" &&
          typeof value.oauth.required === "boolean" &&
          typeof value.oauth.serviceId === "string" &&
          typeof value.oauth.serverUrl === "string" &&
          (value.oauth.oauth === undefined ||
            (object(value.oauth.oauth) &&
              keys(value.oauth.oauth, ["clientId", "clientSecret", "scopes", "resource", "authorizationServerUrl", "redirectUri"]) &&
              optionalString(value.oauth.oauth.clientId) &&
              (value.oauth.oauth.clientSecret === undefined || text(value.oauth.oauth.clientSecret)) &&
              (value.oauth.oauth.scopes === undefined || strings(value.oauth.oauth.scopes)) &&
              optionalString(value.oauth.oauth.resource) &&
              optionalString(value.oauth.oauth.authorizationServerUrl) &&
              (value.oauth.oauth.redirectUri === undefined || oauthRedirectUri(value.oauth.oauth.redirectUri)))))) &&
      officialMcpRecipe(value)
    )
  }
  if (value.kind === "output-style") return keys(value, [...base, "instruction", "description", "keepCodingInstructions"]) && text(value.instruction) && optionalString(value.description) && typeof value.keepCodingInstructions === "boolean"
  if (value.kind === "monitor") return keys(value, [...base, "command", "description", "when"]) && text(value.command) && typeof value.description === "string" && object(value.when) && (value.when.kind === "always" && keys(value.when, ["kind"]) || value.when.kind === "skill" && keys(value.when, ["kind", "sourceName"]) && typeof value.when.sourceName === "string")
  if (value.kind === "lsp") return keys(value, [...base, "server"]) && languageServer(value.server)
  if (value.kind !== "hook" || !keys(value, [...base, "hook"]) || !object(value.hook)) return false
  const hook = value.hook
  return keys(hook, ["event", "matcher", "if", "type", "command", "args", "prompt", "model", "continueOnBlock", "timeoutSeconds", "async", "asyncRewake", "onFailure", "order", "scope"]) &&
    typeof hook.event === "string" && optionalString(hook.matcher) && optionalString(hook.if) &&
    typeof hook.timeoutSeconds === "number" && Number.isFinite(hook.timeoutSeconds) && hook.timeoutSeconds > 0 &&
    (hook.onFailure === "continue" || hook.onFailure === "block") && Number.isSafeInteger(hook.order) && Number(hook.order) >= 0 &&
    object(hook.scope) && (hook.scope.kind === "package" && keys(hook.scope, ["kind"]) || ["skill", "agent"].includes(String(hook.scope.kind)) && keys(hook.scope, ["kind", "entryId"]) && typeof hook.scope.entryId === "string") &&
    (hook.type === "command" && text(hook.command) && (hook.args === undefined || Array.isArray(hook.args) && hook.args.every(text)) && typeof hook.async === "boolean" && typeof hook.asyncRewake === "boolean" && hook.prompt === undefined && hook.model === undefined && hook.continueOnBlock === undefined ||
     hook.type === "prompt" && text(hook.prompt) && (hook.model === undefined || modelHint(hook.model)) && typeof hook.continueOnBlock === "boolean" && hook.command === undefined && hook.args === undefined && hook.async === undefined && hook.asyncRewake === undefined)
}
function openCodePluginTarget(value: unknown): value is OpenCodePluginTarget {
  if (!object(value)) return false
  if (value.kind === "file") return keys(value, ["kind", "entry"]) && pluginRelativePath(value.entry)
  return value.kind === "npm" && keys(value, ["kind", "package", "version", "integrity"]) &&
    typeof value.package === "string" && !!value.package && typeof value.version === "string" &&
    /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-((?:0|[1-9]\d*|\d*[a-zA-Z-][0-9a-zA-Z-]*)(?:\.(?:0|[1-9]\d*|\d*[a-zA-Z-][0-9a-zA-Z-]*))*))?(?:\+([0-9a-zA-Z-]+(?:\.[0-9a-zA-Z-]+)*))?$/.test(value.version) &&
    typeof value.integrity === "string" && /^sha512-[A-Za-z0-9+/]{86}==$/.test(value.integrity)
}

function languageServer(value: unknown): value is LanguageServer {
  const positive = (item: unknown) => item === undefined || Number.isSafeInteger(item) && Number(item) > 0
  const template = (item: unknown) => item === undefined || object(item) && keys(item, ["value", "bindings"]) && json(item.value) && object(item.bindings) && Object.entries(item.bindings).every(([pointer, binding]) => pointer.startsWith("/") && text(binding))
  return object(value) &&
    keys(value, ["command", "args", "extensionToLanguage", "transport", "env", "initializationOptions", "settings", "workspaceFolder", "startupTimeout", "shutdownTimeout", "requestTimeout", "restartOnCrash", "maxRestarts", "diagnostics"]) &&
    text(value.command) && value.command.length > 0 && Array.isArray(value.args) && value.args.every(text) &&
    object(value.extensionToLanguage) && Object.keys(value.extensionToLanguage).length > 0 &&
    Object.entries(value.extensionToLanguage).every(([extension, language]) => extension.length > 1 && extension.startsWith(".") && typeof language === "string" && !!language) &&
    (value.transport === "stdio" || value.transport === "socket") && textMap(value.env) &&
    template(value.initializationOptions) && template(value.settings) && (value.workspaceFolder === undefined || text(value.workspaceFolder)) &&
    positive(value.startupTimeout) && positive(value.shutdownTimeout) && positive(value.requestTimeout) &&
    typeof value.restartOnCrash === "boolean" && (value.maxRestarts === undefined || Number.isSafeInteger(value.maxRestarts) && Number(value.maxRestarts) >= 0) &&
    typeof value.diagnostics === "boolean"
}
function officialMcpRecipe(value: Record<string, unknown>): boolean {
  if (value.officialRecipe === undefined) return true
  if (value.timeoutMs !== undefined || value.timeouts !== undefined) return false
  if (value.transport === "stdio") {
    if (!["forwardEnvironment", "floatingVersion", "cwd", "loopbackPorts", "setup", "appEndpoints", "container"].every(key => value[key] === undefined) ||
      !object(value.environment) || Object.keys(value.environment).length !== 0 || !Array.isArray(value.command)) return false
    if (value.officialRecipe === "dbhub-readonly-v1") return value.command.length === 5 &&
      value.command.every((part, index) => literalText(part, ["npx", "-y", "@bytebase/dbhub@1.5.0", "--transport", "stdio"][index]!))
    return value.officialRecipe === "dbhub-readonly-v2" && value.command.length === 4 &&
    Array.isArray(value.command[0]) && value.command[0].length === 1 && object(value.command[0][0]) &&
    value.command[0][0].binding === "bundledNode" &&
    Array.isArray(value.command[1]) && value.command[1].length === 2 && object(value.command[1][0]) &&
    value.command[1][0].binding === "pluginRoot" && value.command[1][1] === "/dist/dbhub-stdio.mjs" &&
    literalText(value.command[2], "--transport") && literalText(value.command[3], "stdio")
  }
  return value.officialRecipe === "github-remote-v1" && literalText(value.url, "https://api.githubcopilot.com/mcp/") &&
    (value.oauth === undefined || value.oauth === false) && object(value.headers) && Object.keys(value.headers).length === 3 &&
    Array.isArray(value.headers.Authorization) && value.headers.Authorization.length === 2 && value.headers.Authorization[0] === "Bearer " &&
    object(value.headers.Authorization[1]) && keys(value.headers.Authorization[1], ["secret"]) && value.headers.Authorization[1].secret === "GITHUB_PERSONAL_ACCESS_TOKEN" &&
    literalText(value.headers["X-MCP-Toolsets"], "repos") && literalText(value.headers["X-MCP-Readonly"], "true")
}
function literalText(value: unknown, literal: string): boolean {
  return Array.isArray(value) && value.length === 1 && value[0] === literal
}

function cloudBehavior(value: unknown): boolean {
  if (!object(value) || typeof value.pipelineKind !== "string" || !/^[a-z][a-z0-9-]{0,63}$/.test(value.pipelineKind)) return false
  if ("inputContract" in value) {
    const defaults = value.budgetDefaults
    const limits = value.budgetLimits
    return keys(value, ["pipelineKind", "inputContract", "budgetDefaults", "budgetLimits", "tier", "upstreamData"]) &&
    ["research", "code-review", "docs", "office-report"].includes(value.pipelineKind) &&
    Array.isArray(value.inputContract) && value.inputContract.every(item => object(item) && keys(item, ["field", "description", "required"]) &&
      typeof item.field === "string" && typeof item.description === "string" && (item.required === undefined || typeof item.required === "boolean")) &&
    new Set(value.inputContract.map(item => item.field)).size === value.inputContract.length &&
    object(defaults) && object(limits) &&
    [defaults, limits].every(budget => keys(budget, ["max_iter", "max_tokens", "max_wall_clock_sec"]) &&
      [budget.max_iter, budget.max_tokens, budget.max_wall_clock_sec].every(item => Number.isSafeInteger(item) && Number(item) > 0)) &&
    Object.entries(defaults).every(([key, amount]) => Number(amount) <= Number(limits[key])) &&
    typeof value.tier === "string" && Array.isArray(value.upstreamData) && value.upstreamData.every(item => boundedString(item, 500))
  }
  if (!keys(value, ["pipelineKind", "fields", "fixed", "holdUsd", "upstreamData"]) ||
    !Array.isArray(value.fields) || value.fields.length > 16 || !value.fields.every(cloudField) ||
    !Array.isArray(value.fixed) || value.fixed.length > 16 || !value.fixed.every(item => object(item) && keys(item, ["name", "value"]) && cloudInputName(item.name) && boundedString(item.value, 4096)) ||
    typeof value.holdUsd !== "number" || !Number.isFinite(value.holdUsd) || value.holdUsd < 0 ||
    !Array.isArray(value.upstreamData) || value.upstreamData.length < 1 || value.upstreamData.length > 16 || !value.upstreamData.every(item => boundedString(item, 500))) return false
  const names = [...value.fields, ...value.fixed].map(item => item.name)
  return new Set(names).size === names.length
}
function cloudField(value: unknown): boolean {
  if (!object(value) || !cloudInputName(value.name) || typeof value.required !== "boolean" || !boundedString(value.label, 80) ||
    (value.help !== undefined && !boundedString(value.help, 500))) return false
  const base = ["name", "control", "required", "label", "help"]
  if (value.control === "select") {
    if (!keys(value, [...base, "options", "default"]) || !Array.isArray(value.options) || value.options.length < 1 || value.options.length > 32 ||
      !value.options.every(item => object(item) && keys(item, ["value", "label"]) && boundedString(item.value, 256) && boundedString(item.label, 80))) return false
    const values = value.options.map(item => item.value)
    return new Set(values).size === values.length && (value.default === undefined || boundedString(value.default, 256) && values.includes(value.default))
  }
  return keys(value, [...base, "minChars", "maxChars"]) && (value.control === "text" || value.control === "textarea") &&
    Number.isInteger(value.maxChars) && Number(value.maxChars) >= 1 && Number(value.maxChars) <= 65536 &&
    (value.minChars === undefined || Number.isInteger(value.minChars) && Number(value.minChars) >= 0 && Number(value.minChars) <= Number(value.maxChars))
}
function cloudInputName(value: unknown): boolean { return typeof value === "string" && /^[a-z][a-z0-9_]{0,63}$/.test(value) }
function boundedString(value: unknown, max: number): boolean { return typeof value === "string" && value.length > 0 && value.length <= max }

function json(value: unknown): value is Json {
  if (value === null || typeof value === "string" || typeof value === "boolean") return true
  if (typeof value === "number") return Number.isFinite(value)
  if (Array.isArray(value)) return value.every(json)
  return object(value) && Object.values(value).every(json)
}
function invocation(value: unknown): boolean {
  if (
    !object(value) ||
    !keys(value, [
      "argumentHint",
      "model",
      "agent",
      "fork",
      "userInvocable",
      "implicitInvocation",
      "allowedTools",
      "deniedTools",
      "availableTools",
      "arguments", "argumentSyntax", "effort", "paths", "preloadSkills", "memory", "maxTurns", "background",
    ])
  )
    return false
  const rules = (value: unknown) =>
    Array.isArray(value) &&
    value.every(
      (rule) =>
        object(rule) &&
        keys(rule, ["tool", "pattern"]) &&
        typeof rule.tool === "string" &&
        optionalString(rule.pattern),
    )
  return (
    optionalString(value.argumentHint) &&
    optionalString(value.agent) &&
    (value.model === undefined || modelHint(value.model)) &&
    typeof value.fork === "boolean" &&
    typeof value.userInvocable === "boolean" &&
    typeof value.implicitInvocation === "boolean" &&
    rules(value.allowedTools) &&
    rules(value.deniedTools) &&
    strings(value.arguments) && ["claude", "codex", "opencode", "literal"].includes(String(value.argumentSyntax)) &&
    strings(value.paths) && strings(value.preloadSkills) &&
    (value.effort === undefined || ["low", "medium", "high", "xhigh", "max"].includes(String(value.effort))) &&
    (value.memory === undefined || ["user", "project", "local"].includes(String(value.memory))) &&
    (value.maxTurns === undefined || Number.isSafeInteger(value.maxTurns) && Number(value.maxTurns) > 0) &&
    (value.background === undefined || typeof value.background === "boolean") &&
    (value.availableTools === undefined || rules(value.availableTools))
  )
}
function text(value: unknown): value is Text {
  return Array.isArray(value) && value.every(part => {
    if (typeof part === "string") return true
    if (!object(part)) return false
    if ("binding" in part) return keys(part, ["binding"]) && ["pluginRoot", "skillDir", "projectDir", "pluginData", "bundledNode", "bundledOfficePython", "appResources", "firstPartyCacheRoot"].includes(String(part.binding))
    if ("secret" in part) return keys(part, ["secret"]) && typeof part.secret === "string"
    if ("option" in part) return keys(part, ["option"]) && typeof part.option === "string"
    if ("executable" in part) return keys(part, ["executable"]) && typeof part.executable === "string"
    return keys(part, ["environment"]) && object(part.environment) && keys(part.environment, ["name", "default"]) &&
      typeof part.environment.name === "string" && (part.environment.default === undefined || text(part.environment.default))
  })
}
function textMap(value: unknown): boolean {
  return object(value) && Object.values(value).every(text)
}
function strings(value: unknown): boolean {
  return Array.isArray(value) && value.every((part) => typeof part === "string")
}
function oauthRedirectUri(value: unknown): boolean {
  if (typeof value !== "string" || /[\u0000-\u001f\u007f-\u009f]/.test(value) || !URL.canParse(value)) return false
  const url = new URL(value)
  return (url.protocol === "http:" || url.protocol === "https:") && !url.username && !url.password
}
function optionalString(value: unknown): boolean {
  return value === undefined || typeof value === "string"
}
function digest(value: unknown): boolean {
  return typeof value === "string" && /^sha256:[a-f0-9]{64}$/.test(value)
}
/** One line of text: not blank, at most `limit` characters, no control characters. */
function plainLine(value: unknown, limit: number): value is string {
  return typeof value === "string" && value.trim() !== "" && value.length <= limit && !/[\u0000-\u001f\u007f]/.test(value)
}
function connectorSetup(value: unknown): value is ConnectorSetup {
  if (!object(value) || !keys(value, ["app", "addon", "finalStep"]) || Object.keys(value).length === 0) return false
  const app = value.app
  if (app !== undefined && !(object(app) && keys(app, ["name", "bundle", "brewCask"]) && plainLine(app.name, 80) &&
    typeof app.bundle === "string" && /^[^./\\\u0000-\u001f][^/\\\u0000-\u001f]{0,250}\.app$/.test(app.bundle) &&
    typeof app.brewCask === "string" && /^[a-z0-9][a-z0-9@._+-]{0,99}$/.test(app.brewCask))) return false
  const addon = value.addon
  if (addon !== undefined && !(object(addon) && keys(addon, ["command"]) && Array.isArray(addon.command) &&
    addon.command.length > 0 && addon.command.length <= 64 && addon.command.every(word => plainLine(word, 4096)))) return false
  return value.finalStep === undefined || plainLine(value.finalStep, 300)
}
function connectorApp(value: unknown): value is ConnectorApp {
  return object(value) && keys(value, ["bundleId"]) && typeof value.bundleId === "string" && value.bundleId.length <= 255 &&
    /^[A-Za-z0-9-]+(\.[A-Za-z0-9-]+)+$/.test(value.bundleId)
}
/** Revision 7 `appEndpoints` of a local connector, for readers outside a package decode (hub declarations, search candidates); never throws. */
export function validConnectorApp(value: unknown): value is ConnectorApp {
  try {
    return connectorApp(value)
  } catch {
    return false
  }
}
/**
 * A container entry: a pinned image, `docker` and that image as the first two literal words, image arguments after them, environment
 * names a container accepts, and none of the fields that describe a host process.
 */
function containerEntry(value: Record<string, unknown>): boolean {
  const container = value.container
  if (!object(container) || !keys(container, ["image"]) || typeof container.image !== "string" || !parseImageReference(container.image)?.digest) return false
  const command = value.command as unknown[]
  return command.length >= 2 && literalText(command[0], "docker") && literalText(command[1], container.image) &&
    Object.keys(value.environment as object).every(name => /^[^=\s\u0000-\u001f]{1,256}$/.test(name)) &&
    ["loopbackPorts", "appEndpoints", "setup", "cwd", "floatingVersion", "forwardEnvironment", "officialRecipe"].every(key => value[key] === undefined)
}
/** The only command a container entry has: `["docker"], [image], ...args`. Never executed; it carries the image arguments to launch and names the connector. */
export function containerCommand(container: ConnectorContainer, args: readonly Text[]): Text[] {
  return [["docker"], [container.image], ...args]
}
/**
 * The OCI reference grammar (distribution reference). Undefined when it does not parse or names a digest other than sha256. A short
 * Docker Hub name gains `docker.io` and, with one path component, `library/`.
 */
export function parseImageReference(reference: string):
  | { registry: string; repository: string; tag?: string; digest?: Sha256 }
  | undefined {
  if (typeof reference !== "string" || reference.length > 512) return
  const match = /^([^@]+?)(?::([\w][\w.-]{0,127}))?(?:@(sha256:[a-f0-9]{64}))?$/.exec(reference)
  if (!match) return
  const [, name, tag, digest] = match
  const slash = name!.indexOf("/")
  const first = slash < 0 ? "" : name!.slice(0, slash)
  const domain = slash >= 0 && (first.includes(".") || first.includes(":") || first === "localhost")
  const registry = domain ? first : "docker.io"
  const path = domain ? name!.slice(slash + 1) : name!
  const component = "[a-z0-9]+(?:(?:[._]|__|-+)[a-z0-9]+)*"
  if (!new RegExp("^" + component + "(?:/" + component + ")*$").test(path) || registry.length + path.length > 255) return
  if (domain && !/^(?:[a-zA-Z0-9](?:[a-zA-Z0-9-]*[a-zA-Z0-9])?)(?:\.[a-zA-Z0-9](?:[a-zA-Z0-9-]*[a-zA-Z0-9])?)*(?::[0-9]+)?$/.test(registry)) return
  const repository = registry === "docker.io" && !path.includes("/") ? "library/" + path : path
  return { registry, repository, ...(tag !== undefined ? { tag } : {}), ...(digest !== undefined ? { digest: digest as Sha256 } : {}) }
}
/**
 * Each container entry whose image has no digest takes the digest `pins` gives for it (keyed by the image as written), and its
 * command's second word follows. Pure; an image `pins` lacks throws.
 */
export function pinContainerImages(pkg: PluginPackageV2, pins: ReadonlyMap<string, Sha256>): PluginPackageV2 {
  const entries = pkg.entries.map((entry) => {
    if (entry.kind !== "mcp" || entry.transport !== "stdio" || !entry.container || parseImageReference(entry.container.image)?.digest) return entry
    const digest = pins.get(entry.container.image)
    if (!digest) throw new Error("container image not pinned")
    const image = entry.container.image + "@" + digest
    return { ...entry, container: { image }, command: containerCommand({ image }, entry.command.slice(2)) }
  })
  return { ...pkg, entries }
}
/** Revision 6 `setup` of a local connector, for readers outside a package decode (search candidates); never throws. */
export function validConnectorSetup(value: unknown): value is ConnectorSetup {
  try {
    return connectorSetup(value)
  } catch {
    return false
  }
}
function keys(value: Record<string, unknown>, allowed: string[]): boolean {
  const key = Object.keys(value).find(key => !allowed.includes(key))
  if (key !== undefined) throw new UnknownField(value, key)
  return true
}
function object(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value)
}

export function pluginText(value: string, target: "process" | "instruction" = "process"): Text {
  const parts: Text[number][] = []
  let offset = 0
  for (const match of value.matchAll(/\$\{/g)) {
    if (match.index! < offset) continue
    let depth = 1
    let end = match.index! + 2
    for (; end < value.length && depth; end++) {
      if (value[end] === "$" && value[end + 1] === "{") { depth++; end++ }
      else if (value[end] === "}") depth--
    }
    if (depth) continue
    const expression = value.slice(match.index! + 2, end - 1)
    if (!/^(?:user_config\.[^}]+|[A-Za-z_][\w]*(?::-[\s\S]*)?)$/.test(expression)) continue
    const binding = pluginPathBinding(expression)
    if (target === "instruction" && !binding && !expression.startsWith("user_config.")) continue
    const split = expression.indexOf(":-")
    if (match.index! > offset) parts.push(value.slice(offset, match.index))
    parts.push(binding ? { binding } : expression.startsWith("user_config.") ? { option: expression.slice(12) } : { environment: { name: split < 0 ? expression : expression.slice(0, split), ...(split < 0 ? {} : { default: pluginText(expression.slice(split + 2)) }) } })
    offset = end
  }
  if (offset < value.length) parts.push(value.slice(offset))
  return parts.length ? parts : [value]
}
export function pluginPathBinding(value: string): "pluginRoot" | "skillDir" | "projectDir" | "pluginData" | undefined {
  return value === "CLAUDE_PLUGIN_ROOT" || value === "PLUGIN_ROOT" ? "pluginRoot" : value === "CLAUDE_SKILL_DIR" ? "skillDir" : value === "CLAUDE_PROJECT_DIR" ? "projectDir" : value === "CLAUDE_PLUGIN_DATA" || value === "PLUGIN_DATA" ? "pluginData" : undefined
}

function modelHint(value: unknown): value is ModelHint {
  return object(value) && ("alias" in value
    ? keys(value, ["alias"]) && typeof value.alias === "string"
    : keys(value, ["providerID", "modelID"]) && typeof value.providerID === "string" && typeof value.modelID === "string")
}

class UnknownField extends Error {
  constructor(readonly object: Record<string, unknown>, readonly key: string) { super("Unknown field: " + key) }
}

/** Shared shape validators also retain the offending unknown key for the strict decoder. */
export function validatePluginStructure(value: unknown, kind: "tree" | "link" | "linked-node" | "entry" | "option" | "opencode-target"):
  { valid: boolean; unknownField?: string } {
  try {
    return { valid: kind === "tree" ? validPluginTreeShape(value) : kind === "link" ? validPluginLinkShape(value) :
      kind === "linked-node" ? validLinkedNodeShape(value) : kind === "entry" ? validEntryShape(value) : kind === "opencode-target" ? openCodePluginTarget(value) : validPluginOptionShape(value) }
  } catch (error) {
    if (!(error instanceof UnknownField)) return { valid: false }
    const seen = new Set<object>()
    const locate = (part: unknown, path: string): string | undefined => {
      if (part === error.object) return path + "/" + error.key.replaceAll("~", "~0").replaceAll("/", "~1")
      if (part === null || typeof part !== "object" || seen.has(part)) return
      seen.add(part)
      for (const [key, child] of Object.entries(part)) {
        const found = locate(child, path + "/" + key.replaceAll("~", "~0").replaceAll("/", "~1"))
        if (found !== undefined) return found
      }
    }
    return { valid: false, unknownField: locate(value, "") }
  }
}

export function validPluginTree(value: unknown): value is TreeNode[] { return validatePluginStructure(value, "tree").valid }
export function validLinkedNode(value: unknown): value is LinkedNode { return validatePluginStructure(value, "linked-node").valid }
export function validPluginOption(value: unknown): value is PluginOption { return validatePluginStructure(value, "option").valid }

export function validOpenCodePluginTarget(value: unknown): value is OpenCodePluginTarget { return validatePluginStructure(value, "opencode-target").valid }
