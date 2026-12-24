import { realpathSync } from "node:fs"
import { basename, dirname, join } from "node:path"
import type { CodePuppyBootstrap } from "@opencode/util/codepuppy-bootstrap"
import { generationBootstrap } from "../main/fork-bootstrap"
import { layoutPaths } from "../main/user-data-layout"
import { officeRuntimePython } from "./office-advisories"
import { VIDEO_MCP_NAME } from "./media-attachment"
import { VIDEO_DECLARATION_ID } from "./video-service"
import type { ExtensionRuntimeSnapshotV1 } from "./extension-runtime-snapshot"
import { Schema, Option } from "effect"
import { pluginDataDirectory, storedPluginOption } from "./installed-plugin-settings"
import { renderPluginText, pluginOptionEnvironmentName, optionSecretNeed, type Entry, type PluginPackageV2, type Text, type PackageTextBindings } from "@codepuppy/kernel"
import type { McpConfigLeafV1 } from "./plugin-install"

export class PluginMcpBindingError extends Error {
  constructor(readonly code: "missing-config" | "dependency-missing", readonly field: string) { super(code + ": " + field) }
}

/** The bundled interpreter under Code Puppy's resources on `platform` (I-04: Windows has `python.exe`, not `bin/python3`). */
export function officeRuntimePythonPath(codepuppyResources: string, platform: string): string {
  return join(codepuppyResources, "office-runtime", ...officeRuntimePython(platform).split("/"))
}

type AppPathBindings = Pick<PackageTextBindings, "bundledNode" | "bundledOfficePython" | "appResources" | "firstPartyCacheRoot">

/**
 * §4.4 item 4: the four app-owned path slots come only from this generation's bootstrap — its realpath-verified
 * launchers and the real resources root its Office manifest names (the same anchor core's first-party binding reads).
 * Resources and cache roots reach only Code Puppy's own bundled packages.
 */
export function appPathBindings(provider: PluginPackageV2["provider"] | undefined, sourceName: string, bootstrap: CodePuppyBootstrap | undefined = generationBootstrap()): AppPathBindings {
  const launchers = bootstrap?.launchers
  let resources: string | undefined
  try { resources = bootstrap && realpathSync(dirname(dirname(bootstrap.paths.officeMcpManifest))) } catch { resources = undefined }
  const bundled = provider === "bundled"
  return {
    bundledNode: launchers?.node,
    bundledOfficePython: resources && officeRuntimePythonPath(resources, process.platform),
    appResources: bundled ? resources : undefined,
    firstPartyCacheRoot: bundled ? launchers?.firstPartyCacheRoots[sourceName === VIDEO_MCP_NAME ? VIDEO_DECLARATION_ID : sourceName] : undefined,
  }
}

/** A referenced path slot without a value fails closed; it never renders as a placeholder variable. */
export function requirePathBindings(text: Text, bindings: Partial<PackageTextBindings>) {
  for (const part of text) {
    if (typeof part !== "string" && "binding" in part && bindings[part.binding] === undefined) throw new PluginMcpBindingError("dependency-missing", part.binding)
    if (typeof part !== "string" && "executable" in part && bindings.resolveExecutable?.(part.executable) === undefined) throw new PluginMcpBindingError("dependency-missing", "executable:" + part.executable)
    if (typeof part !== "string" && "environment" in part && part.environment.default) requirePathBindings(part.environment.default, bindings)
  }
}

/** Normalized package entries retain their source argv through the existing v1 projection. */
export function pluginMcpConfig(entry: Extract<Entry, { kind: "mcp" }>, bindings?: PackageTextBindings): McpConfigLeafV1 {
  return renderMcpConfig(entry, text => {
    if (bindings) requirePathBindings(text, bindings)
    return renderPluginText(text, bindings ?? { pluginRoot: "${CLAUDE_PLUGIN_ROOT}", projectDir: "${CLAUDE_PROJECT_DIR}" })
  }, bindings)
}

