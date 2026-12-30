import type { LauncherEnvironment } from "../../../util/src/codepuppy-connector-launch"
import type { DocumentPythonEnvironment } from "../../../util/src/codepuppy-document"
// Code Puppy tool identity on OpenCode 2 (ADR-041): who registered a tool, which authority vouches for it, where it
// runs. Replaces the v1 takeovers of tool/registry.ts, plugin/index.ts and mcp/index.ts that stamped identity at
// registration (#1662 L4).
//
// What OpenCode 2 gives a plugin: the registry (`tool.list()` / `tool.transform` editors) keyed by effective name,
// with `options.namespace`, and the configured MCP servers (`mcp.transform` editors). It does not record which plugin
// registered a tool. So identity is derived from facts the extension can observe:
//
//   · mcp      — the tool's namespace is the normalized name of a configured MCP server and the MCP layer registered
//                it for that server (its mark verifies, slice E2: packages/core/src/tool/codepuppy-mcp-tool-mint.ts)
//                ⇒ `mcp:<server>:<tool>`. For a server bound to the bundled Office manifest the tool must also be one the
//                attested declaration lists (slice E). Any other tool in that namespace is someone else's: it gets the
//                plugin identity below, never the server's identity or authority.
//   · builtin  — the tool was already in the registry when the extension's first transform ran, i.e. it came from
//                OpenCode's internal plugins that activate before configured plugins ⇒ `builtin::<id>`
//                If any non-builtin plugin activates before the extension, early tools cannot be told apart from
//                that plugin's, so they fall to the next rule instead (fail-closed: plugin class asks).
//   · host     — #1994 §4.1.2: an engine management tool the extension moved under `codepuppy` (upstream-rehome.ts):
//                it carries the mark that module mints, and the upstream ID it was moved from is in the early registry
//                ⇒ `host::<name>`. A same-named tool from anyone else has no mark and stays a plugin tool. A configured MCP
//                server whose name normalizes to `codepuppy` is isolated: its tools are neither MCP nor first-party.
//   · plugin   — everything else ⇒ `plugin:<origin>:<id>`; the extension's own tools carry the extension's module path
//                as origin (v1 used the loader spec, which is that path) and `codepuppy-bundled` authority only when
//                the bundled manifest verifies; any other tool's origin is unknown ("").
//
// Limits recorded in ADR-047 (authority registry `adr041-registration-identity`): OpenCode 2 keeps the last
// registration of an effective name, so a later plugin replacing an earlier tool cannot be detected from a plugin.
import { createHash } from "node:crypto"
import { readFileSync } from "node:fs"
import { fileURLToPath } from "node:url"
import { resolve } from "node:path"
import { governedMcpEvidence, type GovernedCloudMcp } from "../../../plugin/src/alpha-cloud-authority"
import type { ToolAuthority, ToolIdentity, ToolLocation } from "../../../schema/src/tool-identity"
import { registeredByMcpLayer } from "../../../schema/src/codepuppy-tool-policy"
import { CLOUD_SERVICE_ORIGIN, isCloudNativeTool } from "../../../schema/src/codepuppy-cloud-tools"
import { bundledFirstPartyManifest, declaredFirstPartyBinding } from "../../../core/src/mcp/codepuppy-first-party-mcp"
import { tryCodePuppyBootstrap } from "../../../util/src/codepuppy-bootstrap"
import { bundledPluginTools, type BundledPluginTools } from "./bundled-plugin"
import { canonicalJsonDigest } from "./store"
import { mcpBindingDigest, type McpEntry } from "./resolver"
import type { ToolTransportFact } from "./risk"
import type { ToolRule } from "@codepuppy/kernel"
import { REHOMED_TOOL_NAMESPACES } from "../../host/main/upstream-perception-dispositions"
import { REHOMED_NAMESPACE, rehomedFrom } from "../upstream-rehome"

