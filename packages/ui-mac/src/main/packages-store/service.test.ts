import { afterEach, expect, spyOn, test } from "bun:test"
import { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { DatabaseSync } from "node:sqlite"
import { layoutPaths } from "../user-data-layout"
import { configureMainEngineStorage } from "../../../test-component/codepuppy-bootstrap-fixture"
import { installedPackages, readPackageLedgerStateV1 } from "./queries"
import { collectInventory } from "../ext-inventory"
import { initializePackagesStore, packagesStore, closePackagesStore } from "./service"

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
  const db = new DatabaseSync(paths.packagesDb); db.exec("PRAGMA user_version=1"); db.close()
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