function renderMcpConfig(entry: Extract<Entry, { kind: "mcp" }>, render: (text: Text) => string, bindings?: PackageTextBindings, variable: (text: Text) => string | undefined = render): McpConfigLeafV1 {
  const variables = (fields: Record<string, Text>) => Object.fromEntries(Object.entries(fields).flatMap(([key, text]) => { const value = variable(text); return value === undefined ? [] : [[key, value]] }))
  const timing = { ...(entry.timeoutMs === undefined ? {} : { timeout: entry.timeoutMs }), ...(entry.timeouts ? { timeouts: entry.timeouts } : {}) }
  if (entry.transport !== "stdio") return {
    type: "remote", transport: entry.transport, url: render(entry.url), headers: variables(entry.headers), ...timing,
    ...(entry.oauth === false ? { oauth: false } : entry.oauth?.oauth ? { oauth: {
      ...(entry.oauth.oauth.clientId ? { clientId: entry.oauth.oauth.clientId } : {}),
      ...(entry.oauth.oauth.clientSecret ? { clientSecret: render(entry.oauth.oauth.clientSecret) } : {}),
      ...(entry.oauth.oauth.scopes ? { scope: entry.oauth.oauth.scopes.join(" ") } : {}),
      ...(entry.oauth.oauth.redirectUri ? { redirectUri: entry.oauth.oauth.redirectUri } : {}),
    } } : {}),
  }
  const forwarded = bindings ? Object.fromEntries((entry.forwardEnvironment ?? []).flatMap(variable => {
    if (variable.source === "remote") throw new PluginMcpBindingError("dependency-missing", variable.name)
    const value = bindings.resolveEnvironment(variable.name)
    return value === undefined ? [] : [[variable.name, value]]
  })) : {}
  return { type: "local", command: entry.command.map(render),
    environment: { ...forwarded, ...variables(entry.environment) },
    ...(entry.forwardEnvironment ? { forwardEnvironment: entry.forwardEnvironment } : {}),
    ...(entry.cwd ? { cwd: render(entry.cwd) } : {}), ...timing,
  }
}

type PluginProcessSource = {
  description: Pick<import("@codepuppy/kernel").PluginPackageV2, "options"> & Partial<Pick<import("@codepuppy/kernel").PluginPackageV2, "provider" | "secrets">>
  /** The rendered entry's source name selects its first-party cache root. */
  sourceName?: string
  /**
   * The package provider that selects app-owned path slots and the Claude plugin environment, when the description is a
   * runtime-snapshot projection without one (main's activation path passes it here). A `bundled` package gets no plugin
   * environment, so a first-party connector's environment equals its declaration (#1775).
   */
  provider?: import("@codepuppy/kernel").PluginPackageV2["provider"]
  /** This generation's document for the caller's engine purpose (main); the sidecar's published one when absent. */
  bootstrap?: CodePuppyBootstrap
  settings: import("./installed-plugin-settings").InstalledPluginSettingsV1
  pluginRoot: string
  /** KR 5: the installed package's executable table for this host (snapshot `executables`). */
  executables?: Readonly<Record<string, string>>
  projectDir: string
  skillDir?: string
  resolveEnvironment(name: string): string | undefined
  resolveOptionSecret(reference: string): string | undefined
  resolveSecret(id: string): string | undefined
}

