// ADR-053 数据根迁移识别旧名所需的常量与会话库改写 SQL。
//
// 0.1.x 原地改名迁移(#1569/#1571)已按 U-06 退役;这里只留数据根迁移仍要用的部分:
//   · userData 下旧名持久化项 —— user-data-migration.ts 复制旧根时认得它们,凭据表把旧根里的同名文件围起来;
//   · 会话库快照的指针改写 —— engine-data-migration.ts 在复制出的快照上执行,让旧会话接着用新名的 agent/供应商。
// electron-free。
import { spawnSync } from "node:child_process"
import type { UserDataItem } from "./user-data-layout"

/** userData 下旧名持久化项(新名在 user-data-layout.ts;仅枚举真实历史键)。 */
export const LEGACY_USER_DATA = {
  auth: "alpha-auth.json",
  pkce: "alpha-pkce.json",
  byokKeys: "alpha-byok-keys.json",
  secrets: "alpha-secrets",
  mcpSecrets: "alpha-mcp-secrets",
  behavior: "alpha-behavior.md",
  identity: "alpha-identity.md",
  engineConfig: "alpha-engine-config",
  endpoints: "alpha-endpoints.json",
  discoveredEndpoints: "alpha-discovered-endpoints.json",
  liveModels: "alpha-live-models.json",
  byokCatalog: "alpha-byok-catalog.json",
  appliedCatalog: "alpha-applied-catalog.json",
  shellEnv: "alpha-shell-env.json",
  dbBackups: "alpha-db-backups",
  surfaces: "alpha-surfaces.json",
  connections: "alpha-connections",
  envFile: "alpha.env",
} as const satisfies Partial<Record<UserDataItem, string>>

const OFFICE_SERVER_KEYS: ReadonlyArray<readonly [string, string]> = [
  ["alpha-word", "codepuppy-word"],
  ["alpha-excel", "codepuppy-excel"],
  ["alpha-powerpoint", "codepuppy-powerpoint"],
  ["alpha-pdf", "codepuppy-pdf"],
]
const AGENT_NAMES: ReadonlyArray<readonly [string, string]> = [
  ["alpha-automation", "codepuppy-automation"],
  ["alpha-readonly", "codepuppy-readonly"],
  ["alpha-automation-standard", "codepuppy-automation-standard"],
  ["alpha-ask", "codepuppy-ask"],
]
const PROVIDER_ID: readonly [string, string] = ["alpha", "codepuppy"]
const AUTHORITY_KINDS: ReadonlyArray<readonly [string, string]> = [
  ["alpha-cloud", "codepuppy-cloud"],
  ["alpha-bundled", "codepuppy-bundled"],
]
/** 云端 MCP:旧服务器键 `cloud` → `codepuppy`;远端名去掉 `cloud_` 前缀。#1897 起只为把历史记录读对。 */
const CLOUD_SERVER_KEY: readonly [string, string] = ["cloud", "codepuppy"]
const CLOUD_REMOTE_NAMES: ReadonlyArray<readonly [string, string]> = [
  "dispatch", "status", "await", "artifacts", "cancel", "web_search", "web_fetch", "vision", "decide", "account_status",
  "schedule_create", "schedule_list", "schedule_delete",
].map((name) => [`cloud_${name}`, name] as const)
const PLUGIN_TOOL_NAMES: ReadonlyArray<readonly [string, string]> = [
  ["alpha_cloud_access", "codepuppy_access"],
  ["alpha_reload", "codepuppy_reload"],
  ["alpha_register", "codepuppy_register"],
  ["alpha_echo", "codepuppy_echo"],
  ["alpha_ping", "codepuppy_ping"],
]
/** `hub_*` 只在快照证明是随包工具时才改(第三方插件可能同名)。 */
const BUNDLED_PLUGIN_TOOL_NAMES: ReadonlyArray<readonly [string, string]> = [
  ["hub_search", "codepuppy_hub_search"],
  ["hub_install", "codepuppy_hub_install"],
  ["hub_status", "codepuppy_hub_status"],
]
/** 云端识图写进会话 part 的标记键(ext `VISION_MARKER`)。 */
const VISION_MARKER_KEY: readonly [string, string] = ["alpha_vision", "codepuppy_vision"]

