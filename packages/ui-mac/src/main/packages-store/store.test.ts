import { packageInstallChannel } from "../../../../ext/host/shared/package-install-metadata"
import { readPackageAllowSet } from "../../../../ext/src/gen-skill-paths"
import { allInstalledPluginPackages } from "../../../../ext/src/plugin-package-skills"
import { packageComponentId, packageKey } from "./names"
import { afterEach, expect, test } from "bun:test"
import { chmodSync, existsSync, mkdtempSync, mkdirSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { DatabaseSync } from "node:sqlite"
import { layoutPaths } from "../../../../ext/host/main/user-data-layout"
import { openPackagesStore, PackagesStoreError, type AfterCommit, type PackagesStore, type Writer } from "./index"
import { installPackage, uninstallPackage, setPackageState, setComponentState, packageScope, exactComponentNames, isPackageReadyToEnable, upgradePreservingPreferences, hasPreinstalledTombstone } from "./packages"
import { PACKAGES_DB_VERSION, PACKAGES_MIGRATIONS, PACKAGES_SCHEMA } from "./schema"
import { extensionRuntimeSnapshot, onRuntimeSnapshotWritten, writeRuntimeSnapshot } from "./snapshot"
import { runtimeSnapshotCache, skillProjectionLeaf } from "../../../../ext/host/shared/extension-runtime-snapshot-read"
import { captureFixture, captureStandardFixture, captureWholeFixture } from "../../../../ext/test-fixtures/plugin-helper/fixture"
import githubRegistry from "../../../../ext/test-fixtures/plugin-helper/registry/github-registry-version.json"
import { convertMcpServerDefinition, convertPluginTree, KERNEL_REVISION, pluginText, pluginTreeDigest, sha256Hex, type EntryV2, type PluginPackageV2 } from "@codepuppy/kernel"
import { materializePackageTree, recordPackageFiles } from "./trees"
import { nativePackageFixture } from "../../../test-fixtures/catalog-v2/fixture"
import { credentialLayout, readCredentialTable } from "../../../../ext/host/main/codepuppy-secret-files"
import { resolveConnectorLeaf } from "@opencode/util/codepuppy-credentials"

const roots: string[] = []
const stores: PackagesStore[] = []
afterEach(async () => {
  for (const store of stores.splice(0)) {
    await store.mutate("uninstall", async () => {}, (db) => { db.prepare("DELETE FROM packages").run(); return { value: undefined, afterCommit: [{ kind: "gc" }] } }).catch((cause: unknown) => {
      if (!(cause instanceof PackagesStoreError) || cause.code !== "closed") throw cause
    })
    await store.close()
  }
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true })
})
function fixture(overrides: Partial<Parameters<typeof openPackagesStore>[0]> = {}) {
  const root = mkdtempSync(join(tmpdir(), "packages-store-"))
  roots.push(root)
  const events: string[] = []
  const store = openPackagesStore({
    userDataPath: root, pluginDataHome: join(root, "engine-data"), credentialPush: async () => { events.push("credentials") },
    runtimeSnapshot: () => { events.push("snapshot") }, engineProjection: () => { events.push("engine") },
    projectProjection: () => { events.push("project") }, engineReload: () => { events.push("reload") }, log: (line) => events.push(line), ...overrides,
  })
  stores.push(store)
  store.recover()
  events.length = 0
  return { root, store, events, paths: layoutPaths(root) }
}
function insert(db: Writer, id = "created:sample", digest = "sha256:" + "a".repeat(64)) {
  return Number(db.prepare(`INSERT INTO packages (package_id, scope, scope_key, manifest_json, manifest_digest,
    materialization, content_digest, generation, desired_state, installed_at, updated_at)
    VALUES (?, 'global', '', '{"risk":{"hostCode":false}}', 'manifest', 'copy', ?, 1, 'enabled', 'now', 'now')`).run(id, digest).lastInsertRowid)
}
function component(db: Writer, pkg: number, kind: string, runtime: string | null = null) {
  db.prepare(`INSERT INTO components (pkg, scope, scope_key, kind, name, entry_id, component_digest, runtime_digest, policy_resources_json)
    VALUES (?, 'global', '', ?, ?, ?, 'component', ?, ?)`).run(pkg, kind, kind, kind, runtime, kind === "opencode-plugin" ? "[]" : null)
}
/** A copied package of plain skills; same id with another version or skill list is an update. */
function skillPackage(id: string, version: string, names: string[]) {
  const invocation = { fork: false, userInvocable: true, implicitInvocation: true, allowedTools: [], deniedTools: [], arguments: [], argumentSyntax: "literal" as const, paths: [], preloadSkills: [] }
  const files = new Map(names.map(name => ["skills/" + name + "/SKILL.md", new TextEncoder().encode(`---\nname: ${name}\ndescription: ${name} ${version}\n---\nSkill ${name} at ${version}.\n`)]))
  const entries: EntryV2[] = names.map(name => ({ id: "skill:" + name, kind: "skill", sourceName: name, sourcePath: "skills/" + name + "/SKILL.md", directory: "skills/" + name, instruction: pluginText(`Skill ${name} at ${version}.`, "instruction"), invocation, display: {}, dependencies: [], mcpDependencies: [] }))
  const tree = [...files].map(([path, bytes]) => ({ kind: "file" as const, path, mode: 0o644, bytes: bytes.length, digest: `sha256:${sha256Hex(bytes)}` as const }))
  const manifest: PluginPackageV2 = { schema: "codepuppy.plugin-package.v2", id, provider: "bundled", name: id.slice(id.indexOf(":") + 1), version, source: { kind: "created", locator: id }, entries, secrets: [], diagnostics: [], ownership: { authored: "test fixture", curated: false, distributed: "codepuppy", supportTier: "first-party" }, requires: { kernelRevision: KERNEL_REVISION }, risk: { hostCode: false }, materialization: "copy", tree, treeDigest: pluginTreeDigest(tree) }
  return { manifest, readFile: async (path: string) => files.get(path)! }
}
const actions: AfterCommit[] = [{ kind: "gc" }, { kind: "engine-reload", scope: "global" }, { kind: "engine-projection" }, { kind: "runtime-snapshot" }, { kind: "credential-push" }, { kind: "project-projection", scopeKey: "project" }]

test("private WAL database opens with the combined initial schema and never recreates an unknown version", async () => {
  const f = fixture()
  for (const file of [f.paths.packagesDb, f.paths.packagesDb + "-wal", f.paths.packagesDb + "-shm"]) {
    expect(statSync(file).mode & 0o777).toBe(0o600)
    chmodSync(file, 0o644)
  }
  expect(statSync(f.paths.state).mode & 0o777).toBe(0o700)
  expect(f.store.read((db) => db.prepare("PRAGMA user_version").get()?.user_version)).toBe(PACKAGES_DB_VERSION)
  expect(f.store.read((db) => db.prepare("PRAGMA synchronous").get()?.synchronous)).toBe(2)
  expect(f.store.read((db) => db.prepare("PRAGMA foreign_keys").get()?.foreign_keys)).toBe(1)
  expect(f.store.read((db) => db.prepare("PRAGMA busy_timeout").get()?.timeout)).toBe(5000)
  await f.store.close()
  const reopened = openPackagesStore({ userDataPath: f.root, pluginDataHome: join(f.root, "engine-data"), credentialPush: async () => {}, runtimeSnapshot: () => {}, engineProjection: () => {}, projectProjection: () => {}, engineReload: () => {}, log: () => {} })
  stores.push(reopened)
  reopened.recover()
  for (const file of [f.paths.packagesDb, f.paths.packagesDb + "-wal", f.paths.packagesDb + "-shm"]) expect(statSync(file).mode & 0o777).toBe(0o600)
  await reopened.close()
  const raw = new DatabaseSync(f.paths.packagesDb)
  raw.exec("PRAGMA user_version = 42")
  raw.close()
  expect(() => openPackagesStore({ userDataPath: f.root, pluginDataHome: join(f.root, "engine-data"), credentialPush: async () => {}, runtimeSnapshot: () => {}, engineProjection: () => {}, projectProjection: () => {}, engineReload: () => {}, log: () => {} })).toThrow("version 42")
  const unchanged = new DatabaseSync(f.paths.packagesDb)
  expect(unchanged.prepare("PRAGMA user_version").get()?.user_version).toBe(42)
  expect(unchanged.prepare("SELECT name FROM sqlite_master WHERE name = 'host_code_attempts'").get()?.name).toBe("host_code_attempts")
  unchanged.close()
})

