// legacy-data-names.ts 的会话库快照改写(ADR-053 engine-data-migration 在复制出的快照上执行同一份 SQL)。
import { Database } from "bun:sqlite"
import { expect, test } from "bun:test"
import { buildSessionRewriteCheckSql, buildSessionRewriteSql } from "../../../ext/host/main/legacy-data-names"

const AUTH = { bindingId: "bind-1", evidenceDigest: `sha256:${"a1".repeat(32)}` }
const display = (source: string, origin: string, name: string, kind: string) => ({
  identity: { source, origin, name },
  technicalId: name,
  authority: kind === "not-asserted" ? { kind } : { kind, ...AUTH },
})
const VISION = { images: [{ id: "img_1", text: "a cat" }] }

function seed() {
  const db = new Database(":memory:")
  db.exec(`CREATE TABLE session(id TEXT PRIMARY KEY, agent TEXT, model TEXT);
CREATE TABLE message(id TEXT PRIMARY KEY, session_id TEXT NOT NULL, data TEXT NOT NULL);
CREATE TABLE part(id TEXT PRIMARY KEY, message_id TEXT NOT NULL, session_id TEXT NOT NULL, data TEXT NOT NULL);`)
  const add = (table: string, values: unknown[]) => db.prepare(`INSERT INTO ${table} VALUES (${values.map(() => "?").join(", ")})`).run(...(values as string[]))
  add("session", ["ses_1", "alpha-readonly", JSON.stringify({ id: "flash", providerID: "alpha" })])
  add("session", ["ses_2", "build", JSON.stringify({ id: "sonnet", providerID: "anthropic" })])
  add("message", ["msg_a", "ses_1", JSON.stringify({ role: "user", time: { created: 1 }, agent: "alpha-readonly", model: { providerID: "alpha" } })])
  // 并列时间戳:msg_c 按 id 降序是最近一条,但带压缩部件 ⇒ msg_b 是最近一条普通用户消息
  add("message", ["msg_b", "ses_1", JSON.stringify({ role: "user", time: { created: 5 }, agent: "alpha-ask", model: { providerID: "alpha" } })])
  add("message", ["msg_c", "ses_1", JSON.stringify({ role: "user", time: { created: 5 }, agent: "alpha-readonly", model: { providerID: "alpha" } })])
  add("part", ["prt_c1", "msg_c", "ses_1", JSON.stringify({ type: "compaction" })])
  add("part", ["prt_1", "msg_c", "ses_1", JSON.stringify({ type: "tool", display: display("mcp", "cloud", "cloud_dispatch", "alpha-cloud") })])
  add("part", ["prt_2", "msg_c", "ses_1", JSON.stringify({ type: "tool", display: display("mcp", "alpha-word", "read_docx", "alpha-bundled") })])
  add("part", ["prt_3", "msg_c", "ses_1", JSON.stringify({ type: "tool", display: display("plugin", "@codepuppy/ext", "hub_search", "alpha-bundled") })])
  add("part", ["prt_4", "msg_c", "ses_1", JSON.stringify({ type: "tool", display: display("plugin", "someone-else", "hub_search", "not-asserted") })])
  add("part", ["prt_5", "msg_c", "ses_1", JSON.stringify({ type: "text", metadata: { alpha_vision: VISION } })])
  return db
}

const json = (db: Database, table: string, id: string) =>
  JSON.parse((db.prepare(`SELECT data FROM ${table} WHERE id = ?`).get(id) as { data: string }).data)

test("rewrites session pointers and display snapshots to the new names; older history stays", () => {
  const db = seed()
  db.exec(buildSessionRewriteSql())
  expect(Object.values(db.prepare(buildSessionRewriteCheckSql()).get() as object)[0]).toBe(0)

  const session = db.prepare("SELECT agent, model FROM session WHERE id = 'ses_1'").get() as { agent: string; model: string }
  expect(session.agent).toBe("codepuppy-readonly")
  expect(JSON.parse(session.model).providerID).toBe("codepuppy")
  expect(db.prepare("SELECT agent FROM session WHERE id = 'ses_2'").get()).toEqual({ agent: "build" })

  expect(json(db, "message", "msg_c")).toMatchObject({ agent: "codepuppy-readonly", model: { providerID: "codepuppy" } })
  expect(json(db, "message", "msg_b")).toMatchObject({ agent: "codepuppy-ask", model: { providerID: "codepuppy" } })
  expect(json(db, "message", "msg_a")).toMatchObject({ agent: "alpha-readonly", model: { providerID: "alpha" } })

  expect(json(db, "part", "prt_1").display).toMatchObject({ identity: { origin: "codepuppy", name: "dispatch" }, authority: { kind: "codepuppy-cloud" } })
  expect(json(db, "part", "prt_2").display).toMatchObject({ identity: { origin: "codepuppy-word" }, authority: { kind: "codepuppy-bundled" } })
  expect(json(db, "part", "prt_3").display.identity.name).toBe("codepuppy_hub_search")
  expect(json(db, "part", "prt_4").display.identity.name).toBe("hub_search")
  expect(json(db, "part", "prt_5").metadata).toEqual({ codepuppy_vision: VISION })
})

test("the check query counts what an incomplete rewrite leaves behind", () => {
  const db = seed()
  db.exec("CREATE TEMP TABLE naming_latest_user AS SELECT id FROM message WHERE 0; CREATE TEMP TABLE naming_latest_plain_user AS SELECT id FROM message WHERE 0;")
  expect(Object.values(db.prepare(buildSessionRewriteCheckSql()).get() as object)[0]).toBeGreaterThan(0)
})