export function pluginProcessConfig(input: PluginProcessSource) {
  const secretValues = new Set<string>()
  const values = new Map<string, string | number | boolean>()
  const option = (key: string) => {
    if (values.has(key)) return values.get(key)
    const definition = input.description.options?.[key]
    if (!definition) return
    const stored = storedPluginOption(input.settings, key) === undefined ? definition.default : storedPluginOption(input.settings, key)
    const reference = typeof stored === "object" ? input.settings.secretRefs[stored.secret] : undefined
    const encoded = reference && input.resolveOptionSecret(reference)
    const decoded = encoded === undefined ? undefined : definition.type === "string" ? Option.some(encoded) : Schema.decodeUnknownOption(Schema.fromJsonString(Schema.Unknown))(encoded)
    if (decoded && Option.isNone(decoded)) throw new PluginMcpBindingError("missing-config", key)
    const value: unknown = typeof stored === "object" ? decoded && Option.isSome(decoded) ? decoded.value : undefined : stored
    if (value === undefined) {
      if (definition.required) throw new PluginMcpBindingError("missing-config", key)
      return
    }
    if (typeof value !== definition.type || typeof value === "number" && !Number.isFinite(value)) throw new PluginMcpBindingError("missing-config", key)
    if (definition.sensitive && String(value)) secretValues.add(String(value))
    values.set(key, value as string | number | boolean)
    return value as string | number | boolean
  }
  const bindings: PackageTextBindings = { ...appPathBindings(input.provider ?? input.description.provider, input.sourceName ?? "", input.bootstrap ?? generationBootstrap()), pluginRoot: input.pluginRoot, projectDir: input.projectDir, skillDir: input.skillDir,
    pluginData: pluginDataDirectory(input.settings.dataHome, input.settings.packageId), resolveOption: option, resolveExecutable: packageExecutable(input.pluginRoot, input.executables),
    resolveEnvironment: input.resolveEnvironment, resolveSecret: id => {
      const value = input.resolveSecret(id)
      if (value) secretValues.add(value)
      return value
    },
  }
  const environment = () => {
    // Only consumed required options can stop an entry. Other unset options simply have no environment export.
    const names = new Map<string, string[]>()
    for (const key of Object.keys(input.description.options ?? {})) {
      const name = pluginOptionEnvironmentName(key)
      names.set(name, [...(names.get(name) ?? []), key])
    }
    // #1775 / DESIGN-v033-plugins-preview-office §4.8:「是否随包」与 app 路径槽(上面 bindings)用同一个表达式。
    const environment: Record<string, string> = (input.provider ?? input.description.provider) === "bundled" ? {} : { CLAUDE_PLUGIN_ROOT: input.pluginRoot, CLAUDE_PLUGIN_DATA: pluginDataDirectory(input.settings.dataHome, input.settings.packageId) }
    if (input.skillDir) environment.CLAUDE_SKILL_DIR = input.skillDir
    for (const [name, keys] of names) {
      if (keys.length !== 1) continue
      const key = keys[0]!
      const definition = input.description.options![key]!
      const stored = storedPluginOption(input.settings, key) === undefined ? definition.default : storedPluginOption(input.settings, key)
      if (stored === undefined) continue
      const value = option(key)
      if (value !== undefined) environment[name] = String(value)
    }
    return environment
  }
  const render = (text: Text): string => {
    for (const part of text) {
      if (typeof part === "string") continue
      if ("environment" in part && bindings.resolveEnvironment(part.environment.name) === undefined) {
        const fallback = part.environment.default
        if (fallback?.length === 1 && typeof fallback[0] !== "string" && "secret" in fallback[0]! && bindings.resolveSecret(fallback[0].secret) === undefined)
          throw new PluginMcpBindingError("dependency-missing", part.environment.name)
        if (fallback) render(fallback)
        else throw new PluginMcpBindingError("dependency-missing", part.environment.name)
      }
      if ("option" in part && bindings.resolveOption(part.option) === undefined) throw new PluginMcpBindingError("missing-config", part.option)
      if ("secret" in part && bindings.resolveSecret(part.secret) === undefined) throw new PluginMcpBindingError("missing-config", part.secret)
    }
    requirePathBindings(text, bindings)
    return renderPluginText(text, bindings)
  }
  return { bindings, environment, render, secretValues }
}

export function bindPluginMcp(input: PluginProcessSource & { entry: Extract<Entry, { kind: "mcp" }> }): McpConfigLeafV1 {
  const process = pluginProcessConfig({ ...input, sourceName: input.entry.sourceName })
  const optional = (text: Text, field: string): boolean => text.some(part => {
    if (typeof part === "string") return false
    if ("secret" in part) return (field === part.secret || field === "") && input.description.secrets?.some(need => need.id === part.secret && need.optional === true) === true
    if ("option" in part) return (field === part.option || field === "") && optionSecretNeed({ secrets: input.description.secrets ?? [], options: input.description.options }, part.option)?.optional === true
    return "environment" in part && part.environment.default !== undefined && optional(part.environment.default, part.environment.name === field ? "" : field)
  })
  const config = renderMcpConfig(input.entry, process.render, process.bindings, text => {
    try { return process.render(text) }
    catch (error) { if (error instanceof PluginMcpBindingError && optional(text, error.field)) return; throw error }
  })
  if (config.type !== "local") return config
  selectMcpVersion(config, input.entry, input.settings.mcpVersions[input.entry.id])
  return { ...config, environment: { ...process.environment(), ...config.environment } }
}

