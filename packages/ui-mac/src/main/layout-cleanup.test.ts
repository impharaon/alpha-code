import { afterEach, beforeEach, expect, test } from "bun:test"
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { dirname, join } from "node:path"
import { cleanupLegacyLayout } from "./layout-cleanup"
import { layoutPaths, USER_DATA_LAYOUT } from "../../../ext/host/main/user-data-layout"

// Integration: actual desktop files, using the R1 encrypted envelope and backup names.
let root: string
const messages: string[] = []
beforeEach(() => { root = mkdtempSync(join(tmpdir(), "layout-cleanup-")); messages.length = 0 })
afterEach(() => { chmodSync(root, 0o700); rmSync(root, { recursive: true, force: true }) })
const cleanup = () => cleanupLegacyLayout({ userDataPath: root, appDataPath: join(root, "appData"), environment: "dev", log: message => messages.push(message) })

test("backup import merges with the S14 database backup without replacing it", () => {
  const paths = layoutPaths(root)
  mkdirSync(paths.backups, { recursive: true, mode: 0o700 })
  mkdirSync(join(root, USER_DATA_LAYOUT.dbBackups))
  writeFileSync(join(paths.backups, "sovereignty-import.db"), "S14 backup")
  writeFileSync(join(root, USER_DATA_LAYOUT.dbBackups, "old.db"), "earlier backup")
  cleanup()
  expect(readFileSync(join(paths.backups, "sovereignty-import.db"), "utf8")).toBe("S14 backup")
  expect(readFileSync(join(paths.backups, "old.db"), "utf8")).toBe("earlier backup")
  expect(existsSync(join(root, USER_DATA_LAYOUT.dbBackups))).toBe(false)
  expect(existsSync(paths.layoutCleanup)).toBe(true)
})

test.each(["auth", "byokKeys", "envFile", "dbBackups"] as const)("an existing destination preserves the legacy %s source and leaves cleanup retryable", key => {
  const paths = layoutPaths(root)
  const source = join(root, USER_DATA_LAYOUT[key])
  const destination = key === "dbBackups" ? paths.backups : paths[key]
  const value = key === "auth" ? JSON.stringify({ v: 1, enc: "fixture-ciphertext" }) : "retained source"
  mkdirSync(dirname(destination), { recursive: true, mode: 0o700 })
  if (key === "dbBackups") {
    mkdirSync(source)
    mkdirSync(destination)
    writeFileSync(join(source, "old.db"), value)
    writeFileSync(join(destination, "old.db"), "current backup")
  } else {
    writeFileSync(source, value)
    writeFileSync(destination, "current destination")
  }
  cleanup()
  expect(readFileSync(key === "dbBackups" ? join(source, "old.db") : source, "utf8")).toBe(value)
  expect(existsSync(paths.layoutCleanup)).toBe(false)
  expect(messages.length).toBeGreaterThan(0)
})

test.each(["auth", "byokKeys", "envFile", "dbBackups"] as const)("a failed %s rename keeps the source and permits a later retry", key => {
  const paths = layoutPaths(root)
  const source = join(root, USER_DATA_LAYOUT[key])
  const destination = key === "dbBackups" ? paths.backups : paths[key]
  const value = key === "auth" ? JSON.stringify({ v: 1, enc: "fixture-ciphertext" }) : "retained source"
  if (key === "dbBackups") { mkdirSync(source); writeFileSync(join(source, "old.db"), value) }
  else writeFileSync(source, value)
  mkdirSync(dirname(destination), { recursive: true, mode: 0o700 })
  chmodSync(dirname(destination), 0o500)
  try {
    cleanup()
    expect(existsSync(source)).toBe(true)
    expect(existsSync(paths.layoutCleanup)).toBe(false)
    expect(messages.length).toBeGreaterThan(0)
  } finally { chmodSync(dirname(destination), 0o700) }
  cleanup()
  expect(readFileSync(key === "dbBackups" ? join(destination, "old.db") : destination, "utf8")).toBe(value)
  expect(existsSync(source)).toBe(false)
  expect(existsSync(paths.layoutCleanup)).toBe(true)
})

// DESIGN-v033-shell-layout-a11y §4.19(`#1559`):旧版物理更新记录交给更新器判定并留日志 —— 清理不再删它
// (清理拿不到当前版本、也不是每次启动都跑)。同一批里别的旧存储照删,证明清理确实跑过。
test("the legacy updater record is left for the updater while the other old stores are removed", () => {
  writeFileSync(join(root, "opencode.updater"), JSON.stringify({ ready: { version: "0.2.9" } }))
  writeFileSync(join(root, "opencode.settings"), "{}")
  cleanup()
  expect(readFileSync(join(root, "opencode.updater"), "utf8")).toBe(JSON.stringify({ ready: { version: "0.2.9" } }))
  expect(existsSync(join(root, "opencode.settings"))).toBe(false)
  expect(existsSync(layoutPaths(root).layoutCleanup)).toBe(true)
})