const aliases: Readonly<Record<string, string>> = { Bash: "shell", Read: "read", Write: "write", Edit: "edit", MultiEdit: "edit", Glob: "glob", Grep: "grep", LS: "list", NotebookRead: "read", NotebookEdit: "edit", WebFetch: "webfetch", WebSearch: "websearch", TodoWrite: "todo", AskUserQuestion: "question", Agent: "subagent", Task: "subagent", Skill: "skill", KillShell: "shell_cancel", BashOutput: "shell_read" }
/** Codex spellings of the same built-ins, for tool rules only: hook payloads keep the Claude names above. */
const ruleAliases: Readonly<Record<string, string>> = { ...aliases, apply_patch: "patch", exec_command: "shell", spawn_agent: "subagent" }

/** Source spellings resolve against verified runtime facts, including this package's MCP bindings. */
export function packageToolRule(rule: ToolRule, facts: ToolFacts, bindings: Readonly<Record<string, string>>): ToolRule | undefined {
  const mcp = rule.tool.match(/^mcp__(.+?)__(.+)$/)
  const matches = mcp
    ? facts.identity.source === "mcp" && facts.identity.origin === (bindings["mcp::" + mcp[1]] ?? mcp[1]) && (mcp[2] === "*" || facts.identity.name === mcp[2])
    : rule.tool === "*" || (Object.hasOwn(ruleAliases, rule.tool) ? facts.identity.source === "builtin" && facts.identity.name === ruleAliases[rule.tool] : facts.technicalId === rule.tool || facts.identity.name === rule.tool)
  if (!matches) return
  return { tool: facts.technicalId, ...(rule.pattern === undefined ? {} : { pattern: bindings[(facts.identity.name === "subagent" ? "agent" : facts.identity.name) + "::" + rule.pattern] ?? rule.pattern }) }
}

/** Source hooks and invocation rules consume this same verified identity/field authority. */
export function packageToolCall(facts: ToolFacts, input: unknown, bindings: Readonly<Record<string, string>>, format: "claude" | "runtime", directory: string) {
  const name = facts.identity.source === "mcp"
    ? "mcp__" + (Object.entries(bindings).find(([key, value]) => key.startsWith("mcp::") && value === facts.identity.origin)?.[0].slice(5) ?? facts.identity.origin) + "__" + facts.identity.name
    : facts.identity.source === "builtin" ? Object.entries(aliases).find(([, value]) => value === facts.identity.name)?.[0] ?? facts.identity.name : facts.technicalId
  const fields: Readonly<Record<string, string>> = facts.identity.source === "builtin" && ["read", "write", "edit"].includes(facts.identity.name) ? { path: "file_path", oldString: "old_string", newString: "new_string", replaceAll: "replace_all" } : {}
  const mapping = format === "claude" ? fields : Object.fromEntries(Object.entries(fields).map(([runtime, source]) => [source, runtime]))
  return { name, input: input && typeof input === "object" && !Array.isArray(input) ? Object.fromEntries(Object.entries(input).map(([key, value]) => [mapping[key] ?? key, format === "claude" && key === "path" && fields.path && typeof value === "string" ? resolve(directory, value) : value])) : input }
}

/** Only MCP's advisory fields belong in approval metadata; server extension keys stay out. */
export function mcpToolAnnotations(value: unknown): Readonly<Record<string, unknown>> | undefined {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return
  const annotations = value as Record<string, unknown>
  return Object.fromEntries([
    ...["destructiveHint", "readOnlyHint", "idempotentHint", "openWorldHint"]
      .filter((key) => typeof annotations[key] === "boolean")
      .map((key) => [key, annotations[key]]),
    ...(typeof annotations.title === "string" ? [["title", annotations.title.slice(0, 200)]] : []),
  ])
}

/** Registry entry as the promise plugin API lists it. */
export interface RegisteredTool {
  readonly id: string
  readonly name: string
  readonly options?: { readonly namespace?: string; readonly permission?: string; readonly codemode?: boolean | object }
  /** I-02: the MCP layer copies the server's tool annotations onto its own registrations (packages/core/src/tool/mcp.ts). */
  readonly annotations?: unknown
  /** The server's display title for an MCP tool, copied by the same layer. */
  readonly title?: unknown
}

