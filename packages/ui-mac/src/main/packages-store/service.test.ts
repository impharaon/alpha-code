import { afterEach, expect, spyOn, test } from "bun:test"
import { existsSync, mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { DatabaseSync } from "node:sqlite"
import { layoutPaths } from "../../../../ext/host/main/user-data-layout"
import { configureMainEngineStorage } from "../../../test-component/codepuppy-bootstrap-fixture"
import { installedPackages, readPackageLedgerStateV1 } from "./queries"
import { collectInventory } from "../ext-inventory"
import { initializePackagesStore, onPackagesCommitted, packagesStore, closePackagesStore } from "./service"
import { PACKAGES_DB_VERSION } from "./schema"

const roots: string[] = []
afterEach(async () => { await closePackagesStore(); for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true }) })

// Module/integration layer: real SQLite files and the inventory's production reader.
test.each(["version", "corrupt"])("unreadable %s ledger degrades without changing its bytes or publishing a singleton", async kind => {
  const root = mkdtempSync(join(tmpdir(), "ledger-degraded-")); roots.push(root)
  const paths = layoutPaths(root)
  mkdirSync(paths.state, { recursive: true })
  if (kind === "version") { const db = new DatabaseSync(paths.packagesDb); db.exec("PRAGMA user_version=99"); db.close() }
  else writeFileSync(paths.packagesDb, "This file is deliberately not a SQLite database.")
  configureMainEngineStorage(root, paths.engineGlobal)
  const before = readFileSync(paths.packagesDb)
  const logs: string[] = []
  expect(() => initializePackagesStore(root, join(root, "data"), line => logs.push(line))).toThrow()
  const service = await import("./service")
  expect(service.packagesStoreDegradedReason()).toMatchObject({ code: kind === "version" ? "db-version" : "integrity" })
  expect(() => packagesStore()).toThrow("扩展记录无法读取")
  expect(installedPackages()).toEqual([])
  expect(readPackageLedgerStateV1(paths.engine)).toMatchObject({ ok: false })
  expect(collectInventory({ globalRoot: paths.engine, catalog: null, seedDir: null })).toMatchObject({ rows: [], warnings: ["扩展记录无法读取"], error: { code: kind === "version" ? "db-version" : "integrity", message: "扩展记录无法读取" } })
  expect(readFileSync(paths.packagesDb)).toEqual(before)
  expect(logs.join("\n")).toContain("扩展记录无法读取")
})

test("initialization never publishes an unrecovered store and closes it after recovery fails", async () => {
  const root = mkdtempSync(join(tmpdir(), "ledger-init-failure-")); roots.push(root)
  const paths = layoutPaths(root); mkdirSync(paths.state, { recursive: true })
  const db = new DatabaseSync(paths.packagesDb); db.exec(`PRAGMA user_version=${PACKAGES_DB_VERSION}`); db.close()
  const module = await import("./index")
  const open = module.openPackagesStore
  let candidate: ReturnType<typeof open> | undefined
  const opening = spyOn(module, "openPackagesStore").mockImplementation(input => { candidate = open(input); return candidate })
  try {
    expect(() => initializePackagesStore(root, join(root, "data"), () => {})).toThrow()
    expect(() => packagesStore()).toThrow("扩展记录无法读取")
    await closePackagesStore()
    expect(candidate).toBeDefined()
    expect(() => candidate!.read(() => 1)).toThrow("closed")
  } finally { opening.mockRestore() }
})

// Real SQLite schema with one damaged b-tree page; no synthetic database format.
test("a corrupt table in a version-one ledger degrades before any writable open", async () => {
  const root = mkdtempSync(join(tmpdir(), "ledger-corrupt-page-")); roots.push(root)
  const paths = layoutPaths(root); mkdirSync(paths.state, { recursive: true })
  const { PACKAGES_SCHEMA } = await import("./schema")
  const db = new DatabaseSync(paths.packagesDb); db.exec(PACKAGES_SCHEMA)
  const page = Number(db.prepare("SELECT rootpage FROM sqlite_schema WHERE name='packages'").get()!.rootpage)
  const size = Number(db.prepare("PRAGMA page_size").get()!.page_size)
  db.close()
  const before = readFileSync(paths.packagesDb)
  before[(page - 1) * size] = 0xff
  writeFileSync(paths.packagesDb, before)
  expect(() => initializePackagesStore(root, join(root, "data"), () => {})).toThrow()
  const service = await import("./service")
  expect(service.packagesStoreDegradedReason()).toMatchObject({ code: "integrity" })
  expect(readFileSync(paths.packagesDb)).toEqual(before)
})

