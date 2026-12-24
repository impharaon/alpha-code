import { layoutPaths } from "../../../ext/host/main/user-data-layout"
import { desktopUserDataPath } from "../../../ext/host/main/user-data-path"
import { writeLayerFile } from "../../../ext/host/main/layer-file"
// ecosystem-import — REQ-063(ADR-024):本机其他工具(Claude Code / Codex)里的扩展内容的检测与转换导入。
//
// 上游静默继承面只有两类(源码钉死,skill/index.ts:21-22 + instruction.ts:62-66):
//   skill(~/.claude/skills、~/.agents/skills、项目同名目录)与 CLAUDE.md(全局 + 项目)。
// default-deny `#1667` 起由注入配置里的移除指令 `-opencode.config.compatibility` 承担(裁决书 N3,codepuppy-config-injection.ts
// 的 governanceFloor)。导入只从定制中心「添加 ▾ → 从本机其他工具导入」开始(#1994 §4.2.1;打开项目时不再弹框,#2000);
// 产物为原生资产,与外部目录脱钩 —— 快照语义,重导入是唯一更新通道。

import { createHash } from "node:crypto"
import * as fs from "node:fs"
import * as path from "node:path"
import { parse as parseJsonc, type ParseError } from "jsonc-parser"
import { parse as parseToml } from "smol-toml"
import type { Capture } from "@codepuppy/kernel"
import { codepuppyGlobalRoot } from "../../../ext/host/main/engine-config-truth"

export type ExternalSkill = { name: string; dir: string; source: "claude" | "agents" | "codex" }
export type ExternalContent = { skills: ExternalSkill[]; claudeMd: string | null }

const entriesOf = (dir: string): fs.Dirent[] => { try { return fs.readdirSync(dir, { withFileTypes: true }) } catch { return [] } }

/** 目录下的候选技能(<root>/<name>/SKILL.md;symlink 跟随,同上游 glob 语义)。 */
function scanSkillsDir(root: string, source: ExternalSkill["source"]): ExternalSkill[] {
  const out: ExternalSkill[] = []
  for (const e of entriesOf(root)) {
    if (e.name.startsWith(".")) continue
    const dir = path.join(root, e.name)
    try {
      if (!fs.statSync(dir).isDirectory()) continue // stat 跟随 symlink
      if (!fs.existsSync(path.join(dir, "SKILL.md"))) continue
      out.push({ name: e.name, dir, source })
    } catch {
      /* 坏条目跳过 */
    }
  }
  return out
}

/** 检测一个「根」下的外来内容(只报上游真会继承的范围,instruction.ts:60-68 钉死):
 *  项目根 = <project>(CLAUDE.md 在项目根);全局根 = os home(CLAUDE.md 在 ~/.claude/CLAUDE.md)。 */
export function detectExternal(root: string, scope: "project" | "global"): ExternalContent {
  const skills = [
    ...scanSkillsDir(path.join(root, ".claude", "skills"), "claude"),
    ...scanSkillsDir(path.join(root, ".agents", "skills"), "agents"),
  ]
  const candidate = scope === "project" ? path.join(root, "CLAUDE.md") : path.join(root, ".claude", "CLAUDE.md")
  let claudeMd: string | null = null
  try {
    if (fs.statSync(candidate).isFile()) claudeMd = candidate
  } catch {
    /* absent */
  }
  return { skills, claudeMd }
}

/** 全局 CLAUDE.md → `<current-environment-root>/instructions/imported-claude-code.md`(sidecar 注入通道)。 */
export function importGlobalClaudeMd(claudeMdPath: string): string {
  const dir = layoutPaths(desktopUserDataPath()).instructions
  fs.mkdirSync(dir, { recursive: true, mode: 0o700 })
  const dest = path.join(dir, "imported-claude-code.md")
  writeLayerFile(dest, fs.readFileSync(claudeMdPath, "utf8"))
  return dest
}

/** `<current-environment-root>/instructions/*.md` 清单(sidecar injectCodePuppyConfig 消费;缺目录 = 空)。 */
export function listCodePuppyInstructionFiles(root: string = layoutPaths(desktopUserDataPath()).engine): string[] {
  const dir = path.join(root, "instructions")
  try {
    return fs
      .readdirSync(dir)
      .filter((f) => f.endsWith(".md"))
      .sort()
      .map((f) => path.join(dir, f))
  } catch {
    return []
  }
}

