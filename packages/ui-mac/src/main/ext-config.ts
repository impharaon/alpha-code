import { pluginPackageStoreKey } from "./ext-package-ledger-v3"
import { INSTALLED_PLUGIN_SETTINGS_FILE, validInstalledPluginSettings } from "../shared/installed-plugin-settings"
// Extension Hub config writer (main process). Persists MCP servers to the user's global opencode
// config so they survive restart — opencode reads config once and caches it, so the renderer's live
// sdk.mcp.add covers "this session" while this covers "next launch". We replicate the CLI's
// jsonc-modify approach (packages/opencode/src/cli/cmd/mcp.ts) WITHOUT importing opencode internals
// at runtime (ADR-006): jsonc-parser only + Node built-ins.
//
// Security (ADR-014 §8): everything is validated before any disk I/O — the MCP name, the allowed
// config fields, the local command head (whitelist), and remote URLs (`#1381`: the same https / non-loopback
// admission the egress fence applies — network-egress-derived.ts classifyBaseUrl; remote records then live in
// the main-only truth file mcp-server-truth.ts, never in this config file).
// Writes are atomic (temp + rename) with a .bak rollback, and only ever touch mcp[<name>].

import * as fs from "node:fs"
import * as os from "node:os"
import * as path from "node:path"
import { randomUUID } from "node:crypto"
import { fileURLToPath } from "node:url"
import { applyEdits, findNodeAtLocation, format, modify, parse, parseTree, type ParseError } from "jsonc-parser"
import catalog from "./codepuppy-models.json"
import { byokEngineId, type CodePuppyModelCatalog, type ProviderAddressRejection, type ProviderInput, type ProviderResult } from "../shared/codepuppy-model-types"
import { BYOK_ADAPTERS } from "./byok-adapters"
import { isExtensionName } from "../shared/extension-name"
import type { InstallMeta } from "../preload/types"
import { opencodeHomeDir } from "./codepuppy-bridge"
import {
  collectMcpFileRefPaths,
  gcMcpSecretVersionsLocked,
  pathIdentity,
  removeUnreferencedMcpSecretVersion,
  resolveMcpRefPath,
} from "./codepuppy-mcp-secrets"
import type { TxPreparedResourceV1 } from "./ext-transaction"
import { codepuppyGlobalRoot } from "./codepuppy-installs"
import { findRecordV2, readPackageLedgerStateV1 } from "./ext-receipt-v2"
import { codepuppyJsoncPath, classifyProviderKey, PROVIDER_KEYCHAIN_MARKER, type ProviderKeyKind } from "./engine-config-truth"
import { sealEnginePluginAdditions } from "./engine-plugin-seal"
import { commandHeadBase } from "./platform"
import { tryAcquireBundleLock } from "./ext-bundle-lock"
import { assertProjectCodePuppyRootIdentity } from "./codepuppy-workdir"
import { writeFileAtomicSync } from "./ext-atomic-fs"
import { classifyBaseUrl } from "./network-egress-derived"
import { CLOUD_MCP_SERVER_NAME } from "./cloud-web-search"
import { readMcpServerTruthFromEnvironment } from "./mcp-server-records"
import { findMcpServerRecord, removeMcpServerRecord, upsertMcpServerRecord } from "./mcp-server-lifecycle"
import { invalidMcpServerRecord, remoteMcpLeaf, type McpServerRecord } from "./mcp-server-truth"

/** `code` 只在地址被拒时在场(`#1381`:与自定义节点同一套类别,renderer 据此用用户的语言说原因)。 */
export type ConfigResult = { ok: true } | { ok: false; reason: string; code?: ProviderAddressRejection }

// ── REQ-100 #342:配置写锁 —— 与扩展事务共享同一把环境级 bundle 锁(<globalRoot>/ext-tx/tx.lock)。
// 无锁的并发 read-modify-write 会使在途事务已捕获的 config before-image 过期(恢复/回滚时 digest
// 不符走 fail-closed,用户看到「回滚未复原」)。覆盖面 = writeKey 汇点(值与现文件无关的键写)+
// plugin 列表 RMW 整函数 + 治理直写;引擎事务自身走 ext-config-tx 独立通道,不会重入此锁。
// 非阻塞:事务在途 → 如实 busy(引擎层同约,ext-bundle-lock 不隐式等待)。
export function withConfigWriteLock<T>(fn: () => T): T | { ok: false; reason: string } {
  const acquired = tryAcquireBundleLock(codepuppyGlobalRoot(), { txId: `cfg-${randomUUID()}` })
  if (!acquired.ok) return { ok: false, reason: `config busy: ${acquired.reason} — retry after the in-flight extension transaction` }
  try {
    return fn()
  } finally {
    acquired.lock.release()
  }
}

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
// Command heads we allow for local (stdio) MCP servers. Absolute paths under the standard mac
// package-manager bin dirs are also accepted (Homebrew / system). REQ-076 T2:win32 上 head 经
// seam 归一(npx.cmd → npx,反斜杠 basename)后走同一份白名单;绝对路径前缀白名单不扩 Windows
// (逐机安装路径不可枚举,推荐白名单 head 走 PATH,ADR-026)。
const SAFE_COMMAND_HEADS = new Set(["uv", "uvx", "node", "npx", "bun", "bunx", "python", "python3", "git", "deno"])
const SAFE_ABS_PREFIXES = ["/opt/homebrew/bin/", "/usr/local/bin/", "/usr/bin/"]
// Inline-code flags: a whitelisted head + one of these = arbitrary code execution (`node -e …`,
// `python -c …`, `deno eval …`). Package runners (`npx -y <pkg>`, `uvx <pkg>`) never need them.
const EVAL_FLAGS = new Set(["-e", "--eval", "-p", "--print", "-c", "--command", "eval"])
// Loader/hook env vars that turn a benign command into code execution regardless of its args.
const DANGEROUS_ENV = new Set([
  "NODE_OPTIONS",
  "LD_PRELOAD",
  "LD_LIBRARY_PATH",
  "DYLD_INSERT_LIBRARIES",
  "DYLD_LIBRARY_PATH",
  "PYTHONSTARTUP",
  "BUN_INSPECT",
])

function userConfigDir(): string {
  // Mirror opencode's own resolution (core/global.ts): OPENCODE_CONFIG_DIR wins, else
  // XDG_CONFIG_HOME/opencode, else ~/.config/opencode. This also isolates writes under
  // OPENCODE_TEST_ONBOARDING (which redirects XDG_CONFIG_HOME to a temp dir) so test installs
  // never touch the user's real config.
  if (process.env.OPENCODE_CONFIG_DIR) return process.env.OPENCODE_CONFIG_DIR
  if (process.env.XDG_CONFIG_HOME) return path.join(process.env.XDG_CONFIG_HOME, "opencode")
  return path.join(os.homedir(), ".config", "opencode")
}

function userConfigPath(): string {
  const dir = userConfigDir()
  const jsonc = path.join(dir, "opencode.jsonc")
  const json = path.join(dir, "opencode.json")
  if (fs.existsSync(jsonc)) return jsonc
  if (fs.existsSync(json)) return json
  return jsonc // default to .jsonc (preserves comments)
}

// REQ-018 T2:定制中心安装物(mcp/plugin)的引擎侧持久化改走 ~/.opencode/opencode.jsonc ——
// home `.opencode` 本就是引擎的 config 源(上游 config/paths.ts),且是**文件通道**:实例
// reload(instance.dispose → 重建)会重读它,免重启生效成立;env 注入(OPENCODE_CONFIG_CONTENT)
// 在 sidecar fork 时冻结,不能承载安装物。provider(BYOK 设置域)仍写共享 XDG 根,不迁。
function codepuppyOpencodeConfigPath(): string {
  const dir = opencodeHomeDir()
  const jsonc = path.join(dir, "opencode.jsonc")
  const json = path.join(dir, "opencode.json")
  if (fs.existsSync(jsonc)) return jsonc
  if (fs.existsSync(json)) return json
  return jsonc
}

// REQ-059:alpha 写入的全局引擎配置唯一真源 = <current-environment-root>/codepuppy.jsonc(经 sidecar G1 = OPENCODE_CONFIG
// 注入,引擎原生「额外配置文件」合并,dispose 重读;T0 spike audits/2026-07-07-req059-060-t0-spike)。
// 取代 REQ-018 的 ~/.opencode/opencode.jsonc(home walk 发现)。alpha 从此不写 .opencode。
// codepuppyJsoncPath 由 engine-config-truth 单一真源导出(sidecar 注入用同一路径)。

// mcp / plugin / 治理键 的写入目标。两级逃生:
//   CODEPUPPY_JSONC_TRUTH_DISABLE=1 → 回 REQ-018 行为(~/.opencode/opencode.jsonc);
//   CODEPUPPY_LEGACY_INSTALL_ROOT=1 → 回最旧行为(共享 XDG,不记账)。
export function mcpPluginTargetPath(): string {
  if (process.env.CODEPUPPY_LEGACY_INSTALL_ROOT === "1") return userConfigPath()
  if (process.env.CODEPUPPY_JSONC_TRUTH_DISABLE === "1") return codepuppyOpencodeConfigPath()
  return codepuppyJsoncPath()
}

// provider / BYOK 设置域的写入目标(REQ-059 §3:接管 XDG 写入域)。alpha 停写 XDG;逃生回 XDG。
function providerTargetPath(): string {
  if (process.env.CODEPUPPY_JSONC_TRUTH_DISABLE === "1" || process.env.CODEPUPPY_LEGACY_INSTALL_ROOT === "1")
    return userConfigPath()
  return codepuppyJsoncPath()
}

// 迁移期:主目标之外仍可能残留 alpha 写入物的历史位置(去重、排除主目标)。REQ-018 mcp/plugin 写
// ~/.opencode、更早写 XDG;REQ-059 后 provider 迁入 alpha 当前环境根。清除/读取都要覆盖这些兜底位置,
// 否则存量副本会在下次 reconnect「影子复活」已删条目、或漏读未迁尽的存量。
function legacyConfigPaths(primary: string): string[] {
  const out: string[] = []
  const seen = new Set<string>([primary])
  for (const p of [codepuppyJsoncPath(), codepuppyOpencodeConfigPath(), userConfigPath()]) {
    if (!seen.has(p)) {
      seen.add(p)
      out.push(p)
    }
  }
  return out
}

// provider 读取:真源优先 + 存量兜底(迁移期不漏读)。返回去重路径列表(主目标在首)。
function providerReadPaths(): string[] {
  return [providerTargetPath(), ...legacyConfigPaths(providerTargetPath())]
}

// ── REQ-037 治理层写入(叶子键事务)────────────────────────────────────────────
// 与 persistMcp 同一 home jsonc 目标 + 同一 jsonc-parser 修改姿势,但:①一次事务应用多个**叶子**
// 编辑(agent.<n>.hidden 而非整个 agent.<n> —— 用户同名兄弟字段保留,验收⑥);②独立的路径白名单
// (只允许治理面的三个受控域,与 MCP/plugin 白名单互不放宽);③value=undefined = 删除该叶子(净除)。
export type BuiltinPolicyEdit = { path: string[]; value: unknown; onlyIfAbsent?: boolean }

