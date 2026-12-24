// data-clear —— C16 数据清除逻辑核(electron-free,依赖全注入以便单测;对话框/菜单接线在
// data-clear-boot.ts)。分级:credentials(凭证)⊂ data(全部数据,为卸载做准备)。
//
// 安全边界(fail-closed,与 REQ-044 provenance 同一纪律):
//   - 只删白名单根(userData / 当前环境 mutable root / 引擎数据目录)内的路径,executeClear 逐项 realpath 复核,
//     越界一律拒删(失败留痕,不静默);
//   - symlink 永不跟随:lstat 语义,删链只删链本身;
//   - 保留的旧桌面根、独立 OpenCode 根及其中的链接均不在删除范围。
//   - 引擎数据只接收 main 已解析的 Code Puppy 独立根 D。

import * as path from "node:path"
import { environmentFromMutableRoot } from "../../../ext/host/main/codepuppy-environment"
import { engineGlobalConfigDirectory } from "./engine-paths"
import { migrationMarker, type SovereigntyMigrationRecord } from "./sovereignty-migration"
import { layoutPaths } from "../../../ext/host/main/user-data-layout"

export type ClearLevel = "credentials" | "data"

export type ClearRoots = {
  userData: string
  codepuppyGlobal: string // codepuppyGlobalRoot() —— frozen current environment root
  opencodeHome: string // opencodeHomeDir() —— ~/.opencode(只摘自有链,不作删除根)
  engineData: string // Code Puppy 独立 D
  database: string
}

export type LstatInfo = { isSymlink: boolean; isDir: boolean; size: number }

export type FsDeps = {
  exists(p: string): boolean
  /** lstat 语义(不跟随 symlink);不存在返回 null。 */
  lstat(p: string): LstatInfo | null
  readdir(p: string): string[]
  readlink(p: string): string | null
  realpath(p: string): string | null
  /** rm -rf --force 语义;对 symlink 只删链本身。 */
  remove(p: string): void
  readText(p: string): string
  writeJson(p: string, value: SovereigntyMigrationRecord): void
}

// ── 清单(单一真源:docs/runbooks/uninstall.md 的路径清单由此派生,改这里必须同步文档)────────────
export type ManifestItem = {
  id: string
  root: "userData" | "codepuppyGlobal" | "opencodeHome" | "engineData"
  rel: string
  desc: string
}

export const CREDENTIAL_ITEMS: ManifestItem[] = [
  { id: "codepuppy-auth", root: "userData", rel: layoutPaths("").auth.slice(1), desc: "平台登录 token(safeStorage 加密)" },
  { id: "codepuppy-pkce", root: "userData", rel: layoutPaths("").pkce.slice(1), desc: "登录握手临时凭证(PKCE)" },
  { id: "byok-keys", root: "userData", rel: layoutPaths("").byokKeys.slice(1), desc: "BYOK 密钥库(safeStorage 加密)" },
  { id: "secret-files", root: "userData", rel: layoutPaths("").secrets.slice(1), desc: "密钥文件通道(A6 {file:})" },
  { id: "mcp-secrets", root: "userData", rel: layoutPaths("").mcpSecrets.slice(1), desc: "连接器密钥({file:} 通道)" },
  { id: "codepuppy-env", root: "userData", rel: layoutPaths("").envFile.slice(1), desc: "手写密钥 env 文件(codepuppy.env)" },
  { id: "package-secrets", root: "userData", rel: layoutPaths("").packageSecrets.slice(1), desc: "插件包密钥" },
  { id: "connector-secrets", root: "userData", rel: layoutPaths("").connectorSecrets.slice(1), desc: "官方连接器密文" },
  { id: "engine-auth", root: "engineData", rel: "auth.json", desc: "Code Puppy 引擎凭证存储" },
  // MCP OAuth is scoped to the same independent EngineStoragePaths.data as the database.
  {
    id: "engine-mcp-auth",
    root: "engineData",
    rel: "mcp-auth.json",
    desc: "Code Puppy MCP 服务登录令牌(OAuth)",
  },
]

export type PlanItem = ManifestItem & { path: string; present: boolean; bytes: number }

export type ClearPlan = {
  level: ClearLevel
  items: PlanItem[]
  /** ~/.opencode 内解析进当前环境根的自有 symlink(全部数据级才摘)。 */
  totalBytes: number
}

/** lstat 递归体积(不跟随 symlink,链按 0 计——目标不属于本项)。 */
export function sizeOf(fs: FsDeps, p: string): number {
  const info = fs.lstat(p)
  if (!info) return 0
  if (info.isSymlink) return 0
  if (!info.isDir) return info.size
  let total = 0
  for (const entry of safeReaddir(fs, p)) total += sizeOf(fs, path.join(p, entry))
  return total
}

function safeReaddir(fs: FsDeps, p: string): string[] {
  try {
    return fs.readdir(p)
  } catch {
    return []
  }
}

export function formatBytes(n: number): string {
  if (n < 1024) return `${n} B`
  if (n < 1024 * 1024) return `${Math.round(n / 1024)} KB`
  if (n < 1024 * 1024 * 1024) return `${Math.round((n / (1024 * 1024)) * 10) / 10} MB`
  return `${Math.round((n / (1024 * 1024 * 1024)) * 100) / 100} GB`
}

function isInside(child: string, parent: string): boolean {
  const rel = path.relative(parent, child)
  return rel !== "" && !rel.startsWith("..") && !path.isAbsolute(rel)
}

/**
 * 计划(dry-run):列出将删项 + 体积。credentials = 白名单文件;data = credentials + userData 全部
 * 子项 + 当前环境整根 + 独立引擎数据目录。日志目录排到最后删(留痕窗口)。
 */