// Module layer: OR-DB1 upgrades a version-one ledger in place; every step is idempotent on its own tables.
test("a version-one ledger gains the preinstall column and tombstones without losing rows, and reopening changes nothing", async () => {
  const root = mkdtempSync(join(tmpdir(), "packages-store-v1-"))
  roots.push(root)
  const paths = layoutPaths(root)
  mkdirSync(paths.state, { recursive: true, mode: 0o700 })
  const versionOne = PACKAGES_SCHEMA.replace(/\n  preinstalled INTEGER[^\n]*/, "").replace(/CREATE TABLE preinstalled_tombstones \([^;]*\);\n/, "")
  expect(versionOne).not.toContain("preinstalled")
  const raw = new DatabaseSync(paths.packagesDb)
  raw.exec(versionOne)
  insert(raw)
  raw.close()
  const ledger = () => {
    const store = openPackagesStore({ userDataPath: root, pluginDataHome: join(root, "engine-data"), credentialPush: async () => {}, runtimeSnapshot: () => {}, engineProjection: () => {}, projectProjection: () => {}, engineReload: () => {}, log: () => {} })
    stores.push(store)
    store.recover()
    return {
      store,
      version: store.read(db => db.prepare("PRAGMA user_version").get()?.user_version),
      rows: store.read(db => db.prepare("SELECT package_id, preinstalled FROM packages").all()),
      tombstones: store.read(db => db.prepare("SELECT count(*) AS n FROM preinstalled_tombstones").get()?.n),
    }
  }
  const first = ledger()
  expect(first).toMatchObject({ version: PACKAGES_DB_VERSION, rows: [{ package_id: "created:sample", preinstalled: 0 }], tombstones: 0 })
  await first.store.close()
  const second = ledger()
  expect(second).toMatchObject({ version: PACKAGES_DB_VERSION, rows: [{ package_id: "created:sample", preinstalled: 0 }], tombstones: 0 })
  await second.store.close()
  const again = new DatabaseSync(paths.packagesDb)
  try { for (const step of PACKAGES_MIGRATIONS) { step(again); step(again) } }
  finally { again.close() }
})

test("symlink nodes and S17 constraints reject invalid rows in the same atomic commit", async () => {
  const f = fixture()
  await f.store.mutate("install", async () => {}, (db) => {
    const pkg = insert(db)
    component(db, pkg, "cloud")
    db.prepare("INSERT INTO package_files (content_digest,path,kind,target) VALUES (?, 'link', 'symlink', 'binary')").run("sha256:" + "a".repeat(64))
    return { value: pkg, afterCommit: [] }
  })
  expect(f.store.read((db) => db.prepare("SELECT mode, target FROM package_files").get())).toEqual({ mode: null, target: "binary" })
  for (const sql of [
    "INSERT INTO package_files VALUES ('x', 'bad', 'symlink', 420, NULL, NULL, 'target')",
    "INSERT INTO package_files VALUES ('x', 'bad', 'file', 420, 1, 'digest', 'target')",
    "INSERT INTO components (pkg,scope,scope_key,kind,name,entry_id,component_digest) VALUES (1,'global','','opencode-plugin','bad','bad','bad')",
    "INSERT INTO grants VALUES (1,'host-code','now','manifest',NULL)",
    "INSERT INTO host_code_attempts VALUES ('attempt',1,'entry','/project',1,'digest','now','unknown')",
    "INSERT INTO tx_log (tx_id,op,state,created_at) VALUES ('old','report-crash','prepared','now')",
    "INSERT INTO channel_state VALUES ('channel:stable',1,'digest','later','now',NULL,NULL)",
  ]) await expect(f.store.mutate("save-config", async () => {}, (db) => { db.prepare(sql).run(); return { value: undefined, afterCommit: [] } })).rejects.toThrow()
  await expect(f.store.mutate("install", async () => {}, (db) => {
    const pkg = insert(db, "created:invalid")
    component(db, pkg, "opencode-plugin") // Cross-table copy invariant, beyond SQLite CHECK.
    return { value: pkg, afterCommit: [] }
  })).rejects.toMatchObject({ code: "integrity" })
  expect(f.store.read((db) => db.prepare("SELECT count(*) AS n FROM packages").get()?.n)).toBe(1)
})

test("queue holds through credential acknowledgement, projections, reload and done; close drains queued work", async () => {
  const ack = Promise.withResolvers<void>()
  const entered = Promise.withResolvers<void>()
  const f = fixture({ credentialPush: async () => { entered.resolve(); await ack.promise } })
  const first = f.store.mutate("install", async () => {}, (db) => ({ value: insert(db), afterCommit: actions }))
  await entered.promise
  const second = f.store.mutate("uninstall", async () => { f.events.push("prepare-second") }, (db) => {
    db.prepare("DELETE FROM packages").run()
    return { value: undefined, afterCommit: [{ kind: "gc" }] }
  })
  const close = f.store.close()
  await expect(f.store.mutate("install", async () => {}, () => ({ value: 0, afterCommit: [] }))).rejects.toMatchObject({ code: "closed" })
  expect(f.events).toEqual([])
  ack.resolve()
  await Promise.all([first, second, close])
  expect(f.events).toEqual(["snapshot", "engine", "project", "reload", "prepare-second"])
  const raw = new DatabaseSync(f.paths.packagesDb)
  expect(raw.prepare("SELECT state FROM tx_log").all().map((row) => row.state)).toEqual(["done", "done"])
  expect(raw.prepare("SELECT count(*) AS n FROM packages").get()?.n).toBe(0)
  raw.close()
  expect(() => f.store.read(() => 1)).toThrow("closed")
})

test("registered credentials precede mkdir, and abort restores a sealed staging tree before removing it", async () => {
  const f = fixture()
  await expect(f.store.mutate("install", async (tx) => {
    const secret = join(f.paths.packageSecrets, "key", tx.txId)
    expect(() => tx.registerSecretDir(join(f.paths.packageSecrets, "key", "wrong"))).toThrow("credential directory")
    tx.registerSecretDir(secret)
    expect(f.store.read((db) => db.prepare("SELECT prepared_secret_dirs_json FROM tx_log").get()?.prepared_secret_dirs_json)).toBe(JSON.stringify([secret]))
    expect(existsSync(secret)).toBe(false)
    mkdirSync(secret, { recursive: true, mode: 0o700 })
    writeFileSync(join(secret, "token"), "fixture-value", { mode: 0o600 })
    mkdirSync(join(tx.dir, "sealed"))
    writeFileSync(join(tx.dir, "sealed", "file"), "sample", { mode: 0o444 })
    chmodSync(join(tx.dir, "sealed"), 0o555)
    chmodSync(tx.dir, 0o555)
    throw Error("prepare failed")
  }, () => ({ value: 0, afterCommit: [] }))).rejects.toThrow("prepare failed")
  const row = f.store.read((db) => db.prepare("SELECT * FROM tx_log").get())!
  expect(row.state).toBe("aborted")
  expect(existsSync(String(row.staging_dir))).toBe(false)
  expect(existsSync((JSON.parse(String(row.prepared_secret_dirs_json)) as string[])[0]!)).toBe(false)
})

test("content and runtime trees use the same live-reference union in node cleanup and GC", async () => {
  const f = fixture()
  const content = "a".repeat(64), runtime = "b".repeat(64), dead = "c".repeat(64)
  for (const root of [f.paths.packages, f.paths.runtime]) for (const digest of [content, runtime, dead]) {
    mkdirSync(join(root, digest), { recursive: true })
    writeFileSync(join(root, digest, "file"), "sample", { mode: 0o444 })
    chmodSync(join(root, digest), 0o555)
  }
  await f.store.mutate("install", async () => {}, (db) => {
    const pkg = insert(db)
    db.prepare("UPDATE packages SET manifest_json = '{\"risk\":{\"hostCode\":true}}', source_key = 'source' WHERE pkg = ?").run(pkg)
    component(db, pkg, "opencode-plugin", "sha256:" + runtime)
    db.prepare("INSERT INTO grants (pkg,capability,granted_at,manifest_digest,source_key) VALUES (?,'host-code','now','manifest','source')").run(pkg)
    for (const digest of [content, runtime, dead]) db.prepare("INSERT INTO package_files (content_digest,path,kind,mode) VALUES (?,'file','file',420)").run("sha256:" + digest)
    return { value: pkg, afterCommit: [{ kind: "gc" }] }
  })
  for (const root of [f.paths.packages, f.paths.runtime]) {
    expect(readFileSync(join(root, content, "file"), "utf8")).toBe("sample")
    expect(existsSync(join(root, runtime))).toBe(true)
    expect(existsSync(join(root, dead))).toBe(false)
  }
  expect(f.store.read((db) => db.prepare("SELECT content_digest FROM package_files ORDER BY content_digest").all().map((row) => row.content_digest))).toEqual(["sha256:" + content, "sha256:" + runtime])
  await f.store.mutate("uninstall", async () => {}, (db) => { db.prepare("DELETE FROM packages").run(); return { value: undefined, afterCommit: [{ kind: "gc" }] } })
  for (const root of [f.paths.packages, f.paths.runtime]) for (const digest of [content, runtime]) expect(existsSync(join(root, digest))).toBe(false)
})

