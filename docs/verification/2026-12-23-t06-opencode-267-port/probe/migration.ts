// T06 step 4, second half: 2.6.7 opens a database the real 2.2.5 engine wrote (generate-225.ts).
//   T06_ROOT=<the root of the generator> T06_NODE24=<node 24> bun docs/verification/2026-12-23-t06-opencode-267-port/probe/migration.ts <out.json> <snapshot folder>
// Every scenario starts from a fresh copy of the snapshot, and only the 2.6.7 engine ever opens a copy.
//   whole       — the upgrade in one go, then the conversations go on
//   killed      — the process is killed (SIGKILL) inside each of the 20 new migrations, one after the other on one file
//   refused     — a migration fails; the engine does not start, the file is as before that migration, the next start finishes
import { Database } from "bun:sqlite"
import { spawnSync, type ChildProcess } from "node:child_process"
import { createHash } from "node:crypto"
import { cpSync, existsSync, mkdirSync, readFileSync, rmSync } from "node:fs"
import { dirname, join } from "node:path"
import { textOf } from "../../../../packages/ui-mac/test-component/codepuppy-engine"
import { migrations } from "../../../../packages/core/src/database/migration.gen"
import { close, finish, iso, model, sandbox, sleep, type Check, type Sandbox } from "./harness"

const from = process.argv[3]!
type Message = { id: string; type: string; text?: string; content?: Array<Record<string, any>>; files?: unknown[] }
const snapshot = JSON.parse(readFileSync(join(from, "snapshot.json"), "utf8")) as { version: string; root: string; database: string; tools: string; media: string; parent: string; open: number; conversations: Record<string, Message[]> }
const source = join(from, "dataHome", snapshot.database)
const sha = (file: string) => createHash("sha256").update(readFileSync(file)).digest("hex")
const sourceBefore = sha(source)
const ids = migrations.map((migration) => migration.id)

const read = <T>(file: string, use: (db: Database) => T) => { const db = new Database(file); try { db.exec("PRAGMA query_only=1"); return use(db) } finally { db.close() } }
const journal = (file: string) => read(file, (db) => (db.query("SELECT id FROM migration ORDER BY id").all() as Array<{ id: string }>).map((row) => row.id))
const sound = (file: string) => read(file, (db) => ({ integrity: (db.query("PRAGMA integrity_check").get() as { integrity_check: string }).integrity_check, foreign: db.query("PRAGMA foreign_key_check").all().length }))
/** Every table with its columns and every index: what a file looks like, whatever order it was built in. */
const shape = (file: string) => read(file, (db) => Object.fromEntries((db.query("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name").all() as Array<{ name: string }>).map(({ name }) => [name, {
  columns: (db.query(`SELECT name, type, "notnull" AS required, dflt_value AS fallback, pk FROM pragma_table_info('${name}') ORDER BY name`).all() as unknown[]),
  indexes: (db.query(`SELECT name FROM pragma_index_list('${name}') WHERE origin='c' ORDER BY name`).all() as Array<{ name: string }>).map((row) => row.name),
}])))
/** What the user reads in a conversation: every message with its text, its files and what each tool call came to. */
const seen = (messages: Message[]) => messages.map((message) => ({ id: message.id, type: message.type, text: message.text, files: message.files, content: message.content?.map((part) => ({ type: part.type, text: part.text, name: part.name, status: part.state?.status, output: part.state?.content })) }))

const before = journal(source)
const fresh = ids.filter((id) => !before.includes(id))

// The folder every scenario starts over in: this run's own, whatever the snapshot says. A conversation keeps the absolute path
// of its project, so a snapshot from any other root is refused before anything is touched; its path is only ever compared.
const own = join(iso, "user")
/** The generator's machine again, empty, under this run's own root. */
async function startOver() {
  if (snapshot.root !== own) throw new Error(`the snapshot was made in ${snapshot.root}, this run works in ${own}: start it with T06_ROOT=${dirname(snapshot.root)}`)
  rmSync(own, { recursive: true, force: true })
  return sandbox("node24", "user")
}
/** The process that holds the file's one write lock (the byte of SQLite's `-shm` that stands for it), or 0. */
const writer = (file: string) => Number(spawnSync("/usr/bin/python3", ["-I", "-c", `import fcntl, struct, sys
with open(sys.argv[1], "rb+") as shm:
    print(struct.unpack("qqihh", fcntl.fcntl(shm, fcntl.F_GETLK, struct.pack("qqihh", 120, 1, 0, fcntl.F_WRLCK, 0)))[2])`, `${file}-shm`], { encoding: "utf8" }).stdout.trim() || 0)