const GOV_NAME_RE = /^[a-zA-Z0-9*][a-zA-Z0-9._*-]{0,63}$/
function builtinPolicyPathAllowed(p: string[]): boolean {
  if (p[0] === "agent")
    return p.length === 3 && GOV_NAME_RE.test(p[1]) &&
      ["hidden", "disable", "prompt", "model", "permission", "description", "temperature", "steps", "variant", "color"].includes(p[2])
  if (p[0] === "permission") return p.length === 3 && p[1] === "skill" && GOV_NAME_RE.test(p[2])
  if (p[0] === "command") return p.length === 3 && GOV_NAME_RE.test(p[1]) && ["template", "description", "agent", "model"].includes(p[2])
  return false
}

export type BuiltinPolicyApplyOutcome = { ok: true; applied: string[][] } | { ok: false; reason: string }

/** 一次事务应用全部治理叶子编辑:全部路径过白名单 → 逐条 modify → 解析校验 → 原子写(失败整体回滚)。
 *  返回**实际写入**的叶子路径(onlyIfAbsent 被跳过的不算 —— codex H1:跳过的键绝不能进记账,
 *  否则 reset 会删掉用户自有的同名键,如用户预设的 permission.skill."*")。 */
export function applyBuiltinPolicyEdits(edits: BuiltinPolicyEdit[]): BuiltinPolicyApplyOutcome {
  return withConfigWriteLock(() => applyBuiltinPolicyEditsUnlocked(edits))
}
function applyBuiltinPolicyEditsUnlocked(edits: BuiltinPolicyEdit[]): BuiltinPolicyApplyOutcome {
  for (const e of edits) {
    if (!builtinPolicyPathAllowed(e.path)) return { ok: false, reason: `refused: governance path not allowed: ${e.path.join(".")}` }
  }
  const target = mcpPluginTargetPath()
  const bak = `${target}.bak`
  const tmp = `${target}.tmp`
  let text = "{}"
  try {
    if (fs.existsSync(target)) text = fs.readFileSync(target, "utf8")
  } catch {
    return { ok: false, reason: "failed to read config" }
  }
  try {
    fs.mkdirSync(path.dirname(target), { recursive: true })
    if (fs.existsSync(target)) fs.writeFileSync(bak, text)
    const preParsed = (parse(text) as Record<string, unknown> | undefined) ?? {}
    const nodeAt = (obj: unknown, p: string[]): unknown => {
      let node: unknown = obj
      for (const seg of p) node = node && typeof node === "object" ? (node as Record<string, unknown>)[seg] : undefined
      return node
    }
    const applied: string[][] = []
    for (const e of edits) {
      if (e.onlyIfAbsent) {
        const existing = parse(text) as Record<string, unknown> | undefined
        if (nodeAt(existing, e.path) !== undefined) continue // 用户已有 → 跳过且不记账(codex H1)
      }
      // O4:删除的叶子在当前文档不存在(旧账物化在历史目标文件,账实分离)→ 跳过 ——
      // jsonc-parser 对父路径缺失的删除会 throw("Can not delete in empty document"),一个幽灵键
      // 即砖死整笔事务(治理面所有 apply/reset 永久失败);跳过后本次 apply 以 r.applied 收敛记账,
      // 幽灵键自愈出账。删除不进 applied,记账语义不变。
      if (e.value === undefined && nodeAt(parse(text) as Record<string, unknown> | undefined, e.path) === undefined) continue
      const edits2 = modify(text, e.path, e.value, { formattingOptions: { tabSize: 2, insertSpaces: true } })
      text = applyEdits(text, edits2)
      if (e.value !== undefined) applied.push(e.path)
    }
    // 空壳剪枝:叶子删除后留下的空父对象必须移除 —— `command.<n>: {}` 缺 template 会被引擎
    // schema 硬拒(整份配置作废,memory opencode-config-v1-schema);逐层(深→浅)清空对象。
    // codex L1:只剪「本事务把它删空」的父级 —— 事务前就为空的对象是用户自有占位,不动。
    const removalPaths = edits.filter((e) => e.value === undefined).map((e) => e.path)
    for (let depth = 2; depth >= 1; depth--) {
      for (const p of removalPaths) {
        const parentPath = p.slice(0, depth)
        const before = nodeAt(preParsed, parentPath)
        const wasNonEmpty = before && typeof before === "object" && !Array.isArray(before) && Object.keys(before as object).length > 0
        if (!wasNonEmpty) continue
        const parsed = parse(text) as Record<string, unknown> | undefined
        const node = nodeAt(parsed, parentPath)
        if (node && typeof node === "object" && !Array.isArray(node) && Object.keys(node as object).length === 0) {
          text = applyEdits(text, modify(text, parentPath, undefined, { formattingOptions: { tabSize: 2, insertSpaces: true } }))
        }
      }
    }
    const errors: ParseError[] = []
    parse(text, errors)
    if (errors.length > 0) throw new Error("resulting config is not valid jsonc")
    fs.writeFileSync(tmp, text, "utf8")
    fs.renameSync(tmp, target)
    if (fs.existsSync(bak)) {
      try {
        fs.unlinkSync(bak)
      } catch {
        /* best-effort cleanup */
      }
    }
    return { ok: true, applied }
  } catch (error) {
    try {
      if (fs.existsSync(bak)) fs.unlinkSync(bak)
      if (fs.existsSync(tmp)) fs.unlinkSync(tmp)
    } catch {
      /* nothing more we can do */
    }
    return { ok: false, reason: error instanceof Error ? error.message : "failed to write config" }
  }
}

/** 纯校验(零写盘;REQ-102 #359 裁决 B:seed MCP 走 config action 时在 plan 生成前复用本门 ——
 *  ext-config-tx 只保证 JSONC/顶层键,命令头/inline-eval/URL/危险 env 的安全门在此)。 */
/** 远程 MCP 地址被拒时给调用方的英文原文(renderer 按 `code` 用用户的语言说;这里只是兜底与日志)。 */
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

// Top-level keys we've verified against opencode's V1 schema (packages/core/src/v1/config/config.ts).
// opencode hard-fails its ENTIRE config on any unrecognized top-level key, so a single wrong key
// breaks every session — this allowlist makes such a regression fail loudly here instead.
// `#840`: "command" verified against ConfigCommandV1 (packages/core/src/v1/config/command.ts) and
// a live-engine probe (config `command.<name>` served verbatim by v1 `GET /command`).
const ALLOWED_TOP_KEYS = new Set(["mcp", "plugin", "provider", "agent", "command"])

function writeKey(target: string, keyPath: string[], value: unknown): ConfigResult {
  return withConfigWriteLock(() => writeKeyUnlocked(target, keyPath, value))
}

/** 仅供已持配置写锁的调用方(plugin RMW 整函数锁内)使用;其余一律走 writeKey。 */
function writeKeyUnlocked(target: string, keyPath: string[], value: unknown): ConfigResult {
  if (!ALLOWED_TOP_KEYS.has(keyPath[0])) return { ok: false, reason: `refused: unknown config key "${keyPath[0]}"` }
  let text = "{}"
  try {
    if (fs.existsSync(target)) text = fs.readFileSync(target, "utf8")
  } catch {
    return { ok: false, reason: "failed to read config" }
  }
  // Deleting a key path that is absent has nothing to delete; jsonc modify throws when its parent is missing (cf. #1381, MCP arm).
  if (value === undefined) {
    const errors: ParseError[] = []
    const tree = parseTree(text, errors, { allowTrailingComma: true })
    if (!errors.length && (!tree || findNodeAtLocation(tree, keyPath) === undefined)) return { ok: true }
  }
  try {
    const edits = modify(text, keyPath, value, { formattingOptions: { tabSize: 2, insertSpaces: true } })
    return writeConfigTextAtomic(target, text, applyEdits(text, edits))
  } catch (error) {
    return { ok: false, reason: error instanceof Error ? error.message : "failed to write config" }
  }
}

export type ConfigLeafEdit = { keyPath: Array<string | number>; value: undefined }

/**
 * Apply a planned set of leaf removals while the caller holds the config write lock (or during the
 * single-threaded pre-fork boot window). The dangling-reference sweep needs a single commit across
 * plugin and mcp edits, plus an exact before-image check so indices planned from one JSONC document
 * cannot be applied to another. The final write shares writeKeyUnlocked's atomic commit primitive.
 */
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

/**
 * 引擎 config 的**整文本原子提交**(挂咽喉的那一个)。`before` = 写之前盘上的 live 文本
 * (文件缺席传 `""`/`"{}"`)。
 *
 * 导出是因为 `#832`:boot 期 reconcile 曾经自己 `writeFileSync(tmp)+rename` 写整个 `codepuppy.jsonc`,
 * 于是它写什么都不过咽喉 —— 那是 ADR-040 记录在案的最后一个结构性绕开口。现在它调本函数。
 *
 * **不要把这句话读成「只剩这一个 config 写盘点」**(实读枚举过,那是假的)。不过本咽喉的还有四条,
 * 各自靠**另一道**闸:`applyBuiltinPolicyEditsUnlocked`(本文件,自己的 tmp+rename)靠
 * `builtinPolicyPathAllowed` 具名路径白名单;`codepuppy-config-injection` 只在真源缺席时 seed `{$schema}`;
 * `codepuppy-migrate` 的 legacy 臂只做减法;**`ecosystem-import.ts` 的 `registerProjectSkillsPath`**
 * 整文件写项目级 `<proj>/.codepuppy/codepuppy.jsonc`,而且**它自己没有任何白名单** —— 挡住 `plugin` 的是
 * 另一个包里的 `mergeProjectConfig`(与同族的 `packages/ext/src/register.ts` 类型白名单)。
 * 完整一栏与实测在 `engine-plugin-seal.ts` 抬头,改这一族之前先读那里。
 */
export function writeConfigTextAtomic(target: string, before: string, result: string): ConfigResult {
  // ADR-040 咽喉:凡是「整份文本换一份」的写都收在这里(writeKey* / dangling 清扫 / boot reconcile),
  // 所以「往 plugin[] 加元素一律拒」落在这一行 —— 这几条路上新增的写入调用点不需要登记就已经被挡住。
  const sealed = sealEnginePluginAdditions(target, before, result)
  if (!sealed.ok) return sealed
  const bak = `${target}.bak`
  const tmp = `${target}.tmp`
  try {
    fs.mkdirSync(path.dirname(target), { recursive: true })
    if (fs.existsSync(target)) fs.writeFileSync(bak, before)
    const errors: ParseError[] = []
    parse(result, errors, { allowTrailingComma: true })
    if (errors.length > 0) throw new Error("resulting config is not valid jsonc")
    fs.writeFileSync(tmp, result, "utf8")
    fs.renameSync(tmp, target)
    if (fs.existsSync(bak)) {
      try {
        fs.unlinkSync(bak)
      } catch {
        /* best-effort cleanup */
      }
    }
    return { ok: true }
  } catch (error) {
    try {
      if (fs.existsSync(bak)) fs.unlinkSync(bak)
      if (fs.existsSync(tmp)) fs.unlinkSync(tmp)
    } catch {
      /* nothing more we can do */
    }
    return { ok: false, reason: error instanceof Error ? error.message : "failed to write config" }
  }
}

