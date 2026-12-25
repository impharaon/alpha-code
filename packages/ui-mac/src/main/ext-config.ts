import { engineStoragePaths } from "./engine-paths"
import { officialConnectorCommandSource, officialConnectorConfig, officialConnectorGeneration } from "./official-connector-resources"
import { generationBootstrap } from "../../../ext/host/main/fork-bootstrap"
import fs from "node:fs"
import path from "node:path"
import { applyEdits, format, modify, parse, type ParseError } from "jsonc-parser"
import type { EngineDocumentCheck } from "@opencode/core/config/codepuppy-document-shape"
import catalog from "../../../ext/host/main/codepuppy-models.json"
import { byokEngineId, type CodePuppyModelCatalog, type ProviderAddressRejection, type ProviderInput, type ProviderResult } from "../../../ext/host/shared/codepuppy-model-types"
import { BYOK_ADAPTERS } from "../../../ext/host/main/byok-adapters"
import { isExtensionName } from "../shared/extension-name"
import { codepuppyJsoncPath, classifyProviderKey, type ProviderKeyKind } from "../../../ext/host/main/engine-config-truth"
import { sealEnginePluginAdditions } from "./engine-plugin-seal"
import { writeFileAtomicSync } from "../../../ext/host/main/ext-atomic-fs"
import { commandHeadBase } from "./platform"
import { classifyBaseUrl } from "./network-egress-derived"
import { readRuntimeSnapshot } from "../../../ext/host/shared/extension-runtime-snapshot-read"
import { packageMcpDefinition } from "../../../ext/host/shared/plugin-mcp-config"
import { layoutPaths } from "../../../ext/host/main/user-data-layout"
import { desktopUserDataPath } from "../../../ext/host/main/user-data-path"
export { PROVIDER_KEYCHAIN_MARKER, type ProviderKeyKind } from "../../../ext/host/main/engine-config-truth"

// Installers write the ledger and projections. These writes are explicit user configuration edits.
const userConfigPath = codepuppyJsoncPath
export const mcpPluginTargetPath = codepuppyJsoncPath
// Explicit provider-key replacement still retires plaintext from both current user inputs.
function providerReadPaths() { return [...new Set([codepuppyJsoncPath(), path.join(engineStoragePaths().config, "opencode.json")])] }
export type ConfigResult = { ok: true } | { ok: false; reason: string; code?: ProviderAddressRejection }

const SAFE_MCP_FIELDS = new Set([
  "type",
  "command",
  "url",
  "environment",
  "headers",
  "disabled",
  "enabled",
  "cwd",
  "timeout", "timeouts", "forwardEnvironment",
  "oauth", "transport",
])

const SAFE_COMMAND_HEADS = new Set(["uv", "uvx", "node", "npx", "bun", "bunx", "python", "python3", "git", "deno"])

const SAFE_ABS_PREFIXES = ["/opt/homebrew/bin/", "/usr/local/bin/", "/usr/bin/"]

const EVAL_FLAGS = new Set(["-e", "--eval", "-p", "--print", "-c", "--command", "eval"])

const DANGEROUS_ENV = new Set([
  "NODE_OPTIONS",
  "LD_PRELOAD",
  "LD_LIBRARY_PATH",
  "DYLD_INSERT_LIBRARIES",
  "DYLD_LIBRARY_PATH",
  "PYTHONSTARTUP",
  "BUN_INSPECT",
])

export type BuiltinPolicyEdit = { path: string[]; value: unknown; onlyIfAbsent?: boolean }

const MCP_ADDRESS_REJECTION_REASON: Record<ProviderAddressRejection, string> = {
  "invalid-url": "the server URL is not a valid URL (it must start with https://)",
  "not-https": "only https:// server URLs are supported",
  loopback: "the server URL points at this machine (localhost / 127.0.0.1); local addresses are not supported",
  "host-shape": "the server URL host must be a DNS name or an IPv4 address",
  port: "the server URL port is out of range",
}