export interface ToolFacts {
  /** Effective (advertised) name: the registry key and the `execute.before` `tool` value. */
  readonly technicalId: string
  /** Whole-tool permission action OpenCode filters the snapshot by (`options.permission ?? id`). */
  readonly permission: string
  readonly identity: ToolIdentity
  readonly authority: ToolAuthority
  readonly bindingDigest?: string
  readonly location?: ToolLocation
  readonly transport?: ToolTransportFact
  /** #1568: display identifier of a verified bundled extension tool. */
  readonly readable?: string
  /** I-02: the server's own hints for an MCP-layer tool (untrusted; risk classification only raises on them). */
  readonly annotations?: Readonly<Record<string, unknown>>
  /** #2000: the server's display title for an MCP-layer tool (display only). */
  readonly title?: string
}

/** OpenCode 2 `normalizedName` (packages/core/src/tool/runtime.ts:288), restated; `identity.test.ts` pins it to upstream. */
export function normalizeToolName(name: string) {
  return name.replace(/[^a-zA-Z0-9_-]/g, "_")
}

/** OpenCode 2 registry namespace of an MCP server's tools (packages/core/src/tool/mcp.ts `namespace`). */
export function mcpNamespace(server: string) {
  return normalizeToolName(server).replaceAll(".", "_")
}

/** OpenCode 2 effective name of an MCP tool (`effectiveName` with namespace = normalized server name). */
export function mcpEffectiveName(server: string, tool: string) {
  return `${mcpNamespace(server)}_${normalizeToolName(tool)}`
}

/** The engine's management tools (main's ledger): host identities, as v1 gave the MCP resource tools. */
const hostNamespace = (namespace: string | undefined) => namespace !== undefined && REHOMED_TOOL_NAMESPACES.includes(namespace)

/** The Code Mode runner is rebuilt per snapshot and never registered; its calls reach `execute.before` as `execute`. */
export const CODE_MODE_TOOL = "execute"

export interface IdentityInput {
  /** Effective names present before the extension's first transform; undefined = not captured yet. */
  readonly early: ReadonlySet<string> | undefined
  /** True when a non-builtin plugin activates before the extension (early tools are then ambiguous). */
  readonly earlyAmbiguous: boolean
  /** Configured MCP servers (`mcp.transform` view after the extension's own entries). */
  readonly mcp: ReadonlyMap<string, McpEntry & Record<string, unknown>>
  /** The extension's own verified tools (bundled manifest), if any. */
  readonly bundled: BundledPluginTools | undefined
  /** Origin written for the extension's own tools. */
  readonly extOrigin: string
  /** 启动文档的 `cloudMcp`(`#1698`);缺席 = 没有治理云 MCP。 */
  readonly cloudMcp?: GovernedCloudMcp
  /** 启动文档的 `paths.officeMcpManifest`(`#1698`);缺席 = 不给第一方 MCP 声明。 */
  readonly documentPythonEnvironment?: DocumentPythonEnvironment
  readonly launchers?: LauncherEnvironment
  readonly officeMcpManifest?: string
  /** #1897: the cloud host main last pushed with the cloud access state; absent ⇒ the native cloud tools carry no location. */
  readonly cloudHost?: () => string | undefined
  /** #233: MCP server authorities already derived (`serverAuthorities`); absent ⇒ derived for this tool alone. */
  readonly authorities?: ServerAuthorities
}

/** One MCP server's authority, the tool names a bundled declaration lists, and the binding digest its tools carry. */
interface ServerAuthority {
  readonly authority: ToolAuthority
  readonly declared?: ReadonlySet<string>
  readonly bindingDigest: string
}

/**
 * #233: MCP server authorities by everything their derivation reads except files — server name, config entry, manifest path,
 * the Location's document Python setting, launchers and the governed cloud definition — kept by one policy instance and read
 * for every tool of the server and every request. The key is taken from those values at each lookup (`exactKey`), so an entry
 * changed in place afterwards is a new key. A new key is derived afresh, its files read as they are then, as core verifies a
 * server's declaration again only when its entry is built anew (mcp/index.ts `makeEntry`). Only a completed verification is
 * kept: one a failed read cut short is derived again next time.
 */