/**
 * The installed entry's MCP definition as the engine receives it. `values` replaces how its secret and option parts render (the
 * connector launch host leaves them open to compare a launch with the installed one); every path and executable is the package's.
 */
export function packageMcpDefinition(userDataPath: string, pkg: ExtensionRuntimeSnapshotV1["packages"][number], entry: Extract<import("@codepuppy/kernel").EntryV2, { kind: "mcp" }>, server: string, projectDir: string, bootstrap: CodePuppyBootstrap | undefined = generationBootstrap(), values?: Pick<PackageTextBindings, "resolveSecret" | "resolveOption">) {
  // A global bundled connector follows the session's workspace, as core's verified first-party template does.
  const workspace = pkg.provider === "bundled" && pkg.scope === "global" ? WORKSPACE_SLOT : projectDir
  const config = pluginMcpConfig(entry, { ...appPathBindings(pkg.provider, entry.sourceName, bootstrap), pluginRoot: pkg.packageRoot, projectDir: workspace, pluginData: pluginDataDirectory(pkg.pluginData, pkg.packageId),
    resolveExecutable: packageExecutable(pkg.packageRoot, pkg.executables),
    resolveEnvironment: () => undefined, resolveSecret: id => consumerSecretReference(userDataPath, pkg, server, id),
    resolveOption: key => {
      const value = pkg.options[key] ?? pkg.optionDefs?.[key]?.default
      return typeof value === "object" ? consumerSecretReference(userDataPath, pkg, server, value.secret) : value
    },
    ...values,
  })
  selectMcpVersion(config, entry, pkg.mcpVersions?.[entry.id])
  return config
}

/** The workspace word of a global bundled connector: core's first-party template slot, filled with the session's directory at spawn. */
export const WORKSPACE_SLOT = "{workspace}"

/** KR 5: this host's native executable inside the installed package root, or undefined when the host has no build. */
function packageExecutable(packageRoot: string, executables: Readonly<Record<string, string>> | undefined) {
  return (name: string) => {
    const rel = executables && Object.hasOwn(executables, name) ? executables[name] : undefined
    return rel === undefined ? undefined : join(packageRoot, ...rel.split("/"))
  }
}

/** The bundled video service keeps frame results on the direct MCP path, as the first-party definition does. */
export function packageServerExtras(pkg: Pick<ExtensionRuntimeSnapshotV1["packages"][number], "provider">, entry: { sourceName: string }) {
  return pkg.provider === "bundled" && entry.sourceName === VIDEO_MCP_NAME ? { codemode: false as const } : {}
}

function selectMcpVersion(config: McpConfigLeafV1, entry: Extract<Entry, { kind: "mcp" }>, version: string | undefined) {
  if (config.type !== "local" || entry.transport !== "stdio" || !entry.floatingVersion || !version) return
  const npm = entry.command[0]?.[0] === "npx"
  const token = entry.floatingVersion.token
  const name = npm ? token.replace(/(?<!^)@[^@/]*$/, "") : token.split("==")[0]!
  config.command[entry.floatingVersion.commandIndex] = name + (npm ? "@" : "==") + version
}

export function consumerSecretReference(userDataPath: string, pkg: ExtensionRuntimeSnapshotV1["packages"][number], server: string, id: string) {
  const reference = pkg.secretRefs[id]
  if (!reference) return undefined
  const file = reference.slice(6, -1)
  return `{file:${join(layoutPaths(userDataPath).mcpSecrets, server, basename(dirname(file)), basename(file))}}`
}