function remoteRecordFromLeaf(name: string, leaf: Record<string, unknown>): { ok: true; record: McpServerRecord } | { ok: false; reason: string } {
  const { type, ...definition } = leaf
  const record = { name, ...definition }
  const bad = invalidMcpServerRecord(record, "remote MCP server")
  return bad ? { ok: false, reason: bad } : { ok: true, record: record as McpServerRecord }
}

/** Persist an MCP server: local ⇒ `mcp[<name>]` in the codepuppy-owned engine config file (durable); remote ⇒ the main-only truth file. */
export function persistMcp(name: string, server: Record<string, unknown>, meta?: InstallMeta): ConfigResult {
  if (!isExtensionName(name)) return { ok: false, reason: "invalid server name" }
  if (name === "github-official" || name === "dbhub-readonly")
    return { ok: false, reason: `server name "${name}" is reserved by an official connector recipe` }
  if (!server || typeof server !== "object") return { ok: false, reason: "invalid server config" }
  const state = readPackageLedgerStateV1(codepuppyGlobalRoot(), { sideEffectFree: true })
  const record = state.ok ? state.records.find(record => record.kind === "mcp" && record.name === name) : undefined
  const source = record && record.origin !== "created" && state.ok && state.packageGraphs.some(graph => pluginPackageStoreKey(graph) && graph.children.some(node => node.kind === "mcp" && node.name === record.name && node.componentId === record.id)) ? "plugin" : "connector"
  const valid = validateServer(server, source)
  if (!valid.ok) return valid
  // `#1381`(基线 I1):远程 MCP 的记录住在围栏写不到的真源里(mcp-server-truth.ts);配置文件里的 `mcp.*` 远程条目对注入面与
  // 放行集合一概不算数。所以 type:"remote" 一条都不再写进 codepuppy.jsonc:先把配置文件(主 + legacy)里同名的副本清掉(重加即替换;
  // 清不掉 ⇒ 拒,不让一个仍会被引擎原生合并的旧副本与真源记录并存),再整条写进真源。启停不进真源(账本 desiredState 由
  // sidecar 注入 enabled:false 压住,ext-disabled-injection.ts),所以下面的 disabled 投影只对本地 MCP 做。
  if (server.type === "remote") {
    if (name === CLOUD_MCP_SERVER_NAME) return { ok: false, reason: `server name "${CLOUD_MCP_SERVER_NAME}" is reserved by the platform cloud MCP` }
    const record = remoteRecordFromLeaf(name, server)
    if (!record.ok) return record
    const cleared = withConfigWriteLock(() => {
      const state = readPackageLedgerStateV1(codepuppyGlobalRoot(), { sideEffectFree: true })
      if (!state.ok) return state
      const projectOnly = state.packageGraphs.some((graph) => graph.effect && [graph.root, ...graph.children].some((node) => node.kind === "mcp" && node.name === name))
      if (!projectOnly) return removeMcpLeafCopiesUnlocked(name)
      // Replace the primary copy atomically with the scope override; never publish an enabled gap.
      const target = mcpPluginTargetPath()
      const kept = writeKeyUnlocked(target, ["mcp", name], { enabled: false })
      if (!kept.ok) return kept
      for (const legacy of legacyConfigPaths(target)) {
        const removed = removeMcpLeafFromExistingFile(legacy, name)
        if (!removed.ok) return removed
      }
      return { ok: true as const }
    })
    if (!cleared.ok) return cleared
    return upsertMcpServerRecord(record.record)
  }
  // 本地 MCP 维持现状(codepuppy.jsonc);同名的远程真源记录若在,一并让位(重加即替换 —— 账本键 `mcp.<name>` 是同一个)。
  const vacated = removeMcpServerRecord(name)
  if (!vacated.ok) return vacated
  // #354:catalog 的 eager v1 兜底已下线 —— planner 提交面 fail-closed 后,v1 视图由
  // upsertRecordV2 的 toV1Receipt 锁步派生(单一账本所有权);未策展仍归 orchestrator。
  // #395(Codex r5):未策展重加接入同一投影 —— 账本 disabled 的 server,重写叶必须带引擎
  // 消费键 enabled:false(写「正常叶」= 确定性复活禁用)。内容照常更新;状态只走 set-state 通道。
  const prior = findRecordV2(codepuppyGlobalRoot(), "mcp", name)
  const projected = prior?.desiredState === "disabled" ? { ...server, enabled: false } : server
  return writeKey(mcpPluginTargetPath(), ["mcp", name], projected)
}

/** 读 mcp.<name> 当前叶子(Codex review #355:orchestrator 失败补偿用精确 before-image ——
 *  不得用 removeMcp 全量卸载,那会误删既有配置/legacy/receipt)。不存在或不可读 → undefined。
 *  `#1381`:远程记录的前像来自真源(投影成 `{type:"remote", url, headers?}` 叶);配置文件里的 remote 叶**不是记录**
 *  (基线 I3:不采信、不迁移),读成「没有」—— 否则失败补偿会把一个被忽略的旧条目写进真源。 */
export function readMcpLeaf(name: string): Record<string, unknown> | undefined {
  if (!isExtensionName(name)) return undefined
  const truth = findMcpServerRecord(name, () => {})
  if (truth.ok && truth.record) return remoteMcpLeaf(truth.record)
  try {
    const target = mcpPluginTargetPath()
    if (!fs.existsSync(target)) return undefined
    const parsed = parse(fs.readFileSync(target, "utf8")) as { mcp?: Record<string, unknown> } | undefined
    const v = parsed?.mcp?.[name]
    if (!v || typeof v !== "object" || Array.isArray(v)) return undefined
    return (v as Record<string, unknown>).type === "remote" ? undefined : (v as Record<string, unknown>)
  } catch {
    return undefined
  }
}

/** #354(Codex 裁决必改 2):可失败的严格 leaf 读 —— catalog 提交面区分「不存在」(合法前像
 *  undefined)与「不可读/形状异常」(必须写前拒绝,否则失败补偿会把未知内容当 undefined 删掉)。 */
export function readMcpLeafStrict(
  name: string,
  targetPath?: string,
): { ok: true; value: Record<string, unknown> | undefined } | { ok: false; reason: string } {
  if (!isExtensionName(name)) return { ok: false, reason: "invalid server name" }
  const target = targetPath ?? mcpPluginTargetPath()
  if (target === mcpPluginTargetPath()) {
    const truth = findMcpServerRecord(name, () => {})
    if (!truth.ok) return truth
    if (truth.record) return { ok: true, value: remoteMcpLeaf(truth.record) }
  }
  try {
    if (!fs.existsSync(target)) return { ok: true, value: undefined }
    // review #379 Major:jsonc-parser 容错解析不抛错(损坏文本静默给部分对象)—— 必须收集
    // ParseError[],语法损坏 = 前像不可信,写前拒绝。
    const errors: ParseError[] = []
    const parsed = parse(fs.readFileSync(target, "utf8"), errors) as { mcp?: Record<string, unknown> } | undefined
    if (errors.length > 0) return { ok: false, reason: `config unparseable (${errors.length} syntax error(s)) — refusing before any side effect` }
    const v = parsed?.mcp?.[name]
    if (v === undefined) return { ok: true, value: undefined }
    if (v && typeof v === "object" && !Array.isArray(v)) return { ok: true, value: v as Record<string, unknown> }
    return { ok: false, reason: `mcp.${name} has unexpected shape — refusing to snapshot (compensation would destroy it)` }
  } catch (error) {
    return { ok: false, reason: `config unreadable: ${error instanceof Error ? error.message : String(error)}` }
  }
}

/** `#840`:command 叶的可失败严格读 —— `readMcpLeafStrict` 的 command 面镜像。
 *  「不存在」(合法前像 undefined)与「不可读/语法损坏/形状异常」(写前拒绝)必须分开:
 *  fresh 闸靠它区分「可以装」与「未登记叶不认领不覆盖」(治理路写的 builtin 覆盖叶
 *  `command.init/review` 正是后者的真实实例)。 */
export function readCommandLeafStrict(
  name: string,
): { ok: true; value: Record<string, unknown> | undefined } | { ok: false; reason: string } {
  if (!isExtensionName(name)) return { ok: false, reason: "invalid command name" }
  const target = mcpPluginTargetPath()
  try {
    if (!fs.existsSync(target)) return { ok: true, value: undefined }
    const errors: ParseError[] = []
    const parsed = parse(fs.readFileSync(target, "utf8"), errors) as { command?: Record<string, unknown> } | undefined
    if (errors.length > 0) return { ok: false, reason: `config unparseable (${errors.length} syntax error(s)) — refusing before any side effect` }
    const v = parsed?.command?.[name]
    if (v === undefined) return { ok: true, value: undefined }
    if (v && typeof v === "object" && !Array.isArray(v)) return { ok: true, value: v as Record<string, unknown> }
    return { ok: false, reason: `command.${name} has unexpected shape — refusing to snapshot (compensation would destroy it)` }
  } catch (error) {
    return { ok: false, reason: `config unreadable: ${error instanceof Error ? error.message : String(error)}` }
  }
}

/** #352:plugin[] 的 strict 快照读(原子替换的 plan 快照与锁内 precondition 用)——
 *  缺失文件 = 合法空数组;语法损坏/形状异常写前拒绝(替换以 config 现状为事实基底,
 *  基底不可信就不许动)。 */
export function readPluginArrayStrict(): { ok: true; value: unknown[] } | { ok: false; reason: string } {
  const target = mcpPluginTargetPath()
  try {
    if (!fs.existsSync(target)) return { ok: true, value: [] }
    const errors: ParseError[] = []
    const parsed = parse(fs.readFileSync(target, "utf8"), errors) as { plugin?: unknown } | undefined
    if (errors.length > 0) return { ok: false, reason: `config unparseable (${errors.length} syntax error(s)) — refusing plugin replace` }
    const v = parsed?.plugin
    if (v === undefined) return { ok: true, value: [] }
    if (!Array.isArray(v)) return { ok: false, reason: "config plugin key is not an array — refusing plugin replace" }
    // review #381 minor + #378 r4/r5:引擎 V1 schema 的合法成员 = string 或**恰** [string, Record]
    // 元组(core/v1/config/plugin.ts Spec)—— 元组不许被误拒(带 options 的既有插件让无关新装
    // 假阳性失败),但 ["x"]/["x", null]/多余元素这类引擎非法形状同样拒(不许被写流原样保留)。
    if (!v.every(legalPluginEntry))
      return { ok: false, reason: "config plugin[] contains invalid entries (neither string nor [spec, options]) — refusing (fix the config first)" }
    return { ok: true, value: v }
  } catch (error) {
    return { ok: false, reason: `config unreadable: ${error instanceof Error ? error.message : String(error)}` }
  }
}

