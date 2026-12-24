// 0.3.7 r2(frames.html#hub-skill-detail、#hub-agent-detail):定制中心单个技能 / 助手详情的只读视图,以及本机条目缺说明时
// 从文件头补一句用途。只读包账本里的条目或调用方已核对过的账本绑定文件;不执行、不改任何文件。
// 正文:包条目取 `pluginInstructionDefinition(entry.instruction).body`(助手在引擎里的 system 是空串,不能从引擎读),
// 渲染时路径绑定写回占位、密钥只留 `{secret:名}`;本机 .md 去掉文件头,配置文件里声明的条目取它的 system / prompt / template。
import { closeSync, fstatSync, openSync, readFileSync, readSync, readdirSync, realpathSync, statSync } from "node:fs"
import { basename, dirname, join, relative, sep } from "node:path"
import { pluginInstructionDefinition, pluginToolRules, renderPluginText, type EntryV2, type Invocation, type ModelHint, type ToolRule } from "@codepuppy/kernel"
import { parseMarkdown } from "@codepuppy/kernel/markdown"
import { parseJsonc } from "@codepuppy/kernel/parsers"
import type { HubEntityDetailResultV1, HubEntityDetailV1, HubEntityRefV1, HubEntityToolRuleV1 } from "../shared/hub-entity-detail"
import type { NativeSourceRowV1 } from "../../../ext/host/shared/native-source-view"

/** 只给列表卡片读文件头那一段用;详情读整份文件、列全部附带文件,不截断。 */
const MAX_HEADER_BYTES = 16 * 1024

type PackageRow = {
  manifest: { id: string; name: string; presentation?: { displayName?: string; locales?: Partial<Record<string, { displayName: string }>> } }
  scope: "global" | { project: string }
  scopeKey: string
  root: string
  enabled: boolean
  entries: readonly { entry: EntryV2; hostName: string; enabled: boolean }[]
}
type Instructed = Extract<EntryV2, { kind: "skill" | "command" | "agent" }>

/** renderer 传来的引用:形状不对就当不存在(不报内部细节)。 */
export function decodeHubEntityRef(value: unknown): HubEntityRefV1 | undefined {
  if (!value || typeof value !== "object") return
  const input = value as Record<string, unknown>
  const text = (key: string) => (typeof input[key] === "string" && input[key] ? (input[key] as string) : undefined)
  if (input.source === "package" && (input.kind === "skill" || input.kind === "agent") && text("packageId") && typeof input.scopeKey === "string" && text("name"))
    return { source: "package", kind: input.kind, packageId: text("packageId")!, scopeKey: input.scopeKey, name: text("name")! }
  if (input.source === "native" && (input.kind === "skill" || input.kind === "command" || input.kind === "agent") && text("file") && text("entry"))
    return { source: "native", kind: input.kind, file: text("file")!, entry: text("entry")!, ...(text("projectDir") ? { projectDir: text("projectDir") } : {}) }
}

