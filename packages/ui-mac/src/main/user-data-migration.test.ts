import { cleanupLegacyLayout } from "./layout-cleanup"
import { layoutPaths, USER_DATA_LAYOUT } from "../../../ext/host/main/user-data-layout"
import { afterEach, expect, spyOn, test } from "bun:test"
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, renameSync, rmdirSync, rmSync, statSync, symlinkSync, utimesSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { dirname, join, resolve } from "node:path"
import { APP_IDS, LEGACY_APP_IDS, credentialRefRemap, finishUserDataMigration, hasUserDataContent, prepareUserDataMigration } from "./user-data-migration"
import { migrationDirectory, migrationMarker, readMigrationRecord, writeMigrationRecord } from "./sovereignty-migration"
import { writeMcpSecretVersioned, gcMcpSecretVersionsLocked, newMcpSecretVersionId } from "./codepuppy-mcp-secrets"
import { credentialLayout, readCredentialTable } from "../../../ext/host/main/codepuppy-secret-files"
import { readInstalledPluginSettings, validInstalledPluginSettings } from "../../../ext/host/shared/installed-plugin-settings"

const roots: string[] = []
afterEach(() => roots.splice(0).forEach(root => rmSync(root, { recursive: true, force: true })))

function fixture() {
  const root = mkdtempSync(join(tmpdir(), "sovereignty-user-"))
  roots.push(root)
  const input = { userData: join(root, APP_IDS.dev), legacyUserData: join(root, LEGACY_APP_IDS.dev), environment: "dev" as const, globalRoot: join(root, "state", "env", "dev"), stateBase: join(root, "state"), dataHome: join(root, "data", "codepuppy", "dev") }
  mkdirSync(input.legacyUserData, { recursive: true })
  mkdirSync(input.globalRoot, { recursive: true })
  return input
}

function put(file: string, bytes: string) {
  mkdirSync(dirname(file), { recursive: true })
  writeFileSync(file, bytes)
}

test("product identity and eligibility: pure upstream stores never enter the independent root", () => {
  expect(Object.values(APP_IDS)).toEqual(["com.tide.codepuppy", "com.tide.codepuppy.beta", "com.tide.codepuppy.dev"])
  const input = fixture()
  // These opaque sentinel bytes are never parsed as an upstream store or credential format.
  put(join(input.legacyUserData, "unknown.dat"), "upstream sentinel")
  put(join(input.legacyUserData, "opencode.global.dat"), "upstream store sentinel")
  const migration = prepareUserDataMigration(input)
  expect(migration.outcome).toBe("empty")
  expect(existsSync(input.userData)).toBe(false)
  finishUserDataMigration({ ...input, migration })
  expect(readMigrationRecord(input.userData, "user-data", "dev", input.userData)?.outcome).toBe("empty")
  expect(existsSync(join(input.userData, "opencode.global.dat"))).toBe(false)
})