/** #354(review #379 Blocker):agent 写前在场检查的**配置项**面 —— agents/<name>.md 缺席不代表
 *  不在场,手工 `agent.<name>` 配置同样是既有安装事实;不可读/语法损坏按在场处理(fail-closed)。 */
export function readAgentEntryStrict(
  name: string,
  targetPath?: string,
): { ok: true; present: boolean } | { ok: false; reason: string } {
  if (!isExtensionName(name)) return { ok: false, reason: "invalid agent name" }
  const target = targetPath ?? mcpPluginTargetPath()
  try {
    if (!fs.existsSync(target)) return { ok: true, present: false }
    const errors: ParseError[] = []
    const parsed = parse(fs.readFileSync(target, "utf8"), errors) as { agent?: Record<string, unknown> } | undefined
    if (errors.length > 0) return { ok: false, reason: `config unparseable (${errors.length} syntax error(s))` }
    return { ok: true, present: parsed?.agent?.[name] !== undefined }
  } catch (error) {
    return { ok: false, reason: `config unreadable: ${error instanceof Error ? error.message : String(error)}` }
  }
}

/** 恢复 mcp.<name> 到给定 before-image(undefined = 删除本次写入)。只动主配置该叶子。
 *  `#1381`:前像是远程记录 ⇒ 写回真源(配置文件里不留副本);前像是本地叶或不存在 ⇒ 本次写进真源的同名记录让位,再复原配置叶。 */
export function restoreMcpLeaf(name: string, value: Record<string, unknown> | undefined): ConfigResult {
  if (!isExtensionName(name)) return { ok: false, reason: "invalid server name" }
  if (value?.type === "remote") {
    const record = remoteRecordFromLeaf(name, value)
    if (!record.ok) return record
    const cleared = withConfigWriteLock(() => removeMcpLeafCopiesUnlocked(name))
    if (!cleared.ok) return cleared
    return upsertMcpServerRecord(record.record)
  }
  const vacated = removeMcpServerRecord(name)
  if (!vacated.ok) return vacated
  // 前像不存在 = 撤掉本次写入:远程首装时 codepuppy.jsonc 里本来就没有这片叶(可能连 `mcp` 键都没有),缺席是成功的 no-op,不是错。
  if (value === undefined)
    return withConfigWriteLock(() => {
      const removed = removeMcpLeafFromExistingFile(mcpPluginTargetPath(), name)
      return removed.ok ? { ok: true } : removed
    })
  return writeKey(mcpPluginTargetPath(), ["mcp", name], value)
}

/** #378 r7/r10:全部 legacy 源 mcp.<name> leaf 的 {file:} 引用集(各按其文件目录解析;
 *  语法/形状损坏或不可读 = 引用集不可信,strict 失败)。GC 与安装失败清理共用。 */
export function collectLegacyMcpRefPathsStrict(name: string): { ok: true; refs: string[] } | { ok: false; reason: string } {
  if (!isExtensionName(name)) return { ok: false, reason: `invalid server name: ${name}` }
  const isRec = (v: unknown): v is Record<string, unknown> => !!v && typeof v === "object" && !Array.isArray(v)
  const refs: string[] = []
  for (const file of legacyConfigPaths(mcpPluginTargetPath())) {
    try {
      if (!fs.existsSync(file)) continue
      const errors: ParseError[] = []
      const parsed: unknown = parse(fs.readFileSync(file, "utf8"), errors)
      if (errors.length > 0) return { ok: false, reason: `legacy config unparseable: ${file}` }
      if (parsed !== undefined && !isRec(parsed)) return { ok: false, reason: `legacy config root is not an object: ${file}` }
      const mcpMap = isRec(parsed) ? parsed.mcp : undefined
      // r11 Major:mcp 值形状非法(数组/标量)不得折叠成「无引用」—— 修好形状后引用复活而
      // 密钥已被按零引用清理,strict 合同一致性。
      if (mcpMap !== undefined && !isRec(mcpMap)) return { ok: false, reason: `legacy config mcp key has unexpected shape: ${file}` }
      const legacyLeaf = isRec(mcpMap) ? mcpMap[name] : undefined
      if (legacyLeaf === undefined) continue
      const legacyDir = path.dirname(file)
      for (const p of collectMcpFileRefPaths(legacyLeaf)) refs.push(resolveMcpRefPath(p, legacyDir))
    } catch (error) {
      return { ok: false, reason: `legacy config unreadable: ${file}: ${error instanceof Error ? error.message : String(error)}` }
    }
  }
  return { ok: true, refs }
}

/** #378(Codex 裁决 Q1):安装成功后的密钥版本 GC —— 配置锁内读当前 mcp.<name> leaf 收集
 *  {file:} 引用集,交 gcMcpSecretVersionsLocked 收未引用且过宽限的版本/flat/快照残留。锁在途
 *  (busy)= 跳过本轮(GC 是 best-effort,残留由下次安装/卸载收),绝不阻塞安装成功路径。
 *  review r1 Major:引用集读取必须 **strict** —— 容错读把「配置暂不可读/损坏」折叠成
 *  undefined = 零引用,会让 GC 把仍被引用的版本全删;读不出可信引用集就整轮安全退出,
 *  leaf 缺席(刚成功的安装不可能缺席)同样拒绝零引用清扫。 */
export function gcMcpSecretsAgainstConfig(userDataPath: string, name: string): { removed: string[]; warnings: string[] } {
  if (!isExtensionName(name)) return { removed: [], warnings: [`invalid server name: ${name}`] }
  const r = withConfigWriteLock(() => {
    // #712:合并引用集(主 leaf + retained legacy,任一来源不可信即整体失败)抽进
    // collectMergedMcpRefPathsStrict —— GC 与 prepared resource 释放消费同一份解析器。
    // GC 额外要求 leaf 在场(刚成功的安装不可能缺席;缺席即拒绝零引用清扫)。
    const merged = collectMergedMcpRefPathsStrict(name, { requireLeafPresent: true })
    if (!merged.ok) return { removed: [], warnings: [`secret gc skipped for ${name}: ${merged.reason}`] }
    // r8 Major:兄弟备份活体排除 —— 在册名读不出 = 引用集同源不可信,整轮安全退出。
    const live = listConfiguredMcpServerNamesStrict()
    if (!live.ok) return { removed: [], warnings: [`secret gc skipped for ${name}: ${live.reason}`] }
    const liveNames = new Set(live.names)
    return gcMcpSecretVersionsLocked(userDataPath, name, merged.refs, (cand) => liveNames.has(cand))
  })
  return "removed" in r ? r : { removed: [], warnings: [r.reason] }
}

/**
 * #712:**合并视图**的 `{file:}` 引用集 —— 主配置 `mcp.<name>` leaf(strict)+ 引擎随后合并的
 * 全部 retained legacy 源(strict),各按其 config 文件所在目录以引擎解析语义归一
 * (`~/` 展开 + 相对解析,resolveMcpRefPath)。任一来源不可读 / 语法损坏 / 形状异常 =
 * 引用集不可信,整体失败 —— 调用方一律 fail-closed 不删。
 *
 * `requireLeafPresent`:GC 用(刚成功的安装不可能缺席,缺席即拒绝零引用清扫);
 * prepared resource 释放**不用**——失败/回滚后 leaf 本就应当缺席,那正是可以释放的证据。
 */
export function collectMergedMcpRefPathsStrict(
  name: string,
  opts: { requireLeafPresent?: boolean } = {},
): { ok: true; refs: string[] } | { ok: false; reason: string } {
  if (!isExtensionName(name)) return { ok: false, reason: `invalid server name: ${name}` }
  const leaf = readMcpLeafStrict(name)
  if (!leaf.ok) return { ok: false, reason: leaf.reason }
  if (opts.requireLeafPresent && leaf.value === undefined)
    return { ok: false, reason: "mcp leaf absent — refusing a zero-reference sweep" }
  // r4/r5 Major:引用集按引擎解析语义规范化(resolveMcpRefPath:先展开 ~/,再按 config
  // 文件所在目录 resolve 相对)—— 任何等价形态被误判未引用都会删掉在用密钥。
  const configDir = path.dirname(mcpPluginTargetPath())
  const refs = collectMcpFileRefPaths(leaf.value).map((p) => resolveMcpRefPath(p, configDir))
  // r7 Blocker:引擎在主配置之后还合并 retained home(~/.opencode)/XDG 等 legacy 源 ——
  // 其 mcp.<name> leaf 可能仍引用更旧的版本目录或 flat 密钥;引用集漏掉它们就会删掉
  // 合并视图仍在用的凭证。任一 legacy 源不可读/解析失败 = 引用集不可信,整体失败。
  const legacy = collectLegacyMcpRefPathsStrict(name)
  if (!legacy.ok) return legacy
  refs.push(...legacy.refs)
  const settingsPath = path.join(codepuppyGlobalRoot(), "ext-store", "bundle--" + name, INSTALLED_PLUGIN_SETTINGS_FILE)
  try {
    const settings: unknown = JSON.parse(fs.readFileSync(settingsPath, "utf8"))
    if (!validInstalledPluginSettings(settings)) return { ok: false, reason: "plugin settings references are unreadable" }
    refs.push(...Object.values(settings.secretRefs).map(ref => ref.slice(6, -1)))
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code !== "ENOENT") return { ok: false, reason: "plugin settings references are unreadable" }
  }
  return { ok: true, refs }
}

/**
 * #712:释放一个**未提交事务准备的**密钥版本目录。合并视图仍引用它 / 任一来源不可读 /
 * 路径身份不可判 → 一律保留(retained),绝不误删在用密钥。
 *
 * 不取任何锁:`withConfigWriteLock` 取的是与扩展事务**同一把**环境级 bundle 锁,而本函数的两个
 * 调用点(事务失败路径、崩溃恢复)都已经持着它 —— 重取必然 busy。读侧全部走 strict 原语。
 */
export function releasePreparedMcpSecretVersion(
  userDataPath: string,
  server: string,
  verId: string,
): { ok: true; state: "removed" | "referenced" | "absent" } | { ok: false; reason: string } {
  const merged = collectMergedMcpRefPathsStrict(server)
  if (!merged.ok) return merged
  return removeUnreferencedMcpSecretVersion(userDataPath, server, verId, merged.refs)
}

/**
 * #712:prepared resource 释放接缝的**唯一**实现 —— 安装路径(`TxHooks.releasePrepared`)与崩溃
 * 恢复(`RecoverOptions.releasePrepared`)共用,两处各写一份就会在「什么算仍被引用」上漂移。
 *
 * 未登记的 kind/store 一律拒绝:引擎不认识别人的 store 布局,更不许猜。任何一条没能释放(含
 * 「仍被引用」)即抛错 —— 引擎把它如实收进 warnings / 恢复日志,资源保留在盘上等下一轮。
 */