/** 包里的技能(含命令)或助手:按包、作用域与引擎看到的名字找。 */
export function packageEntityDetail(ref: Extract<HubEntityRefV1, { source: "package" }>, rows: readonly PackageRow[]): HubEntityDetailResultV1 {
  const row = rows.find((item) => item.manifest.id === ref.packageId && item.scopeKey === ref.scopeKey)
  const kinds = ref.kind === "skill" ? ["skill", "command"] : ["agent"]
  const found = row?.entries.find((item) => kinds.includes(item.entry.kind) && item.hostName === ref.name)
  if (!row || !found) return { ok: false, reason: "not-found" }
  const entry = found.entry as Instructed
  const definition = pluginInstructionDefinition(entry.instruction)
  // 展示用:路径绑定写回占位(不露本机路径),选项 / 密钥留占位(不解出值)。
  const body = renderPluginText(definition.body, { pluginRoot: "${CLAUDE_PLUGIN_ROOT}", projectDir: "${CLAUDE_PROJECT_DIR}", skillDir: "${CLAUDE_SKILL_DIR}" })
  const hosts = new Map(row.entries.filter((item) => item.entry.kind === "mcp").map((item) => [item.entry.sourceName, item.hostName] as const))
  const label = (item: { entry: EntryV2; hostName: string }) => item.entry.display?.displayName ?? item.hostName
  const detail: HubEntityDetailV1 = {
    kind: ref.kind,
    name: found.hostName,
    displayName: label(found),
    ...(entry.display?.shortDescription ?? definition.description ? { shortDescription: entry.display?.shortDescription ?? definition.description } : {}),
    provenance: {
      kind: "package",
      packageId: row.manifest.id,
      packageName: row.manifest.presentation?.locales?.zh?.displayName ?? row.manifest.presentation?.displayName ?? row.manifest.name,
      scopeKey: row.scopeKey,
      ...(row.scope === "global" ? {} : { projectPath: row.scope.project }),
    },
    enabled: row.enabled && found.enabled,
    body,
    ...(entry.kind === "command" || (entry.kind === "skill" && entry.invocation.userInvocable) ? { command: "/" + found.hostName } : {}),
    mcpDependencies: entry.kind === "skill" ? [...new Set(entry.mcpDependencies.map((source) => hosts.get(source) ?? source))] : [],
    rules: invocationRules(entry.invocation).map((rule) => ({ ...rule, tool: hostTool(rule.tool, hosts) })),
    bundledFiles: entry.kind === "skill" ? bundledFiles(join(row.root, entry.directory), row.root, "SKILL.md") : [],
    ...agentFacts(entry.invocation, ref.kind),
    preloadSkills: ref.kind === "agent"
      ? entry.invocation.preloadSkills.map((name) => {
          const skill = row.entries.find((item) => item.entry.kind === "skill" && (item.hostName === name || item.entry.sourceName === name))
          return skill ? { name: skill.hostName, displayName: label(skill) } : { name, displayName: name }
        })
      : [],
  }
  return { ok: true, detail }
}

/** 账本绑定过、调用方核对过可见的本机文件:.md 去掉文件头;配置文件里声明的条目读它的字段。 */
export function nativeEntityDetail(row: NativeSourceRowV1): HubEntityDetailResultV1 {
  if (row.kind !== "skill" && row.kind !== "command" && row.kind !== "agent") return { ok: false, reason: "not-found" }
  let text: string
  try {
    text = readFileSync(row.file, "utf8")
  } catch {
    return { ok: false, reason: "unreadable" }
  }
  const kind = row.kind === "agent" ? "agent" : "skill"
  const declared = row.file.endsWith(".md") ? markdownFields(text) : documentFields(text, row.kind, row.entry)
  if (!declared) return { ok: false, reason: "unreadable" }
  const data = declared.data
  const string = (key: string) => (typeof data[key] === "string" && data[key] ? (data[key] as string) : undefined)
  const description = string("description") ?? row.description
  const detail: HubEntityDetailV1 = {
    kind,
    name: row.entry,
    displayName: string("title") ?? row.entry,
    ...(description ? { shortDescription: description } : {}),
    provenance: { kind: row.scope },
    enabled: row.desiredState === "enabled" && !row.removed,
    body: declared.body,
    ...(row.kind === "command" ? { command: "/" + row.entry } : row.kind === "skill" && data["user-invocable"] !== false ? { command: "/" + row.entry } : {}),
    mcpDependencies: [],
    rules: nativeRules(data),
    bundledFiles: row.kind === "skill" && row.file.endsWith(".md") ? bundledFiles(dirname(row.file), dirname(row.file), basename(row.file)) : [],
    ...(kind === "agent" ? nativeAgentFacts(data) : {}),
    preloadSkills: kind === "agent" ? stringList(data.skills).map((name) => ({ name, displayName: name })) : [],
  }
  return { ok: true, detail }
}

const headers = new Map<string, { mtimeMs: number; description?: string; title?: string }>()
/** 本机 .md 文件头里的一句用途(与可选标题);按规范路径与修改时间缓存,只读文件开头一段。 */
export function nativeMarkdownHeader(file: string): { description?: string; title?: string } {
  if (!file.endsWith(".md")) return {}
  let key: string
  let mtimeMs: number
  try {
    key = realpathSync(file)
    mtimeMs = statSync(key).mtimeMs
  } catch {
    return {}
  }
  const cached = headers.get(key)
  if (cached?.mtimeMs === mtimeMs) return cached
  const text = boundedRead(key, MAX_HEADER_BYTES)
  const data = text === undefined ? {} : (parseMarkdown(text)?.data ?? {})
  const pick = (name: string) => (typeof data[name] === "string" && (data[name] as string).trim() ? (data[name] as string).trim() : undefined)
  const value = { mtimeMs, ...(pick("description") ? { description: pick("description") } : {}), ...(pick("title") ? { title: pick("title") } : {}) }
  headers.set(key, value)
  return value
}

