import { expect, test } from "bun:test"
import { Database } from "bun:sqlite"
import { join } from "node:path"
import { assertEngineSandboxed, engineSandbox } from "../../../ext/test-fixtures/engine-sandbox"
import { codepuppyEngine, scriptedModel } from "../../test-component/codepuppy-engine"

test("real engine sessions survive Electron WAL backup and independent continuation", async () => {
  const sandbox = engineSandbox()
  await assertEngineSandboxed(sandbox)
  const model = scriptedModel()
  const host = codepuppyEngine({ sandbox, name: "sovereignty-source", modelBaseURL: model.baseURL })
  const source = await host.start()
  let copied: Awaited<ReturnType<typeof host.start>> | undefined
  const observer = new Database(host.slot.databasePath)
  try {
    const plugins=(await source.send("GET","/api/plugin")).json.data as {id:string}[]
    expect(plugins.map(plugin=>plugin.id)).not.toContain("opencode.provider.opencode")
    expect(plugins.map(plugin=>plugin.id)).toContain("opencode.config.policy")
    const created = await source.send("POST", "/api/session", {})
    expect(created.status).toBeLessThan(300)
    const id = String(created.json.data.id)
    observer.exec("PRAGMA wal_checkpoint(TRUNCATE); BEGIN")
    observer.query("SELECT count(*) FROM session_message").get()
    expect((await source.send("POST", `/api/session/${id}/prompt`, { text: "sovereignty WAL tail" })).status).toBeLessThan(300)
    await source.send("POST", `/api/experimental/session/${id}/wait`)
    observer.exec("COMMIT")
    const build = await Bun.build({ entrypoints: ["./src/main/engine-data-migration.cases.ts"], target: "node", outdir: join(sandbox.root, "sqlite-probe"), external: ["electron"] })
    expect(build.success).toBe(true)
    const target = join(sandbox.root, "copied.db")
    const child = Bun.spawn(["./node_modules/.bin/electron", join(sandbox.root, "sqlite-probe/engine-data-migration.cases.js"), host.slot.databasePath, "real-engine", target], { env: { ...process.env, ELECTRON_RUN_AS_NODE: "1" }, stdout: "pipe", stderr: "pipe" })
    const [out, err, exit] = await Promise.all([new Response(child.stdout).text(), new Response(child.stderr).text(), child.exited])
    console.log(out)
    expect({ exit, err }).toEqual({ exit: 0, err: "" })
    copied = await codepuppyEngine({ sandbox, name: "sovereignty-target", databasePath: target, modelBaseURL: model.baseURL }).start()
    const history = await copied.send("GET", `/api/session/${id}/message`)
    expect(history.status).toBe(200)
    expect(JSON.stringify(history.json.data)).toContain("sovereignty WAL tail")
    await source.send("POST", `/api/session/${id}/prompt`, { text: "later source only" })
    await source.send("POST", `/api/experimental/session/${id}/wait`)
    expect(JSON.stringify((await copied.send("GET", `/api/session/${id}/message`)).json.data)).not.toContain("later source only")
    await copied.send("POST", `/api/session/${id}/prompt`, { text: "independent target continuation" })
    await copied.send("POST", `/api/experimental/session/${id}/wait`)
    expect(JSON.stringify((await source.send("GET", `/api/session/${id}/message`)).json.data)).not.toContain("independent target continuation")
  } finally {
    observer.close()
    await copied?.close()
    await source.close()
    model.stop()
  }
}, 60_000)