async function open(name: string) {
  const box = await startOver()
  mkdirSync(dirname(box.storage.dataHome), { recursive: true })
  rmSync(box.storage.dataHome, { recursive: true, force: true })
  cpSync(join(from, "dataHome"), box.storage.dataHome, { recursive: true })
  if (sha(box.storage.database) !== sourceBefore) throw new Error(`${name}: not a copy of the snapshot`)
  return box
}
const scenario = async (name: string, use: (box: Sandbox, check: (name: string, ok: boolean, detail?: unknown) => void) => Promise<void>) => {
  const checks: Check[] = []
  const began = performance.now()
  let failed: string | undefined
  const box = await open(name)
  try { await use(box, (title, ok, detail = null) => void checks.push({ name: title, ok, detail })) } catch (error) { failed = String((error as Error)?.stack ?? error).slice(0, 3000) }
  await box.ledger.close()
  return { runtime: name, checks, startMs: Math.round(performance.now() - began), ...(failed ? { failed } : {}) }
}
/** The conversations are what 2.2.5 showed, nothing ran by itself, and they go on: a reply, a tool call, a second start. */
async function goesOn(box: Sandbox, check: (name: string, ok: boolean, detail?: unknown) => void) {
  const requests = model.requests.length
  const engine = await box.boot()
  await box.active(engine, box.trusted)
  const version = (await engine.call("GET", "/api/info")).json?.version
  const different: string[] = []
  for (const [id, messages] of Object.entries(snapshot.conversations))
    if (JSON.stringify(seen((await box.messages(engine, id)) as Message[])) !== JSON.stringify(seen(messages))) different.push(id)
  check("2.6.7 shows every conversation exactly as 2.2.5 does when it opens the same file again", version === "2.6.7" && different.length === 0, { version, conversations: Object.keys(snapshot.conversations).length, messages: Object.values(snapshot.conversations).flat().length, different })
  await sleep(1000)
  check("nothing runs by itself after the upgrade, the open approval's write included", model.requests.length === requests && !existsSync(join(box.trusted, "open.txt")), { modelRequests: model.requests.length - requests })
  await engine.call("POST", `/api/session/${snapshot.tools}/prompt`, { text: "go on after the upgrade" })
  await engine.call("POST", `/api/experimental/session/${snapshot.tools}/wait`)
  const history = model.requests.at(-1)!.messages.map((message) => textOf(message.content)).join("\n")
  check("a 2.2.5 conversation goes on: the model gets its earlier turns", history.includes("allowed.txt") && history.includes("from-225") && history.includes("go on after the upgrade"), { sent: model.requests.at(-1)!.messages.length })
  const write = await box.turn(engine, snapshot.tools, "write", { path: join(box.trusted, "after.txt"), content: "2.6.7\n" }, "once")
  check("a tool call in it still asks and then writes", write.asked.length > 0 && existsSync(join(box.trusted, "after.txt")), write.asked.map((item) => item.action))
  await engine.call("POST", `/api/session/${snapshot.media}/prompt`, { text: "and the picture" })
  await engine.call("POST", `/api/experimental/session/${snapshot.media}/wait`)
  const picture = await box.messages(engine, snapshot.media)
  check("the conversation with an image and a compaction goes on", (picture.at(-1) as Message | undefined) !== undefined && picture.length > snapshot.conversations[snapshot.media]!.length && JSON.stringify(picture[0]).includes("dot.png"), { messages: picture.length })
  const children = ((await engine.call("GET", `/api/session?parentID=${snapshot.parent}`)).json?.data ?? []) as unknown[]
  check("the subagent's conversation still belongs to its parent", children.length === 1, children.length)
  const after = (await box.messages(engine, snapshot.tools)).length
  const closed = await box.stop(engine)
  check("it closes cleanly", closed.exitCode === 0 && closed.orphans.length === 0, closed)
  const again = await box.boot()
  await box.active(again, box.trusted)
  check("the next start changes nothing", (await box.messages(again, snapshot.tools)).length === after && journal(box.storage.database).length === ids.length)
  await box.stop(again)
}