// ── 私有 ─────────────────────────────────────────────────────────────────────────────────────────────

/** 预先允许 ⇒ 允许;只列为能用(未预先允许)⇒ 每次询问;禁止 ⇒ 禁止。 */
function invocationRules(invocation: Invocation): HubEntityToolRuleV1[] {
  const same = (a: ToolRule, b: ToolRule) => a.tool === b.tool && a.pattern === b.pattern
  const listed = (invocation.availableTools ?? []).filter((rule) => !invocation.allowedTools.some((item) => same(item, rule)) && !invocation.deniedTools.some((item) => same(item, rule)))
  return [
    ...invocation.allowedTools.map((rule) => ({ ...rule, rule: "allow" as const })),
    ...listed.map((rule) => ({ ...rule, rule: "ask" as const })),
    ...invocation.deniedTools.map((rule) => ({ ...rule, rule: "deny" as const })),
  ]
}

/** 规则里的 `mcp__<包里的名字>__工具` 换成引擎里的服务名(与 renderInstalledSkill 同一换法)。 */
function hostTool(tool: string, hosts: ReadonlyMap<string, string>): string {
  for (const [source, host] of hosts) if (tool.startsWith("mcp__" + source + "__")) return "mcp__" + host + "__" + tool.slice(("mcp__" + source + "__").length)
  return tool
}

function modelText(model: ModelHint | undefined): string | undefined {
  if (!model) return
  return "alias" in model ? model.alias : `${model.providerID}/${model.modelID}`
}

function agentFacts(invocation: Invocation, kind: "skill" | "agent"): Pick<HubEntityDetailV1, "model" | "effort" | "memory" | "maxTurns"> {
  if (kind !== "agent") return {}
  const model = modelText(invocation.model)
  return {
    ...(model ? { model } : {}),
    ...(invocation.effort ? { effort: invocation.effort } : {}),
    ...(invocation.memory ? { memory: invocation.memory } : {}),
    ...(invocation.maxTurns !== undefined ? { maxTurns: invocation.maxTurns } : {}),
  }
}

function nativeAgentFacts(data: Record<string, unknown>): Pick<HubEntityDetailV1, "model" | "effort" | "memory" | "maxTurns"> {
  const text = (key: string) => (typeof data[key] === "string" && data[key] ? (data[key] as string) : undefined)
  const effort = text("effort") ?? text("reasoningEffort")
  const turns = typeof data.maxTurns === "number" ? data.maxTurns : typeof data.steps === "number" ? data.steps : undefined
  return { ...(text("model") ? { model: text("model") } : {}), ...(effort ? { effort } : {}), ...(text("memory") ? { memory: text("memory") } : {}), ...(turns !== undefined ? { maxTurns: turns } : {}) }
}

/**
 * 本机文件里的工具规则:Claude 的 allowed-tools / disallowed-tools / tools(只列出能用 ⇒ 每次询问)/ disallowedTools,
 * OpenCode 的 permission(工具 → allow / ask / deny,或工具 → { 模式 → allow / ask / deny })与 tools(工具 → 开 / 关),
 * 以及 OpenCode 2 的 permissions([{ action, resource?, effect }],resource 为 `*` 即整个工具)。读不懂的值不列。
 */