// ── I-05/I-06:已装 Claude 插件与 MCP 配置的全局迁移导入 ─────────────────────────────────────
// 插件与 MCP 走与定制中心同一条转换 + 安装管线(shared converter → installFromSource),本模块只负责找到它们
// 并把 MCP 那一段配置切成一棵最小的捕获树 —— 其它配置(~/.claude.json 里的会话、项目记录等)不读也不复制。

import type { ExtensionScope, ExternalCandidate, ExternalCandidateSource, ImportSelectedCandidatesInput, ImportSelectedCandidatesResult } from "../../../ext/host/shared/extension-status-projection"

export type ExternalPlugin = { name: string; dir: string }
/** `label` = 转换后的包名(同一来源在家目录与项目里各是一个包)。 */
export type ExternalMcpConfig = { ecosystem: "claude" | "opencode" | "codex"; file: string; servers: string[]; mcp: Record<string, unknown>; label: string }

/** 读一个配置文件的顶层对象(Codex 的 config.toml 用 TOML);读不出、解析有错或不是对象 ⇒ undefined(不是导入来源)。 */
function readConfigObject(file: string, format: "json" | "jsonc" | "toml" = "json"): Record<string, unknown> | undefined {
  try {
    const errors: ParseError[] = []
    const text = fs.readFileSync(file, "utf8")
    const value: unknown = format === "toml" ? parseToml(text) : format === "jsonc" ? parseJsonc(text, errors, { allowTrailingComma: true }) : JSON.parse(text)
    if (errors.length) return undefined
    return value && typeof value === "object" && !Array.isArray(value) ? (value as Record<string, unknown>) : undefined
  } catch {
    return undefined
  }
}
const record = (value: unknown): value is Record<string, unknown> => !!value && typeof value === "object" && !Array.isArray(value)

/** Claude Code 用户级已装插件(`~/.claude/plugins/installed_plugins.json` 的 installPath);项目/本地级安装归各自项目,不在全局导入。 */
export function detectClaudePlugins(home: string): ExternalPlugin[] {
  const plugins = readConfigObject(path.join(home, ".claude", "plugins", "installed_plugins.json"))?.plugins
  if (!record(plugins)) return []
  return Object.entries(plugins).flatMap(([id, installs]): ExternalPlugin[] => {
    const install = (Array.isArray(installs) ? installs : [installs]).find((item): item is Record<string, unknown> & { installPath: string } => {
      if (!record(item) || typeof item.installPath !== "string" || !path.isAbsolute(item.installPath) || (item.scope !== undefined && item.scope !== "user")) return false
      try { return fs.statSync(item.installPath).isDirectory() } catch { return false }
    })
    if (!install) return []
    return [{ name: id.split("@")[0] || id, dir: install.installPath }]
  })
}

/** 用户级 MCP:`~/.claude.json` 的顶层 mcpServers,与 OpenCode 全局配置 `~/.config/opencode/opencode.json(c)` 的 mcp(两种写法)。 */
export function detectExternalMcp(home: string): ExternalMcpConfig[] {
  const found: ExternalMcpConfig[] = []
  const claudeFile = path.join(home, ".claude.json")
  const claude = readConfigObject(claudeFile)?.mcpServers
  if (record(claude) && Object.keys(claude).length) found.push({ ecosystem: "claude", file: claudeFile, servers: Object.keys(claude), mcp: claude, label: "claude-code-mcp" })
  for (const name of ["opencode.json", "opencode.jsonc"]) {
    const file = path.join(home, ".config", "opencode", name)
    const mcp = readConfigObject(file, "jsonc")?.mcp
    if (!record(mcp)) continue
    const nested = record(mcp.servers) && mcp.servers.type !== "local" && mcp.servers.type !== "remote" ? mcp.servers : {}
    const servers = [...Object.entries(nested), ...Object.entries(mcp).filter(([key, value]) => key !== "servers" && key !== "timeout" || record(value) && (value.type === "local" || value.type === "remote"))]
      .filter(([, value]) => record(value) && !(value.enabled === false && Object.keys(value).length === 1)).map(([name]) => name)
    if (servers.length) found.push({ ecosystem: "opencode", file, servers, mcp, label: "opencode-mcp-" + path.extname(file).slice(1) })
  }
  return found
}