export function validateServer(server: Record<string, unknown>, source: "plugin" | "connector" = "connector"): ConfigResult {
  for (const key of Object.keys(server)) {
    if (!SAFE_MCP_FIELDS.has(key)) return { ok: false, reason: `field not allowed: ${key}` }
  }
  const command = (server as { command?: unknown }).command
  if (Array.isArray(command) && command.length > 0) {
    const head = String(command[0])
    const base = commandHeadBase(head)
    const allowed = SAFE_COMMAND_HEADS.has(base) || SAFE_ABS_PREFIXES.some((p) => head.startsWith(p))
    if (source !== "plugin" && !allowed) return { ok: false, reason: `command not allowed: ${head}` }
    // A whitelisted head with arbitrary args is still config-time RCE — the command-head check alone
    // doesn't cover `node -e <payload>`. Reject inline-eval flags in the args (C2).
    for (const arg of command.slice(1)) {
      if (typeof arg !== "string") return { ok: false, reason: "command args must be strings" }
      if (source !== "plugin" && EVAL_FLAGS.has(arg)) return { ok: false, reason: `command arg not allowed: ${arg}` }
    }
  }
  const url = (server as { url?: unknown }).url
  if (url !== undefined) {
    // `#1381`(基线 I4):远程 MCP 的地址准入与出网准入**同一个函数**(network-egress-derived.ts classifyBaseUrl:https、
    // 非 loopback、DNS 名或 IPv4 字面量、端口在范围内)—— 出网派生收不进放行集合的地址,添加那一刻就拒。此前这里放行
    // loopback `http://`,而出网侧拒 ⇒「加得进、连不上」(与 `#1383` 自定义节点的症状同形)。拒绝带类别 `code`,renderer 据此说人话。
    const portable = source === "plugin" && typeof url === "string" && (url.includes("${") || url.includes("{file:") || URL.canParse(url) && ["http:", "https:"].includes(new URL(url).protocol))
    const address = portable ? { ok: true as const } : classifyBaseUrl(url, "mcp")
    if (!address.ok) return { ok: false, reason: MCP_ADDRESS_REJECTION_REASON[address.code], code: address.code }
  }
  // environment / headers were previously accepted by field-name only — their VALUES were unvalidated
  // (C2). Require string maps and block loader/hook env vars that achieve code execution.
  const environment = (server as { environment?: unknown }).environment
  if (environment !== undefined) {
    if (typeof environment !== "object" || environment === null || Array.isArray(environment))
      return { ok: false, reason: "environment must be an object" }
    for (const [k, v] of Object.entries(environment as Record<string, unknown>)) {
      if (source !== "plugin" && DANGEROUS_ENV.has(k)) return { ok: false, reason: `env var not allowed: ${k}` }
      if (typeof v !== "string") return { ok: false, reason: `env value must be a string: ${k}` }
    }
  }
  const headers = (server as { headers?: unknown }).headers
  if (headers !== undefined) {
    if (typeof headers !== "object" || headers === null || Array.isArray(headers))
      return { ok: false, reason: "headers must be an object" }
    for (const v of Object.values(headers as Record<string, unknown>)) {
      if (typeof v !== "string") return { ok: false, reason: "header values must be strings" }
    }
  }
  return { ok: true }
}

export type ConfigLeafEdit = { keyPath: Array<string | number>; value: undefined }