export type ServerAuthorities = Map<string, ServerAuthority>
export const serverAuthorities = (): ServerAuthorities => new Map()

/**
 * A key that tells apart every value a derivation can read: `undefined` from absent, array holes, -0, non-enumerable data
 * properties, a null prototype. Undefined when it cannot (a function, symbol, bigint, accessor, symbol key, other prototype
 * or cycle): those inputs are derived afresh every time and never kept.
 */
function exactKey(value: unknown, within: readonly object[] = []): string | undefined {
  switch (typeof value) {
    case "undefined":
      return "u"
    case "boolean":
      return value ? "t" : "f"
    case "number":
      return Object.is(value, -0) ? "n-0" : `n${value}`
    case "string":
      return JSON.stringify(value)
    case "object":
      break
    default:
      return undefined
  }
  if (value === null) return "z"
  if (within.includes(value)) return undefined
  const array = Array.isArray(value)
  const prototype = Object.getPrototypeOf(value)
  if (array ? prototype !== Array.prototype : prototype !== Object.prototype && prototype !== null) return undefined
  if (Object.getOwnPropertySymbols(value).length > 0) return undefined
  const parts: string[] = []
  for (const key of Object.getOwnPropertyNames(value)) {
    const property = Object.getOwnPropertyDescriptor(value, key)!
    if (!("value" in property)) return undefined
    const item = exactKey(property.value, [...within, value])
    if (item === undefined) return undefined
    parts.push(`${JSON.stringify(key)}${property.enumerable ? ":" : "~"}${item}`)
  }
  return `${array ? "[" : prototype === null ? "{0" : "{"}${parts.join(",")}${array ? "]" : "}"}`
}

/** Set when a file read failed; reset before each derivation that may be kept (derivations are synchronous). */
let unreadable = false
/**
 * Every policy read of the bundled manifest and protected code: one function, so `fileSha256` keeps its per-version digests
 * of the protected code across derivations.
 */
const readProtected = (file: string): Uint8Array => {
  try {
    return readFileSync(file)
  } catch (error) {
    unreadable = true
    throw error
  }
}
/** #233: a server authority derived afresh reads the manifest again only when its file version changed (core's memo). */
const readManifest = (file: string): unknown => {
  try {
    return bundledFirstPartyManifest(file)
  } catch (error) {
    unreadable = true
    throw error
  }
}


function serverAuthority(server: string, entry: McpEntry, input: IdentityInput): ServerAuthority {
  const known = input.authorities
  // The governed definition `governedMcpEvidence` falls back to when none is given: the published bootstrap's.
  const cloudMcp = known ? input.cloudMcp ?? tryCodePuppyBootstrap()?.cloudMcp : input.cloudMcp
  const key = known && exactKey([server, entry, input.officeMcpManifest, input.documentPythonEnvironment, input.launchers, cloudMcp])
  if (!known || key === undefined) {
    // #2000 item 21: derived afresh (no memo here, e.g. the video verification on each tool-table rebuild), still verified in
    // full; only the declaration file's decode is reused for an unchanged file version.
    const { authority, declared, bindingDigest } = mcpAuthority(server, entry, cloudMcp, input.officeMcpManifest, input.documentPythonEnvironment, input.launchers, readManifest)
    return { authority, declared, bindingDigest: bindingDigest ?? mcpBindingDigest(server, entry) }
  }
  const remembered = known.get(key)
  if (remembered) return remembered
  unreadable = false
  const { authority, declared, bindingDigest } = mcpAuthority(server, entry, cloudMcp, input.officeMcpManifest, input.documentPythonEnvironment, input.launchers, readManifest)
  const derived = { authority, declared, bindingDigest: bindingDigest ?? mcpBindingDigest(server, entry) }
  if (!unreadable) known.set(key, derived)
  return derived
}