test("recorded agent and MCP payload install and uninstall atomically with isolated per-consumer credentials", async () => {
  const f = fixture()
  // Recorded upstream archives + registry response, pinned by plugin-helper/*/provenance.json.
  const capture = await captureStandardFixture("claude:feature-dev")
  const identity = { id: "claude-code:ledger-sample", ownership: { authored: "recorded upstream", curated: false, distributed: "third-party" as const, supportTier: "community" as const } }
  const agent = await convertPluginTree(capture, identity)
  const registry = convertMcpServerDefinition(githubRegistry.server, { kind: "mcp-registry", locator: "https://registry.modelcontextprotocol.io" }, identity)
  if (agent.package.materialization !== "copy" || registry.package.materialization !== "copy") throw Error("Expected copied fixture")
  const need = registry.package.secrets[0]!
  expect(need).toBeDefined()
  const bytes = new Map<string, Uint8Array>()
  for (const node of agent.package.tree) if (node.kind === "file") bytes.set(node.path, agent.replacements.get(node.path) ?? await capture.readFile(node.path))
  for (const [path, value] of registry.replacements) bytes.set(path, value)
  const tree = [...agent.package.tree, ...registry.package.tree, { kind: "symlink" as const, path: "definition-link", target: registry.package.tree[0]!.path }]
  const originalMcp = registry.package.entries.find(entry => entry.kind === "mcp")!
  if (originalMcp.kind !== "mcp") throw Error("Expected registry MCP")
  const optionMcp = { ...originalMcp, id: originalMcp.id + "-option", sourceName: originalMcp.sourceName + "-option",
    ...(originalMcp.transport === "stdio" ? { environment: { TOKEN: [{ option: "token" }] } } : { headers: { Authorization: [{ option: "token" }] } }) }
  const manifest: PluginPackageV2 = { ...agent.package, entries: [...agent.package.entries, ...registry.package.entries, optionMcp], tree, treeDigest: pluginTreeDigest(tree), secrets: registry.package.secrets,
    // Controlled package option consumer of the recorded registry need exercises the shared-secret branch.
    options: { token: { type: "string", title: "Token", description: "Token", required: true, sensitive: true, default: { secret: need.id } } },
  }
  const credentials = new Map(registry.package.secrets.map((need) => [need.id, "fixture-credential-value"]))
  await installPackage(f.store, f.root, { manifest, scope: "global", readFile: async (path) => bytes.get(path)!, secrets: credentials, options: { token: { secret: need.id } } })
  const snapshot = f.store.read((db) => extensionRuntimeSnapshot(db, f.root, "/engine-data"))
  const pkg = snapshot.packages[0]!
  const mcp = pkg.entries.find((entry) => entry.entry.kind === "mcp")!
  expect(pkg.secretRefs[need.id]).toContain(f.paths.packageSecrets + "/")
  const secretRows = f.store.read((db) => db.prepare("SELECT credential_path FROM package_secrets WHERE secret_id = ?").all(need.id))
  expect(secretRows).toHaveLength(3)
  const optionHost = pkg.entries.find(item => item.entry.id === optionMcp.id)!.hostName!
  expect(secretRows.some(row => String(row.credential_path).includes("/" + optionHost + "/"))).toBe(true)
  const connector = secretRows.find((row) => String(row.credential_path).startsWith(f.paths.mcpSecrets + "/"))!
  expect(String(connector.credential_path)).toContain("/" + mcp.hostName + "/")
  const table = readCredentialTable(credentialLayout({ userDataPath: f.root }).tables)
  const loaded = resolveConnectorLeaf({ server: mcp.hostName!, leaf: { headers: { token: `{file:${connector.credential_path}}` } }, table, isStoreTarget: () => true, readFile: () => { throw Error("Must use credential table") } })
  expect(loaded).toEqual({ headers: { token: "fixture-credential-value" } })
  const rejected = resolveConnectorLeaf({ server: pkg.name, leaf: { headers: { token: pkg.secretRefs[need.id] } }, table, isStoreTarget: () => true, readFile: () => { throw Error("Must not read package credentials") } })
  expect(rejected).toEqual({ headers: { token: "" } })
  f.store.read((db) => writeRuntimeSnapshot(db, f.root, join(f.root, "engine-data")))
  expect(readFileSync(f.paths.runtimeSnapshot, "utf8")).not.toContain("fixture-credential-value")
  expect(f.store.read((db) => db.prepare("SELECT * FROM package_files WHERE kind = 'symlink'").get()?.mode)).toBe(null)
  expect(pkg.entries.some((entry) => entry.entry.kind === "agent")).toBe(true)
  // App-owned record shape from package-codepuppy-connection.test.ts; uninstall releases only this package's bindings.
  const connection = { schema: "codepuppy.connection-record.v1", connectionId: "c-" + "a".repeat(32), handlerId: "test-handler", serviceId: "example", accountLabel: "fixture account", reuseKey: "fixture-account", state: "ready", packageBindings: [packageComponentId(manifest.id, "", manifest.entries.find(entry => entry.kind === "agent")!.id), packageComponentId(manifest.id, "", originalMcp.id), "mcp:other"], createdAt: "2026-07-31T00:00:00.000Z", updatedAt: "2026-07-31T00:00:00.000Z" }
  await f.store.mutate("save-config", async () => {}, db => { db.prepare("INSERT INTO connections (connection_id,record_json) VALUES (?,?)").run(connection.connectionId, JSON.stringify(connection)); return { value: undefined, afterCommit: [] } })
  expect(await uninstallPackage(f.store, manifest.id, "global")).toEqual({ removed: true })
  const remaining = f.store.read(db => JSON.parse(String(db.prepare("SELECT record_json FROM connections").get()!.record_json)))
  expect(remaining.packageBindings).toEqual(["mcp:other"])
  expect(remaining.state).toBe("ready")
  expect(f.store.read(db => db.prepare("SELECT count(*) AS total FROM tx_log WHERE op = 'uninstall'").get()?.total)).toBe(1)

  expect(f.store.read((db) => db.prepare("SELECT count(*) AS n FROM components").get()?.n)).toBe(0)
  expect(existsSync(pkg.packageRoot)).toBe(false)
  expect(f.events.some((line) => line.includes("config busy"))).toBe(false)
})

// Module layer: source names belong to their packages; the installed engine name owns collision checks.
test("different packages keep distinct installed component names for the same source name", async () => {
  const f = fixture()
  const capture = await captureStandardFixture("claude:feature-dev")
  const converted = await convertPluginTree(capture, { id: "local:first", ownership: { authored: "recorded upstream", curated: false, distributed: "third-party", supportTier: "community" } })
  const second: PluginPackageV2 = { ...converted.package, id: "local:second", entries: converted.package.entries.map(entry => entry.kind === "agent" ? { ...entry, instruction: [...entry.instruction, "\nPackage-specific instruction."] } : entry) }
  for (const manifest of [converted.package, second]) await installPackage(f.store, f.root, { manifest, scope: "global", readFile: async file => converted.replacements.get(file) ?? capture.readFile(file) })
  const snapshot = f.store.read(db => extensionRuntimeSnapshot(db, f.root, "/engine-data"))
  expect(snapshot.packages).toHaveLength(2)
  const names = snapshot.packages.map(pkg => pkg.entries.find(item => item.entry.kind === "agent")!.hostName)
  expect(new Set(names).size).toBe(2)
  const persisted = f.store.read(db => db.prepare("SELECT name FROM components WHERE kind = 'agent'").all().map(row => row.name))
  expect(persisted).toContain(names[0])
  expect(persisted).toContain(names[1])
})