export function writeConfigLeafEditsUnlocked(
  target: string,
  expectedText: string,
  leafEdits: ConfigLeafEdit[],
): ConfigResult {
  if (leafEdits.length === 0) return { ok: true }
  for (const edit of leafEdits) {
    const pluginLeaf = edit.keyPath[0] === "plugin" && edit.keyPath.length === 2 && typeof edit.keyPath[1] === "number"
    const mcpLeaf =
      edit.keyPath[0] === "mcp" &&
      edit.keyPath.length === 4 &&
      typeof edit.keyPath[1] === "string" &&
      (edit.keyPath[2] === "environment" || edit.keyPath[2] === "headers") &&
      typeof edit.keyPath[3] === "string"
    if (!pluginLeaf && !mcpLeaf)
      return { ok: false, reason: `refused: dangling sweep path not allowed: ${edit.keyPath.join(".")}` }
  }

  let current: string
  try {
    current = fs.readFileSync(target, "utf8")
  } catch {
    return { ok: false, reason: "failed to read config" }
  }
  if (current !== expectedText) return { ok: false, reason: "config changed while dangling sweep was being planned" }

  const beforeErrors: ParseError[] = []
  parse(current, beforeErrors, { allowTrailingComma: true })
  if (beforeErrors.length > 0) return { ok: false, reason: "config is not valid jsonc" }

  const applyLeafEdits = (text: string) => leafEdits.reduce(
    (next, edit) =>
      applyEdits(next, modify(next, edit.keyPath, undefined, { formattingOptions: { tabSize: 2, insertSpaces: true } })),
    text,
  )
  const first = applyLeafEdits(current)
  const firstErrors: ParseError[] = []
  parse(first, firstErrors)
  // jsonc-parser 3.3 can emit an invalid intermediate when deleting several array entries from a
  // one-line document. Formatting through the same parser preserves comments and gives modify stable
  // token boundaries; the final parse gate below still decides whether anything may reach disk.
  const result = firstErrors.length === 0
    ? first
    : applyLeafEdits(applyEdits(current, format(current, undefined, { tabSize: 2, insertSpaces: true })))
  return writeConfigTextAtomic(target, current, result)
}

const PROVIDER_CATALOG = catalog as unknown as Pick<CodePuppyModelCatalog, "platformProvider">

function isReservedProviderId(id: string): boolean {
  if (id === PROVIDER_CATALOG.platformProvider.id) return true
  return BYOK_ADAPTERS.some((adapter) => adapter.id === id || byokEngineId(adapter.id) === id)
}

const ADDRESS_REJECTION_REASON: Record<NonNullable<Extract<ProviderResult, { ok: false }>["code"]>, string> = {
  "invalid-url": "the base URL is not a valid URL (it must start with https://)",
  "not-https": "only https:// base URLs are supported",
  loopback: "the base URL points at this machine (localhost / 127.0.0.1); local services are not supported",
  "host-shape": "the base URL host must be a DNS name or an IPv4 address",
  port: "the base URL port is out of range",
}

export function validateProviderInput(input: ProviderInput): ProviderResult {
  if (!isExtensionName(input.id)) return { ok: false, reason: "invalid provider id" }
  if (isReservedProviderId(input.id)) return { ok: false, reason: "provider id is reserved by the built-in catalog" }
  if (!input.name || typeof input.name !== "string") return { ok: false, reason: "missing provider name" }
  if (input.compat !== "openai" && input.compat !== "anthropic") return { ok: false, reason: "invalid compat" }
  const address = classifyBaseUrl(input.baseURL, input.id)
  if (!address.ok) return { ok: false, reason: ADDRESS_REJECTION_REASON[address.code], code: address.code }
  if (!input.apiKey || typeof input.apiKey !== "string") return { ok: false, reason: "missing api key" }
  const ids = (Array.isArray(input.models) ? input.models : []).map((m) => String(m).trim()).filter(Boolean)
  if (ids.length === 0) return { ok: false, reason: "at least one model id is required" }
  // REQ-228 #1420:用户声明能看图的模型必须是本次 models 的子集 —— 声明一个不在清单里的 id 不猜意图,当场拒(不存钥匙、不写真源)。
  if (input.imageInput !== undefined) {
    if (!Array.isArray(input.imageInput)) return { ok: false, reason: "imageInput must be a list of model ids" }
    for (const m of input.imageInput)
      if (!ids.includes(String(m).trim())) return { ok: false, reason: `imageInput names a model that is not in the model list: ${JSON.stringify(m)}` }
  }
  return { ok: true }
}