const quote = (value: string) => `'${value.replaceAll("'", "''")}'`
const inList = (pairs: ReadonlyArray<readonly [string, string]>) => `(${pairs.map(([from]) => quote(from)).join(", ")})`
const caseOf = (expr: string, pairs: ReadonlyArray<readonly [string, string]>) =>
  `CASE ${expr} ${pairs.map(([from, to]) => `WHEN ${quote(from)} THEN ${quote(to)}`).join(" ")} ELSE ${expr} END`
const id = (field: string) => `json_extract(data, '$.display.identity.${field}')`
const POINTERS = `id IN (SELECT id FROM temp.naming_latest_user UNION SELECT id FROM temp.naming_latest_plain_user)`

/**
 * 一个事务内的全部改写:`session.model` 供应商与 `session.agent`、每个会话最近一条(及最近一条普通)用户消息的
 * `model.providerID` / `agent`、全部 part 的显示快照身份与 `authority.kind`、识图标记键名。其余历史不碰。
 */
export function buildSessionRewriteSql(): string {
  const [oldProvider, newProvider] = PROVIDER_ID
  const [oldServer, newServer] = CLOUD_SERVER_KEY
  const [oldMarker, newMarker] = VISION_MARKER_KEY
  const latest = (plainOnly: boolean) =>
    `SELECT id FROM (SELECT m.id, ROW_NUMBER() OVER (PARTITION BY m.session_id ORDER BY json_extract(m.data, '$.time.created') DESC, m.id DESC) AS rn FROM message m WHERE json_extract(m.data, '$.role') = 'user'${
      plainOnly ? ` AND NOT EXISTS (SELECT 1 FROM part p WHERE p.message_id = m.id AND json_extract(p.data, '$.type') = 'compaction')` : ""
    }) WHERE rn = 1`
  const marker = (base: string) =>
    `UPDATE part SET data = json_set(json_remove(data, '${base}.${oldMarker}'), '${base}.${newMarker}', json(data -> '${base}.${oldMarker}')) WHERE json_type(data, '${base}.${oldMarker}') IS NOT NULL;`
  return [
    "BEGIN IMMEDIATE;",
    `UPDATE session SET model = json_set(model, '$.providerID', ${quote(newProvider)}) WHERE json_valid(model) AND json_extract(model, '$.providerID') = ${quote(oldProvider)};`,
    `UPDATE session SET agent = ${caseOf("agent", AGENT_NAMES)} WHERE agent IN ${inList(AGENT_NAMES)};`,
    "DROP TABLE IF EXISTS temp.naming_latest_user;",
    "DROP TABLE IF EXISTS temp.naming_latest_plain_user;",
    `CREATE TEMP TABLE naming_latest_user AS ${latest(false)};`,
    `CREATE TEMP TABLE naming_latest_plain_user AS ${latest(true)};`,
    `UPDATE message SET data = json_set(data, '$.model.providerID', ${quote(newProvider)}) WHERE ${POINTERS} AND json_extract(data, '$.model.providerID') = ${quote(oldProvider)};`,
    `UPDATE message SET data = json_set(data, '$.agent', ${caseOf("json_extract(data, '$.agent')", AGENT_NAMES)}) WHERE ${POINTERS} AND json_extract(data, '$.agent') IN ${inList(AGENT_NAMES)};`,
    // 显示快照:先改身份(hub_* 要看旧的 authority.kind 才知道是不是随包工具),最后改 authority.kind
    `UPDATE part SET data = json_set(data, '$.display.identity.origin', ${quote(newServer)}, '$.display.identity.name', ${caseOf(id("name"), CLOUD_REMOTE_NAMES)}) WHERE ${id("source")} = 'mcp' AND ${id("origin")} = ${quote(oldServer)} AND ${id("name")} IN ${inList(CLOUD_REMOTE_NAMES)};`,
    `UPDATE part SET data = json_set(data, '$.display.identity.origin', ${caseOf(id("origin"), OFFICE_SERVER_KEYS)}) WHERE ${id("source")} = 'mcp' AND ${id("origin")} IN ${inList(OFFICE_SERVER_KEYS)};`,
    `UPDATE part SET data = json_set(data, '$.display.identity.name', ${caseOf(id("name"), PLUGIN_TOOL_NAMES)}) WHERE ${id("source")} = 'plugin' AND ${id("name")} IN ${inList(PLUGIN_TOOL_NAMES)};`,
    `UPDATE part SET data = json_set(data, '$.display.identity.name', ${caseOf(id("name"), BUNDLED_PLUGIN_TOOL_NAMES)}) WHERE ${id("source")} = 'plugin' AND ${id("name")} IN ${inList(BUNDLED_PLUGIN_TOOL_NAMES)} AND json_extract(data, '$.display.authority.kind') = ${quote(AUTHORITY_KINDS[1]![0])};`,
    `UPDATE part SET data = json_set(data, '$.display.authority.kind', ${caseOf("json_extract(data, '$.display.authority.kind')", AUTHORITY_KINDS)}) WHERE json_extract(data, '$.display.authority.kind') IN ${inList(AUTHORITY_KINDS)};`,
    marker("$.metadata"),
    marker("$.state.metadata"),
    "COMMIT;",
  ].join("\n")
}