test("process exits at every durable boundary recover the whole old or new revision and collect sealed staging", async () => {
  for (const phase of ["begin", "register-before", "register-after", "mkdir", "secret", "prepare", "materialize", "commit", "after-commit", "reinstall", "official"]) {
    const f = fixture()
    await f.store.close()
    const child = Bun.spawn([process.execPath, new URL("./crash.cases.ts", import.meta.url).pathname, f.root, phase], { stdout: "ignore", stderr: "pipe" })
    expect(await child.exited, await new Response(child.stderr).text()).not.toBe(0)
    const reopened = openPackagesStore({ userDataPath: f.root, pluginDataHome: join(f.root, "engine-data"), credentialPush: async () => { throw Error("Recovery must not push credentials") }, runtimeSnapshot: (db) => {
      mkdirSync(f.paths.engine, { recursive: true })
      writeFileSync(f.paths.runtimeSnapshot, JSON.stringify(db.prepare("SELECT package_id FROM packages").all()))
    }, engineProjection: () => {}, projectProjection: () => {}, engineReload: () => { throw Error("Recovery must not reload engine") }, log: () => {} })
    stores.push(reopened)
    const report = reopened.recover()
    const committed = ["commit", "after-commit", "reinstall"].includes(phase)
    expect(reopened.read((db) => db.prepare("SELECT count(*) AS n FROM packages").get()?.n)).toBe(committed ? 1 : 0)
    expect(report.aborted.length).toBe(committed ? 0 : 1)
    expect(report.completed.length).toBe(phase === "reinstall" ? 2 : committed ? 1 : 0)
    expect(readdirSync(f.paths.staging)).toEqual([])
    for (const root of [f.paths.connectorSecrets, f.paths.connectors]) {
      const parent = join(root, "dbhub-readonly")
      if (existsSync(parent)) expect(readdirSync(parent)).toEqual([])
    }
    const secretDirs = existsSync(join(f.paths.packageSecrets, "key")) ? readdirSync(join(f.paths.packageSecrets, "key")) : []
    expect(secretDirs).toHaveLength(committed ? 1 : 0)
    const contentDirs = existsSync(f.paths.packages) ? readdirSync(f.paths.packages) : []
    expect(contentDirs).toHaveLength(committed ? 1 : 0)
    expect(JSON.parse(readFileSync(f.paths.runtimeSnapshot, "utf8"))).toHaveLength(committed ? 1 : 0)
  }
})

test.skipIf(process.platform === "win32")("sealed copied executable can launch and reuse requires unchanged bytes and modes", async () => {
  const f = fixture()
  // Actual executable script from the pinned upstream plugin-dev archive; no source bytes changed.
  const script = "skills/agent-development/scripts/validate-agent.sh"
  const capture = await captureWholeFixture("plugin-dev", (path) => path === script)
  if (capture.materialization !== "copy") throw Error("Expected copied fixture")
  const bytes = await capture.readFile(script)
  const tree = capture.nodes
  const root = await f.store.mutate("install", (tx) => materializePackageTree({ tx, userDataPath: f.root, kind: "packages", tree, readFile: async () => bytes }), (db, prepared) => {
    insert(db, "created:executable", prepared.digest)
    recordPackageFiles(db, prepared.digest, tree)
    return { value: prepared.root, afterCommit: [] }
  })
  expect(statSync(root).mode & 0o777).toBe(0o555)
  expect(statSync(join(root, script)).mode & 0o777).toBe(0o555)
  const child = Bun.spawn([join(root, script)], { stdout: "pipe", stderr: "pipe" })
  expect(await child.exited).toBe(1)
  expect(await new Response(child.stdout).text()).toContain("Usage:")
  chmodSync(join(root, script), 0o755)
  await expect(f.store.mutate("update", (tx) => materializePackageTree({ tx, userDataPath: f.root, kind: "packages", tree, readFile: async () => bytes }), () => ({ value: 0, afterCommit: [] }))).rejects.toMatchObject({ code: "integrity" })
})

test("host-code snapshots require digest and source-bound consent and updates preserve quarantine", async () => {
  const f = fixture()
  const capture = await captureFixture("superpowers", {}, "opencode")
  const converted = await convertPluginTree(capture, { id: "opencode:superpowers", ownership: { authored: "obra", curated: false, distributed: "third-party", supportTier: "community" } })
  const manifest = converted.package
  if (manifest.materialization !== "copy") throw Error("Expected copied fixture")
  const readFile = async (path: string) => converted.replacements.get(path) ?? await capture.readFile(path)
  const policyResources = new Map(manifest.entries.filter((entry) => entry.kind === "opencode-plugin").map((entry) => [entry.id, [manifest.source.locator]]))
  const hostCode = { sourceKey: "git:obra/superpowers", policyResources, runtime: { tree: manifest.tree, readFile } }
  const install = (grants?: string[], sourceKey = hostCode.sourceKey) => installPackage(f.store, f.root, { manifest, scope: "global", readFile, hostCode: { ...hostCode, sourceKey }, grants })
  const snapshot = () => f.store.read((db) => extensionRuntimeSnapshot(db, f.root, "/engine-data"))
  await installPackage(f.store, f.root, { manifest, scope: "global", readFile })
  expect(snapshot().packages[0]!.hostCode).toBe(false)
  expect(snapshot().packages[0]!.entries.some(item => item.entry.kind === "opencode-plugin")).toBe(false)
  expect(snapshot().packages[0]!.entries.length).toBeGreaterThan(0)
  expect(f.store.read(db => db.prepare("SELECT enabled, runtime_digest FROM components WHERE kind = 'opencode-plugin'").all()).every(row => row.enabled === 0 && row.runtime_digest === null)).toBe(true)
  const { setPackageState } = await import("./packages")
  await setPackageState(f.store, f.root, manifest.id, "global", false)
  expect(snapshot().packages[0]!.entries.every(item => !item.enabled)).toBe(true)
  await expect(setPackageState(f.store, f.root, manifest.id, "global", true)).rejects.toThrow("consent-required")
  expect(snapshot().packages[0]!.entries.every(item => !item.enabled)).toBe(true)
  expect(f.store.read(db => db.prepare("SELECT enabled FROM components WHERE kind = 'opencode-plugin'").all()).every(row => row.enabled === 0)).toBe(true)
  await expect(f.store.mutate("set-state", async () => {}, db => {
    db.prepare("UPDATE components SET enabled = 1 WHERE kind = 'opencode-plugin'").run()
    return { value: undefined, afterCommit: [] }
  })).rejects.toThrow("host-code")
  await install(["host-code"])
  const binding = snapshot().packages[0]!.entries.find((entry) => entry.entry.kind === "opencode-plugin")!.hostCode!
  expect(binding.materialization).toBe("copy")
  if (binding.materialization !== "copy") throw Error("Expected runtime tree")
  expect(binding.runtimeRoot).toStartWith(f.paths.runtime + "/")
  expect(binding.loadTarget).toStartWith(binding.runtimeRoot + "/.entries/")
  expect(binding.runtimeRoot).not.toStartWith(snapshot().packages[0]!.packageRoot + "/")
  await f.store.mutate("host-code-quarantine", async () => {}, (db) => {
    db.prepare("UPDATE components SET crash_count = 1, tripped_at = 'now', trip_reason = 'load-failed' WHERE kind = 'opencode-plugin'").run()
    return { value: undefined, afterCommit: [] }
  })
  await install()
  expect(snapshot().packages[0]!.entries.filter((entry) => entry.entry.kind === "opencode-plugin").every((entry) => entry.tripped)).toBe(true)
  expect(snapshot().packages[0]!.grants).toContain("host-code")
  await install(undefined, "git:another/source")
  expect(snapshot().packages[0]!.hostCode).toBe(false)
  expect(snapshot().packages[0]!.entries.some(item => item.entry.kind === "opencode-plugin")).toBe(false)
  const native = { ...manifest, id: "opencode:native-only", entries: manifest.entries.filter(entry => entry.kind === "opencode-plugin") }
  await installPackage(f.store, f.root, { manifest: native, scope: "global", readFile })
  expect(snapshot().packages.some(pkg => pkg.packageId === native.id)).toBe(false)
})

