import { expect, test } from "bun:test"
import { closeSync, existsSync, openSync, readFileSync, readdirSync, writeFileSync } from "node:fs"
import { join } from "node:path"
import { spawnSync } from "node:child_process"
import { engineSandbox, assertEngineSandboxed } from "../../../../ext/test-fixtures/engine-sandbox"
import { codepuppyEngine, scriptedModel } from "../../../test-component/codepuppy-engine"
import { layoutPaths } from "../../../../ext/host/main/user-data-layout"

const sandbox = engineSandbox()
const userData = process.env.CODEPUPPY_LEDGER_PROOF_USER_DATA!
const marker = process.env.CODEPUPPY_LEDGER_PROOF_MARKER!
const paths = layoutPaths(userData)
const handles = () => {
  const ps = spawnSync("/bin/ps", ["-axo", "pid=,ppid="], { encoding: "utf8" })
  expect(ps.status).toBe(0)
  const processes = ps.stdout.trim().split("\n").map(line => line.trim().split(/\s+/).map(Number))
  const ids = new Set([process.pid])
  for (let changed = true; changed;) {
    changed = false
    for (const [pid, parent] of processes) if (pid !== ps.pid && ids.has(parent!) && !ids.has(pid!)) { ids.add(pid!); changed = true }
  }
  const result = spawnSync("/usr/sbin/lsof", ["-nP", "-Fn", "-p", [...ids].join(",")], { encoding: "utf8" })
  expect(result.status, result.stderr + " PIDs=" + [...ids].join(",")).toBe(0)
  return result.stdout.split("\n").filter(line => line === "n" + paths.packagesDb || line === "n" + paths.packagesDb + "-wal" || line === "n" + paths.packagesDb + "-shm")
}

// Scenario: actual embedded engine and production ext, in a process separate from the SQLite owner.
test("the real engine serves snapshot entries with zero package-ledger descriptors", async () => {
  await assertEngineSandboxed(sandbox)
  const model = scriptedModel()
  const host = codepuppyEngine({ sandbox, name: "package-snapshot-only", userDataPath: userData, ledgerOwnedElsewhere: true, modelBaseURL: model.baseURL })
  const engine = await host.start()
  try {
    const rendezvous = process.env.CODEPUPPY_LEDGER_PROOF_CONNECTION!
    writeFileSync(rendezvous, JSON.stringify({ url: engine.url, username: "opencode", password: "cp-package-snapshot-only", directory: host.projectDirectory }), { mode: 0o600 })
    for (let attempt = 0; attempt < 400 && !existsSync(rendezvous + ".ack"); attempt++) await Bun.sleep(25)
    expect(existsSync(rendezvous + ".ack")).toBe(true)
    const snapshot = JSON.parse(readFileSync(paths.runtimeSnapshot, "utf8")) as { packages: { entries: { entry: { kind: string }; hostName: string }[] }[] }
    const entries = snapshot.packages[0]!.entries
    const skills = (await engine.send("GET", "/api/skill")).json.data as { id: string }[]
    const commands = (await engine.send("GET", "/api/command")).json.data as { name: string }[]
    expect(skills.map(item => item.id)).toContain("skill--" + entries.find(item => item.entry.kind === "skill")!.hostName)
    expect(commands.map(item => item.name)).toContain(entries.find(item => item.entry.kind === "command")!.hostName)
    const server = entries.find(item => item.entry.kind === "mcp")!.hostName
    let status: string | undefined
    for (let attempt = 0; attempt < 100; attempt++) {
      const servers = (await engine.send("GET", "/api/mcp")).json.data as { name: string; status: { status: string } }[]
      status = servers.find(item => item.name === server)?.status.status
      if (status === "connected") break
      await Bun.sleep(50)
    }
    expect(status).toBe("connected")
    const session = await engine.send("POST", "/api/session", {})
    expect(session.status).toBe(200)
    expect((await engine.send("POST", `/api/session/${session.json.data.id}/prompt`, { text: "Verify the installed runtime snapshot." })).status).toBe(200)
    for (let attempt = 0; attempt < 100 && !existsSync(marker); attempt++) await Bun.sleep(25)
    expect(readFileSync(marker, "utf8")).toBe("snapshot-hook")
    expect(existsSync(join(paths.engine, "ext-store"))).toBe(false)
    expect(existsSync(join(paths.engine, "skills-enabled.json"))).toBe(false)
    for (const root of [userData, sandbox.root]) expect(readdirSync(root, { recursive: true }).filter(name => /(^|\/)(ext-store|skills-enabled\.json)(\/|$)/.test(String(name)))).toEqual([])
    expect(handles()).toEqual([])
    // Known-bad control proves this OS inspection sees an actual ledger handle.
    const held = openSync(paths.packagesDb, "r")
    try { expect(handles()).toEqual(["n" + paths.packagesDb]) }
    finally { closeSync(held) }
    expect(handles()).toEqual([])
  } finally { await engine.close(); model.stop() }
}, 60_000)