const results = []
try {
  // The shape of a file 2.6.7 creates itself: the upgraded one has to end the same.
  const empty = await startOver()
  const created = await empty.boot()
  await empty.active(created, empty.trusted)
  await empty.stop(created)
  const native = shape(empty.storage.database)
  await empty.ledger.close()
  const same = (box: Sandbox) => { const now = shape(box.storage.database); return [...new Set([...Object.keys(native), ...Object.keys(now)])].filter((table) => JSON.stringify(now[table]) !== JSON.stringify(native[table])) }

  results.push(await scenario("whole", async (box, check) => {
    check("the snapshot is a 2.2.5 database", snapshot.version === "2.2.5" && before.length === 59 && fresh.length === 20, { recorded: before.length, new: fresh.length })
    await goesOn(box, check)
    const now = journal(box.storage.database)
    check("59 migrations became 79, all of 2.6.7's", now.length === 79 && ids.every((id) => now.includes(id)), now.length)
    check("the upgraded file is sound", sound(box.storage.database).integrity === "ok" && sound(box.storage.database).foreign === 0, sound(box.storage.database))
    check("it has the tables, columns and indexes of a file 2.6.7 creates", same(box).length === 0, same(box))
  }))

  results.push(await scenario("killed", async (box, check) => {
    const file = box.storage.database
    const cut: Array<{ id: string; inside: boolean; heldMs: number; recorded: number; signal: string | null; integrity: string }> = []
    for (const id of fresh) {
      // The journal row is written last inside the migration's transaction; this makes that write take minutes, so the kill
      // lands after the migration did its work and before it commits.
      const db = new Database(file)
      db.exec(`CREATE TRIGGER t06_hold BEFORE INSERT ON migration WHEN NEW.id = '${id}' BEGIN SELECT count(*) FROM migration a, migration b, migration c, migration d, migration e WHERE a.time_completed + b.time_completed + c.time_completed + d.time_completed + e.time_completed = 1; END`)
      db.close()
      const held = fresh.indexOf(id) + before.length
      let proc!: ChildProcess
      const start = box.boot({}, (spawned) => (proc = spawned)).then(() => "listened", (error) => String(error).split("\n")[0]!)
      // Inside this migration: everything before it is recorded, it is not, and this process has the write lock and keeps it.
      // Migrations run one after the other and only this one's last write takes longer than an instant.
      const holds = () => writer(file) === proc.pid && journal(file).length === held
      let since = 0
      for (const until = Date.now() + 25_000; Date.now() < until && !(since && Date.now() - since > 500); await sleep(25)) since = holds() ? since || Date.now() : 0
      // Stopped, it can neither commit nor go on: what is read now is what the kill finds.
      proc.kill("SIGSTOP")
      const inside = since > 0 && holds() && !journal(file).includes(id)
      const heldMs = since ? Date.now() - since : 0
      proc.kill("SIGKILL")
      const outcome = await start
      if (outcome === "listened") throw new Error(`${id} was not held`)
      const now = journal(file)
      cut.push({ id, inside, heldMs, recorded: now.length, signal: proc.signalCode, integrity: sound(file).integrity })
      if (now.length !== held || now.includes(id)) throw new Error(`${id}: ${now.length} recorded, ${held} expected`)
      const clean = new Database(file)
      clean.exec("DROP TRIGGER t06_hold")
      clean.close()
      // The next round lets this one through and holds the next.
    }
    check("killed inside each of the 20 new migrations: none is half done, the file is sound, the next start takes up there", cut.length === 20 && cut.every((item, index) => item.inside && item.recorded === before.length + index && item.signal === "SIGKILL" && item.integrity === "ok"), cut)
    await goesOn(box, check)
    check("the file ends as in one go", journal(file).length === 79 && same(box).length === 0 && sound(file).foreign === 0, same(box))
  }))

  results.push(await scenario("refused", async (box, check) => {
    const file = box.storage.database
    const id = "20261202041631_blob_hash"
    const db = new Database(file)
    db.exec(`CREATE TRIGGER t06_refuse BEFORE INSERT ON migration WHEN NEW.id = '${id}' BEGIN SELECT RAISE(ABORT, 't06 refused'); END`)
    db.close()
    const outcome = await box.boot().then(() => "listened", (error) => String(error))
    const now = journal(file)
    // The error names the failed statement, not the migration: which one it was is read from the journal below.
    check("a failing migration stops the start", outcome !== "listened" && outcome.includes('Failed query: INSERT INTO "migration"'), { namesTheMigration: outcome.includes(id), error: outcome.slice(0, 600) })
    check("what came before it is kept, it and what follows are not", !now.includes(id) && now.length === before.length + fresh.indexOf(id) && sound(file).integrity === "ok", { recorded: now.length })
    const fixed = new Database(file)
    fixed.exec("DROP TRIGGER t06_refuse")
    fixed.close()
    await goesOn(box, check)
    check("the file ends as in one go", journal(file).length === 79 && same(box).length === 0, same(box))
  }))
  results.push({ runtime: "snapshot", startMs: 0, checks: [{ name: "the 2.2.5 file itself was never opened by 2.6.7", ok: sha(source) === sourceBefore, detail: sourceBefore }] })
} finally { await close() }
finish(results, { from: snapshot.version, to: "2.6.7", migrations: { before: before.length, after: ids.length } })