test("boot-created entries do not hide eligible copy; published 1a resumes 1b without copying again", () => {
  const input = fixture()
  put(join(input.legacyUserData, "codepuppy-auth.json"), "opaque encrypted sentinel")
  put(join(input.legacyUserData, "opencode.draft.project.hash.dat"), "draft sentinel")
  put(join(input.legacyUserData, "unknown.dat"), "not whitelisted")
  put(join(input.legacyUserData, "Local Storage", "browser"), "not whitelisted")
  for (const name of ["logs/run/main.log", "engine-scratch-cwd/empty", "Crashpad/dump", "SingletonLock", "state/migrations/placeholder"]) put(join(input.userData, name), "boot")
  expect(hasUserDataContent(input.userData)).toBe(false)
  const migration = prepareUserDataMigration(input)
  expect(migration.outcome).toBe("copied")
  expect(existsSync(migrationMarker(input.userData, "user-data"))).toBe(false)
  expect(JSON.parse(readFileSync(join(migrationDirectory(input.userData), "user-data", "journal.json"), "utf8")).phase).toBe("1a-published")
  expect(existsSync(join(input.userData, "unknown.dat"))).toBe(false)
  expect(existsSync(join(input.userData, "Local Storage"))).toBe(false)
  put(join(input.userData, "opencode.draft.project.hash.dat"), "new target draft")
  put(join(input.legacyUserData, "opencode.draft.project.hash.dat"), "new legacy draft")
  const resumed = prepareUserDataMigration(input)
  finishUserDataMigration({ ...input, migration: resumed })
  expect(readFileSync(join(input.userData, "opencode.draft.project.hash.dat"), "utf8")).toBe("new target draft")
  expect(readFileSync(join(input.legacyUserData, "opencode.draft.project.hash.dat"), "utf8")).toBe("new legacy draft")
  expect(readFileSync(join(migrationDirectory(input.userData), "user-data", "staging", "opencode.draft.project.hash.dat"), "utf8")).toBe("draft sentinel")
  expect(statSync(migrationMarker(input.userData, "user-data")).mode & 0o777).toBe(0o600)
  // Completion must be read before even inspecting a now-unavailable legacy root.
  renameSync(input.legacyUserData, `${input.legacyUserData}.away`)
  expect(prepareUserDataMigration(input).record?.outcome).toBe("copied")
})

test("used target wins; unfinished legacy naming journal is archived and never presented to naming undo", () => {
  const input = fixture()
  put(join(input.legacyUserData, "codepuppy-auth.json"), "opaque encrypted sentinel")
  const journal = join(input.legacyUserData, "codepuppy-naming-migration/journal.json")
  put(journal, JSON.stringify({ v: 1, runId: "fixture", environment: "dev", status: "running", steps: [] }))
  const migration = prepareUserDataMigration(input)
  expect(existsSync(join(input.userData, "codepuppy-naming-migration/journal.json"))).toBe(false)
  expect(JSON.parse(readFileSync(journal, "utf8")).status).toBe("running")
  expect(finishUserDataMigration({ ...input, migration }).notes).toEqual(["legacy-naming-journal-unfinished"])
  const used = fixture()
  put(join(used.userData, "state/engine/used"), "new state")
  put(join(used.legacyUserData, "codepuppy-auth.json"), "legacy")
  expect(prepareUserDataMigration(used).outcome).toBe("existing-target")
  expect(existsSync(join(used.userData, "codepuppy-auth.json"))).toBe(false)
})

test("manifest resumes staging publication with conflicts preserved and target priority", () => {
  const input = fixture()
  put(join(input.legacyUserData, "codepuppy-auth.json"), "opaque encrypted sentinel")
  prepareUserDataMigration(input)
  const journal = join(migrationDirectory(input.userData), "user-data/journal.json")
  const value = JSON.parse(readFileSync(journal, "utf8"))
  value.phase = "1a-staging"
  put(journal, JSON.stringify(value))
  put(join(input.userData, "codepuppy-auth.json"), "target wins")
  expect(prepareUserDataMigration(input).journal?.phase).toBe("1a-published")
  expect(readFileSync(join(input.userData, "codepuppy-auth.json"), "utf8")).toBe("target wins")
  expect(readFileSync(join(migrationDirectory(input.userData), "user-data/staging/codepuppy-auth.json"), "utf8")).toBe("opaque encrypted sentinel")
})