export function mcpLocation(entry: McpEntry | undefined): ToolLocation | undefined {
  if (!entry) return undefined
  if (entry.type === "local") return { kind: "local" }
  const host = URL.canParse(entry.url) ? new URL(entry.url).hostname : ""
  return host ? { kind: "remote", host } : undefined
}

export function mcpTransportFact(entry: McpEntry | undefined): ToolTransportFact | undefined {
  if (!entry) return undefined
  if (entry.type === "remote") return { kind: "mcp-remote", url: entry.url }
  return { kind: "mcp-local", command: [...entry.command] }
}

/** `officeMcpManifest` = 启动文档的 `paths.officeMcpManifest`(`#1698`)。 */
export function authorityForMcp(name: string, entry: McpEntry, cloudMcp: GovernedCloudMcp | undefined, officeMcpManifest: string | undefined, pythonEnvironment?: DocumentPythonEnvironment, launchers?: LauncherEnvironment): ToolAuthority {
  return mcpAuthority(name, entry, cloudMcp, officeMcpManifest, pythonEnvironment, launchers).authority
}

/** The server's authority and, for a server bound to the bundled manifest, the tool names that manifest declares. */
function mcpAuthority(
  name: string,
  entry: McpEntry,
  cloudMcp: GovernedCloudMcp | undefined,
  officeMcpManifest: string | undefined,
  pythonEnvironment?: DocumentPythonEnvironment,
  launchers?: LauncherEnvironment,
  manifestOf?: (manifestPath: string) => unknown,
): { authority: ToolAuthority; declared?: ReadonlySet<string>; bindingDigest?: string } {
  const evidence = governedMcpEvidence(name, entry, cloudMcp)
  if (evidence)
    return {
      authority: {
        kind: "codepuppy-cloud",
        bindingId: `mcp:${encodeURIComponent(name)}`,
        evidenceDigest: `sha256:${createHash("sha256").update(evidence).digest("hex")}`,
      },
    }
  const matched = declaredFirstPartyBinding(name, entry, officeMcpManifest, readProtected, pythonEnvironment, launchers, manifestOf)
  const declared = matched?.declaration
  if (!declared || entry.type !== "local") return { authority: { kind: "not-asserted" } }
  return {
    authority: {
      kind: "codepuppy-bundled",
      bindingId: `mcp:${encodeURIComponent(name)}`,
      evidenceDigest: canonicalJsonDigest({ kind: "codepuppy-bundled-mcp", name, command: entry.command, environment: entry.environment ?? {}, cwd: entry.cwd ?? null, tools: declared.tools, declarationSha256: declared.declarationSha256, recipeSha256: declared.recipeSha256 }),
    },
    ...(matched?.binding ? { bindingDigest: canonicalJsonDigest({ kind: "codepuppy-bundled-mcp-binding", name, ...matched.binding }) } : {}),
    declared: new Set(declared.tools.map((tool) => (tool as { name?: unknown } | null)?.name).filter((tool): tool is string => typeof tool === "string")),
  }
}