export function ignoredConfigRemoteMcpEntries(): Array<{ file: string; names: string[] }> {
  const out: Array<{ file: string; names: string[] }> = []
  const isRec = (v: unknown): v is Record<string, unknown> => !!v && typeof v === "object" && !Array.isArray(v)
  for (const target of [mcpPluginTargetPath()]) {
    try {
      if (!fs.existsSync(target)) continue
      const parsed = parse(fs.readFileSync(target, "utf8")) as { mcp?: unknown } | undefined
      if (!isRec(parsed?.mcp)) continue
      const names = Object.entries(parsed.mcp)
        .filter(([, leaf]) => isRec(leaf) && leaf.type === "remote")
        .map(([name]) => name)
      if (names.length) out.push({ file: target, names })
    } catch {
      /* unreadable → nothing to report for this source */
    }
  }
  return out
}

export function ignoredConfigProviderBlocks(): Array<{ file: string; ids: string[] }> {
  const out: Array<{ file: string; ids: string[] }> = []
  for (const target of providerReadPaths()) {
    try {
      if (!fs.existsSync(target)) continue
      const parsed = parse(fs.readFileSync(target, "utf8")) as { provider?: unknown } | undefined
      const prov = parsed?.provider
      if (!prov || typeof prov !== "object" || Array.isArray(prov)) continue
      const ids = Object.keys(prov as Record<string, unknown>)
      if (ids.length) out.push({ file: target, ids })
    } catch {
      /* unreadable → nothing to report for this source */
    }
  }
  return out
}

export function readConfiguredProviderKeys(): Map<string, ProviderKeyKind> {
  const out = new Map<string, ProviderKeyKind>()
  // Real source first; existing sources only fill ids not already seen (migration-period fallback).
  for (const target of providerReadPaths()) {
    try {
      if (!fs.existsSync(target)) continue
      const parsed = parse(fs.readFileSync(target, "utf8")) as { providers?: Record<string, { settings?: { apiKey?: unknown } }>; provider?: Record<string, { options?: { apiKey?: unknown } }> } | undefined
      const prov = target === codepuppyJsoncPath()
        ? Object.fromEntries(Object.entries(parsed?.providers ?? {}).map(([id, value]) => [id, { options: value.settings }]))
        : parsed?.provider
      if (prov && typeof prov === "object") {
        for (const [id, def] of Object.entries(prov)) {
          if (out.has(id)) continue
          const kind = classifyProviderKey((def as { options?: { apiKey?: unknown } } | null)?.options?.apiKey)
          if (kind) out.set(id, kind)
        }
      }
    } catch {
      /* unreadable config → skip this source */
    }
  }
  return out
}

function legacyKeyLeafPresent(file: string, id: string): boolean {
  try {
    if (!fs.existsSync(file)) return false
    const parsed = parse(fs.readFileSync(file, "utf8")) as
      | { provider?: Record<string, { options?: { apiKey?: unknown } } | null> }
      | undefined
    return classifyProviderKey(parsed?.provider?.[id]?.options?.apiKey) === "legacy-plaintext"
  } catch {
    return false /* unreadable → nothing we can retire there */
  }
}

export type ConfigHealth = { broken: boolean; reason?: string; path?: string }

export function configHealth(check: (text: string) => EngineDocumentCheck): ConfigHealth {
  if (process.env.CODEPUPPY_CONFIG_HEALTH_DISABLE === "1") return { broken: false }
  const file = userConfigPath()
  let text: string
  try {
    if (!fs.existsSync(file)) return { broken: false, path: file }
    text = fs.readFileSync(file, "utf8")
  } catch {
    return { broken: false, path: file }
  }
  if (!text.trim()) return { broken: false, path: file }
  const result = check(text)
  return result.status === "rejected"
    ? { broken: true, reason: `引擎无法加载此配置（${result.reason}）`, path: file }
    : result.ignored.length ? { broken: true, reason: `引擎忽略了部分配置项（${result.ignored.join("，")}）`, path: file } : { broken: false, path: file }
}