// D24 ③ (engine-config-fence §10): the temporary copy publish makes before its atomic link lives in this migration's own directory
// (inside C1's state/migrations), never beside the target in the desktop root, so a crash mid-publish leaves nothing readable there.
test("D24 ③: user-data publish stages every temporary copy in the migration directory; no .sovereignty-* entry appears in the desktop root", async () => {
  const input = fixture()
  put(join(input.legacyUserData, "codepuppy-auth.json"), "opaque encrypted sentinel")
  put(join(input.legacyUserData, "alpha-pkce.json"), "opaque pkce sentinel")
  put(join(input.legacyUserData, "codepuppy-secrets", "CODEPUPPY_API_KEY"), "FAKE-secret")
  const fs = await import("node:fs")
  const link = fs.linkSync
  const seen: Array<{ from: string; to: string; inRoot: string[] }> = []
  const observed = spyOn(fs, "linkSync").mockImplementation((from, to) => {
    // Observed while the copy exists: every directory a published file lands in, starting at the desktop root.
    const parents = [input.userData, dirname(String(to))]
    seen.push({ from: String(from), to: String(to), inRoot: parents.flatMap(parent => readdirSync(parent).filter(name => name.startsWith(".sovereignty-")).map(name => join(parent, name))) })
    return link(from, to)
  })
  try {
    expect(prepareUserDataMigration(input).outcome).toBe("copied")
  } finally {
    observed.mockRestore()
  }
  const directory = join(migrationDirectory(input.userData), "user-data")
  expect(seen.map(call => call.to).sort()).toEqual([join(input.userData, "alpha-pkce.json"), join(input.userData, "codepuppy-auth.json"), join(input.userData, "codepuppy-secrets", "CODEPUPPY_API_KEY")])
  for (const call of seen) {
    expect(dirname(call.from), call.to).toBe(directory)
    expect(call.inRoot, call.to).toEqual([])
  }
  expect(readdirSync(directory).filter(name => name.startsWith(".sovereignty-"))).toEqual([])
  expect(readFileSync(join(input.userData, "codepuppy-auth.json"), "utf8")).toBe("opaque encrypted sentinel")
})

test("embedded, lexical, canonical and historical credential references remap to lexical target while retired credentials stay out of the new table", () => {
  const input = fixture()
  const alias = `${input.legacyUserData}-alias`
  symlinkSync(input.legacyUserData, alias)
  const target = `${input.userData}-alias`
  mkdirSync(input.userData, { recursive: true })
  symlinkSync(input.userData, target)
  // Fixture is produced by the actual versioned secret writer, not an invented connector payload.
  const version = newMcpSecretVersionId()
  const secret = writeMcpSecretVersioned(input.legacyUserData, "github", version, "TOKEN", "test-only-secret")
  expect(secret.ok).toBe(true)
  // Preserve the historical directory spelling used by the S14 source image.
  renameSync(join(input.legacyUserData, "credentials/mcp"), join(input.legacyUserData, "codepuppy-mcp-secrets"))
  rmdirSync(join(input.legacyUserData, "credentials"))
  const rewrite = credentialRefRemap(alias, target)
  const legacyRef = `{file:${join(alias, "alpha-mcp-secrets", "github", version, "TOKEN")}}`
  const newFile = join(resolve(target), "codepuppy-mcp-secrets", "github", version, "TOKEN")
  expect(rewrite(`Bearer ${legacyRef} suffix`)).toBe(`Bearer {file:${newFile}} suffix`)
  expect(rewrite(`{file:${join(input.legacyUserData, "codepuppy-secrets", "KEY")}}`)).toBe(`{file:${join(target, "codepuppy-secrets", "KEY")}}`)
  expect(rewrite(`{file:${join(alias, "alpha-secrets", "KEY")}}`)).toBe(`{file:${join(target, "codepuppy-secrets", "KEY")}}`)
  expect(rewrite("Bearer plain-token")).toBe("Bearer plain-token")
  expect(rewrite(rewrite(legacyRef))).toBe(rewrite(legacyRef))
  // Remove only our empty target so eligibility, rather than existing-target, selects the actual copy.
  rmSync(target)
  rmSync(input.userData, { recursive: true })
  put(join(input.legacyUserData, "codepuppy-auth.json"), "opaque encrypted sentinel")
  put(join(input.globalRoot, "codepuppy.jsonc"), JSON.stringify({ mcp: { github: { headers: { Authorization: `Bearer ${legacyRef}` } } } }))
  const migration = prepareUserDataMigration({ ...input, legacyUserData: alias })
  finishUserDataMigration({ ...input, legacyUserData: alias, migration })
  const actual = join(input.userData, "codepuppy-mcp-secrets", "github", version, "TOKEN")
  expect(readFileSync(join(input.globalRoot, "codepuppy.jsonc"), "utf8")).toContain(`Bearer {file:${actual}}`)
  const table = readCredentialTable(credentialLayout({ userDataPath: input.userData }).tables)
  expect(Object.keys(table)).not.toContain(actual) // copied legacy package secrets are retired, never imported into the new table
  expect(existsSync(actual)).toBe(true)
})

