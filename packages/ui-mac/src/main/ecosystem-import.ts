import { layoutPaths } from "./user-data-layout"
import { desktopUserDataPath } from "./user-data-path"
import { writeLayerFile } from "./layer-file"
// ecosystem-import — REQ-063(ADR-024):外部生态继承 default-deny 的「同意 = 安装期转换导入」后端。
//
// 上游静默继承面只有两类(源码钉死,skill/index.ts:21-22 + instruction.ts:62-66):
//   skill(~/.claude/skills、~/.agents/skills、项目同名目录)与 CLAUDE.md(全局 + 项目)。
// default-deny `#1667` 起由注入配置里的移除指令 `-opencode.config.compatibility` 承担(裁决书 N3,codepuppy-config-injection.ts
// 的 governanceFloor;v1 的两个进程级 flag OPENCODE_DISABLE_EXTERNAL_SKILLS / OPENCODE_DISABLE_CLAUDE_CODE_PROMPT 在 2.x
// 无读者,随之删除;2.x 核心也不读 CLAUDE.md,指令文件只认 AGENTS.md)。本模块承载 consent 之后的
// **转换导入**(ADR-023 一脉:产物为原生 alpha 资产,与外部目录脱钩 —— 快照语义,重导入是唯一
// 更新通道):
//   - skill  → importSkillFolder(既有 REQ-033 管线:frontmatter 校验/防逃逸/receipts),
//              origin 标 imported-claude / imported-agents 可溯源;
//   - 项目 CLAUDE.md → AGENTS.md(引擎原生指令约定,零新通道;已有 AGENTS.md → loud 让用户手动
//              合并,绝不静默覆盖/追加,C28);
//   - 全局 CLAUDE.md → `<current-environment-root>/instructions/imported-claude-code.md`(sidecar injectCodePuppyConfig
//              扫描该目录并入 instructions —— alpha 原生通道)。
//
// 记账:项目决策 = `.codepuppy/prefs.json` 的 externalImport(版本化,REQ-060 extensionsConsent 同款);
// 全局一次性迁移门 = `<current-environment-root>/ecosystem-import.json`(marker,防重复弹)。

import { createHash } from "node:crypto"
import * as fs from "node:fs"
import * as path from "node:path"
import { parse as parseJsonc, type ParseError } from "jsonc-parser"
import type { Capture } from "@codepuppy/kernel"
import { exportedFlag } from "@opencode/util/codepuppy-bootstrap"
import { codepuppyGlobalRoot } from "./engine-config-truth"
import { importSkillFolder } from "./ext-fs-installer"
import type { InstallTarget } from "../preload/types"

export const EXTERNAL_IMPORT_VERSION = 1

/** 与启动文档的 switches.ecosystemInherit 同一判法(开关的唯一判法 exportedFlag,`#1698`),main 的检测 / 弹窗与引擎侧不会各判各的。 */
export function ecosystemInheritEnabled(env: NodeJS.ProcessEnv = process.env): boolean {
  return exportedFlag(env.CODEPUPPY_ECOSYSTEM_INHERIT) === true
}

export type ExternalSkill = { name: string; dir: string; source: "claude" | "agents" }
export type ExternalContent = { skills: ExternalSkill[]; claudeMd: string | null }