export function writeConfigTextAtomic(target: string, before: string, result: string): ConfigResult {
  const sealed = sealEnginePluginAdditions(target, before, result)
  if (!sealed.ok) return sealed
  try {
    const current = fs.existsSync(target) ? fs.readFileSync(target, "utf8") : "{}"
    if (current !== before) return { ok: false, reason: "Configuration changed while editing" }
    const errors: ParseError[] = []
    const parsed: unknown = parse(result, errors, { allowTrailingComma: true })
    if (errors.length || !record(parsed)) return { ok: false, reason: "Configuration is not a JSONC object" }
    writeFileAtomicSync(target, result, { mode: 0o600 })
    return { ok: true }
  } catch { return { ok: false, reason: "Configuration could not be written" } }
}
export function retireLegacyProviderKeys(id: string): ConfigResult {
  if (!isExtensionName(id)) return { ok: false, reason: "invalid provider id" }
  for (const file of providerReadPaths()) {
    if (!legacyKeyLeafPresent(file, id)) continue
    const text = fs.readFileSync(file, "utf8")
    const result = writeConfigTextAtomic(file, text, applyEdits(text, modify(text, ["provider", id, "options", "apiKey"], undefined, {})))
    if (!result.ok) return result
  }
  return { ok: true }
}
export function readMcpLeafStrict(name: string, targetPath?: string): { ok: true; value: Record<string, unknown> | undefined } | { ok: false; reason: string } {
  if (!isExtensionName(name)) return { ok: false, reason: "invalid server name" }
  try {
    const target = targetPath ?? codepuppyJsoncPath()
    const errors: ParseError[] = []
    const parsed: unknown = fs.existsSync(target) ? parse(fs.readFileSync(target, "utf8"), errors, { allowTrailingComma: true }) : {}
    if (errors.length || !record(parsed)) return { ok: false, reason: "Configuration is not a JSONC object" }
    const servers = record(parsed.mcp) && record(parsed.mcp.servers) ? parsed.mcp.servers : {}
    const value = servers[name]
    if (value !== undefined) return record(value) ? { ok: true, value } : { ok: false, reason: "Connector configuration is not an object" }
    if (targetPath) return { ok: true, value: undefined }
    const userData = desktopUserDataPath()
    const pkg = readRuntimeSnapshot(layoutPaths(userData).engine)?.packages.find(pkg => pkg.scope === "global" && pkg.entries.some(item => item.hostName === name && item.entry.kind === "mcp"))
    const entry = pkg?.entries.find(item => item.hostName === name)?.entry
    const official = pkg && entry && officialConnectorGeneration(layoutPaths(userData).engine, entry, pkg.secretRefs)
    return { ok: true, value: official ? officialConnectorConfig(layoutPaths(userData).engine, officialConnectorCommandSource(official.name, entry, pkg.packageRoot, generationBootstrap()?.launchers?.node), official.version, name).config : pkg && entry?.kind === "mcp" ? packageMcpDefinition(userData, pkg, entry, name, userData) : undefined }
  } catch { return { ok: false, reason: "Connector configuration could not be read" } }
}
export function listConfiguredMcpServerNamesStrict(): { ok: true; names: string[] } | { ok: false; reason: string } {
  try {
    const userData = desktopUserDataPath()
    const errors: ParseError[] = []
    const file = codepuppyJsoncPath()
    const parsed: unknown = fs.existsSync(file) ? parse(fs.readFileSync(file, "utf8"), errors, { allowTrailingComma: true }) : {}
    if (errors.length || !record(parsed)) return { ok: false, reason: "Configuration is not a JSONC object" }
    const user = record(parsed.mcp) && record(parsed.mcp.servers) ? Object.keys(parsed.mcp.servers) : []
    return { ok: true, names: [...new Set([...user, ...(readRuntimeSnapshot(layoutPaths(userData).engine)?.packages.filter(pkg => pkg.scope === "global").flatMap(pkg => pkg.entries.flatMap(item => item.entry.kind === "mcp" && item.hostName ? [item.hostName] : [])) ?? [])])] }
  } catch { return { ok: false, reason: "Connector configuration could not be read" } }
}
function record(value: unknown): value is Record<string, unknown> { return !!value && typeof value === "object" && !Array.isArray(value) }