test("cleared record suppresses import; malformed or mismatched record is not treated as completion", () => {
  const input = fixture()
  put(join(input.legacyUserData, "codepuppy-auth.json"), "old login")
  writeMigrationRecord(input.userData, { v: 1, slice: "user-data", environment: "dev", source: input.legacyUserData, target: input.userData, outcome: "cleared", files: [], notes: [] })
  expect(prepareUserDataMigration(input).record?.outcome).toBe("cleared")
  expect(readdirSync(input.userData)).toEqual(["state"])
  expect(readMigrationRecord(input.userData, "user-data", "prod", input.userData)).toBeUndefined()
  expect(readMigrationRecord(input.userData, "user-data", "dev", `${input.userData}-other`)).toBeUndefined()
})

test("source symlink outside the eligible root fails honestly and never writes source or completion", () => {
  const input = fixture()
  const outside = join(dirname(input.userData), "outside")
  put(outside, "outside sentinel")
  symlinkSync(outside, join(input.legacyUserData, "codepuppy-auth.json"))
  expect(() => prepareUserDataMigration(input)).toThrow("source link escapes")
  expect(readFileSync(outside, "utf8")).toBe("outside sentinel")
  expect(existsSync(migrationMarker(input.userData, "user-data"))).toBe(false)
})

// Historical artifacts are no longer migration inputs; their references stay untouched.
// Runtime readers consume the new snapshot, never this retired directory.
test("retired package settings are not rewritten or admitted by the snapshot reader", () => {
  for (const withDataHome of [true, false]) {
    const input = fixture()
    put(join(input.legacyUserData, "codepuppy-auth.json"), "opaque encrypted sentinel")
    const file = join(input.globalRoot, "ext-store", "bundle--settings", "package-settings.json")
    const settings = { packageId: "local:settings", ...(withDataHome ? { dataHome: join(input.legacyUserData, "data") } : {}), values: { TOKEN: { secret: "private" } }, secretRefs: { private: `{file:${join(input.legacyUserData, "alpha-secrets", "TOKEN")}}` }, versions: {}, mcpVersions: {} }
    expect(validInstalledPluginSettings(settings)).toBe(withDataHome)
    put(file, JSON.stringify(settings))
    finishUserDataMigration({ ...input, migration: prepareUserDataMigration(input) })
    const result = JSON.parse(readFileSync(file, "utf8"))
    expect(result).toEqual(settings)
    expect(readInstalledPluginSettings(input.globalRoot, "bundle--settings")).toBeUndefined()
    expect(validInstalledPluginSettings(result)).toBe(withDataHome)
  }
})