// Integration: absent truth is empty; existing unopened truth still requires startup recovery.
test("installed reads are empty before a first ledger exists without creating a database", () => {
  const root = mkdtempSync(join(tmpdir(), "ledger-not-installed-")); roots.push(root)
  configureMainEngineStorage(root, layoutPaths(root).engineGlobal)
  expect(installedPackages()).toEqual([])
  expect(() => packagesStore()).toThrow("扩展记录无法读取")
  expect(() => readFileSync(layoutPaths(root).packagesDb)).toThrow()
})

test("an existing unopened ledger is never silently treated as an empty installation", () => {
  const root = mkdtempSync(join(tmpdir(), "ledger-unrecovered-")); roots.push(root)
  const paths = layoutPaths(root); mkdirSync(paths.state, { recursive: true })
  const db = new DatabaseSync(paths.packagesDb); db.exec("PRAGMA user_version=99"); db.close()
  configureMainEngineStorage(root, paths.engineGlobal)
  const before = readFileSync(paths.packagesDb)
  expect(() => installedPackages()).toThrow("扩展记录无法读取")
  expect(readFileSync(paths.packagesDb)).toEqual(before)
})

// Integration: connector recovery must not publish availability through a missing/degraded writer.
test.each(["missing", "degraded"])("official connector recovery is empty with a %s ledger", async kind => {
  const root = mkdtempSync(join(tmpdir(), "connector-recovery-")); roots.push(root)
  const paths = layoutPaths(root)
  configureMainEngineStorage(root, paths.engineGlobal)
  if (kind === "degraded") {
    mkdirSync(paths.state, { recursive: true })
    const db = new DatabaseSync(paths.packagesDb); db.exec("PRAGMA user_version=99"); db.close()
    expect(() => initializePackagesStore(root, join(root, "data"), () => {})).toThrow()
  }
  const { restoreCommittedOfficialConnectors } = await import("../official-connector-resources")
  expect(restoreCommittedOfficialConnectors()).toEqual([])
})

test("installed ledger reads reuse decoded graphs until a local write or external data_version change", async () => {
  const { packageStoreFixture, seedInstalledPackage } = await import("../../../test-component/package-store-fixture")
  const root = mkdtempSync(join(tmpdir(), "ledger-cache-")); roots.push(root)
  const fixture = packageStoreFixture(root)
  await seedInstalledPackage({ id: "mcp:cached", kind: "mcp", name: "cached" }, root)
  const kernel = await import("@codepuppy/kernel")
  const decode = spyOn(kernel, "decodePluginPackageV2")
  try {
    const first = installedPackages(root)
    const decoded = decode.mock.calls.length
    expect(decoded).toBe(1)
    expect(installedPackages(root)).toBe(first)
    expect(installedPackages(root)[0]!.manifest).toBe(first[0]!.manifest)
    expect(decode.mock.calls.length).toBe(decoded)
    await fixture.store.write(db => db.prepare("UPDATE packages SET desired_state='disabled'").run())
    const local = installedPackages(root)
    expect(local).not.toBe(first)
    expect(local[0]!.enabled).toBe(false)
    const external = new DatabaseSync(fixture.paths.packagesDb)
    try { external.prepare("UPDATE packages SET desired_state='enabled'").run() } finally { external.close() }
    expect(installedPackages(root)[0]!.enabled).toBe(true)
    const after = decode.mock.calls.length
    installedPackages(root)
    expect(decode.mock.calls.length).toBe(after)
  } finally { decode.mockRestore(); await fixture.close() }
})

// DESIGN-computer-use §5 第 2 条: a commit that publishes the runtime snapshot tells its listeners once, after the snapshot exists
// (the computer-use host stops its driver when the package goes); a commit without an engine projection tells no one.
test("listener: committed package changes reach listeners once, after the snapshot is published", async () => {
  const { packageStoreFixture } = await import("../../../test-component/package-store-fixture")
  const root = mkdtempSync(join(tmpdir(), "ledger-listener-")); roots.push(root)
  const fixture = packageStoreFixture(root)
  const seen: boolean[] = []
  const stop = onPackagesCommitted(() => seen.push(existsSync(layoutPaths(root).runtimeSnapshot)))
  try {
    await fixture.store.mutate("set-state", async () => {}, () => ({ value: undefined, afterCommit: [{ kind: "runtime-snapshot" }, { kind: "engine-projection" }] }))
    expect(seen).toEqual([true])
    await fixture.store.mutate("save-config", async () => {}, () => ({ value: undefined, afterCommit: [{ kind: "gc" }] }))
    expect(seen).toHaveLength(1)
    stop()
    await fixture.store.mutate("set-state", async () => {}, () => ({ value: undefined, afterCommit: [{ kind: "engine-projection" }] }))
    expect(seen).toHaveLength(1)
  } finally { stop(); await fixture.close() }
})