export function releasePreparedTxResources(
  userDataPath: string,
  resources: readonly TxPreparedResourceV1[],
): void {
  const retained: string[] = []
  for (const resource of resources) {
    if (resource.kind !== "mcp-secret-version" || resource.store !== "codepuppy-mcp-secrets") {
      retained.push(`no release seam for prepared resource "${String(resource.store)}/${String(resource.kind)}" — refused`)
      continue
    }
    const released = releasePreparedMcpSecretVersion(userDataPath, resource.server, resource.version)
    if (!released.ok) retained.push(`${resource.server}/${resource.version}: ${released.reason}`)
    else if (released.state === "referenced")
      retained.push(`${resource.server}/${resource.version}: still referenced by the merged config view — retained`)
  }
  if (retained.length > 0) throw new Error(retained.join("; "))
}

/** 读 agent.<name> 当前条目(writeAgent 覆盖/补偿用 before-image)。 */
export function readAgentEntry(name: string, targetPath?: string): Record<string, unknown> | undefined {
  if (!isExtensionName(name)) return undefined
  try {
    const target = targetPath ?? mcpPluginTargetPath()
    if (!fs.existsSync(target)) return undefined
    const parsed = parse(fs.readFileSync(target, "utf8")) as { agent?: Record<string, unknown> } | undefined
    const v = parsed?.agent?.[name]
    return v && typeof v === "object" && !Array.isArray(v) ? (v as Record<string, unknown>) : undefined
  } catch {
    return undefined
  }
}

/** REQ-059 T3b:agent 条目写 codepuppy.jsonc 的 agent.<name>(桥退役后引擎经 G1 见到全局 agent)。
 *  targetPath 可覆盖(项目分支写 <proj>/.codepuppy/codepuppy.jsonc);条目由 agent-md-entry 转换器产出。 */
export function persistAgentEntry(name: string, entry: Record<string, unknown>, targetPath?: string): ConfigResult {
  if (!isExtensionName(name)) return { ok: false, reason: "invalid agent name" }
  if (!entry || typeof entry !== "object" || Array.isArray(entry)) return { ok: false, reason: "invalid agent entry" }
  return writeKey(targetPath ?? mcpPluginTargetPath(), ["agent", name], entry)
}

export function removeAgentEntry(name: string, targetPath?: string): ConfigResult {
  if (!isExtensionName(name)) return { ok: false, reason: "invalid agent name" }
  return writeKey(targetPath ?? mcpPluginTargetPath(), ["agent", name], undefined)
}

/** `#840`:删 `command.<name>` 叶(整包卸载的 command 臂用;`removeAgentEntry` 的 command 镜像)。
 *  自取 config 写锁(`writeKey` 内)—— 只可在锁外路径调用(整包卸载无事务,满足)。 */
export function removeCommandEntry(name: string, targetPath?: string): ConfigResult {
  if (!isExtensionName(name)) return { ok: false, reason: "invalid command name" }
  return writeKey(targetPath ?? mcpPluginTargetPath(), ["command", name], undefined)
}

/**
 * Remove mcp[<name>] — from the codepuppy-owned file, and (pre-migration installs, T3) from the legacy
 * shared XDG config when it still carries the entry. Receipt goes too.
 */
export function removeMcp(name: string): ConfigResult {
  return withConfigWriteLock(() => removeMcpUnlocked(name)) // 主文件+legacy 多写一把锁,不允许中途 busy 半删
}

/** #346(ADR:Codex 裁决):**仅**删除 MCP 配置副本(主文件 + 全部 legacy 路径),零账本副作用
 *  —— 账本删除只归事务的 commitLedger(ledger-second 边界)。**锁契约:调用方必须已持有全局根
 *  bundle 锁**(journaled 卸载事务/恢复期内调用;绝不在此重取锁,否则自死锁)。与
 *  removeMcpUnlocked 的两点差异:① 不做 removeReceipt;② legacy 文件存在但不可读/不可解析时
 *  fail-closed 返回失败(吞错继续会让「配置已净除」不可证明,后续密钥吊销/删账都失据)。 */
export function removeMcpConfigInLock(name: string): ConfigResult {
  if (!isExtensionName(name)) return { ok: false, reason: "invalid server name" }
  // `#1381`:远程 MCP 在 codepuppy.jsonc 里没有叶(记录住在真源),缺席的叶 / 缺席的 `mcp` 键是成功的 no-op(jsonc modify 对着空文档删键会抛);
  // 文件在但解析不出 ⇒ fail-closed(与 legacy 分支同一口径)。
  const primary = removeMcpLeafFromExistingFile(mcpPluginTargetPath(), name)
  if (!primary.ok) return primary
  for (const legacy of legacyConfigPaths(mcpPluginTargetPath())) {
    let exists = false
    try {
      exists = fs.existsSync(legacy)
    } catch (error) {
      return { ok: false, reason: `legacy config unreadable (fail closed): ${legacy}: ${error instanceof Error ? error.message : String(error)}` }
    }
    if (!exists) continue
    let parsed: { mcp?: Record<string, unknown> } | undefined
    try {
      // review #374 Major:jsonc-parser 对语法错误不抛异常而是返回部分对象 —— 必须收集 errors[],
      // 任何解析错误 = 无法证明该文件不含此 MCP,fail-closed(损坏 legacy 影子复活的通道)。
      const errors: ParseError[] = []
      parsed = parse(fs.readFileSync(legacy, "utf8"), errors) as { mcp?: Record<string, unknown> } | undefined
      if (errors.length > 0)
        return { ok: false, reason: `legacy config unparsable (fail closed): ${legacy}: ${errors.length} parse error(s)` }
    } catch (error) {
      return { ok: false, reason: `legacy config unreadable (fail closed): ${legacy}: ${error instanceof Error ? error.message : String(error)}` }
    }
    if (parsed?.mcp && typeof parsed.mcp === "object" && name in parsed.mcp) {
      const legacyResult = writeKeyUnlocked(legacy, ["mcp", name], undefined)
      if (!legacyResult.ok) return legacyResult
    }
  }
  // `#1381`(AC3):远程记录住在真源 —— 卸载同样要把它删掉,下一代就不再注入、不再放行。本就不在 = 幂等;真源坏了 ⇒ 拒(fail closed)。
  return removeMcpServerRecord(name)
}

/** REQ-136 project MCP removal primitive. The caller already owns this root's Bundle lock; this
 *  function revalidates the project endpoint immediately before mutation and edits only
 *  `<projectRoot>/codepuppy.jsonc`. Missing file/leaf is an idempotent success and no file is created.
 *  Global/legacy config enumeration, receipts and secret stores are unreachable by construction. */
export function removeProjectMcpConfigInLock(projectRoot: string, name: string): ConfigResult {
  if (!isExtensionName(name)) return { ok: false, reason: "invalid server name" }
  try {
    assertProjectMcpTransactionRootIdentity(projectRoot)
  } catch {
    return { ok: false, reason: "project MCP transaction root identity cannot be confirmed — removal refused" }
  }
  const target = path.join(projectRoot, "codepuppy.jsonc")
  const removed = removeMcpLeafFromExistingFile(target, name, writeProjectConfigTextAtomic)
  return removed.ok ? { ok: true } : removed
}

/** R8 (#1760): rewrite only `mcp.<name>.cwd` of an existing local project definition. The caller owns this root's
 *  Bundle lock; the same root identity check, plugin seal and atomic commit as the project removal primitive apply. */
export function rebindProjectMcpCwdInLock(projectRoot: string, name: string, cwd: string): ConfigResult {
  if (!isExtensionName(name)) return { ok: false, reason: "invalid server name" }
  const target = path.join(projectRoot, "codepuppy.jsonc")
  let text: string
  try {
    assertProjectMcpTransactionRootIdentity(projectRoot)
    text = fs.readFileSync(target, "utf8")
  } catch {
    return { ok: false, reason: "project MCP config cannot be confirmed — working directory not changed" }
  }
  const errors: ParseError[] = []
  const leaf = (parse(text, errors, { allowTrailingComma: true }) as { mcp?: Record<string, unknown> } | undefined)?.mcp?.[name]
  if (errors.length > 0 || !leaf || typeof leaf !== "object" || Array.isArray(leaf) || (leaf as Record<string, unknown>).type === "remote")
    return { ok: false, reason: `project mcp.${name} is not a local definition — working directory not changed` }
  const result = applyEdits(text, modify(text, ["mcp", name, "cwd"], cwd, { formattingOptions: { tabSize: 2, insertSpaces: true } }))
  return writeProjectConfigTextAtomic(target, text, result)
}

/** REQ-136 C2/C3/C6:validate every existing endpoint the project MCP transaction algebra may
 * mutate or trust. The root itself, config, ledger, journal/lock/staging tree, and capability store
 * must be real filesystem objects beneath D; a symlink or non-regular leaf fails closed. */
export function assertProjectMcpTransactionRootIdentity(projectRoot: string): void {
  assertProjectCodePuppyRootIdentity(projectRoot)
  assertRegularFileOrMissing(path.join(projectRoot, "codepuppy.jsonc"))
  assertRegularFileOrMissing(path.join(projectRoot, "installs.json"))
  assertRealTreeOrMissing(path.join(projectRoot, "ext-tx"))
  assertRealTreeOrMissing(path.join(projectRoot, "ext-store"))
}

/** A project gate must not feed arbitrary root-confined transaction actions into the generic
 * recovery engine. In particular, a crafted config journal targeting prefs.json could otherwise
 * replay consent bytes. Admit only REQ-136's one-leaf MCP algebra plus the generation-only
 * skill/agent journals retained from the pre-ADR-030 project management surface. */
export function assertProjectRecoveryJournalAlgebra(projectRoot: string, journals: readonly unknown[]): void {
  assertProjectMcpTransactionRootIdentity(projectRoot)
  for (const value of journals) {
    if (!isUnknownRecord(value)) continue
    const journal = value
    if (["committed", "rolled-back", "aborted", "uninstalled"].includes(String(journal.state))) continue
    if (journal.prepared !== undefined && (!Array.isArray(journal.prepared) || journal.prepared.length > 0))
      throw new Error("project recovery journal carries a prepared resource")
    if (!Array.isArray(journal.items) || journal.items.length === 0)
      throw new Error("project recovery journal has no typed items")
    if (projectMcpRecoveryJournalAllowed(projectRoot, journal, journal.items)) continue
    if (legacyProjectGenerationJournalAllowed(projectRoot, journal.authorization, journal.items)) continue
    throw new Error("project recovery journal is outside the admitted project transaction algebra")
  }
}