// Integration: recorded agentforce plugin defaults, used by BR-25's lead-agent invocation.
// DESIGN-v033-plugins-preview-office §4.7 / R10:安装元数据在 installPackage 一处按键合并;切到目录渠道时去掉来源检出的两个键。
test("installation metadata merges key by key; a catalog channel drops the source checkout facts", async () => {
  const f = fixture()
  const { manifest, readFile } = skillPackage("created:channel", "1.0.0", ["one"])
  const input = { manifest, scope: "global" as const, readFile }
  const read = () => f.store.read(db => JSON.parse(String(db.prepare("SELECT install_metadata_json FROM packages").get()!.install_metadata_json)))
  const commandSource = { command: "fixture-command", resolvedRoot: "/source", mode: "copy" as const, identity: manifest.materialization === "copy" ? manifest.treeDigest : "" }
  await installPackage(f.store, f.root, { ...input, installMetadata: { commandSource, mcpVersions: { "mcp:x": "1.2.3" } } })
  const source = { kind: "created" as const }
  await installPackage(f.store, f.root, { ...input, installMetadata: { installChannel: { kind: "source", source } } })
  expect(read()).toEqual({ commandSource, mcpVersions: { "mcp:x": "1.2.3" }, installChannel: { kind: "source", source } })
  await installPackage(f.store, f.root, { ...input, installMetadata: { installChannel: { kind: "catalog", catalogId: "created:channel" } } })
  expect(read()).toEqual({ mcpVersions: { "mcp:x": "1.2.3" }, installChannel: { kind: "catalog", catalogId: "created:channel" } })
  await expect(installPackage(f.store, f.root, { ...input, installMetadata: { installChannel: { kind: "mirror" } } as never })).rejects.toThrow("metadata")
  await expect(installPackage(f.store, f.root, { ...input, installMetadata: { installChannel: { kind: "source", source: { kind: "folder" } } } as never })).rejects.toThrow("metadata")
  // 读侧分类:有渠道看渠道;缺渠道的旧行,目录清单来的(listing)仍算目录,其余不归类(沿用旧推导)。
  expect(packageInstallChannel({ installChannel: { kind: "catalog", catalogId: "x" } }, { kind: "git" })).toBe("catalog")
  expect(packageInstallChannel({ installChannel: { kind: "source", source } }, { kind: "listing" })).toBe("source")
  expect(packageInstallChannel({}, { kind: "listing" })).toBe("catalog")
  expect(packageInstallChannel({}, { kind: "git" })).toBeUndefined()
})

test("runtime snapshot keeps manifest defaults and publishes read-only discovery references", async () => {
  const f = fixture()
  const capture = await captureStandardFixture("claude:agentforce-adlc")
  const converted = await convertPluginTree(capture, { id: "claude-code:agentforce-adlc", ownership: { authored: "recorded upstream", curated: false, distributed: "third-party", supportTier: "community" } })
  expect(converted.package.defaults?.agent).toBeDefined()
  // App-owned command receipt and version choices, following the live installed-package contracts.
  const metadata = { commandSource: { command: "fixture-command", resolvedRoot: capture.source.locator, mode: "copy" as const, identity: converted.package.materialization === "copy" ? converted.package.treeDigest : converted.package.link.bindingId }, mcpVersions: { "mcp:fixture": "1.2.3" }, linkView: converted.package.materialization === "copy" ? converted.package.tree : converted.package.link.topLevel }
  const input = { manifest: converted.package, scope: "global" as const, readFile: async (path: string) => converted.replacements.get(path) ?? await capture.readFile(path) }
  await installPackage(f.store, f.root, { ...input, installMetadata: metadata })
  expect(f.store.read(db => JSON.parse(String(db.prepare("SELECT install_metadata_json FROM packages").get()!.install_metadata_json)))).toEqual(metadata)
  // An update with no new choices retains these facts; they are independent of signed content.
  await installPackage(f.store, f.root, input)
  await expect(installPackage(f.store, f.root, { ...input, installMetadata: { credential: "must-not-persist" } as never })).rejects.toThrow("metadata")
  await expect(f.store.mutate("save-config", async () => {}, db => { db.prepare("UPDATE packages SET install_metadata_json = ?").run('{"mcpVersions":{"bad":{ "secret":"forbidden"}}}'); return { value: undefined, afterCommit: [] } })).rejects.toThrow("metadata")
  f.store.read(db => writeRuntimeSnapshot(db, f.root, join(f.root, "engine-data")))
  const snapshot = JSON.parse(readFileSync(f.paths.runtimeSnapshot, "utf8"))
  expect(snapshot.packages[0].defaults).toEqual(converted.package.defaults)
  expect(snapshot.packages[0].mcpVersions).toEqual(metadata.mcpVersions)
  expect(allInstalledPluginPackages(f.paths.engine)[0]!.settings.mcpVersions).toEqual(metadata.mcpVersions)
  expect(snapshot.packages[0].commandSource).toBeUndefined()
  expect(snapshot.packages[0].linkView).toBeUndefined()
  expect(statSync(f.paths.runtimeSnapshot).mode & 0o777).toBe(0o400)
  for (const entry of snapshot.enabledSkillDirs) expect(existsSync(join(entry.dir, "SKILL.md"))).toBe(true)
  expect(existsSync(join(f.paths.engine, "ext-store"))).toBe(false)
  expect(existsSync(join(f.paths.engine, "skills-enabled.json"))).toBe(false)
})

// Integration: the application's own DBHub recipe and ledger schema.
test("official connector generations register before creation and GC retains both roots through either live reference", async () => {
  const f = fixture()
  const generation = (txId: string) => ({ secret: join(f.paths.connectorSecrets, "dbhub-readonly", txId), config: join(f.paths.connectors, "dbhub-readonly", txId) })
  const prepare = async (tx: import("./index").Staging) => {
    const dirs = generation(tx.txId)
    for (const dir of [dirs.secret, dirs.config]) {
      tx.registerSecretDir(dir)
      expect(existsSync(dir)).toBe(false)
      mkdirSync(dir, { recursive: true, mode: 0o700 })
    }
    writeFileSync(join(dirs.secret, "secret.enc"), "fixture-ciphertext", { mode: 0o600 })
    writeFileSync(join(dirs.config, "dbhub.toml"), require("../official-connector-recipes").DBHUB_READONLY_TOML, { mode: 0o400 })
    chmodSync(dirs.config, 0o555)
    return { ...dirs, txId: tx.txId }
  }
  let aborted: ReturnType<typeof generation> | undefined
  await expect(f.store.mutate("install", async tx => {
    expect(() => tx.registerSecretDir(join(f.paths.connectorSecrets, "unknown", tx.txId))).toThrow("transaction")
    expect(() => tx.registerSecretDir(join(f.paths.connectors, "dbhub-readonly", "different-tx"))).toThrow("directory")
    aborted = await prepare(tx)
    throw Error("abort official prepare")
  }, () => ({ value: undefined, afterCommit: [] }))).rejects.toThrow("abort official prepare")
  expect(existsSync(aborted!.secret)).toBe(false)
  expect(existsSync(aborted!.config)).toBe(false)
  const first = await f.store.mutate("install", prepare, (db, prepared) => {
    const pkg = insert(db, "created:official")
    db.prepare("INSERT INTO package_secrets VALUES (?,'ciphertext',?,?)").run(pkg, join(prepared.secret, "secret.enc"), prepared.txId)
    return { value: { ...prepared, pkg }, afterCommit: [{ kind: "gc" }] }
  })
  const second = await f.store.mutate("update", prepare, (db, prepared) => {
    db.prepare("UPDATE packages SET manifest_json = ? WHERE pkg = ?").run(JSON.stringify({ risk: { hostCode: false }, entries: [{ id: "mcp", command: [[join(prepared.config, "dbhub.toml")]] }] }), first.pkg)
    component(db, first.pkg, "mcp")
    return { value: prepared, afterCommit: [{ kind: "gc" }] }
  })
  const orphan = await f.store.mutate("update", prepare, (_db, prepared) => ({ value: prepared, afterCommit: [{ kind: "gc" }] }))
  expect(existsSync(orphan.config)).toBe(true)
  f.store.recover()
  for (const live of [first, second]) for (const dir of [live.secret, live.config]) expect(existsSync(dir)).toBe(true)
  for (const dir of [orphan.secret, orphan.config]) expect(existsSync(dir)).toBe(false)
  expect(statSync(join(second.config, "dbhub.toml")).mode & 0o777).toBe(0o400)
  expect(JSON.stringify(credentialLayout({ userDataPath: f.root }).tables)).not.toContain(f.paths.connectorSecrets)
  await f.store.mutate("uninstall", async () => {}, db => {
    db.prepare("DELETE FROM package_secrets").run()
    return { value: undefined, afterCommit: [{ kind: "gc" }] }
  })
  for (const dir of [first.secret, first.config]) expect(existsSync(dir)).toBe(false)
  for (const dir of [second.secret, second.config]) expect(existsSync(dir)).toBe(true)
  await f.store.mutate("uninstall", async () => {}, db => {
    db.prepare("DELETE FROM components").run()
    return { value: undefined, afterCommit: [{ kind: "gc" }] }
  })
  for (const dir of [second.secret, second.config]) expect(existsSync(dir)).toBe(false)
  expect(f.store.read(db => db.prepare("PRAGMA user_version").get()?.user_version)).toBe(PACKAGES_DB_VERSION)
})

