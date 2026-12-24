import type { EnginePurpose } from "../../../../ext/host/shared/host-code"
import { officialConnectorCommandSource, officialConnectorConfig, officialConnectorGeneration } from "../official-connector-resources"
import { pluginInstructionDefinition, renderPluginText } from "@codepuppy/kernel"
import { join } from "node:path"
import { existsSync, readFileSync } from "node:fs"
import { applyEdits, modify, parse, type ParseError } from "jsonc-parser"
import { readRuntimeSnapshot } from "../../../../ext/host/shared/extension-runtime-snapshot-read"
import type { ExtensionRuntimeSnapshotV1 } from "../../../../ext/host/shared/extension-runtime-snapshot"
import { pluginDataDirectory } from "../../../../ext/host/shared/installed-plugin-settings"
import { PluginMcpBindingError, appPathBindings, packageMcpDefinition, packageServerExtras, consumerSecretReference, requirePathBindings } from "../../../../ext/host/shared/plugin-mcp-config"
import { projectServerConfig } from "../../../../ext/src/engine-transforms"
import { layoutPaths } from "../../../../ext/host/main/user-data-layout"
import { writeLayerFile } from "../../../../ext/host/main/layer-file"
import { safeResolveInCodePuppy } from "../codepuppy-workdir"
import { generationBootstrap } from "../../../../ext/host/main/fork-bootstrap"
import { NEUTRALIZED_MCP_SERVER } from "../../../../ext/host/main/mcp-default-deny"

/** Definitions contain only private file references. Credential values never enter a projection. */
export function packageEngineDocument(userDataPath: string, scope: "global" | { scopeKey: string; projectPath: string }, purpose: EnginePurpose = "interactive"): Record<string, unknown> {
  const snapshot = readRuntimeSnapshot(layoutPaths(userDataPath).engine)
  const agents: Record<string, unknown> = {}, commands: Record<string, unknown> = {}, servers: Record<string, unknown> = {}
  const bootstrap = generationBootstrap(purpose)
  for (const pkg of snapshot?.packages ?? []) {
    if (scope === "global" ? pkg.scope !== "global" : pkg.scope === "global" || pkg.scope.scopeKey !== scope.scopeKey) continue
    for (const item of pkg.entries) {
      if (!item.hostName || item.entry.kind !== "mcp" && (!item.enabled || item.tripped)) continue
      const bindings = { ...appPathBindings(pkg.provider, item.entry.sourceName, bootstrap), pluginRoot: pkg.packageRoot, projectDir: scope === "global" ? userDataPath : scope.projectPath,
        pluginData: pluginDataDirectory(pkg.pluginData, pkg.packageId), resolveEnvironment: (_name: string) => undefined,
        resolveSecret: (id: string) => item.entry.kind === "mcp" ? consumerSecretReference(userDataPath, pkg, item.hostName!, id) : undefined,
        resolveOption: (key: string) => {
          const value = pkg.options[key] ?? pkg.optionDefs?.[key]?.default
          if (pkg.optionDefs?.[key]?.sensitive && item.entry.kind !== "mcp") return undefined
          return typeof value === "object" ? consumerSecretReference(userDataPath, pkg, item.hostName!, value.secret) : value
        },
      }
      if (item.entry.kind === "mcp") {
        try {
        const official = officialConnectorGeneration(layoutPaths(userDataPath).engine, item.entry, pkg.secretRefs)
        let source
        // An official recipe without a runnable command stays out of the engine (the official failure channel), never a host fallback.
        if (official) try { source = officialConnectorCommandSource(official.name, item.entry, pkg.packageRoot, bindings.bundledNode) } catch {
          console.warn(`[packages-store] Connector ${item.hostName} awaits official-connector-needs-reentry`)
          continue
        }
        const server = projectServerConfig(official && source ? officialConnectorConfig(layoutPaths(userDataPath).engine, source, official.version, item.hostName, purpose).config : packageMcpDefinition(userDataPath, pkg, item.entry, item.hostName, scope === "global" ? userDataPath : scope.projectPath, bootstrap))
        if (server) servers[item.hostName] = { ...server, ...packageServerExtras(pkg, item.entry), ...(!item.enabled || item.tripped ? { disabled: true } : {}) }
        } catch (cause) {
          if (!(cause instanceof PluginMcpBindingError)) throw cause
          console.warn(`[packages-store] Connector ${item.hostName} awaits ${cause.code}`)
        }
      }
      if (item.entry.kind === "agent" || item.entry.kind === "command") {
        const definition = pluginInstructionDefinition(item.entry.instruction)
        try { requirePathBindings(definition.body, bindings) } catch (cause) {
          if (!(cause instanceof PluginMcpBindingError)) throw cause
          console.warn(`[packages-store] ${item.entry.kind} ${item.hostName} awaits ${cause.code}`)
          continue
        }
        const text = renderPluginText(definition.body, bindings)
        if (item.entry.kind === "agent") agents[item.hostName] = { prompt: text, description: definition.description ?? item.entry.sourceName, mode: "subagent" }
        if (item.entry.kind === "command") {
          const invocation = item.entry.invocation
          commands[item.hostName] = { template: text, description: definition.description ?? item.entry.sourceName,
            ...(invocation.fork ? { subagent: true } : {}),
            ...(invocation.agent ? { agent: pkg.entries.find(item => item.entry.kind === "agent" && item.entry.sourceName === invocation.agent)?.hostName ?? invocation.agent } : {}),
            ...(invocation.model ? { model: "alias" in invocation.model ? invocation.model.alias : invocation.model.providerID + "/" + invocation.model.modelID } : {}),
          }
        }
      }
    }
  }
  const skills = snapshot?.enabledSkillDirs.filter(item => scope === "global" ? item.scope === "global" : item.scope !== "global" && item.scope.scopeKey === scope.scopeKey).map(item => item.dir) ?? []
  return { ...(skills.length ? { skills } : {}), ...(Object.keys(agents).length ? { agents } : {}), ...(Object.keys(commands).length ? { commands } : {}), ...(Object.keys(servers).length ? { mcp: { servers } } : {}) }
}