function projectMcpRecoveryJournalAllowed(
  projectRoot: string,
  journal: Record<string, unknown>,
  items: unknown[],
): boolean {
  if (items.length !== 1 || !isUnknownRecord(items[0])) return false
  const item = items[0]
  if (typeof item.key !== "string" || !item.key.startsWith("mcp--")) return false
  const name = item.key.slice("mcp--".length)
  if (!isExtensionName(name) || item.action !== "config") return false
  if (item.genId !== "gen-000000-000000" || !Array.isArray(item.files) || item.files.length !== 0) return false
  if (item.file !== undefined || item.packageMutation !== undefined) return false
  if (!projectJournalAuthorizationAllowed(journal.authorization, new Set([item.key]))) return false
  const op = journal.op ?? "install"
  if (op !== "install" && op !== "uninstall") return false
  if (item.config !== undefined) {
    if (!isUnknownRecord(item.config)) return false
    if (item.config.target !== path.join(projectRoot, "codepuppy.jsonc")) return false
  }
  if (op === "install" && item.config === undefined) return false
  if (item.receipt === undefined) return op === "uninstall"
  return projectReceiptMatches(item.receipt, "mcp", name, projectRoot)
}

function legacyProjectGenerationJournalAllowed(
  projectRoot: string,
  authorization: unknown,
  items: unknown[],
): boolean {
  const keys = new Set<string>()
  const allowed = items.every((value) => {
    if (!isUnknownRecord(value)) return false
    const item = value
    if (item.action !== undefined && item.action !== "generation") return false
    if (typeof item.key !== "string" || !Array.isArray(item.files)) return false
    if (item.config !== undefined || item.file !== undefined || item.packageMutation !== undefined) return false
    const kind = item.key.startsWith("skill--") ? "skill" : item.key.startsWith("agent--") ? "agent" : undefined
    if (!kind) return false
    const name = item.key.slice(`${kind}--`.length)
    if (!isExtensionName(name)) return false
    keys.add(item.key)
    return item.receipt === undefined || projectReceiptMatches(item.receipt, kind, name, projectRoot)
  })
  return allowed && projectJournalAuthorizationAllowed(authorization, keys)
}

function projectJournalAuthorizationAllowed(authorization: unknown, keys: ReadonlySet<string>): boolean {
  if (authorization === undefined) return true
  if (!isUnknownRecord(authorization) || !Array.isArray(authorization.items)) return false
  if (authorization.skippedOptional !== undefined) {
    if (!Array.isArray(authorization.skippedOptional) || authorization.skippedOptional.length > 0) return false
  }
  return authorization.items.every((value) => isUnknownRecord(value) && typeof value.key === "string" && keys.has(value.key))
}

function projectReceiptMatches(receipt: unknown, kind: "mcp" | "skill" | "agent", name: string, projectRoot: string): boolean {
  if (!isUnknownRecord(receipt)) return false
  const value = receipt
  if (value.kind !== kind || value.name !== name) return false
  if (!isUnknownRecord(value.scope)) return false
  const scope = value.scope
  return scope.kind === "project" && scope.projectPath === path.dirname(projectRoot)
}

function isUnknownRecord(value: unknown): value is Record<string, unknown> {
  return !!value && typeof value === "object" && !Array.isArray(value)
}

function assertRegularFileOrMissing(target: string): void {
  try {
    const stat = fs.lstatSync(target)
    if (stat.isSymbolicLink() || !stat.isFile()) throw new Error(`not a regular file: ${target}`)
  } catch (error) {
    const code = isUnknownRecord(error) && typeof error.code === "string" ? error.code : undefined
    if (code === "ENOENT" || code === "ENOTDIR") return
    throw error
  }
}

function assertRealTreeOrMissing(target: string): void {
  let stat: fs.Stats
  try {
    stat = fs.lstatSync(target)
  } catch (error) {
    const code = isUnknownRecord(error) && typeof error.code === "string" ? error.code : undefined
    if (code === "ENOENT" || code === "ENOTDIR") return
    throw error
  }
  if (stat.isSymbolicLink() || !stat.isDirectory()) throw new Error(`not a real directory: ${target}`)
  fs.readdirSync(target).forEach((name) => {
    const child = path.join(target, name)
    const childStat = fs.lstatSync(child)
    if (childStat.isSymbolicLink()) throw new Error(`symlink in project transaction tree: ${child}`)
    if (childStat.isDirectory()) {
      assertRealTreeOrMissing(child)
      return
    }
    if (!childStat.isFile()) throw new Error(`non-regular project transaction entry: ${child}`)
  })
}

/**
 * REQ-135 boot teardown: delete mcp[name] from the live engine target and every retained
 * legacy copy the engine still merges. Missing files and missing leaves are successful
 * no-ops and never create a file (`writeKeyUnlocked` would seed `{}`). Unreadable or
 * unparseable copies fail closed. Caller must already hold the global bundle lock.
 */
export function removeMcpLeafCopiesUnlocked(
  name: string,
): { ok: true; removed: boolean } | { ok: false; reason: string } {
  if (!isExtensionName(name)) return { ok: false, reason: "invalid server name" }
  const primary = mcpPluginTargetPath()
  let removed = false
  for (const target of [primary, ...legacyConfigPaths(primary)]) {
    const one = removeMcpLeafFromExistingFile(target, name)
    if (!one.ok) return one
    if (one.removed) removed = true
  }
  return { ok: true, removed }
}

function removeMcpLeafFromExistingFile(
  target: string,
  name: string,
  write: (target: string, before: string, result: string) => ConfigResult = writeConfigTextAtomic,
): { ok: true; removed: boolean } | { ok: false; reason: string } {
  let text: string
  try {
    text = fs.readFileSync(target, "utf8")
  } catch (error) {
    const code = (error as NodeJS.ErrnoException).code
    if (code === "ENOENT" || code === "ENOTDIR") return { ok: true, removed: false }
    return {
      ok: false,
      reason: `config unreadable (fail closed): ${target}: ${error instanceof Error ? error.message : String(error)}`,
    }
  }

  const errors: ParseError[] = []
  const parsed: unknown = parse(text, errors, { allowTrailingComma: true, disallowComments: false })
  if (errors.length > 0)
    return { ok: false, reason: `config unparsable (fail closed): ${target}: ${errors.length} parse error(s)` }
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed))
    return { ok: false, reason: `config root is not an object (fail closed): ${target}` }

  const mcp = (parsed as Record<string, unknown>).mcp
  if (mcp === undefined) return { ok: true, removed: false }
  if (!mcp || typeof mcp !== "object" || Array.isArray(mcp))
    return { ok: false, reason: `mcp key is not an object (fail closed): ${target}` }
  if (!Object.hasOwn(mcp, name)) return { ok: true, removed: false }

  const result = applyEdits(
    text,
    modify(text, ["mcp", name], undefined, {
      formattingOptions: { tabSize: 2, insertSpaces: true },
    }),
  )
  const written = write(target, text, result)
  if (!written.ok) return { ok: false, reason: `config teardown write failed: ${target}: ${written.reason}` }
  return { ok: true, removed: true }
}

function writeProjectConfigTextAtomic(target: string, before: string, result: string): ConfigResult {
  try {
    assertProjectMcpTransactionRootIdentity(path.dirname(target))
  } catch {
    return { ok: false, reason: "project MCP transaction root identity changed before config write — refused" }
  }
  const sealed = sealEnginePluginAdditions(target, before, result)
  if (!sealed.ok) return sealed
  const errors: ParseError[] = []
  parse(result, errors, { allowTrailingComma: true })
  if (errors.length > 0) return { ok: false, reason: "resulting project config is not valid jsonc" }
  try {
    writeFileAtomicSync(target, result)
    return { ok: true }
  } catch (error) {
    return { ok: false, reason: error instanceof Error ? error.message : "failed to write project config" }
  }
}

function removeMcpUnlocked(name: string): ConfigResult {
  if (!isExtensionName(name)) return { ok: false, reason: "invalid server name" }
  // `#1381`:远程 MCP 在 codepuppy.jsonc 里没有叶(记录住在真源),缺席的叶 / 缺席的 `mcp` 键是成功的 no-op(jsonc modify 对着空文档删键会抛);
  // 文件在但解析不出 ⇒ fail-closed(与 legacy 分支同一口径)。
  const primary = removeMcpLeafFromExistingFile(mcpPluginTargetPath(), name)
  if (!primary.ok) return primary
  for (const legacy of legacyConfigPaths(mcpPluginTargetPath())) {
    try {
      if (!fs.existsSync(legacy)) continue
      const parsed = parse(fs.readFileSync(legacy, "utf8")) as { mcp?: Record<string, unknown> } | undefined
      if (parsed?.mcp && typeof parsed.mcp === "object" && name in parsed.mcp) {
        const legacyResult = writeKeyUnlocked(legacy, ["mcp", name], undefined)
        if (!legacyResult.ok) return legacyResult
      }
    } catch {
      /* unreadable legacy config → nothing to remove there */
    }
  }
  // REQ-128 `#706`:账本副作用已从配置写器里删掉(v1 物理写器会抹掉 V3 的 packageGraphs/claims,
  // 且发生在实物变更之后、返回值被忽略)。去账只归外层单点提交。
  // `#1381`(AC3):远程记录住在真源,这里一并删(幂等;真源坏了 ⇒ 拒)。
  return removeMcpServerRecord(name)
}

const PROVIDER_CATALOG = catalog as unknown as Pick<CodePuppyModelCatalog, "platformProvider">

/** REQ-226 (`#1343`): the marker constant and the one classifier for a provider block's `options.apiKey`.
 *  They live in engine-config-truth (the electron-free core this module already imports) because the boot
 *  lift planner there needs them too (`#1359`); re-exported here so consumers keep one import site. */
export { PROVIDER_KEYCHAIN_MARKER, type ProviderKeyKind } from "./engine-config-truth"

/** Ids alpha itself injects (catalog BYOK display ids, their `<id>-byok` engine ids, the platform id). A
 * custom provider with one of these names would make two injection paths write `provider.<id>.options`
 * for the same id, with the winner decided by object key order (baseline §三 I4).
 * REQ-237 `#1556`:BYOK 的保留 id 只认 App 内置适配器表(远程目录只能在表内 provider 上增删模型,不能新增 provider)。 */
function isReservedProviderId(id: string): boolean {
  if (id === PROVIDER_CATALOG.platformProvider.id) return true
  return BYOK_ADAPTERS.some((adapter) => adapter.id === id || byokEngineId(adapter.id) === id)
}

/** 地址被拒时给调用方的英文原文(renderer 按 `code` 用用户的语言说;这里只是兜底与日志)。 */
const ADDRESS_REJECTION_REASON: Record<NonNullable<Extract<ProviderResult, { ok: false }>["code"]>, string> = {
  "invalid-url": "the base URL is not a valid URL (it must start with https://)",
  "not-https": "only https:// base URLs are supported",
  loopback: "the base URL points at this machine (localhost / 127.0.0.1); local services are not supported",
  "host-shape": "the base URL host must be a DNS name or an IPv4 address",
  port: "the base URL port is out of range",
}

