import { afterEach, expect, test } from "bun:test"
import { mkdirSync, mkdtempSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs"
import { homedir, tmpdir } from "node:os"
import { join } from "node:path"
import { projectScopeIdentity, reconcileSkillsDerivation, setDesiredStateV2, upsertRecordV2 } from "./ext-receipt-v2"
import { createManagedMcpConvergence, packageAppliesAt } from "./package-mcp-activation"

const scratch: string[] = []
afterEach(() => scratch.splice(0).forEach((directory) => rmSync(directory, { recursive: true, force: true })))

test("project MCP activation rechecks the Location identity, including aliases and missing roots", () => {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "package-effect-")))
  scratch.push(root)
  const project = join(root, "project")
  const alias = join(root, "alias")
  mkdirSync(project)
  symlinkSync(project, alias)
  const identity = projectScopeIdentity(project)
  if (!identity.ok) throw Error(identity.reason)
  expect(packageAppliesAt({ effect: identity.scope }, alias)).toBe(true)
  expect(packageAppliesAt({ effect: identity.scope }, root)).toBe(false)
  rmSync(project, { recursive: true })
  expect(packageAppliesAt({ effect: identity.scope }, project)).toBe(false)
  expect(packageAppliesAt(undefined, root)).toBe(true)
})


test("project MCP does not treat a no-project home Location as a matching project", () => {
  const identity = projectScopeIdentity(homedir())
  if (!identity.ok) throw Error(identity.reason)
  expect(packageAppliesAt({ effect: identity.scope }, homedir())).toBe(false)
})

// secrets design v3.6 §4.3.2 (b) and its R2 Minor: an enabled definition reaches the engine only after the credential table
// holding its token was acknowledged; a disable never waits, not even on an acknowledgement still held.
async function convergenceRig(records: Record<string, "enabled" | "disabled">, listed: readonly string[]) {
  const base = realpathSync(mkdtempSync(join(tmpdir(), "converge-publication-")))
  scratch.push(base)
  const root = join(base, "codepuppy-state", "env", "dev")
  mkdirSync(root, { recursive: true })
  for (const [name, desiredState] of Object.entries(records)) {
    const written = upsertRecordV2(root, { id: `user:${name}`, name, kind: "mcp", environment: "dev", scope: { kind: "global" }, desiredState, origin: "created", configKey: `mcp.${name}`, installedAt: "2026-11-30T00:00:00.000Z" })
    if (!written.ok) throw Error(written.reason)
  }
  // The set-state channel's own ledger write (an update keeps the recorded desiredState).
  const toggle = (name: string, desiredState: "enabled" | "disabled") => {
    const written = setDesiredStateV2(root, "mcp", name, desiredState)
    if (!written.ok) throw Error(written.reason)
  }
  const requests: string[] = []
  // This repository's typed API response shapes (as in install-from-source.test.ts); listed servers are disconnected by a disable.
  const engine = Bun.serve({ port: 0, hostname: "127.0.0.1", fetch(request) {
    const path = new URL(request.url).pathname
    requests.push(`${request.method} ${path}`)
    if (path === "/api/debug/location") return Response.json([])
    if (path === "/api/mcp") return Response.json({ location: { directory: base }, data: listed.map((name) => ({ name, status: { status: "connected" } })) })
    if (path.endsWith("/disconnect")) return new Response(null, { status: 204 })
    return new Response(null, { status: 500 })
  } })
  const held = Promise.withResolvers<void>()
  const converge = createManagedMcpConvergence({ root: () => root, directory: () => base, userDataPath: () => base, awaitServer: async () => ({ url: engine.url.href, username: null, password: null }), credentialsPublished: () => held.promise })
  const settle = async () => { for (let turn = 0; turn < 20; turn++) await new Promise<void>((resolve) => setTimeout(resolve, 5)) }
  return { root, requests, held, converge, toggle, settle, stop: async () => { held.resolve(); await engine.stop(true) } }
}

test("the enable path waits for the table publication before reaching the engine; a disable does not wait on a held acknowledgement", async () => {
  const rig = await convergenceRig({ alpha: "enabled", beta: "disabled" }, ["beta"])
  try {
    await rig.converge(["beta"])
    expect(rig.requests.some((request) => request.endsWith("/disconnect"))).toBe(true)
    rig.requests.length = 0
    const enabling = rig.converge(["alpha"])
    await rig.settle()
    expect(rig.requests).toEqual([])
    rig.held.resolve()
    await enabling
    expect(rig.requests[0]).toBe("GET /api/debug/location")
  } finally {
    await rig.stop()
  }
})

test("a disable of the same name supersedes an enable still waiting for its acknowledgement; that enable never applies", async () => {
  const rig = await convergenceRig({ gamma: "enabled" }, ["gamma"])
  try {
    const enabling = rig.converge(["gamma"])
    await rig.settle()
    expect(rig.requests).toEqual([])
    rig.toggle("gamma", "disabled")
    const disabling = rig.converge(["gamma"])
    expect(await Promise.race([disabling.then(() => "disconnected"), Bun.sleep(1000).then(() => "still waiting")])).toBe("disconnected")
    expect(rig.requests.some((request) => request.endsWith("/disconnect"))).toBe(true)
    expect(await enabling).toEqual(await disabling)
    rig.held.resolve()
    await rig.settle()
    expect(rig.requests.filter((request) => !request.startsWith("GET ") && !request.endsWith("/disconnect"))).toEqual([])
  } finally {
    await rig.stop()
  }
})

test("a round applies the definition it read with its acknowledgement; one written while it waits is left to the next round", async () => {
  const rig = await convergenceRig({ delta: "enabled" }, [])
  const previous = process.env.CODEPUPPY_GLOBAL_DIR
  process.env.CODEPUPPY_GLOBAL_DIR = rig.root
  try {
    const derived = reconcileSkillsDerivation(rig.root)
    if (!derived.ok) throw Error(derived.reason)
    const enabling = rig.converge(["delta"])
    await rig.settle()
    writeFileSync(join(rig.root, "codepuppy.jsonc"), JSON.stringify({ mcp: { delta: { type: "local", command: ["/bin/echo", "written-meanwhile"] } } }))
    rig.held.resolve()
    expect(await enabling).toMatchObject([{ name: "delta", status: "unavailable", detail: "Installed connector definition is unavailable" }])
    expect(rig.requests.filter((request) => !request.startsWith("GET "))).toEqual([])
  } finally {
    if (previous === undefined) delete process.env.CODEPUPPY_GLOBAL_DIR
    else process.env.CODEPUPPY_GLOBAL_DIR = previous
    await rig.stop()
  }
})