/** 提交后回查:受影响范围内旧值的总数;非 0 ⇒ 改写不完整。须与改写同一连接(用到两张临时表)。 */
export function buildSessionRewriteCheckSql(): string {
  const [oldProvider] = PROVIDER_ID
  const [oldServer] = CLOUD_SERVER_KEY
  const [oldMarker] = VISION_MARKER_KEY
  return `SELECT
  (SELECT count(*) FROM session WHERE json_valid(model) AND json_extract(model, '$.providerID') = ${quote(oldProvider)})
+ (SELECT count(*) FROM session WHERE agent IN ${inList(AGENT_NAMES)})
+ (SELECT count(*) FROM message WHERE ${POINTERS} AND (json_extract(data, '$.model.providerID') = ${quote(oldProvider)} OR json_extract(data, '$.agent') IN ${inList(AGENT_NAMES)}))
+ (SELECT count(*) FROM part WHERE json_extract(data, '$.display.authority.kind') IN ${inList(AUTHORITY_KINDS)})
+ (SELECT count(*) FROM part WHERE ${id("source")} = 'mcp' AND (${id("origin")} IN ${inList(OFFICE_SERVER_KEYS)} OR (${id("origin")} = ${quote(oldServer)} AND ${id("name")} IN ${inList(CLOUD_REMOTE_NAMES)})))
+ (SELECT count(*) FROM part WHERE ${id("source")} = 'plugin' AND ${id("name")} IN ${inList(PLUGIN_TOOL_NAMES)})
+ (SELECT count(*) FROM part WHERE json_type(data, '$.metadata.${oldMarker}') IS NOT NULL OR json_type(data, '$.state.metadata.${oldMarker}') IS NOT NULL);`
}

/** 一次 sqlite3 调用:参数数组(无 shell),可选 stdin。 */
type SqliteRun = (args: string[], stdin?: string) => { code: number; stdout: string; stderr: string }

/** 真 sqlite3:固定绝对路径(db-safety 同款),SQL 走 stdin,一次调用一个连接。 */
export function sqliteRunner(binary: string): SqliteRun {
  return (args, stdin) => {
    const proc = spawnSync(binary, args, { input: stdin ?? "", encoding: "utf8" })
    return { code: proc.status ?? -1, stdout: proc.stdout ?? "", stderr: proc.stderr ?? String(proc.error ?? "") }
  }
}