test("a new ledger gets every migration step at once; a version-one ledger upgrades in place and keeps its rows", async () => {
  const f = fixture()
  expect(f.store.read(db => db.prepare("SELECT name FROM sqlite_master WHERE name = 'mcp_skill_consents'").get()?.name)).toBe("mcp_skill_consents")
  await f.store.close()
  const root = mkdtempSync(join(tmpdir(), "packages-store-v1-")); roots.push(root)
  const paths = layoutPaths(root); mkdirSync(paths.state, { recursive: true })
  const raw = new DatabaseSync(paths.packagesDb)
  raw.exec(PACKAGES_SCHEMA)
  insert(raw)
  raw.close()
  const open = () => openPackagesStore({ userDataPath: root, pluginDataHome: join(root, "engine-data"), credentialPush: async () => {}, runtimeSnapshot: () => {}, engineProjection: () => {}, projectProjection: () => {}, engineReload: () => {}, log: () => {} })
  const upgraded = open(); stores.push(upgraded); upgraded.recover()
  expect(upgraded.read(db => db.prepare("PRAGMA user_version").get()?.user_version)).toBe(PACKAGES_DB_VERSION)
  expect(upgraded.read(db => db.prepare("SELECT name FROM sqlite_master WHERE name = 'mcp_skill_consents'").get()?.name)).toBe("mcp_skill_consents")
  expect(upgraded.read(db => db.prepare("SELECT package_id FROM packages").all().map(row => row.package_id))).toEqual(["created:sample"])
  await upgraded.close()
  // Reopening at the latest version is a no-op, not a second migration.
  const again = open(); stores.push(again); again.recover()
  expect(again.read(db => db.prepare("PRAGMA user_version").get()?.user_version)).toBe(PACKAGES_DB_VERSION)
})

test("row-only writes are serialized and transactional without a tx_log row", async () => {
  const f = fixture()
  await f.store.write(db => db.prepare("INSERT INTO mcp_skill_consents VALUES ('global', '', 's', 'u', ?, 'now')").run("a".repeat(64)))
  await expect(f.store.write(db => {
    db.prepare("DELETE FROM mcp_skill_consents").run()
    db.prepare("INSERT INTO mcp_skill_consents VALUES ('global', '', 's', 'u', 'bad', 'now')").run()
  })).rejects.toBeInstanceOf(PackagesStoreError)
  expect(f.store.read(db => db.prepare("SELECT COUNT(*) AS n FROM mcp_skill_consents").get()?.n)).toBe(1)
  expect(f.store.read(db => db.prepare("SELECT COUNT(*) AS n FROM tx_log").get()?.n)).toBe(0)
})

test("canonical updates replace the component set atomically and collect only the departing content tree", async () => {
  const f = fixture()
  // Unit layer: controlled revisions of the pinned upstream feature-dev capture used above.
  const capture = await captureStandardFixture("claude:feature-dev")
  const converted = await convertPluginTree(capture, { id: "claude-code:update-sample", ownership: { authored: "recorded upstream", curated: false, distributed: "third-party", supportTier: "community" } })
  if (converted.package.materialization !== "copy") throw Error("Expected copied capture")
  const manifest = converted.package
  const readFile = async (path: string) => converted.replacements.get(path) ?? capture.readFile(path)
  await installPackage(f.store, f.root, { manifest, scope: "global", readFile })
  const removed = manifest.entries.find(entry => entry.kind === "agent")!
  const tree = manifest.tree.filter(node => node.path !== removed.sourcePath)
  const next = { ...manifest, version: "fixture-next", entries: manifest.entries.filter(entry => entry.id !== removed.id), tree, treeDigest: pluginTreeDigest(tree) }
  const before = f.store.read(db => extensionRuntimeSnapshot(db, f.root, "/engine-data"))
  const oldRoot = before.packages[0]!.packageRoot
  await expect(installPackage(f.store, f.root, { manifest: next, scope: "global", readFile: async () => { throw Error("injected content read failure") } })).rejects.toThrow("injected content read failure")
  expect(f.store.read(db => extensionRuntimeSnapshot(db, f.root, "/engine-data"))).toEqual(before)
  expect(existsSync(join(oldRoot, removed.sourcePath))).toBe(true)
  await installPackage(f.store, f.root, { manifest: next, scope: "global", readFile })
  const after = f.store.read(db => extensionRuntimeSnapshot(db, f.root, "/engine-data"))
  expect(after.packages[0]!.entries.map(item => item.entry.id)).toEqual(next.entries.map(entry => entry.id))
  expect(f.store.read(db => db.prepare("SELECT entry_id FROM components WHERE entry_id = ?").all(removed.id))).toEqual([])
  expect(existsSync(oldRoot)).toBe(false)
  expect(existsSync(after.packages[0]!.packageRoot)).toBe(true)
})

// Module layer: retain the former receipt test's empty-root membership using canonical rows and the ext reader.
test("a bundle-only package projects enabled disabled and project-enabled root membership", async () => {
  const f = fixture()
  const capture = await captureStandardFixture("claude:feature-dev")
  const converted = await convertPluginTree(capture, { id: "created:bundle-only", ownership: { authored: "test fixture", curated: false, distributed: "third-party", supportTier: "community" } })
  const manifest = { ...converted.package, id: "created:bundle-only", entries: [], secrets: [], defaults: undefined }
  const input = { manifest, readFile: async (file: string) => converted.replacements.get(file) ?? capture.readFile(file) }
  const publish = () => f.store.read(db => writeRuntimeSnapshot(db, f.root, join(f.root, "engine-data")))
  await installPackage(f.store, f.root, { ...input, scope: "global" })
  publish()
  expect(readPackageAllowSet(f.paths.engine)?.keys).toEqual(["bundle--" + packageKey("global", "", manifest.id)])
  await setPackageState(f.store, f.root, manifest.id, "global", false)
  publish()
  expect(readPackageAllowSet(f.paths.engine)?.keys).toEqual([])
  const directory = join(f.root, "project")
  mkdirSync(directory)
  await installPackage(f.store, f.root, { ...input, scope: { project: directory } })
  publish()
  const scope = packageScope({ project: directory })
  expect(readPackageAllowSet(f.paths.engine)?.scoped).toEqual([{ kind: "bundle", name: packageKey("project", scope.scopeKey, manifest.id), projectPath: scope.projectPath }])
})

// Module layer, #1994 (DESIGN-desktop-sole-authority-and-ux §4.2.2): main announces a revision only after it is published,
// and the projection directories it writes are exactly the live directories readers derive from the index.
test("each written runtime snapshot is announced after it is readable, and its skill projections are the index's live directories", async () => {
  const f = fixture()
  const heard: Array<{ revision: number; readable?: number; live?: readonly string[] }> = []
  const stop = onRuntimeSnapshotWritten(revision => {
    const index = runtimeSnapshotCache().get(f.paths.engine)
    heard.push({ revision, readable: index?.revision, live: index?.liveSkillDirs })
  })
  const publish = () => f.store.read(db => writeRuntimeSnapshot(db, f.root, join(f.root, "engine-data")))
  try {
    const { manifest, readFile } = skillPackage("created:announced", "1.0.0", ["one", "two"])
    await installPackage(f.store, f.root, { manifest, readFile, scope: "global" })
    publish()
    const revision = JSON.parse(readFileSync(f.paths.runtimeSnapshot, "utf8")).revision as number
    const expected = ["skill:one", "skill:two"].map(id => join(f.paths.engineSkills, skillProjectionLeaf({ scope: "global", packageId: manifest.id }, id))).sort()
    expect(heard).toEqual([{ revision, readable: revision, live: expected }])
    expect(expected.every(dir => existsSync(dir))).toBe(true)
    stop()
    publish()
    expect(heard).toHaveLength(1)
  } finally { stop() }
})

