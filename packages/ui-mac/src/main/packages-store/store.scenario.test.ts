import { expect, test } from "bun:test"
import { mkdirSync, mkdtempSync, readFileSync, rmSync, existsSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join, resolve } from "node:path"
import { spawnSync } from "node:child_process"
import { convertPluginTree, type PluginPackageV2 } from "@codepuppy/kernel"
import { captureFixture } from "../../../../ext/test-fixtures/plugin-helper/fixture"
import { packageStoreFixture } from "../../../test-component/package-store-fixture"
import { createManagedMcpConvergence } from "../package-mcp-activation"
import { installPackage, uninstallPackage } from "./packages"
import { layoutPaths } from "../../../../ext/host/main/user-data-layout"
import { relativeImportClosure } from "../process-fence-write-sites"

// Scenario/nightly: the approved production engine harness runs in its own OS process.
test.skipIf(process.platform !== "darwin")("real engine consumes only the runtime snapshot and never opens the main package ledger", async () => {
  const root = mkdtempSync(join(tmpdir(), "ledger-sidecar-"))
  const userData = join(root, "user-data"), marker = join(root, "hook-marker")
  mkdirSync(userData)
  const capture = await captureFixture("plugins/frontend-design")
  const converted = await convertPluginTree(capture, { id: "created:ledger-proof", ownership: { authored: "test fixture", curated: false, distributed: "third-party", supportTier: "community" } })
  const skill = converted.package.entries.find(entry => entry.kind === "skill")!
  if (skill.kind !== "skill") throw Error("Missing recorded skill")
  const manifest: PluginPackageV2 = { ...converted.package, entries: [...converted.package.entries,
    { id: "command:proof", kind: "command", sourcePath: skill.sourcePath, sourceName: "snapshot-command", instruction: ["Read the snapshot command."], invocation: skill.invocation },
    { id: "mcp:proof", kind: "mcp", sourcePath: skill.sourcePath, sourceName: "snapshot-mcp", transport: "stdio", command: [[process.execPath], [resolve(import.meta.dir, "../../../../core/test/fixture/codepuppy-mcp-startup-stdio.ts")]], environment: {} },
    { id: "hook:proof", kind: "hook", sourcePath: skill.sourcePath, sourceName: "snapshot-hook", hook: { event: "SessionStart", timeoutSeconds: 5, onFailure: "block", order: 0, scope: { kind: "package" }, type: "command", command: ["printf snapshot-hook > " + marker], async: false, asyncRewake: false } },
  ] }
  const fixture = packageStoreFixture(userData)
  const store = fixture.store
  try {
    await installPackage(store, userData, { manifest, scope: "global", readFile: async file => converted.replacements.get(file) ?? capture.readFile(file) })
    const paths = layoutPaths(userData)
    const mainHandles = spawnSync("/usr/sbin/lsof", ["-nP", "-Fn", "-p", String(process.pid)], { encoding: "utf8" })
    expect(mainHandles.status).toBe(0)
    expect(mainHandles.stdout).toContain("n" + paths.packagesDb)
    const repo = resolve(import.meta.dir, "../../../../..")
    for (const entry of ["packages/ext/src/plugin.ts", "packages/ext/host/main/sidecar.ts"]) {
      const closure = relativeImportClosure(join(repo, entry))
      expect(closure.some(file => file.includes("/packages-store/"))).toBe(false)
      expect(closure.flatMap(file => readFileSync(file, "utf8").match(/from ["']node:sqlite["']/g) ?? [])).toEqual([])
    }
    const rendezvous = join(root, "connection.json")
    const child = Bun.spawn([process.execPath, "test", join(import.meta.dir, "store.engine.cases.ts")], { cwd: resolve(import.meta.dir, "../../.."), env: { ...process.env, CODEPUPPY_LEDGER_PROOF_USER_DATA: userData, CODEPUPPY_LEDGER_PROOF_MARKER: marker, CODEPUPPY_LEDGER_PROOF_CONNECTION: rendezvous }, stdout: "pipe", stderr: "pipe" })
    const timer = setTimeout(() => child.kill(), 90_000)
    const output = Promise.all([new Response(child.stdout).text(), new Response(child.stderr).text(), child.exited])
    for (let attempt = 0; attempt < 400 && !existsSync(rendezvous); attempt++) await Bun.sleep(25)
    expect(existsSync(rendezvous)).toBe(true)
    const connection = JSON.parse(readFileSync(rendezvous, "utf8"))
    const names = JSON.parse(readFileSync(paths.runtimeSnapshot, "utf8")).packages.flatMap((pkg: { entries: { hostName: string; entry: { kind: string } }[] }) => pkg.entries.filter(item => item.entry.kind === "mcp").map(item => item.hostName))
    const converge = createManagedMcpConvergence({ root: () => paths.engine, userDataPath: () => userData, directory: () => connection.directory, awaitServer: async () => connection, credentialsPublished: async () => {} })
    // #2000 F3 (6a7c948ce5): a round no longer waits for the connector it enabled to finish starting, so it may still read
    // pending. Production runs one round per reload (reload-coordinator.ts) and never re-converges to wait; the engine side
    // (store.engine.cases.ts) polls /api/mcp read-only until the connector reads connected.
    const convergence = await converge(names)
    expect(names.length).toBeGreaterThan(0)
    for (const name of names) expect(["pending", "connected"]).toContain(convergence.find(item => item.name === name)?.status)
    writeFileSync(rendezvous + ".ack", "ready")
    const [stdout, stderr, code] = await output

    clearTimeout(timer)
    expect(code, stdout + stderr).toBe(0)
    expect(stdout + stderr).toMatch(/\b1 pass\b/)
    expect(stdout + stderr).toMatch(/\b0 fail\b/)
  } finally {
    await uninstallPackage(store, manifest.id, "global")
    await fixture.close()
    rmSync(root, { recursive: true, force: true })
  }
}, 120_000)