/** Claude 项目级 MCP(`<project>/.mcp.json` 的 mcpServers)。 */
function detectProjectClaudeMcp(project: string): ExternalMcpConfig[] {
  const file = path.join(project, ".mcp.json")
  const mcp = readConfigObject(file)?.mcpServers
  return record(mcp) && Object.keys(mcp).length ? [{ ecosystem: "claude", file, servers: Object.keys(mcp), mcp, label: "claude-code-project-mcp" }] : []
}

/** Codex `<root>/.codex/config.toml` 的 `[mcp_servers.<name>]`;`enabled = false` 的不导入。其余配置(模型、项目信任、插件…)不读不复制。 */
function detectCodexMcp(root: string, label: string): ExternalMcpConfig[] {
  const file = path.join(root, ".codex", "config.toml")
  const table = readConfigObject(file, "toml")?.mcp_servers
  if (!record(table)) return []
  const mcp = Object.fromEntries(Object.entries(table).filter(([, value]) => record(value) && value.enabled !== false))
  return Object.keys(mcp).length ? [{ ecosystem: "codex", file, servers: Object.keys(mcp), mcp, label }] : []
}

/** 内存里的一棵最小捕获树(只含挑出来的那几个文件)。 */
function memoryCapture(locator: string, ecosystem: "claude" | "opencode" | "codex", entryName: string, files: ReadonlyMap<string, Uint8Array>): Extract<Capture, { materialization: "copy" }> {
  const nodes = [...files].map(([file, bytes]) => ({ kind: "file" as const, path: file, mode: 0o600, bytes: bytes.length, digest: ("sha256:" + createHash("sha256").update(bytes).digest("hex")) as `sha256:${string}` }))
  return { source: { kind: "folder", locator, ecosystem, entryName }, materialization: "copy", nodes, readFile: async (requested) => files.get(requested) ?? Promise.reject(new Error("Captured file is missing")) }
}

/** 只含该文件 MCP 那一段的捕获树,交给共享转换器(凭据字段按其既有规则转成密钥需求,不进公开字节)。 */
export function externalMcpCapture(config: ExternalMcpConfig): Extract<Capture, { materialization: "copy" }> {
  const file = config.ecosystem === "opencode" ? "opencode.json" : ".mcp.json"
  const bytes = new TextEncoder().encode(JSON.stringify(config.ecosystem === "opencode" ? { mcp: config.mcp } : { mcpServers: config.mcp }, null, 2) + "\n")
  return memoryCapture(config.file, config.ecosystem, config.label, new Map([[file, bytes]]))
}

/** Codex 已装插件:`~/.codex/config.toml` 的 `[plugins."<name>@<marketplace>"]`(`enabled = false` 不算),
 *  内容在 `~/.codex/plugins/cache/<marketplace>/<name>/<version>/`;有几个版本取最近写入的那个真实目录。 */
export function detectCodexPlugins(home: string): ExternalPlugin[] {
  const plugins = readConfigObject(path.join(home, ".codex", "config.toml"), "toml")?.plugins
  if (!record(plugins)) return []
  const segment = (value: string) => /^[\w-][\w.-]*$/.test(value)
  return Object.entries(plugins).flatMap(([id, settings]): ExternalPlugin[] => {
    const at = id.lastIndexOf("@")
    const name = id.slice(0, at)
    const marketplace = id.slice(at + 1)
    if (!record(settings) || settings.enabled === false || at <= 0 || !segment(name) || !segment(marketplace)) return []
    const base = path.join(home, ".codex", "plugins", "cache", marketplace, name)
    const dirs = entriesOf(base).filter((entry) => entry.isDirectory() && !entry.name.startsWith(".") && fs.existsSync(path.join(base, entry.name, ".codex-plugin", "plugin.json")))
      .map((entry) => path.join(base, entry.name)).sort((a, b) => fs.statSync(b).mtimeMs - fs.statSync(a).mtimeMs)
    return dirs[0] ? [{ name, dir: dirs[0] }] : []
  })
}