/** Validation only — no disk I/O. provider-lifecycle runs it BEFORE the keychain write so an invalid
 * request never leaves an orphan key in the store.
 * `#1392`(基线 I4):地址准入与出网准入**同一个函数**(network-egress-derived.ts classifyBaseUrl)—— 出网派生收不进
 * 放行集合的地址,添加那一刻就拒(此前这里放行 loopback `http://`,而出网侧拒,用户填 `http://localhost:11434`
 * 会「加得进、发不出」)。拒绝带类别 `code`,renderer 据此说人话。 */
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

/**
 * `#1392`(基线 I1 / I3):自定义节点的记录**不再**住在任何配置文件里 —— 真源是 `<appData>/codepuppy-state/custom-providers/<env>.json`
 * (custom-provider-truth.ts,只有 main 写;添加 / 删除在 provider-lifecycle.ts,注入面在 codepuppy-models.ts,两者都经
 * custom-provider-records.ts 读)。`persistProvider` / `readUserProviderIds` / `removeProvider` 随之退场:三处配置文件
 * (providerReadPaths)的 `provider.*` 对 enabled_providers、注入面与放行集合**一概不算数** —— 它们全在围栏的可写集里。
 *
 * 下面这一个函数只服务**日志**:升级后配置文件里既有的 provider 块被忽略时,说得出忽略了哪些、在哪个文件(server.ts 每个
 * 进程出声一次)。不采信、不迁移、不建「待确认」面(基线 §五 M1);用户同名重新添加一次即可。
 */
/** `#1381`(基线 I3):配置文件(主 + legacy)里既有的 `mcp.*` **远程**条目被忽略时,说得出忽略了哪些、在哪个文件 —— 只服务日志
 *  (server.ts 每进程一次)。压住它们(enabled:false)的是 sidecar 侧 mcp-default-deny.ts;本地条目不在此列,它们照旧生效。 */