/** Identity, authority and transport facts for one registered tool. */
export function toolFacts(tool: RegisteredTool, input: IdentityInput): ToolFacts {
  const technicalId = tool.id
  const permission = tool.options?.permission ?? tool.id
  const namespace = tool.options?.namespace
  const upstream = rehomedFrom(tool)
  if (upstream !== undefined && namespace === REHOMED_NAMESPACE && input.early?.has(upstream) && !input.earlyAmbiguous)
    return {
      technicalId,
      permission,
      identity: { source: "host", origin: "", name: tool.name },
      authority: { kind: "not-asserted" },
      bindingDigest: APP_BUILTIN_BINDING_DIGEST,
      location: { kind: "local" },
    }
  let borrowed = false
  if (namespace !== undefined) {
    // Several configured servers can normalize to one namespace (`docs.svc`, `docs_svc`): each is tried; the tool is a
    // plugin tool only when none of them registered it (review R1/2).
    for (const [server, entry] of input.mcp) {
      if (mcpNamespace(server) !== namespace.replaceAll(".", "_")) continue
      // #1994: `codepuppy` is Code Puppy's own namespace; a server normalizing to it vouches for nothing there.
      if (mcpNamespace(server) === REHOMED_NAMESPACE) {
        borrowed = true
        continue
      }
      // slice E2 (ADR-041): registered by the MCP layer for this server, under the effective name the registry gave it
      // then. The key does not move afterwards, while a listed tool's `options` (namespace included) is shared and
      // writable through a plugin's editor.get (review R1/1) — so the key, not the namespace, says whose tool it is.
      if (technicalId !== mcpEffectiveName(server, tool.name) || !registeredByMcpLayer(tool, server, tool.name)) {
        borrowed = true
        continue
      }
      const { authority, declared, bindingDigest } = serverAuthority(server, entry, input)
      // slice E (ADR-041): not one of the tools the bundled server's MCP layer registers ⇒ not that server's tool.
      if (declared && !declared.has(tool.name)) {
        borrowed = true
        continue
      }
      const annotations = mcpToolAnnotations(tool.annotations)
      const title = typeof tool.title === "string" && tool.title.trim() ? tool.title.trim().slice(0, 200) : undefined
      return {
        technicalId,
        permission,
        identity: { source: "mcp", origin: server, name: tool.name },
        authority: { ...authority },
        bindingDigest,
        location: mcpLocation(entry),
        transport: mcpTransportFact(entry),
        ...(annotations === undefined ? {} : { annotations }),
        ...(title === undefined ? {} : { title }),
      }
    }
  }
  if (!borrowed && input.early?.has(technicalId) && !input.earlyAmbiguous)
    return {
      technicalId,
      permission,
      identity: hostNamespace(namespace)
        ? { source: "host", origin: "", name: tool.name }
        : { source: "builtin", origin: "", name: technicalId },
      authority: { kind: "not-asserted" },
      bindingDigest: APP_BUILTIN_BINDING_DIGEST,
      location: { kind: "local" },
    }
  const own = !borrowed && input.bundled?.tools.has(technicalId) ? input.bundled : undefined
  // #1897 (D-11, ADR-041 amendment): a native cloud tool is minted only when the bundled manifest (SHA-verified) lists it
  // AND it is on CLOUD_NATIVE_TOOLS. A third-party plugin with the same name has no `own` and stays not-asserted.
  if (own && isCloudNativeTool(technicalId)) {
    const host = input.cloudHost?.()
    return {
      technicalId,
      permission,
      identity: { source: "plugin", origin: CLOUD_SERVICE_ORIGIN, name: technicalId },
      authority: { kind: "codepuppy-cloud", bindingId: CLOUD_NATIVE_BINDING_ID, evidenceDigest: APP_CLOUD_NATIVE_BINDING_DIGEST },
      bindingDigest: APP_CLOUD_NATIVE_BINDING_DIGEST,
      ...(host ? { location: { kind: "remote", host } } : {}),
      readable: `codepuppy:${technicalId}`,
    }
  }
  return {
    technicalId,
    permission,
    identity: { source: "plugin", origin: own ? input.extOrigin : "", name: technicalId },
    authority: own ? own.authority : { kind: "not-asserted" },
    bindingDigest: own ? own.authority.evidenceDigest : undefined,
    location: { kind: "local" },
    ...(own?.readable.get(technicalId) ? { readable: own.readable.get(technicalId) } : {}),
  }
}

/**
 * #366: what is known of a server's tool while the registry does not list it, from the permission action of its call alone.
 * The server is the configured one whose namespace the action begins with (the longest, where one begins another). Nothing
 * vouches for the tool and it has no binding digest, so a saved enable does not answer for it yet, while a deny holds. No
 * such server ⇒ a plugin tool of unknown origin, as `toolFacts` has it.
 */
