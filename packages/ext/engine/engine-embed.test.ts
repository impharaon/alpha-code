// Code Puppy's engine has credentials from Code Puppy only (BR-04 of docs/specs/data-sovereignty-migration-i45/spec.md). OpenCode 2.6.7
// takes the `auth.json` of its data folder into the credentials whenever it creates a database file, so `startEngine` of both clients
// creates a new one beforehand. The real engine, on its own database each time; the file in its data folder is a made-up one.
//
// Isolation: the ext test preload (scripts/test-isolation/preload.ts) points HOME / XDG_* / TMPDIR at a fresh temp root, and the
// engine refuses to boot unless its own directories are inside it (`assertEngineSandboxed`).
import { afterAll, beforeAll, expect, test } from "bun:test"
import { Database } from "bun:sqlite"
import fs from "node:fs"
import os from "node:os"
import path from "node:path"
import { Global } from "@opencode/util/global"
import { TEST_ROOT_KEY } from "../../../scripts/test-isolation/env"
import { withEngineAuthorization } from "../host/main/engine-authorization"
import { engineProjectTrust } from "../host/main/engine-project-trust"
import { buildEngineServerOptions } from "../host/main/engine-server-options"
import { assertEngineSandboxed } from "../test-fixtures/engine-sandbox"
import { startEngine } from "./engine-embed"

const PASSWORD = "engine-embed"
const legacy = path.join(Global.Path.data, "auth.json")

beforeAll(async () => {
  await assertEngineSandboxed({ root: process.env[TEST_ROOT_KEY]! } as Parameters<typeof assertEngineSandboxed>[0])
  fs.mkdirSync(Global.Path.data, { recursive: true })
  fs.writeFileSync(legacy, JSON.stringify({ "standalone-probe": { type: "api", key: "not-a-real-key" } }))
})
afterAll(() => fs.rmSync(legacy, { force: true }))

/** What `GET /api/credential` answers after one start on `databasePath`. */
async function credentials(databasePath: string) {
  let dispatch: ((request: Request) => Response | Promise<Response>) | undefined
  const engine = await startEngine(
    buildEngineServerOptions({
      hostname: "127.0.0.1",
      port: 0,
      password: PASSWORD,
      engineVersion: "test",
      databasePath,
      configDirectory: path.join(path.dirname(databasePath), "config"),
      config: { content: "{}" },
      models: { fetch: false },
      filewatcher: false,
      platform: process.platform,
    }),
    { onDispatch: (inner) => (dispatch = withEngineAuthorization(inner, PASSWORD)), projectTrust: engineProjectTrust, packageManagerEnvironment: {} },
  )
  try {
    const response = await dispatch!(new Request("http://codepuppy-sidecar.invalid/api/credential"))
    expect(response.status).toBe(200)
    return JSON.stringify(await response.json())
  } finally {
    await engine.close()
  }
}

const folder = () => fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "engine-embed-")))

test("a new database takes nothing from the auth.json of a standalone OpenCode", async () => {
  const database = path.join(folder(), "engine.db")
  expect(await credentials(database)).not.toContain("standalone-probe")
  expect(await credentials(database)).not.toContain("standalone-probe")
  expect(JSON.parse(fs.readFileSync(legacy, "utf8"))).toHaveProperty("standalone-probe")
}, 60_000)

test("nor does one whose first start ended before it had tables", async () => {
  const database = path.join(folder(), "engine.db")
  const interrupted = new Database(database, { create: true })
  interrupted.run("PRAGMA journal_mode = WAL")
  interrupted.close()
  expect(fs.statSync(database).size).toBeGreaterThan(0)
  expect(await credentials(database)).not.toContain("standalone-probe")
}, 60_000)