/**
 * DESIGN-v033-core-reliability §4.5 / R29(#1919):写进热层(显式文件、项目文件)的托管包 MCP 一律是中和形态 ——
 * 引擎监视显式文件不得先行启动它,fork 之后才安装的也一样;连接只由托管收敛经运行时覆盖层开关(唯一启动方)。
 */
export function neutralizePackageMcp(document: Record<string, unknown>): Record<string, unknown> {
  if (!record(document.mcp) || !record(document.mcp.servers)) return document
  return { ...document, mcp: { ...document.mcp, servers: Object.fromEntries(Object.keys(document.mcp.servers).map((name) => [name, { ...NEUTRALIZED_MCP_SERVER }])) } }
}

const OWNED = /^\/\/ codepuppy-packages:([^\r\n]*)\r?\n/m
/** The comment records only the last projection's owned keys so removal can leave user entries intact. */
export function writeProjectPackageProjection(userDataPath: string, scopeKey: string, projectPath: string) {
  const file = safeResolveInCodePuppy(projectPath, "codepuppy.jsonc")
  if (!file) throw Error("Project extension configuration identity cannot be confirmed")
  const projected = neutralizePackageMcp(packageEngineDocument(userDataPath, { scopeKey, projectPath }))
  if (!existsSync(file) && (!record(projected.mcp) || !record(projected.mcp.servers) || !Object.keys(projected.mcp.servers).length)) return
  const original = existsSync(file) ? readFileSync(file, "utf8") : "{}\n"
  const errors: ParseError[] = []
  const user: unknown = parse(original, errors, { allowTrailingComma: true })
  if (errors.length || !record(user)) throw Error(`Project extension configuration cannot be read: ${file}`)
  const match = original.match(OWNED)
  const previous: unknown = match ? JSON.parse(match[1]!) : []
  const owned = Array.isArray(previous) ? previous.filter((key): key is string => typeof key === "string") : []
  // ADR-030: managed project projections are MCP-only. User agents/commands remain user-owned.
  const servers = record(projected.mcp) && record(projected.mcp.servers) ? projected.mcp.servers : {}
  let text = original.replace(OWNED, "")
  for (const name of owned) text = applyEdits(text, modify(text, ["mcp", "servers", name], undefined, { formattingOptions: { insertSpaces: true, tabSize: 2 } }))
  const maintained: string[] = []
  for (const [name, value] of Object.entries(servers)) {
    const existing = record(user.mcp) && record(user.mcp.servers) ? user.mcp.servers[name] : undefined
    if (existing !== undefined && !owned.includes(name)) continue
    text = applyEdits(text, modify(text, ["mcp", "servers", name], value, { formattingOptions: { insertSpaces: true, tabSize: 2 } }))
    maintained.push(name)
  }
  if (safeResolveInCodePuppy(projectPath, "codepuppy.jsonc") !== file) throw Error("Project extension configuration identity has moved")
  writeLayerFile(file, `// codepuppy-packages:${JSON.stringify(maintained)}\n` + text)
}

export function mergePackageEngineDocument(user: Record<string, unknown>, installed: Record<string, unknown>): Record<string, unknown> {
  const userMcp = record(user.mcp) ? user.mcp : {}
  const installedMcp = record(installed.mcp) ? installed.mcp : {}
  return { ...installed, ...user,
    ...(Array.isArray(installed.skills) ? { skills: [...new Set([...installed.skills, ...(Array.isArray(user.skills) ? user.skills : record(user.skills) && Array.isArray(user.skills.paths) ? user.skills.paths : [])])] } : {}),
    ...(["agents", "commands", "providers"].reduce<Record<string, unknown>>((result, key) => {
      const base = record(installed[key]) ? installed[key] : {}
      const added = record(user[key]) ? user[key] : {}
      if (record(installed[key]) || record(user[key])) result[key] = Object.fromEntries([...new Set([...Object.keys(base), ...Object.keys(added)])].map(name => [name, record(base[name]) && record(added[name]) ? { ...base[name], ...added[name] } : added[name] ?? base[name]]))
      return result
    }, {})),
    ...(record(installedMcp.servers) || record(userMcp.servers) ? { mcp: { ...installedMcp, ...userMcp, servers: { ...(record(installedMcp.servers) ? installedMcp.servers : {}), ...(record(userMcp.servers) ? userMcp.servers : {}) } } } : {}),
  }
}

function record(value: unknown): value is Record<string, unknown> { return !!value && typeof value === "object" && !Array.isArray(value) }