export function planClear(fs: FsDeps, level: ClearLevel, roots: ClearRoots): ClearPlan {
  const items: PlanItem[] = []
  const push = (m: ManifestItem) => {
    const p = path.join(roots[m.root], m.rel)
    items.push({ ...m, path: p, present: fs.lstat(p) !== null, bytes: sizeOf(fs, p) })
  }

  if (level === "credentials") {
    for (const m of CREDENTIAL_ITEMS) push(m)
    return { level, items, totalBytes: items.reduce((n, i) => n + i.bytes, 0) }
  }

  // data 级:userData 逐子项(而非整根删除——logs 需最后删,且逐项结果可留痕)
  const children = safeReaddir(fs, roots.userData).sort((a, b) => a.localeCompare(b))
  for (const child of children) {
    if (child === "state" && !fs.lstat(path.join(roots.userData, child))?.isSymlink) {
      for (const entry of safeReaddir(fs, path.join(roots.userData, child))) {
        const rel = path.join(child, entry)
        const entries = entry === "migrations" ? safeReaddir(fs, path.join(roots.userData, rel)).filter(name => !/^sovereignty-(user-data|engine-data|engine-config)-v1\.json$/.test(name)).map(name => path.join(rel, name)) : [rel]
        for (const name of entries) items.push({ id: `userdata:${name}`, root: "userData", rel: name, desc: "应用状态", path: path.join(roots.userData, name), present: true, bytes: sizeOf(fs, path.join(roots.userData, name)) })
      }
      continue
    }
    items.push({
      id: `userdata:${child}`,
      root: "userData",
      rel: child,
      desc: "应用数据(userData)",
      path: path.join(roots.userData, child),
      present: true,
      bytes: sizeOf(fs, path.join(roots.userData, child)),
    })
  }
  const codepuppyRoot: ManifestItem = {
    id: "codepuppy-global",
    root: "codepuppyGlobal",
    rel: ".",
    desc: "当前环境的全局安装物与自动化",
  }
  push({ ...codepuppyRoot })
  const engineRoot: ManifestItem = {
    id: "engine-data",
    root: "engineData",
    rel: ".",
    desc: "Code Puppy 引擎数据:会话数据库/项目元数据/引擎凭证",
  }
  push(engineRoot)

  // logs 目录排全批最后删:其余项的逐项结果先落 main.log,留痕窗口最大化
  items.sort((a, b) => Number(a.id === "userdata:logs") - Number(b.id === "userdata:logs"))

  return { level, items, totalBytes: items.reduce((n, i) => n + i.bytes, 0) }
}

export type ClearResultItem = { id: string; path: string; outcome: "ok" | "missing" | "failed" | "skipped"; error?: string }

/**
 * 执行清除。每项删除前 realpath 复核仍在白名单根内;单项失败不中断批次,逐项结果交调用方留痕。
 */
export function executeClear(
  fs: FsDeps,
  plan: ClearPlan,
  roots: ClearRoots,
): ClearResultItem[] {
  const codepuppyInfo = fs.lstat(roots.codepuppyGlobal)
  const codepuppyCanonical = fs.realpath(roots.codepuppyGlobal)
  if (!codepuppyInfo?.isDir || codepuppyInfo.isSymlink || codepuppyCanonical !== path.normalize(roots.codepuppyGlobal))
    throw new Error("current alpha root identity cannot be confirmed — clear refused")
  if (plan.level === "data") {
    const info = environmentFromMutableRoot(roots.codepuppyGlobal)
    if (!info) throw new Error("current environment cannot be confirmed — clear refused")
    for (const [slice, target] of [["user-data", roots.userData], ["engine-data", roots.database], ["engine-config", engineGlobalConfigDirectory(roots.userData)]] as const) {
      const file = migrationMarker(roots.userData, slice)
      const previous = readClearRecord(fs, file)
      fs.writeJson(file, { v: 1, slice, environment: info.environment, source: typeof previous?.source === "string" && path.isAbsolute(previous.source) ? previous.source : null, target: canonicalClearTarget(fs, target), outcome: "cleared", files: [], notes: [] })
    }
  }
  const guards = [roots.userData, roots.codepuppyGlobal, roots.engineData].map((r) => fs.realpath(r) ?? path.normalize(r))
  const results: ClearResultItem[] = []

  for (const item of plan.items) {
    if (!item.present && !fs.exists(item.path)) {
      results.push({ id: item.id, path: item.path, outcome: "missing" })
      continue
    }
    // 复核:链不跟随(lstat 为链时删链本身,天然安全);实体路径 realpath 须在守卫根内
    const info = fs.lstat(item.path)
    if (info && !info.isSymlink) {
      const resolved = fs.realpath(item.path)
      const inGuard = resolved !== null && guards.some((g) => resolved === g || isInside(resolved, g))
      if (!inGuard) {
        results.push({ id: item.id, path: item.path, outcome: "failed", error: "resolved path escapes guard roots" })
        continue
      }
    }
    try {
      fs.remove(item.path)
      results.push({ id: item.id, path: item.path, outcome: fs.exists(item.path) ? "failed" : "ok" })
    } catch (error) {
      results.push({ id: item.id, path: item.path, outcome: "failed", error: String(error) })
    }
  }


  return results
}

function canonicalClearTarget(fs: FsDeps, target: string): string {
  if (target === ":memory:") return target
  const actual = fs.realpath(target)
  if (actual) return actual
  const parent = path.dirname(target)
  return parent === target ? path.resolve(target) : path.join(canonicalClearTarget(fs, parent), path.basename(target))
}

function readClearRecord(fs: FsDeps, file: string): SovereigntyMigrationRecord | undefined {
  if (!fs.exists(file)) return
  try { return JSON.parse(fs.readText(file)) } catch (error) { if (error instanceof SyntaxError) return; throw error }
}
