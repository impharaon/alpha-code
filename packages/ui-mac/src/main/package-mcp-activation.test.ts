import { afterEach, expect, test } from "bun:test"
import { mkdirSync, mkdtempSync, realpathSync, rmSync, symlinkSync } from "node:fs"
import { homedir, tmpdir } from "node:os"
import { join } from "node:path"
import { projectScopeIdentity, upsertRecordV2 } from "./ext-receipt-v2"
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
// holding its token was acknowledged; a disable never waits, not even on another name's acknowledgement still held.
test("the enable path waits for the table publication before reaching the engine; a disable does not wait on a held acknowledgement", async () => {
  const base = realpathSync(mkdtempSync(join(tmpdir(), "converge-publication-")))
  scratch.push(base)
  const root = join(base, "codepuppy-state", "env", "dev")
  mkdirSync(root, { recursive: true })
  for (const [name, desiredState] of [["alpha", "enabled"], ["beta", "disabled"]] as const) {
    const written = upsertRecordV2(root, { id: `user:${name}`, name, kind: "mcp", environment: "dev", scope: { kind: "global" }, desiredState, origin: "created", configKey: `mcp.${name}`, installedAt: "2026-11-30T00:00:00.000Z" })
    if (!written.ok) throw Error(written.reason)
  }
  const requests: string[] = []
  // This repository's typed API response shapes (as in install-from-source.test.ts); beta is listed so a disable disconnects it.
  const engine = Bun.serve({ port: 0, hostname: "127.0.0.1", fetch(request) {
    const path = new URL(request.url).pathname
    requests.push(`${request.method} ${path}`)
    if (path === "/api/debug/location") return Response.json([])
    if (path === "/api/mcp") return Response.json({ location: { directory: base }, data: [{ name: "beta", status: { status: "connected" } }] })
    if (path.endsWith("/disconnect")) return new Response(null, { status: 204 })
    return new Response(null, { status: 500 })
  } })
  const held = Promise.withResolvers<void>()
  try {
    const converge = createManagedMcpConvergence({ root: () => root, directory: () => base, userDataPath: () => base, awaitServer: async () => ({ url: engine.url.href, username: null, password: null }), credentialsPublished: () => held.promise })
    await converge(["beta"])
    expect(requests.some((request) => request.endsWith("/disconnect"))).toBe(true)
    requests.length = 0
    const enabling = converge(["alpha"])
    for (let turn = 0; turn < 20; turn++) await new Promise<void>((resolve) => setTimeout(resolve, 5))
    expect(requests).toEqual([])
    held.resolve()
    await enabling
    expect(requests[0]).toBe("GET /api/debug/location")
  } finally {
    held.resolve()
    await engine.stop(true)
  }
})