function nativeRules(data: Record<string, unknown>): HubEntityToolRuleV1[] {
  const parsed = (value: unknown) => pluginToolRules(value, () => {})
  const rules: HubEntityToolRuleV1[] = [
    ...parsed(data["allowed-tools"]).map((rule) => ({ ...rule, rule: "allow" as const })),
    ...(isRecord(data.tools) ? [] : parsed(data.tools).map((rule) => ({ ...rule, rule: "ask" as const }))),
    ...parsed(data["disallowed-tools"] ?? data.disallowedTools).map((rule) => ({ ...rule, rule: "deny" as const })),
  ]
  const verdict = (value: unknown): value is HubEntityToolRuleV1["rule"] => value === "allow" || value === "ask" || value === "deny"
  if (isRecord(data.permission))
    for (const [tool, value] of Object.entries(data.permission)) {
      if (verdict(value)) rules.push({ tool, rule: value })
      else if (isRecord(value))
        for (const [pattern, rule] of Object.entries(value)) if (verdict(rule)) rules.push({ tool, ...(pattern === "*" ? {} : { pattern }), rule })
    }
  if (Array.isArray(data.permissions))
    for (const item of data.permissions)
      if (isRecord(item) && typeof item.action === "string" && item.action && verdict(item.effect)) {
        const pattern = typeof item.resource === "string" && item.resource && item.resource !== "*" ? item.resource : undefined
        rules.push({ tool: item.action, ...(pattern ? { pattern } : {}), rule: item.effect })
      }
  if (isRecord(data.tools))
    for (const [tool, value] of Object.entries(data.tools))
      if (typeof value === "boolean" && !rules.some((rule) => rule.tool === tool)) rules.push({ tool, rule: value ? "ask" : "deny" })
  return rules
}

function markdownFields(text: string): { data: Record<string, unknown>; body: string } {
  const parsed = parseMarkdown(text)
  return parsed ? { data: parsed.data, body: parsed.content } : { data: {}, body: text }
}

/** opencode.json(c) 里声明的条目:agents / agent 下的 system / prompt,commands / command 下的 template。 */
function documentFields(text: string, kind: "skill" | "command" | "agent", entry: string): { data: Record<string, unknown>; body: string } | undefined {
  let document: unknown
  try {
    document = parseJsonc(text)
  } catch {
    return
  }
  if (!isRecord(document)) return
  const keys = kind === "agent" ? ["agents", "agent"] : ["commands", "command"]
  const item = keys.map((key) => (isRecord(document[key]) ? (document[key] as Record<string, unknown>)[entry] : undefined)).find(isRecord)
  if (!item) return
  const body = [item.system, item.prompt, item.template].find((value): value is string => typeof value === "string") ?? ""
  return { data: item, body }
}

/** 技能目录里的文件(不含 SKILL.md 本身):每一项的真实路径都必须在 `boundary` 里(指到外面的链接不列),走过的目录不再走(链接成环也会停)。 */
function bundledFiles(directory: string, boundary: string, skip: string): { path: string; bytes: number }[] {
  let root: string
  let limit: string
  try {
    root = realpathSync(directory)
    limit = realpathSync(boundary)
  } catch {
    return []
  }
  if (root !== limit && !root.startsWith(limit + sep)) return []
  const found: { path: string; bytes: number }[] = []
  const visited = new Set<string>([root])
  const walk = (current: string, depth: number) => {
    let names: string[]
    try {
      names = readdirSync(current).sort()
    } catch {
      return
    }
    for (const name of names) {
      if (name.startsWith(".") || name === "node_modules") continue
      const full = join(current, name)
      if (depth === 0 && name === skip) continue
      let real: string
      let info: ReturnType<typeof statSync>
      try {
        real = realpathSync(full)
        info = statSync(real)
      } catch {
        continue
      }
      if (real !== limit && !real.startsWith(limit + sep)) continue
      if (info.isDirectory()) {
        if (visited.has(real)) continue
        visited.add(real)
        walk(full, depth + 1)
      }
      else if (info.isFile()) found.push({ path: relative(root, full).split(sep).join("/"), bytes: info.size })
    }
  }
  walk(root, 0)
  return found
}

function boundedRead(file: string, max: number): string | undefined {
  let fd: number | undefined
  try {
    fd = openSync(file, "r")
    const size = Math.min(fstatSync(fd).size, max)
    const buffer = Buffer.alloc(size)
    const read = size ? readSync(fd, buffer, 0, size, 0) : 0
    return buffer.subarray(0, read).toString("utf8")
  } catch {
    return
  } finally {
    if (fd !== undefined) closeSync(fd)
  }
}

const stringList = (value: unknown): string[] =>
  typeof value === "string" ? value.split(/[\s,]+/).filter(Boolean) : Array.isArray(value) ? value.filter((item): item is string => typeof item === "string" && !!item) : []
const isRecord = (value: unknown): value is Record<string, unknown> => !!value && typeof value === "object" && !Array.isArray(value)