export function unlistedToolFacts(action: string, servers: IdentityInput["mcp"]): ToolFacts {
  const [server, entry] =
    [...servers]
      .filter(([name]) => mcpNamespace(name) !== REHOMED_NAMESPACE && action.startsWith(`${mcpNamespace(name)}_`))
      .sort(([left], [right]) => mcpNamespace(right).length - mcpNamespace(left).length)[0] ?? []
  return {
    technicalId: action,
    permission: action,
    identity:
      server === undefined
        ? { source: "plugin", origin: "", name: action }
        : { source: "mcp", origin: server, name: action.slice(mcpNamespace(server).length + 1) },
    authority: { kind: "not-asserted" },
    location: mcpLocation(entry),
    transport: mcpTransportFact(entry),
  }
}

/**
 * #1994 (DESIGN-desktop-sole-authority-and-ux §4.4.2 point 7): how often a call's output needs a fresh secret collection.
 * `state-read` and `managed-catalog` tools write nothing a protected source holds, so they may reuse a refresh within the
 * same turn and collection epoch; anything else — shell, write, other plugins, MCP servers — refreshes at begin and end.
 * Trust comes from the verified first-party identity and authority, never from the name: a third party's same-named tool
 * is `may-mutate-disk`. `codepuppy_hub_search` updates main's signed catalog cache, which no protected source holds.
 */
export type SecretRefreshClass = "state-read" | "managed-catalog" | "may-mutate-disk"
const STATE_READ_TOOLS: ReadonlySet<string> = new Set(["codepuppy_hub_status", "codepuppy_access", "codepuppy_diagnostics"])
const MANAGED_CATALOG_TOOLS: ReadonlySet<string> = new Set(["codepuppy_hub_search"])

export function secretRefreshClass(facts: { readonly identity: ToolIdentity; readonly authority: ToolAuthority } | undefined): SecretRefreshClass {
  if (facts?.identity.source !== "plugin" || facts.authority.kind !== "codepuppy-bundled") return "may-mutate-disk"
  if (STATE_READ_TOOLS.has(facts.identity.name)) return "state-read"
  if (MANAGED_CATALOG_TOOLS.has(facts.identity.name)) return "managed-catalog"
  return "may-mutate-disk"
}

/** The Code Mode runner's identity: a builtin. Its child calls are judged one by one. */
export function codeModeFacts(): ToolFacts {
  return {
    technicalId: CODE_MODE_TOOL,
    permission: CODE_MODE_TOOL,
    identity: { source: "builtin", origin: "", name: CODE_MODE_TOOL },
    authority: { kind: "not-asserted" },
    bindingDigest: APP_BUILTIN_BINDING_DIGEST,
    location: { kind: "local" },
  }
}

/**
 * Builtins ship with the application and have no rebind lifecycle: a constant binding, so service/tool enabled records
 * survive version upgrades (§5). Same value v1 used.
 */
export const APP_BUILTIN_BINDING_DIGEST = canonicalJsonDigest({ kind: "codepuppy-app-builtin" })

/**
 * #1897: the native cloud tools ship with the application and call one service; like builtins they carry a constant
 * binding, so a user's choice for the cloud class or a cloud tool survives version upgrades (design §6 rejected option 4).
 */
export const APP_CLOUD_NATIVE_BINDING_DIGEST = canonicalJsonDigest({ kind: "codepuppy-app-cloud-native" })
export const CLOUD_NATIVE_BINDING_ID = "native:codepuppy-cloud"

/** The extension's module file: the bundle at runtime (`dist/plugin.js`), this source file under test. */
export function extModulePath(moduleUrl: string): string {
  return moduleUrl.startsWith("file:") ? fileURLToPath(moduleUrl) : moduleUrl
}

export function loadBundledTools(moduleUrl: string, manifestPath: string | undefined) {
  return bundledPluginTools({ source: "file", entry: moduleUrl }, manifestPath, readFileSync)
}

/** Identity of a root invocation, shared by masking and permission association. */
export const toolCallKey = (call: { sessionID: string; messageID: string; id: string }) => JSON.stringify([call.sessionID, call.messageID, call.id])