/** 目录下的候选技能(<root>/<name>/SKILL.md;symlink 跟随,同上游 glob 语义)。 */
function scanSkillsDir(root: string, source: "claude" | "agents"): ExternalSkill[] {
  const out: ExternalSkill[] = []
  let entries: fs.Dirent[]
  try {
    entries = fs.readdirSync(root, { withFileTypes: true })
  } catch {
    return out
  }
  for (const e of entries) {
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

export type ImportOutcome = {
  importedSkills: string[]
  skipped: Array<{ name: string; reason: string }>
  claudeMd: "agents-md-created" | "agents-md-exists" | "instructions-file" | "none"
}

/** skills 转换导入(项目/全局同一管线,只差 target 与 origin)。
 *  项目 scope 成功导入 ≥1 项时,补项目 `codepuppy.jsonc` 的 skills.paths 注册("./.codepuppy/skills")
 *  —— 引擎经 ext config hook 按此发现项目技能;漏注册 =
 *  文件落了但引擎永远看不见(2026-07-08 真机验收当场抓到的缺口)。 */
/** #390:global 未策展技能安装器 —— 由 electron 侧调用方注入(planner 的 CAS 事务路径),使本
 *  纯 fs 模块不必 import planner(保持 bun test 无 electron 加载不变量,见文件头 §纯 fs)。 */
export type EcosystemGlobalSkillInstaller = (
  dir: string,
  origin: "imported-claude" | "imported-agents",
) => Promise<{ ok: true; name?: string } | { ok: false; reason: string }>

export async function importExternalSkills(
  skills: readonly ExternalSkill[],
  target: InstallTarget,
  // #390:global scope **必须**注入 CAS 事务安装器(缺省即 fail-closed,不静默退回 flat —— review r1
  // Major 1);project scope 走 flat sanctioned 路径(ADR-030,忽略 installGlobal)。
  installGlobal?: EcosystemGlobalSkillInstaller,
): Promise<Pick<ImportOutcome, "importedSkills" | "skipped">> {
  const importedSkills: string[] = []
  const skipped: Array<{ name: string; reason: string }> = []
  // global 漏注入安装器 = fail-closed 全跳(绝不把 global 内容退回 flat 直写路径)。
  if (target.scope === "global" && !installGlobal) {
    return { importedSkills, skipped: skills.map((s) => ({ name: s.name, reason: "global import requires a transactional installer (fail-closed)" })) }
  }
  for (const s of skills) {
    const origin = s.source === "claude" ? "imported-claude" : "imported-agents"
    const r =
      target.scope === "global"
        ? await installGlobal!(s.dir, origin)
        : await importSkillFolder(s.dir, target, origin)
    if (r.ok) importedSkills.push(("name" in r && r.name) ? r.name : s.name)
    else skipped.push({ name: s.name, reason: r.reason })
  }
  return { importedSkills, skipped }
}

/** 项目 CLAUDE.md → AGENTS.md(引擎原生约定)。已有 AGENTS.md → 不动 + 如实报告(C28)。 */
export function importProjectClaudeMd(projectDir: string, claudeMdPath: string): "agents-md-created" | "agents-md-exists" {
  const agentsMd = path.join(projectDir, "AGENTS.md")
  if (fs.existsSync(agentsMd)) return "agents-md-exists"
  const body = fs.readFileSync(claudeMdPath, "utf8")
  const provenance = `<!-- imported from ${path.basename(path.dirname(claudeMdPath)) === ".claude" ? ".claude/CLAUDE.md" : "CLAUDE.md"} by Code Puppy (REQ-063 snapshot import; re-import to refresh) -->\n\n`
  fs.writeFileSync(agentsMd, provenance + body)
  return "agents-md-created"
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

import type { ExtensionScope, ExternalCandidate, ExternalCandidateSource, ImportSelectedCandidatesInput, ImportSelectedCandidatesResult } from "../shared/extension-status-projection"

export type ExternalPlugin = { name: string; dir: string }
export type ExternalMcpConfig = { ecosystem: "claude" | "opencode"; file: string; servers: string[]; mcp: Record<string, unknown> }

function readJsonObject(file: string, jsonc = false): Record<string, unknown> | undefined {
  try {
    const errors: ParseError[] = []
    const value: unknown = jsonc ? parseJsonc(fs.readFileSync(file, "utf8"), errors, { allowTrailingComma: true }) : JSON.parse(fs.readFileSync(file, "utf8"))
    if (errors.length) return undefined
    return value && typeof value === "object" && !Array.isArray(value) ? (value as Record<string, unknown>) : undefined
  } catch {
    return undefined
  }
}
const record = (value: unknown): value is Record<string, unknown> => !!value && typeof value === "object" && !Array.isArray(value)

/** Claude Code 用户级已装插件(`~/.claude/plugins/installed_plugins.json` 的 installPath);项目/本地级安装归各自项目,不在全局导入。 */
export function detectClaudePlugins(home: string): ExternalPlugin[] {
  const plugins = readJsonObject(path.join(home, ".claude", "plugins", "installed_plugins.json"))?.plugins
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
  const claude = readJsonObject(claudeFile)?.mcpServers
  if (record(claude) && Object.keys(claude).length) found.push({ ecosystem: "claude", file: claudeFile, servers: Object.keys(claude), mcp: claude })
  for (const name of ["opencode.json", "opencode.jsonc"]) {
    const file = path.join(home, ".config", "opencode", name)
    const mcp = readJsonObject(file, true)?.mcp
    if (!record(mcp)) continue
    const nested = record(mcp.servers) && mcp.servers.type !== "local" && mcp.servers.type !== "remote" ? mcp.servers : {}
    const servers = [...Object.entries(nested), ...Object.entries(mcp).filter(([key, value]) => key !== "servers" && key !== "timeout" || record(value) && (value.type === "local" || value.type === "remote"))]
      .filter(([, value]) => record(value) && !(value.enabled === false && Object.keys(value).length === 1)).map(([name]) => name)
    if (servers.length) found.push({ ecosystem: "opencode", file, servers, mcp })
  }
  return found
}

/** 只含该文件 MCP 那一段的捕获树,交给共享转换器(凭据字段按其既有规则转成密钥需求,不进公开字节)。 */
export function externalMcpCapture(config: ExternalMcpConfig): Extract<Capture, { materialization: "copy" }> {
  const file = config.ecosystem === "claude" ? ".mcp.json" : "opencode.json"
  const bytes = new TextEncoder().encode(JSON.stringify(config.ecosystem === "claude" ? { mcpServers: config.mcp } : { mcp: config.mcp }, null, 2) + "\n")
  const digest = ("sha256:" + createHash("sha256").update(bytes).digest("hex")) as `sha256:${string}`
  return {
    source: { kind: "folder", locator: config.file, ecosystem: config.ecosystem, entryName: config.ecosystem === "claude" ? "claude-code-mcp" : "opencode-mcp-" + path.extname(config.file).slice(1) },
    materialization: "copy",
    nodes: [{ kind: "file", path: file, mode: 0o600, bytes: bytes.length, digest }],
    readFile: async (requested) => {
      if (requested !== file) throw new Error("Captured file is missing")
      return bytes
    },
  }
}


// ── 项目决策记账(T2;REQ-060 extensionsConsent 同款版本化)────────────────────────
import type { ProjectPrefs } from "./codepuppy-cloud-consent"
import { PROJECT_HIDDEN_DIR } from "../shared/project-hidden-dir"

export type ExternalImportPref = { version: number; decision: "imported" | "declined"; at: string }

export function hasExternalImportDecision(prefs: ProjectPrefs): boolean {
  const p = prefs.externalImport as ExternalImportPref | undefined
  return p?.version === EXTERNAL_IMPORT_VERSION
}

export function withExternalImportDecision(prefs: ProjectPrefs, decision: "imported" | "declined", iso: string): ProjectPrefs {
  return { ...prefs, externalImport: { version: EXTERNAL_IMPORT_VERSION, decision, at: iso } }
}

// ── #1994 §4.2.1:「添加 ▾ → 从本机其他工具导入」(显式入口,取代启动时的一次性导入弹窗)──────────────────
// 候选只在用户打开导入抽屉时现扫;默认一个也不选;准备与提交分两步 —— 任一准备失败整批零提交,提交后整批至多一次定向收敛。
// 来源只有 Claude Code(已装插件、~/.claude.json 的 MCP、~/.claude/skills)与 Codex(~/.agents/skills);
// OpenCode 自己的全局配置(~/.config/opencode)不再作为导入来源(同机独立 OpenCode 是另一个产品,ADR-053)。

export type ExternalSourceDraft = {
  source: ExternalCandidateSource
  name: string
  origin: { dir: string } | { capture: Extract<Capture, { materialization: "copy" }> }
}

export function detectExternalSources(home: string, source: ExternalCandidateSource): ExternalSourceDraft[] {
  const skills = detectExternal(home, "global").skills
  if (source === "codex")
    return skills.filter((skill) => skill.source === "agents").map((skill) => ({ source, name: skill.name, origin: { dir: skill.dir } }))
  return [
    ...detectClaudePlugins(home).map((plugin) => ({ source, name: plugin.name, origin: { dir: plugin.dir } })),
    ...detectExternalMcp(home)
      .filter((config) => config.ecosystem === "claude")
      .map((config) => ({ source, name: config.servers.join("、"), origin: { capture: externalMcpCapture(config) } })),
    ...skills.filter((skill) => skill.source === "claude").map((skill) => ({ source, name: skill.name, origin: { dir: skill.dir } })),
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