// Fast layer: real files in the existing migration fixture. Auth envelope is the production persist shape.
test("layout cleanup after S14 preserves only R1=1A items and never changes source roots or migration records", () => {
  const input = fixture()
  const encrypted = JSON.stringify({ v: 1, enc: Buffer.from("encrypted fixture bytes").toString("base64") })
  put(join(input.legacyUserData, USER_DATA_LAYOUT.auth), encrypted)
  put(join(input.legacyUserData, USER_DATA_LAYOUT.byokKeys), encrypted)
  put(join(input.legacyUserData, USER_DATA_LAYOUT.envFile), "DEEPSEEK_API_KEY=fixture-only")
  put(join(input.legacyUserData, USER_DATA_LAYOUT.dbBackups, "snapshot.db"), "opaque backup fixture")
  put(join(input.legacyUserData, "default.dat"), "old settings")
  const migration = prepareUserDataMigration(input)
  finishUserDataMigration({ ...input, migration })
  const marker = migrationMarker(input.userData, "user-data")
  const before = readFileSync(marker, "utf8")
  const paths = layoutPaths(input.userData)
  cleanupLegacyLayout({ userDataPath: input.userData, appDataPath: dirname(input.userData), environment: "dev", log: () => {} })
  expect(readFileSync(paths.auth, "utf8")).toBe(encrypted)
  expect(readFileSync(paths.byokKeys, "utf8")).toBe(encrypted)
  expect(readFileSync(paths.envFile, "utf8")).toBe("DEEPSEEK_API_KEY=fixture-only")
  expect(readFileSync(join(paths.backups, "snapshot.db"), "utf8")).toBe("opaque backup fixture")
  expect(readFileSync(marker, "utf8")).toBe(before)
  expect(readFileSync(join(input.legacyUserData, USER_DATA_LAYOUT.auth), "utf8")).toBe(encrypted)
  expect(existsSync(join(input.userData, "default.dat"))).toBe(false)
  expect(existsSync(join(input.userData, USER_DATA_LAYOUT.auth))).toBe(false)
  expect(existsSync(paths.layoutCleanup)).toBe(true)
  put(join(input.userData, "default.dat"), "later marker guard")
  cleanupLegacyLayout({ userDataPath: input.userData, appDataPath: dirname(input.userData), environment: "dev", log: () => {} })
  expect(readFileSync(join(input.userData, "default.dat"), "utf8")).toBe("later marker guard")
})

test("layout cleanup deletes plain login forms and a preexisting package database suppresses cleanup", () => {
  const input = fixture()
  put(join(input.userData, USER_DATA_LAYOUT.auth), JSON.stringify({ v: 1, plain: "retired-refresh" }))
  cleanupLegacyLayout({ userDataPath: input.userData, appDataPath: dirname(input.userData), environment: "dev", log: () => {} })
  expect(existsSync(layoutPaths(input.userData).auth)).toBe(false)
  expect(existsSync(join(input.userData, USER_DATA_LAYOUT.auth))).toBe(false)
  rmSync(layoutPaths(input.userData).layoutCleanup)
  put(layoutPaths(input.userData).packagesDb, "opaque existing database")
  put(join(input.userData, "default.dat"), "db guard")
  cleanupLegacyLayout({ userDataPath: input.userData, appDataPath: dirname(input.userData), environment: "dev", log: () => {} })
  expect(readFileSync(join(input.userData, "default.dat"), "utf8")).toBe("db guard")
})

test.each(["fence-workspaces/prod.json", "custom-providers/prod.json", "project-trust/prod.json", "egress-grants/sites.prod.json", "unknown-entry"])("layout cleanup retains a sibling channel and shared CAS while %s remains", (entry) => {
  const input = fixture()
  const appData = dirname(input.userData)
  const base = join(appData, "codepuppy-state")
  for (const env of ["dev", "beta", "prod"]) mkdirSync(join(base, "env", env), { recursive: true })
  put(join(base, "cas", "blob"), "shared cache")
  put(join(base, entry), "preserved other channel")
  put(join(base, "env", "dev", "codepuppy.jsonc"), "current channel")
  put(join(base, "egress-grants", "passes.dev.jsonl"), "current channel passes")
  mkdirSync(input.userData, { recursive: true })
  cleanupLegacyLayout({ userDataPath: input.userData, appDataPath: appData, environment: "dev", log: () => {} })
  expect(readFileSync(join(base, entry), "utf8")).toBe("preserved other channel")
  expect(existsSync(join(base, "env"))).toBe(false)
  expect(existsSync(join(base, "egress-grants", "passes.dev.jsonl"))).toBe(false)
  expect(readFileSync(join(base, "cas", "blob"), "utf8")).toBe("shared cache")
  if (entry === "unknown-entry") return
  rmSync(layoutPaths(input.userData).layoutCleanup)
  cleanupLegacyLayout({ userDataPath: input.userData, appDataPath: appData, environment: "prod", log: () => {} })
  expect(existsSync(base)).toBe(false)
})