// Module layer: recovery failures are isolated at each durable projection boundary.
test("recovery reports a failed project replay, continues other work and keeps the ledger readable", async () => {
  const f = fixture({ projectProjection: () => { throw Error("Malformed project configuration") } })
  await f.store.mutate("save-config", async () => {}, db => {
    const journal = db.prepare("INSERT INTO tx_log (tx_id,op,state,staging_dir,after_commit_json,created_at) VALUES (?,'install','committed',?,?,'now')")
    journal.run("bad-project", join(f.paths.staging, "bad-project"), JSON.stringify([{ kind: "project-projection", scopeKey: "missing" }, { kind: "engine-projection" }]))
    journal.run("healthy-global", join(f.paths.staging, "healthy-global"), JSON.stringify([{ kind: "engine-projection" }]))
    return { value: undefined, afterCommit: [] }
  })
  const orphan = join(f.paths.staging, "orphan")
  mkdirSync(orphan, { recursive: true })
  const report = f.store.recover()
  expect(report.warnings).toContainEqual({ txId: "bad-project", action: "project-projection", detail: "Malformed project configuration" })
  expect(report.completed).toContain("healthy-global")
  expect(f.events.filter(event => event === "engine")).toHaveLength(2)
  expect(f.events.some(event => event.includes("bad-project") && event.includes("Malformed project configuration"))).toBe(true)
  expect(f.store.read(db => db.prepare("SELECT state FROM tx_log WHERE tx_id = 'bad-project'").get()?.state)).toBe("committed")
  expect(existsSync(orphan)).toBe(false)
  await expect(f.store.mutate("save-config", async () => {}, () => ({ value: "still open", afterCommit: [] }))).resolves.toBe("still open")
})

test("recovery reports a snapshot replay failure and still collects orphan staging", () => {
  let fail = false
  const f = fixture({ runtimeSnapshot: () => { if (fail) throw Error("Snapshot cannot be written") } })
  fail = true
  const orphan = join(f.paths.staging, "orphan")
  mkdirSync(orphan, { recursive: true })
  expect(f.store.recover().warnings).toContainEqual({ action: "runtime-snapshot", detail: "Snapshot cannot be written" })
  expect(f.store.read(db => db.prepare("PRAGMA user_version").get()?.user_version)).toBe(PACKAGES_DB_VERSION)
  expect(existsSync(orphan)).toBe(false)
})

test("unknown database versions are inspected without changing bytes, journal mode or sidecar files", async () => {
  const f = fixture()
  await f.store.close()
  const raw = new DatabaseSync(f.paths.packagesDb)
  raw.exec("PRAGMA journal_mode=DELETE; PRAGMA user_version=99")
  raw.close()
  const before = readFileSync(f.paths.packagesDb)
  expect(() => openPackagesStore({ userDataPath: f.root, pluginDataHome: join(f.root, "engine-data"), credentialPush: async () => {}, runtimeSnapshot: () => {}, engineProjection: () => {}, projectProjection: () => {}, engineReload: () => {}, log: () => {} })).toThrow("version 99")
  expect(readFileSync(f.paths.packagesDb)).toEqual(before)
  for (const suffix of ["-wal", "-shm"]) expect(existsSync(f.paths.packagesDb + suffix)).toBe(false)
  const probe = new DatabaseSync(f.paths.packagesDb, { readOnly: true })
  expect(probe.prepare("PRAGMA journal_mode").get()?.journal_mode).toBe("delete")
  probe.close()
})

test("mutate rejects asynchronously before recovery as well as during and after close", async () => {
  const f = fixture()
  await f.store.close()
  const store = openPackagesStore({ userDataPath: f.root, pluginDataHome: join(f.root, "engine-data"), credentialPush: async () => {}, runtimeSnapshot: () => {}, engineProjection: () => {}, projectProjection: () => {}, engineReload: () => {}, log: () => {} })
  stores.push(store)
  const prepare = async () => {}
  const commit = () => ({ value: 0, afterCommit: [] })
  await expect(store.mutate("install", prepare, commit).catch(cause => cause.code)).resolves.toBe("integrity")
  await store.close()
  await expect(store.mutate("install", prepare, commit).catch(cause => cause.code)).resolves.toBe("closed")
})

// Module layer: §4.4 item 1 — a removed preinstalled package stays removed until something installs it again.
test("a global removal of a preinstalled package leaves a tombstone that the next global install clears", async () => {
  const f = fixture()
  const seeded = skillPackage("package:seeded", "1.0.0", ["seeded"])
  const plain = skillPackage("package:plain", "1.0.0", ["plain"])
  const tombstone = (id: string) => f.store.read(db => hasPreinstalledTombstone(db, id))
  await installPackage(f.store, f.root, { ...seeded, scope: "global", componentNames: exactComponentNames(seeded.manifest), preinstalled: true })
  await installPackage(f.store, f.root, { ...seeded, scope: "global", componentNames: exactComponentNames(seeded.manifest) })
  expect(f.store.read(db => db.prepare("SELECT preinstalled FROM packages WHERE package_id = ?").get(seeded.manifest.id)?.preinstalled)).toBe(1)
  expect(await uninstallPackage(f.store, seeded.manifest.id, "global")).toEqual({ removed: true })
  expect(tombstone(seeded.manifest.id)).toBe(true)

  await installPackage(f.store, f.root, { ...plain, scope: "global", componentNames: exactComponentNames(plain.manifest) })
  await uninstallPackage(f.store, plain.manifest.id, "global")
  expect(tombstone(plain.manifest.id)).toBe(false)
  await installPackage(f.store, f.root, { ...plain, scope: "global", componentNames: exactComponentNames(plain.manifest) })
  await uninstallPackage(f.store, plain.manifest.id, "global", true)
  expect(tombstone(plain.manifest.id)).toBe(true)

  const project = join(f.root, "project")
  mkdirSync(project)
  await installPackage(f.store, f.root, { ...seeded, scope: { project }, componentNames: exactComponentNames(seeded.manifest), preinstalled: true })
  await uninstallPackage(f.store, seeded.manifest.id, { project }, true)
  expect(f.store.read(db => db.prepare("SELECT package_id FROM preinstalled_tombstones ORDER BY package_id").all().map(row => row.package_id))).toEqual(["package:plain", "package:seeded"])

  await installPackage(f.store, f.root, { ...seeded, scope: "global", componentNames: exactComponentNames(seeded.manifest) })
  expect(tombstone(seeded.manifest.id)).toBe(false)
  expect(tombstone(plain.manifest.id)).toBe(true)
})

// Module layer: §4.4 items 2–3 — an update keeps the user's switches and names components exactly.
test("an update keeps a user-disabled component off, moves the version and turns on a new component of an enabled package", async () => {
  const f = fixture()
  const v1 = skillPackage("package:prefs", "1.0.0", ["alpha", "beta"])
  await installPackage(f.store, f.root, { ...v1, scope: "global", componentNames: exactComponentNames(v1.manifest), desiredState: "enabled", preinstalled: true })
  await setComponentState(f.store, f.root, v1.manifest.id, "global", "skill:beta", false)
  const v2 = skillPackage("package:prefs", "2.0.0", ["alpha", "beta", "gamma"])
  await upgradePreservingPreferences(f.store, f.root, { ...v2, scope: "global" })
  const row = f.store.read(db => db.prepare("SELECT manifest_json, desired_state, generation, preinstalled FROM packages").get()!)
  expect([JSON.parse(String(row.manifest_json)).version, row.desired_state, row.generation, row.preinstalled]).toEqual(["2.0.0", "enabled", 2, 1])
  expect(f.store.read(db => db.prepare("SELECT entry_id, name, enabled FROM components ORDER BY entry_id").all())).toEqual([
    { entry_id: "skill:alpha", name: "alpha", enabled: 1 },
    { entry_id: "skill:beta", name: "beta", enabled: 0 },
    { entry_id: "skill:gamma", name: "gamma", enabled: 1 },
  ])
  const files = f.store.read(db => extensionRuntimeSnapshot(db, f.root, "/engine-data")).packages[0]!
  expect(readFileSync(join(files.packageRoot, "skills/gamma/SKILL.md"), "utf8")).toContain("2.0.0")
})

