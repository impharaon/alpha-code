// T06 step 4, first half: a conversation database written by the real 2.2.5 engine Code Puppy shipped before this upgrade.
// Runs inside an export of alpha before the upgrade (`git archive 51a1d49303`), never in this tree: copy this folder to the
// same place there, build its engine and extension, then
//   T06_ROOT=<fixed root> T06_NODE24=<node 24> bun docs/verification/2026-12-23-t06-opencode-267-port/probe/generate-225.ts <snapshot folder>
// The snapshot is the engine's data folder after a clean close, plus what 2.2.5 itself shows of each conversation when it opens
// that same folder again (closing with an approval open changes that call, so what it showed before the close is not the measure).
import { cpSync, existsSync, mkdirSync, writeFileSync } from "node:fs"
import { join } from "node:path"
import { close, model, sandbox, sleep } from "./harness"

const out = process.argv[2]!
const PNG = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=="
try {
  const box = await sandbox("node24", "user")
  const engine = await box.boot()
  const version = (await engine.call("GET", "/api/info")).json?.version
  if (version !== "2.2.5") throw new Error(`this must be the 2.2.5 engine, not ${version}`)
  await box.active(engine, box.trusted)
  await sleep(1500)
  const session = async (agent: string) => (await engine.call("POST", "/api/session", { location: { directory: box.trusted }, model: { id: "m", providerID: "codepuppy" }, agent })).json.data.id as string
  const say = async (id: string, body: Record<string, unknown>) => {
    const sent = await engine.call("POST", `/api/session/${id}/prompt`, body)
    if (sent.status !== 200) throw new Error(JSON.stringify(sent))
    await engine.call("POST", `/api/experimental/session/${id}/wait`)
  }
  // Tools, an approval given and one refused, a connector called through Code Mode, an approval still open at the close.
  const tools = await session("codepuppy-ask")
  await box.turn(engine, tools, "write", { path: join(box.trusted, "allowed.txt"), content: "written by 2.2.5\n" }, "once")
  await box.turn(engine, tools, "write", { path: join(box.trusted, "rejected.txt"), content: "no\n" }, "reject")
  await box.turn(engine, tools, "shell", { command: "echo from-225" }, "once")
  await box.turn(engine, tools, "execute", { code: "return await tools.proj.echo({})" }, "once")
  // An image in a message, then a compaction, then a turn after it.
  const media = await session("build")
  await say(media, { text: "look at this picture", files: [{ uri: `data:image/png;base64,${PNG}`, name: "dot.png" }] })
  await engine.call("POST", `/api/session/${media}/compact`, {})
  await engine.call("POST", `/api/experimental/session/${media}/wait`)
  await say(media, { text: "after the compaction" })
  // A subagent: a child conversation.
  const parent = await session("build")
  await box.turn(engine, parent, "subagent", { agent: "general", description: "look", prompt: "say ok" }, "once")
  await engine.call("POST", `/api/experimental/session/${parent}/wait`)
  await sleep(1500)
  // Enough plain conversation that the upgrade moves real rows.
  for (let i = 0; i < 12; i++) { const id = await session("build"); for (let n = 0; n < 5; n++) await say(id, { text: `conversation ${i} message ${n}` }) }
  await engine.call("POST", `/api/session/${tools}/prompt`, { text: `CP-CALL ${JSON.stringify({ name: "write", args: { path: join(box.trusted, "open.txt"), content: "x" } })}` })
  for (let i = 0; i < 100 && (await box.pending(engine, tools)).length === 0; i++) await sleep(50)
  const open = (await box.pending(engine, tools)).length
  const ids = (((await engine.call("GET", "/api/session?limit=200")).json?.data ?? []) as Array<{ id: string }>).map((item) => item.id)
  const stopped = async (running: typeof engine) => {
    const closed = await box.stop(running)
    if (closed.exitCode !== 0 || closed.orphans.length) throw new Error(JSON.stringify(closed))
  }
  await stopped(engine)
  mkdirSync(out, { recursive: true })
  cpSync(box.storage.dataHome, join(out, "dataHome"), { recursive: true })
  const again = await box.boot()
  await box.active(again, box.trusted)
  const conversations: Record<string, unknown> = {}
  for (const id of ids) conversations[id] = await box.messages(again, id)
  await stopped(again)
  await box.ledger.close()
  if (!existsSync(box.storage.database)) throw new Error("no database")
  writeFileSync(join(out, "snapshot.json"), JSON.stringify({ version, root: box.root, database: box.storage.database.slice(box.storage.dataHome.length + 1), tools, media, parent, open, modelRequests: model.requests.length, conversations }))
  console.log(`2.2.5 database: ${ids.length} conversations, ${Object.values(conversations).flat().length} messages, ${open} open approval`)
} finally { await close() }
process.exit(0)