export function ignoredConfigRemoteMcpEntries(): Array<{ file: string; names: string[] }> {
  const out: Array<{ file: string; names: string[] }> = []
  const isRec = (v: unknown): v is Record<string, unknown> => !!v && typeof v === "object" && !Array.isArray(v)
  for (const target of [mcpPluginTargetPath(), ...legacyConfigPaths(mcpPluginTargetPath())]) {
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

/**
 * Classify each provider block's `options.apiKey` in codepuppy.jsonc (+ legacy read paths) WITHOUT returning
 * the value — REQ-226 AC7's choke point: after `#1343` no function in main reads a plaintext key out of a
 * config file into memory. Consumer: getProviderKeyStatus (keychain / needs-reentry / config faces). `#1392` 起
 * 注入面不再是它的消费者 —— 自定义节点整块来自真源(codepuppy-models.ts 第 (3) 段),配置文件的 provider 块不参与注入。
 *   "keychain-marker"   value === PROVIDER_KEYCHAIN_MARKER (the marker `#1343` used to write into codepuppy.jsonc; `#1392` 起不再写)
 *   "user-ref"          `{file:…}` / `{env:…}` — a hand-written power-user reference; alpha does not manage it
 *   "legacy-plaintext"  any other non-empty string — a pre-#1343 inline key; never read, never migrated
 * A block with no / empty apiKey is not in the map (K class with the field absent).
 */
export function readConfiguredProviderKeys(): Map<string, ProviderKeyKind> {
  const out = new Map<string, ProviderKeyKind>()
  // Real source first; existing sources only fill ids not already seen (migration-period fallback).
  for (const target of providerReadPaths()) {
    try {
      if (!fs.existsSync(target)) continue
      const parsed = parse(fs.readFileSync(target, "utf8")) as { provider?: Record<string, unknown> } | undefined
      const prov = parsed?.provider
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

/**
 * REQ-226 (`#1343`) — retire a pre-#1343 inline plaintext key for `id`: delete ONLY the
 * `provider.<id>.options.apiKey` LEAF, in every provider read path that actually carries a legacy-plaintext
 * leaf for that id (codepuppy.jsonc and the user's own opencode CLI config alike). The block itself — npm / name /
 * baseURL / models, often hand-written by the user — is never touched; an `options` left `{}` is left as is;
 * a marker or a `{file:}` / `{env:}` reference is not a legacy leaf and is not written. Files without the leaf
 * are not written at all: jsonc-parser's `modify` throws `Can not delete in empty document` when the path's
 * parent does not exist (codepuppy.jsonc holding only `$schema` — the R2 blocker), and a whole-block delete would
 * have silently removed the user's CLI-side definition (R2 major). No lock is taken when there is nothing to
 * retire, so a busy lock only ever refuses a call that would have written.
 */
export function retireLegacyProviderKeys(id: string): ConfigResult {
  if (!isExtensionName(id)) return { ok: false, reason: "invalid provider id" }
  if (!providerReadPaths().some((file) => legacyKeyLeafPresent(file, id))) return { ok: true }
  return withConfigWriteLock(() => {
    for (const file of providerReadPaths()) {
      if (!legacyKeyLeafPresent(file, id)) continue // re-checked under the lock; skip = never written
      const result = writeKeyUnlocked(file, ["provider", id, "options", "apiKey"], undefined)
      if (!result.ok) return result
    }
    return { ok: true }
  })
}

// npm package name (optional scope), optionally pinned with @version. No shell metacharacters —
// opencode installs the package itself on next launch (loader.ts resolvePluginTarget), so we never
// shell out; this only gates what we write into the config.
const SAFE_PACKAGE = /^(@[a-z0-9][a-z0-9._-]*\/)?[a-z0-9][a-z0-9._-]*(@[a-z0-9][a-z0-9.+~^*<>=|-]*)?$/i

// Strip a trailing @version while preserving a leading @scope (so "@a/b@1" → "@a/b", "b@1" → "b").
function pkgBase(spec: string): string {
  const at = spec.lastIndexOf("@")
  return at > 0 ? spec.slice(0, at) : spec
}


// ADR-040(`#825` 第 1 条):`persistPlugin` / `persistPluginUnlocked` / `pluginRecordName` /
// `removePluginEntryExact` / `persistPluginPath` 全部随未策展 npm 导入通道退场 —— 它们的唯一
// 存在理由是**往 plugin[] 追加元素**,而那件事本身已经不再合法(咽喉见 engine-plugin-seal.ts)。
// `SAFE_PACKAGE` 与 `pkgBase` 留在上面:`removePlugin` 与 `findPluginBaseConflictStrict` 复用它们。

/** plugin[] 成员的引擎合法形状(V1 schema:string 或恰 [string, Record])。 */
function legalPluginEntry(x: unknown): boolean {
  return (
    typeof x === "string" ||
    (Array.isArray(x) && x.length === 2 && typeof x[0] === "string" && !!x[1] && typeof x[1] === "object" && !Array.isArray(x[1]))
  )
}

/** #378 r8(Major):全配置源(主 + legacy)在册 MCP server 名集合 —— 兄弟级备份判别的活体
 *  排除种子:`foo.bak-<hex8>` 完全可以是另一个**合法在册 server** 的名字,只按名字模式删除会
 *  吊销别家在用凭证。任一源不可读/解析失败 = 集合不可信(strict 调用方必须失败)。 */
export function listConfiguredMcpServerNamesStrict(): { ok: true; names: string[] } | { ok: false; reason: string } {
  const names = new Set<string>()
  const remote = readMcpServerTruthFromEnvironment(() => {})
  if (!remote.ok && !("unresolved" in remote)) return { ok: false, reason: remote.reason }
  if (remote.ok) for (const server of remote.servers) names.add(server.name)
  const isRec = (v: unknown): v is Record<string, unknown> => !!v && typeof v === "object" && !Array.isArray(v)
  for (const file of [mcpPluginTargetPath(), ...legacyConfigPaths(mcpPluginTargetPath())]) {
    try {
      if (!fs.existsSync(file)) continue
      const errors: ParseError[] = []
      const parsed: unknown = parse(fs.readFileSync(file, "utf8"), errors)
      if (errors.length > 0) return { ok: false, reason: `config unparseable: ${file}` }
      if (parsed !== undefined && !isRec(parsed)) return { ok: false, reason: `config root is not an object: ${file}` }
      const mcpMap = isRec(parsed) ? parsed.mcp : undefined
      if (mcpMap === undefined) continue
      if (!isRec(mcpMap)) return { ok: false, reason: `config mcp key has unexpected shape: ${file}` }
      for (const k of Object.keys(mcpMap)) names.add(k)
    } catch (error) {
      return { ok: false, reason: `config unreadable: ${file}: ${error instanceof Error ? error.message : String(error)}` }
    }
  }
  return { ok: true, names: [...names] }
}

/** #378 r7(Major):引擎配置真源路径(escape-hatch 路由后的实际写入目标)—— 事务安装的
 *  config action 圈禁在事务根内,真源被路由到别处时必须 fail-closed 拒(否则「账本记 active、
 *  引擎读不到」谎报成功)。planner 经 seam 消费。 */
export function mcpConfigTruthPath(): string {
  return mcpPluginTargetPath()
}

/** #378 r6/r7(Blocker):**全部** legacy 配置源的 plugin[] strict 读 —— 引擎合并 XDG **与**
 *  retained home(~/.opencode)等历史位置(legacyConfigPaths 单一枚举真源;r7:只读 XDG 会漏
 *  home 源,GC/fresh/replace 拿到不完整合并视图)。fresh 冲突检查、旧目录 GC 引用对账都必须
 *  看得见每一份。成员形状与主配置同判(**非法成员 fail-closed**:引擎会因 schema 非法拒整份
 *  合并配置,安装侧不得当作可安装状态继续落账);文件缺失 = 跳过。每源携带自己的 configDir
 *  —— 相对条目按**其所在目录**解析。 */
export function readLegacyPluginArrayStrict():
  | { ok: true; sources: Array<{ value: unknown[]; configDir: string }> }
  | { ok: false; reason: string } {
  const sources: Array<{ value: unknown[]; configDir: string }> = []
  for (const file of legacyConfigPaths(mcpPluginTargetPath())) {
    try {
      if (!fs.existsSync(file)) continue
      const errors: ParseError[] = []
      const parsed: unknown = parse(fs.readFileSync(file, "utf8"), errors)
      if (errors.length > 0) return { ok: false, reason: `legacy config unparseable (${errors.length} syntax error(s)): ${file} — refusing plugin install` }
      // r10 Major:标量/数组根 = 引擎会拒该源致整份配置回退空 —— 不得当「无 plugin」放行安装。
      if (parsed !== undefined && (!parsed || typeof parsed !== "object" || Array.isArray(parsed)))
        return { ok: false, reason: `legacy config root is not an object: ${file} — the engine would reject it; refusing plugin install` }
      const v = parsed && typeof parsed === "object" && !Array.isArray(parsed) && "plugin" in parsed ? parsed.plugin : undefined
      if (v === undefined) continue
      if (!Array.isArray(v)) return { ok: false, reason: `legacy config plugin key is not an array: ${file} — refusing plugin install` }
      if (!v.every(legalPluginEntry))
        return { ok: false, reason: `legacy config plugin[] contains invalid entries: ${file} — the engine would reject the merged config; refusing (fix the legacy config first)` }
      sources.push({ value: v, configDir: path.dirname(file) })
    } catch (error) {
      return { ok: false, reason: `legacy config unreadable: ${file}: ${error instanceof Error ? error.message : String(error)}` }
    }
  }
  return { ok: true, sources }
}

/** #378(Codex 裁决 Q5):npm plugin fresh 的跨配置源同 base 严格检查 —— 引擎合并主配置与
 *  legacy XDG 两份 plugin 数组,任一侧同 base 在场都不是 fresh(persistPlugin 的跨源幂等语义,
 *  此处 strict 化:任一侧不可读/语法损坏/**成员形状非法**(r6)即拒,不能当不存在)。tuple 形态
 *  的头元素同样计入。计划前与锁内 precondition 都必须调用。 */
export function findPluginBaseConflictStrict(
  pkg: string,
): { ok: true; existing: { spec: string; source: "main" | "legacy" } | undefined } | { ok: false; reason: string } {
  if (!SAFE_PACKAGE.test(pkg)) return { ok: false, reason: "invalid package name" }
  const base = pkgBase(pkg)
  const findIn = (list: unknown[], source: "main" | "legacy"): { spec: string; source: "main" | "legacy" } | undefined => {
    for (const p of list) {
      if (typeof p === "string" && pkgBase(p) === base) return { spec: p, source }
      if (Array.isArray(p) && typeof p[0] === "string" && pkgBase(p[0]) === base) return { spec: p[0], source }
    }
    return undefined
  }
  const main = readPluginArrayStrict()
  if (!main.ok) return main
  const hitMain = findIn(main.value, "main")
  if (hitMain) return { ok: true, existing: hitMain }
  const legacy = readLegacyPluginArrayStrict()
  if (!legacy.ok) return legacy
  for (const src of legacy.sources) {
    const hit = findIn(src.value, "legacy")
    if (hit) return { ok: true, existing: hit }
  }
  return { ok: true, existing: undefined }
}

/**
 * Remove a plugin package from config `plugin[]` (codepuppy-owned file + legacy XDG file, pre-migration)
 * and drop its receipt. Idempotent — absent package is a no-op success.
 */
export function removePlugin(pkg: string): ConfigResult {
  return withConfigWriteLock(() => removePluginUnlocked(pkg))
}
function removePluginUnlocked(pkg: string): ConfigResult {
  if (!SAFE_PACKAGE.test(pkg)) return { ok: false, reason: "invalid package name" }
  const base = pkgBase(pkg)
  const dropFrom = (file: string): ConfigResult => {
    let text = "{}"
    try {
      if (!fs.existsSync(file)) return { ok: true }
      text = fs.readFileSync(file, "utf8")
    } catch {
      return { ok: false, reason: "failed to read config" }
    }
    const parsed = parse(text) as { plugin?: unknown } | undefined
    const current: unknown[] = Array.isArray(parsed?.plugin) ? (parsed!.plugin as unknown[]) : []
    const next = current.filter((p) => {
      if (typeof p === "string") return pkgBase(p) !== base
      if (Array.isArray(p) && typeof p[0] === "string") return pkgBase(p[0]) !== base
      return true
    })
    if (next.length === current.length) return { ok: true } // not present here
    return writeKeyUnlocked(file, ["plugin"], next)
  }
  const primary = dropFrom(mcpPluginTargetPath())
  if (!primary.ok) return primary
  for (const legacy of legacyConfigPaths(mcpPluginTargetPath())) {
    const r = dropFrom(legacy)
    if (!r.ok) return r
  }
  // REQ-128 `#706`:账本副作用已从配置写器里删掉(v1 物理写器会抹掉 V3 的 packageGraphs/claims,
  // 且发生在实物变更之后、返回值被忽略)。去账只归外层单点提交。
  return { ok: true }
}

// ── REQ-023 T2 的 vendored 绝对路径**写入**通道随 ADR-040 退场;卸载侧(removePluginPath)保留 ──
// 引擎 plugin[] 原生接受绝对路径(config/plugin.ts:42-60)。写入不再合法,移除仍是清理方向。

export function removePluginPath(name: string, absJsPath: string): ConfigResult {
  return withConfigWriteLock(() => removePluginPathUnlocked(name, absJsPath))
}
/** #378 r8(Major):条目按**引擎解析语义**与目标 jsPath 等值(string / [spec, options] 元组头 /
 *  file:// / 相对按 config 目录)—— 词法 `p !== absJsPath` 会漏等价形态,卸载「成功」后留下
 *  指向已删 plugin.js 的条目。 */
function pluginEntryMatchesPath(entry: unknown, targetResolved: string, configDir: string): boolean | "unprovable" {
  const spec = typeof entry === "string" ? entry : Array.isArray(entry) && typeof entry[0] === "string" ? entry[0] : null
  if (spec === null || spec.length === 0) return false
  let p = spec
  if (p.startsWith("file://")) {
    try {
      p = fileURLToPath(p)
    } catch {
      return false
    }
  } else if (!p.startsWith(".") && !path.isAbsolute(p)) {
    return false
  }
  // r14 Major:symlink 别名条目同样匹配(文件系统身份双形态)—— 否则卸载「成功」后目录被删
  // 而别名条目残留成悬空引用。r15 Major:词法不中且任一侧身份不可判(非缺席类 fs 错)=
  // "unprovable" —— 调用侧必须整体拒卸载(净除不可证明),不得静默按词法判「不匹配」放行。
  const entryIdent = pathIdentity(path.resolve(configDir, p))
  const targetIdent = pathIdentity(targetResolved)
  if (entryIdent.forms.some((f) => targetIdent.forms.includes(f))) return true
  if (!entryIdent.certain || !targetIdent.certain) return "unprovable"
  return false
}

function removePluginPathUnlocked(name: string, absJsPath: string): ConfigResult {
  if (!path.isAbsolute(absJsPath)) return { ok: false, reason: "invalid plugin path" }
  const targetResolved = path.resolve(absJsPath)
  const isRec = (v: unknown): v is Record<string, unknown> => !!v && typeof v === "object" && !Array.isArray(v)
  // r9 Major:主 + 全部 legacy 源同扫(escape-hatch 切换后原主属 legacy 集合,残留等价条目会在
  // 载荷删除后悬空);**strict 解析**(语法损坏的容错部分对象会让卸载谎报成功 —— 修好语法后
  // 条目复活指向已删 plugin.js)。任一源不可净除 = 卸载失败,载荷/账本不动。
  for (const file of [mcpPluginTargetPath(), ...legacyConfigPaths(mcpPluginTargetPath())]) {
    try {
      if (!fs.existsSync(file)) continue
      const errors: ParseError[] = []
      const parsed: unknown = parse(fs.readFileSync(file, "utf8"), errors)
      if (errors.length > 0) return { ok: false, reason: `config unparseable (fail closed): ${file}: ${errors.length} parse error(s)` }
      // r10 Major:语法合法但形状非法(非对象根 / plugin 非数组)不得折叠成「无条目」——
      // 那会让卸载在未证明净除的情况下删载荷/账本,修好形状后条目复活指向已删 plugin.js。
      if (parsed !== undefined && !isRec(parsed)) return { ok: false, reason: `config root is not an object (fail closed): ${file}` }
      const pluginVal = isRec(parsed) ? parsed.plugin : undefined
      if (pluginVal !== undefined && !Array.isArray(pluginVal)) return { ok: false, reason: `config plugin key is not an array (fail closed): ${file}` }
      const current = Array.isArray(pluginVal) ? pluginVal : []
      const configDir = path.dirname(file)
      // r15 Major:任一条目身份不可判 = 净除不可证明 —— 整体拒卸载(载荷/账本不动),不得在
      // 可能残留悬空别名条目的情况下继续删载荷。
      let unprovable = false
      const next = current.filter((p) => {
        const m = pluginEntryMatchesPath(p, targetResolved, configDir)
        if (m === "unprovable") unprovable = true
        return m !== true
      })
      if (unprovable) return { ok: false, reason: `a plugin[] entry's filesystem identity is unresolvable (non-absence fs error, fail closed): ${file}` }
      if (next.length !== current.length) {
        const written = writeKeyUnlocked(file, ["plugin"], next)
        if (!written.ok) return written
      }
    } catch (error) {
      return { ok: false, reason: `config unreadable (fail closed): ${file}: ${error instanceof Error ? error.message : String(error)}` }
    }
  }
  // REQ-128 `#706`:账本副作用已从配置写器里删掉(v1 物理写器会抹掉 V3 的 packageGraphs/claims,
  // 且发生在实物变更之后、返回值被忽略)。去账只归外层单点提交。
  return { ok: true }
}

// ── B11/B23:全局配置健康探测 ─────────────────────────────────────────────────────────────────
// 上游行为(不可改,ADR-005):opencode 对全局 opencode.jsonc 的 jsonc 语法错误或**任何未识别
// 顶层 key** 都会让 loadGlobal 失败 → 整份配置被静默清零为 {}(config.ts:281-289,parse.ts
// unrecognized_keys)。这里在 main 侧用同一份文件做前置探测,给 renderer 一个显式告警入口。
//
// 顶键集提取自引擎真 schema `packages/core/src/v1/config/config.ts` Info Struct(2026-07-04);
// 上游新增顶键会造成误报(banner 多报,不吞真错)→ upstream sync 后如误报,重新提取此表即可;
// 逃生:CODEPUPPY_CONFIG_HEALTH_DISABLE=1。
const V1_TOP_KEYS = new Set([
  "$schema", "shell", "logLevel", "server", "command", "skills", "references", "reference",
  "watcher", "snapshot", "plugin", "share", "autoshare", "autoupdate", "disabled_providers",
  "enabled_providers", "model", "small_model", "default_agent", "username", "mode", "agent",
  "provider", "mcp", "formatter", "lsp", "instructions", "layout", "permission", "tools",
  "attachment", "enterprise", "tool_output", "compaction", "experimental",
])

export type ConfigHealth = { broken: boolean; reason?: string; path?: string }

export function configHealth(): ConfigHealth {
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
  const errors: ParseError[] = []
  const obj = parse(text, errors, { allowTrailingComma: true })
  if (errors.length > 0) {
    return { broken: true, reason: "配置文件存在语法错误,引擎会忽略整份配置", path: file }
  }
  if (obj && typeof obj === "object" && !Array.isArray(obj)) {
    const unknown = Object.keys(obj).filter((k) => !V1_TOP_KEYS.has(k))
    if (unknown.length > 0) {
      return {
        broken: true,
        reason: `存在无法识别的配置项(${unknown.slice(0, 3).join(", ")}${unknown.length > 3 ? "…" : ""}),引擎会忽略整份配置`,
        path: file,
      }
    }
  }
  return { broken: false, path: file }
}