// Module layer: package enablement is a gate over the saved component choices.
test("package toggles preserve connector choices and initial defaultEnabled", async () => {
  const f = fixture()
  const converted = convertMcpServerDefinition(githubRegistry.server, { kind: "mcp-registry", locator: "https://registry.modelcontextprotocol.io" }, { id: "package:connector-prefs", ownership: { authored: "recorded registry fixture", curated: false, distributed: "third-party", supportTier: "community" } })
  const first = converted.package.entries.find(entry => entry.kind === "mcp")!
  if (first.kind !== "mcp") throw Error("Expected recorded MCP")
  const manifest = { ...converted.package, requires: { kernelRevision: KERNEL_REVISION }, entries: [{ ...first, defaultEnabled: false }, { ...first, id: first.id + "-second", sourceName: first.sourceName + "-second" }] }
  await installPackage(f.store, f.root, { manifest, scope: "global", readFile: async path => converted.replacements.get(path)! })
  const choices = () => f.store.read(db => db.prepare("SELECT enabled FROM components ORDER BY entry_id").all().map(row => row.enabled))
  expect(choices()).toEqual([0, 1])
  await setPackageState(f.store, f.root, manifest.id, "global", false)
  expect(choices()).toEqual([0, 1])
  expect(f.store.read(db => extensionRuntimeSnapshot(db, f.root, "/engine-data")).packages[0]!.entries.every(item => !item.enabled)).toBe(true)
  await setPackageState(f.store, f.root, manifest.id, "global", true)
  expect(choices()).toEqual([0, 1])
  await setComponentState(f.store, f.root, manifest.id, "global", first.id, true)
  await setComponentState(f.store, f.root, manifest.id, "global", first.id + "-second", false)
  await setPackageState(f.store, f.root, manifest.id, "global", false)
  await setPackageState(f.store, f.root, manifest.id, "global", true)
  expect(choices()).toEqual([1, 0])
  await upgradePreservingPreferences(f.store, f.root, { manifest: { ...manifest, entries: [...manifest.entries, { ...first, id: first.id + "-third", sourceName: first.sourceName + "-third", defaultEnabled: false }] }, scope: "global", readFile: async path => converted.replacements.get(path)! })
  expect(choices()).toEqual([1, 0, 0])
})

test("an update while disabled preserves component choices for re-enabling the package", async () => {
  const f = fixture()
  const v1 = skillPackage("package:off", "1.0.0", ["alpha", "beta"])
  await installPackage(f.store, f.root, { ...v1, scope: "global", componentNames: exactComponentNames(v1.manifest), desiredState: "enabled" })
  await setComponentState(f.store, f.root, v1.manifest.id, "global", "skill:beta", false)
  await setPackageState(f.store, f.root, v1.manifest.id, "global", false)
  await upgradePreservingPreferences(f.store, f.root, { ...skillPackage("package:off", "2.0.0", ["alpha", "beta", "gamma"]), scope: "global" })
  expect(f.store.read(db => db.prepare("SELECT desired_state FROM packages").get()?.desired_state)).toBe("disabled")
  expect(f.store.read(db => db.prepare("SELECT entry_id, enabled FROM components ORDER BY entry_id").all())).toEqual([
    { entry_id: "skill:alpha", enabled: 1 },
    { entry_id: "skill:beta", enabled: 0 },
    { entry_id: "skill:gamma", enabled: 1 },
  ])
  expect(f.store.read(db => extensionRuntimeSnapshot(db, f.root, "/engine-data")).packages[0]!.entries.every(item => !item.enabled)).toBe(true)
  await setPackageState(f.store, f.root, v1.manifest.id, "global", true)
  expect(f.store.read(db => extensionRuntimeSnapshot(db, f.root, "/engine-data")).packages[0]!.entries.map(item => [item.entry.id, item.enabled])).toEqual([["skill:alpha", true], ["skill:beta", false], ["skill:gamma", true]])
  await expect(upgradePreservingPreferences(f.store, f.root, { ...skillPackage("package:absent", "1.0.0", ["alpha"]), scope: "global" })).rejects.toThrow("not installed")
})

// U-27: only host code waits for its own consent; a key or an account still needed shows 待配置 / 需要登录 on a package that is on.
test("a package is ready to turn on unless it runs host code; a missing key or a required login does not keep it off", () => {
  const { manifest } = skillPackage("package:ready", "1.0.0", ["alpha"])
  const need = { id: "TOKEN", componentId: "skill:alpha", label: "Token", targets: [] }
  const login = { id: "login", componentId: "mcp:remote", kind: "mcp-oauth" as const, required: true, serviceId: "remote", serverUrl: "https://remote.example/mcp" }
  const remote = (oauth: false | typeof login | undefined): EntryV2 => ({ id: "mcp:remote", kind: "mcp", sourceName: "remote", sourcePath: "remote.json", transport: "http", url: pluginText("https://remote.example/mcp"), headers: {}, ...(oauth === undefined ? {} : { oauth }) })
  expect(isPackageReadyToEnable(manifest)).toBe(true)
  expect(isPackageReadyToEnable({ ...manifest, risk: { hostCode: true } })).toBe(false)
  expect(isPackageReadyToEnable({ ...manifest, secrets: [need] })).toBe(true)
  for (const oauth of [login, false, undefined, { ...login, required: false }] as const)
    expect(isPackageReadyToEnable({ ...manifest, entries: [...manifest.entries, remote(oauth)] })).toBe(true)
})

// §4.9 item 4 / D-19: the ledger installs and verifies the merged tree of one platform, and a connector's digest covers its binary.
test("a platform package installs this host's merged tree, digests its binary per component and verifies per platform when enabled", async () => {
  const f = fixture()
  const readFrom = (native: Awaited<ReturnType<typeof nativePackageFixture>>) => async (path: string) =>
    path === "README.md" ? native.readme : Object.values(native.binaries).find(binary => binary.path === path)!.content
  const v1 = await nativePackageFixture()
  await installPackage(f.store, f.root, { manifest: v1.manifest, scope: "global", readFile: readFrom(v1), platform: "darwin-arm64" })
  const digest = () => f.store.read(db => String(db.prepare("SELECT component_digest FROM components WHERE entry_id = 'dbtool'").get()!.component_digest))
  const first = digest()
  // Same entry and common tree, another binary: the connector's digest changes.
  const v2 = await nativePackageFixture({ binary: "patched" })
  expect([v2.manifest.entries, v2.manifest.materialization === "copy" && v2.manifest.treeDigest]).toEqual([v1.manifest.entries, v1.manifest.materialization === "copy" && v1.manifest.treeDigest])
  await upgradePreservingPreferences(f.store, f.root, { manifest: { ...v2.manifest, version: "1.0.1" }, scope: "global", readFile: readFrom(v2), platform: "darwin-arm64" })
  expect(digest()).not.toBe(first)
  // No build for a host: nothing installs there, and an installed copy is damaged on another platform, never repaired.
  const noBuild = { code: "integrity", detail: "Package has no build for this computer" }
  await expect(installPackage(f.store, f.root, { manifest: { ...v1.manifest, id: "package:dbtool-other" }, scope: "global", readFile: readFrom(v1), platform: "win32-arm64" })).rejects.toMatchObject(noBuild)
  await expect(installPackage(f.store, f.root, { manifest: { ...v1.manifest, id: "package:dbtool-none" }, scope: "global", readFile: readFrom(v1), platform: undefined })).rejects.toMatchObject(noBuild)
  await setPackageState(f.store, f.root, v1.manifest.id, "global", false)
  await expect(setPackageState(f.store, f.root, v1.manifest.id, "global", true, "win32-arm64")).rejects.toMatchObject(noBuild)
  await expect(setPackageState(f.store, f.root, v1.manifest.id, "global", true, "win32-x64")).rejects.toMatchObject({ code: "integrity" })
  await expect(setComponentState(f.store, f.root, v1.manifest.id, "global", "dbtool", true, "win32-arm64")).rejects.toMatchObject(noBuild)
  await setPackageState(f.store, f.root, v1.manifest.id, "global", true, "darwin-arm64")
  await setComponentState(f.store, f.root, v1.manifest.id, "global", "dbtool", true, "darwin-arm64")
  expect(f.store.read(db => db.prepare("SELECT desired_state FROM packages WHERE package_id = ?").get(v1.manifest.id)!.desired_state)).toBe("enabled")
})