/** `<root>` 下所有 `.md`(相对路径,子目录照 Claude 的命令名保留;跳过隐藏项与属于已装插件的文件)。
 *  符号链接只跟到 `<root>` 的真实路径之内:指出去的(如 `helper.md -> ~/.aws/credentials`)或解析不了的不读。 */
function markdownFiles(root: string, skip: readonly string[], within: string, relative = "", depth = 0): string[] {
  return entriesOf(path.join(root, relative)).sort((a, b) => a.name.localeCompare(b.name)).flatMap((entry) => {
    if (entry.name.startsWith(".")) return []
    const rel = relative ? relative + "/" + entry.name : entry.name
    const file = path.join(root, rel)
    try {
      const real = fs.realpathSync(file)
      if (!real.startsWith(within + path.sep) || skip.some((dir) => real === dir || real.startsWith(dir + path.sep))) return []
      const stat = fs.statSync(file)
      if (stat.isDirectory()) return depth < 4 ? markdownFiles(root, skip, within, rel, depth + 1) : []
      return stat.isFile() && entry.name.endsWith(".md") ? [rel] : []
    } catch {
      return []
    }
  })
}

/** Claude 独立的命令或助手(`<root>/.claude/commands|agents/**.md`)合成一个来源,捕获树里放在同名目录下交给共享转换器。 */
function claudeMarkdownSource(root: string, kind: "commands" | "agents", label: string, skip: readonly string[]): ExternalSourceDraft[] {
  const dir = path.join(root, ".claude", kind)
  const within = (() => { try { return fs.realpathSync(dir) } catch { return undefined } })()
  const found = within ? markdownFiles(dir, skip, within) : []
  if (!found.length) return []
  const files = new Map(found.map((rel) => [kind + "/" + rel, new Uint8Array(fs.readFileSync(path.join(dir, rel)))]))
  return [{ source: "claude", name: found.map((rel) => rel.slice(0, -".md".length)).join("、"), origin: { capture: memoryCapture(dir, "claude", label, files) } }]
}

// ── #1994 §4.2.1:「添加 ▾ → 从本机其他工具导入」(显式入口,取代启动时的一次性导入弹窗)──────────────────
// 候选只在用户打开导入抽屉时现扫;默认一个也不选;准备与提交分两步 —— 任一准备失败整批零提交,提交后整批至多一次定向收敛。
// 来源只有 Claude Code(已装插件、~/.claude.json 的 MCP、~/.claude/commands|agents|skills)与 Codex(已装插件、~/.codex/config.toml 的 MCP、
// ~/.agents/skills 与 ~/.codex/skills);导入到项目时再加上该项目里的同类来源(项目里的同名技能优先);
// OpenCode 自己的全局配置(~/.config/opencode)不再作为导入来源(同机独立 OpenCode 是另一个产品,ADR-053)。

export type ExternalSourceDraft = {
  source: ExternalCandidateSource
  name: string
  origin: { dir: string } | { capture: Extract<Capture, { materialization: "copy" }> }
}

/** `project` = 导入目标是项目时的项目目录。 */
export function detectExternalSources(home: string, source: ExternalCandidateSource, project?: string): ExternalSourceDraft[] {
  const fromDir = (item: { name: string; dir: string }): ExternalSourceDraft => ({ source, name: item.name, origin: { dir: item.dir } })
  const fromMcp = (config: ExternalMcpConfig): ExternalSourceDraft => ({ source, name: config.servers.join("、"), origin: { capture: externalMcpCapture(config) } })
  const skills = (roots: readonly (readonly [string, ExternalSkill["source"]])[], seen = new Set<string>()) =>
    roots.flatMap(([root, family]) => scanSkillsDir(root, family)).filter((skill) => !seen.has(skill.name) && !!seen.add(skill.name)).map(fromDir)
  if (source === "codex")
    return [
      ...detectCodexPlugins(home).map(fromDir),
      ...detectCodexMcp(home, "codex-mcp").map(fromMcp),
      ...(project ? detectCodexMcp(project, "codex-project-mcp").map(fromMcp) : []),
      ...skills([...(project ? [[path.join(project, ".agents", "skills"), "agents"] as const] : []), [path.join(home, ".agents", "skills"), "agents"], [path.join(home, ".codex", "skills"), "codex"]]),
    ]
  const plugins = detectClaudePlugins(home)
  const owned = plugins.flatMap((plugin) => { try { return [fs.realpathSync(plugin.dir)] } catch { return [] } })
  return [
    ...plugins.map(fromDir),
    ...detectExternalMcp(home).filter((config) => config.ecosystem === "claude").map(fromMcp),
    ...(project ? detectProjectClaudeMcp(project).map(fromMcp) : []),
    ...claudeMarkdownSource(home, "commands", "claude-code-commands", owned),
    ...(project ? claudeMarkdownSource(project, "commands", "claude-code-project-commands", owned) : []),
    ...claudeMarkdownSource(home, "agents", "claude-code-agents", owned),
    ...(project ? claudeMarkdownSource(project, "agents", "claude-code-project-agents", owned) : []),
    ...skills([...(project ? [[path.join(project, ".claude", "skills"), "claude"] as const] : []), [path.join(home, ".claude", "skills"), "claude"]]),
  ]
}

export type DiscoverExternalDeps = {
  /** 捕获并转换成包;成功时发一个不透明的候选编号(main 的 plugin-sources 发),失败 ⇒ undefined(不列出)。 */
  prepare(origin: ExternalSourceDraft["origin"]): Promise<{ candidateId: string; name: string; componentCount: number } | undefined>
  /** 已装包的名字(按当前作用域);同名的候选置灰。 */
  installedNames(): ReadonlySet<string>
}

export async function discoverExternalCandidates(drafts: readonly ExternalSourceDraft[], deps: DiscoverExternalDeps): Promise<ExternalCandidate[]> {
  const installed = deps.installedNames()
  const out: ExternalCandidate[] = []
  for (const draft of drafts) {
    const prepared = await deps.prepare(draft.origin).catch(() => undefined)
    if (!prepared) continue
    out.push({ candidateId: prepared.candidateId, source: draft.source, name: prepared.name || draft.name, componentCount: prepared.componentCount, alreadyInstalled: installed.has(prepared.name) })
  }
  return out
}

export type ImportSelectedDeps = {
  /** 这个编号是不是本进程的导入抽屉发出去的(不是就不认,不猜)。 */
  known(candidateId: string): boolean
  /** 提交前再核一次:来源没变、仍能转换成合法的包,且不需要交互授权(含运行代码的插件要单独确认,不进批量)。 */
  validate(candidateId: string, scope: ExtensionScope): Promise<"ok" | "source_changed" | "invalid_package" | "consent_required">
  install(candidateId: string, scope: ExtensionScope): Promise<{ ok: true; packageId: string } | { ok: false; code: "source_changed" | "invalid_package" | "io" }>
  /** 整批一次的定向收敛(只含本批提交的包)。 */
  converge(packageIds: readonly string[]): Promise<void>
  revision(): number
}

export async function importSelectedCandidates(input: ImportSelectedCandidatesInput, deps: ImportSelectedDeps): Promise<ImportSelectedCandidatesResult> {
  const ids = [...new Set(input.candidateIds)]
  if (ids.length === 0) return { ok: true, packageIds: [], revision: deps.revision() }
  if (ids.some((id) => !deps.known(id))) return { ok: false, code: "invalid_candidate" }
  for (const id of ids) {
    const verdict = await deps.validate(id, input.scope).catch(() => "invalid_package" as const)
    if (verdict !== "ok") return { ok: false, code: verdict }
  }
  const packageIds: string[] = []
  for (const id of ids) {
    const result = await deps.install(id, input.scope).catch(() => ({ ok: false as const, code: "io" as const }))
    if (!result.ok) {
      // 已提交的前几个包如实保留(各自状态可见),同样只收敛一次。
      if (packageIds.length) await deps.converge(packageIds).catch(() => undefined)
      return { ok: false, code: result.code }
    }
    packageIds.push(result.packageId)
  }
  await deps.converge(packageIds).catch(() => undefined)
  return { ok: true, packageIds, revision: deps.revision() }
}
