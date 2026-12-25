import { layoutPaths } from "../../ext/host/main/user-data-layout"
import { configureMainEngineStorage, testBootstrap, testLaunchers } from "./codepuppy-bootstrap-fixture"
import { __resetForkBootstrapsForTests, recordForkBootstrap } from "../../ext/host/main/fork-bootstrap"
import { __resetCodePuppyBootstrapForTests } from "@opencode/util/codepuppy-bootstrap"
import { writeLayerFile } from "../../ext/host/main/layer-file"
import { testEgressDial } from "./egress-upstream-fixture"
import { afterEach, beforeEach, expect, mock, spyOn, test } from "bun:test"
import { fetchStub } from "./fetch-stub"
import { createCipheriv, createDecipheriv, createHash, randomBytes } from "node:crypto"
import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  realpathSync,
  renameSync,
  rmSync,
  statSync,
  symlinkSync,
  writeFileSync,
} from "node:fs"
import { tmpdir } from "node:os"
import { dirname, join, resolve } from "node:path"
import { Database } from "bun:sqlite"
import { engineSandbox, assertEngineSandboxed, engineSlot } from "../../ext/test-fixtures/engine-sandbox"
import { createRequire } from "node:module"
// codepuppySidecar.receive also takes the write-scope reader and the package-manager handler; these cases send neither request.
const unexpectedSidecarCall = (): never => { throw Error("unexpected main-side write-scope or package-manager request") }

// `#1662`(OpenCode 2):v1 引擎 packages/opencode 随换代删除。「引擎真的那份 {file:} 实现」换成 2.x 的
// `@opencode/core/config/variable`(Effect,读文件走 FSUtil);MCP 客户端换成 2.x 引擎自己用的 `@modelcontextprotocol/client`。
async function substituteWithEngine(input: { type: "virtual"; source: string; dir: string; text: string }): Promise<string> {
  const { Effect } = await import("effect")
  const { ConfigVariable } = await import("@opencode/core/config/variable")
  const { AppNodeBuilder } = await import("@opencode/core/effect/app-node-builder")
  const { FSUtil } = await import("@opencode/util/fs-util")
  return Effect.runPromise(ConfigVariable.substitute(input).pipe(Effect.provide(AppNodeBuilder.build(FSUtil.node))))
}
const engineRequire = createRequire(resolve(import.meta.dir, "../../core/package.json"))

// The OS keychain boundary is replaced with real AES-GCM, not a plaintext/base64 stand-in.
const key = randomBytes(32)
let available = true
mock.module("../src/main/codepuppy-keychain-backend", () => ({
  keychainBackend: () => ({
    isEncryptionAvailable: () => available,
    encryptString: (value: string) => {
      const iv = randomBytes(12)
      const c = createCipheriv("aes-256-gcm", key, iv)
      return Buffer.concat([iv, c.update(value), c.final(), c.getAuthTag()])
    },
    decryptString: (value: Buffer) => {
      const c = createDecipheriv("aes-256-gcm", key, value.subarray(0, 12))
      c.setAuthTag(value.subarray(-16))
      return Buffer.concat([c.update(value.subarray(12, -16)), c.final()]).toString()
    },
  }),
}))
const { initCodePuppyEnvironment, getCodePuppyEnvironment, __resetCodePuppyEnvironmentForTests } = await import(
  "../../ext/host/main/codepuppy-environment"
)
const { DBHUB_READONLY_TOML } = await import("../src/main/official-connector-recipes")
// Production projects a local connector only after an engine generation was planned; its Node check runs under that profile.
const { installGenerationFence } = await import("./generation-fence")
const {
  restoreCommittedOfficialConnectors,
  clearOfficialConnectorRuntime,
  officialConnectorCommandSource,
  officialConnectorConfig,
  officialConnectorPaths,
  officialConnectorRuntimeFile,
  officialRuntimeRoot,
  prepareOfficialConnector,
  restoreOfficialConnector,
} = await import("../src/main/official-connector-resources")
const { createPackageAdmissionCoordinator } = await import("../src/main/package-admission")
const { packageStoreFixture } = await import("./package-store-fixture")
const { packagesStore } = await import("../src/main/packages-store/service")
const { installPackage, uninstallPackage, setPackageState } = await import("../src/main/packages-store/packages")
const { prepareCatalogPackage } = await import("../src/main/packages-store/catalog")
const { installedPackages, findRecordV2 } = await import("../src/main/packages-store/queries")
let ledger: ReturnType<typeof packageStoreFixture>
const { evaluatePackageForHost } = await import("../src/main/package-installability")
const { createSidecarEnv } = await import("../../ext/host/main/sidecar-env")
import { decodePluginPackageV2 } from "@codepuppy/kernel"
import { catalogFixture, catalogWithPackages, packageArchive, withDbhubRecipeV2 } from "../test-fixtures/catalog-v2/fixture"
import { credentialsPublished } from "../../ext/host/main/sidecar-credentials"
let iso = "",
  root = "",
  home = ""
const pat = "github_pat_FAKE_aw256_CANARY_ONLY"
beforeEach(() => {
  available = true
  __resetCodePuppyEnvironmentForTests()
  delete process.env.CODEPUPPY_GLOBAL_DIR
  iso = mkdtempSync(join(tmpdir(), "official-connectors-"))
  home = join(iso, "home")
  mkdirSync(home)
  mkdirSync(join(home, "userData"), { mode: 0o700 })
  root = join(home, "state", "env", "dev")
  initCodePuppyEnvironment({ userDataPath: home + "/userData",
    isPackaged: false,
    channel: "dev",
    appDataDir: home,
    baseRoot: join(home, "state"),
    homeDir: home,
  })
  root = getCodePuppyEnvironment().mutableRoot
  configureMainEngineStorage(join(home, "userData"), join(home, "userData", "state", "engine", "engine-global"))
  mkdirSync(join(home, "userData", "state"), { recursive: true, mode: 0o700 })
  installGenerationFence(iso)
  ledger = packageStoreFixture(join(home, "userData"))
  // `#1889`: main projects DBHub with the Node of the fork's bootstrap (fork-bootstrap.ts); these cases fork no sidecar.
  // This process plays main, and main never publishes a bootstrap into its own process (only the sidecar does,
  // sidecar-bootstrap-gate.ts). The store fixture's published sidecar document would otherwise outrank the recorded fork.
  __resetCodePuppyBootstrapForTests()
  recordForkBootstrap(testBootstrap({ globalRoot: root, userData: join(home, "userData"), launchers: testLaunchers(iso) }))
})
afterEach(async () => {
  await ledger.close()
  __resetForkBootstrapsForTests()
  clearOfficialConnectorRuntime()
  __resetCodePuppyEnvironmentForTests()
  rmSync(iso, { recursive: true, force: true })
})

// Real Catalog V2 producer output at 45f53ab; ZIP pins are unchanged, DBHub carries the current bundled-Node recipe (#1889).
async function fixture(name: "github-official" | "dbhub-readonly" = "github-official") {
  const envelope = withDbhubRecipeV2(catalogFixture().usable.find(item => item.manifest.id === "package:" + name)!.manifest)
  return { envelope, bytes: await packageArchive(envelope.id) }
}
function depsFor(f: Awaited<ReturnType<typeof fixture>>) {
  return { loadVerifiedCatalog: async () => ({ source: "remote" as const, catalog: catalogWithPackages(f.envelope), snapshotDigest: "7".repeat(64) }), root: () => root, userDataPath: join(home, "userData"), advisoryGate: () => ({ allowed: true as const }), fetchAsset: async () => f.bytes }
}
async function seedOfficial(name: "github-official" | "dbhub-readonly", value?: string) {
  const f = await fixture(name)
  const prepared = await prepareCatalogPackage({ catalog: catalogWithPackages(f.envelope), packageId: f.envelope.id, fetchAsset: async () => f.bytes })
  await installPackage(packagesStore(), join(home, "userData"), { manifest: prepared.manifest, scope: "global", desiredState: "enabled", componentNames: prepared.componentNames, readFile: async path => prepared.files.get(path)!, secrets: value === undefined ? undefined : new Map([[prepared.manifest.secrets[0]!.id, value]]) })
  restoreCommittedOfficialConnectors()
  await (await import("../src/main/official-connector-resources")).officialAvailabilityPublished()
  return generation(name)
}
function generation(name: "github-official" | "dbhub-readonly") {
  return packagesStore().read(db => String(db.prepare("SELECT tx_id FROM package_secrets JOIN packages USING(pkg) WHERE package_id = ? LIMIT 1").get("package:" + name)!.tx_id))
}
function projection() { return (require("../src/main/packages-store/projections").packageEngineDocument(join(home, "userData"), "global").mcp?.servers ?? {}) as Record<string, Record<string, unknown>> }
async function install(attemptId: string, value: string, refuseCommit = false) {
  const f = await fixture()
  const admit = createPackageAdmissionCoordinator(depsFor(f))
  const intent = { catalogId: f.envelope.id, scope: { scope: "global" }, attemptId }
  const preview = await admit(intent)
  if (preview.ok || !("authorization" in preview) || !("packageAuthorization" in preview)) throw Error(JSON.stringify(preview))
  const call = () => admit({ ...intent, grants: { secrets: { "GITHUB_PERSONAL_ACCESS_TOKEN": value } }, authorization: { confirmed: Object.fromEntries(preview.authorization.map(item => [item.key, item.requested])), binding: preview.packageAuthorization.binding } })
  if (!refuseCommit) return call()
  const original = ledger.store.mutate.bind(ledger.store)
  const failure = spyOn(ledger.store, "mutate").mockImplementation((op, prepare, commit) => original(op, prepare, (db, staged) => { commit(db, staged); throw Error("injected disk failure") }))
  try { return await call() } finally { failure.mockRestore() }
}
function contents(dir: string): Buffer[] { return readdirSync(dir, { withFileTypes: true }).flatMap(entry => entry.isDirectory() ? contents(join(dir, entry.name)) : [readFileSync(join(dir, entry.name))]) }
test("closed V2 recipes reject altered endpoint, argv, secret, auth and unknown recipe", async () => {
  for (const name of ["github-official", "dbhub-readonly"] as const) {
    const { envelope } = await fixture(name)
    expect(decodePluginPackageV2(envelope).ok).toBe(true)
    for (const patch of [
      { officialRecipe: "unknown" },
      ...(name === "github-official" ? [{ url: ["https://evil.invalid/"] }, { oauth: { kind: "mcp-oauth" } }, { headers: {} }]
        : [{ command: [["npx"], ["-y"], ["@bytebase/dbhub@0.12.0"]] }, { environment: { DSN: ["sqlite:///secret.db"] } }]),
    ]) {
      const changed = structuredClone(envelope)
      Object.assign(changed.entries[0]!, patch)
      expect(decodePluginPackageV2(changed).ok).toBe(false)
    }
    expect(decodePluginPackageV2({ ...envelope, secrets: [] }).ok).toBe(false)
  }
})

// `#1889`: DBHub runs its own package's verified dbhub-readonly-v2 bundle on the generation's Node — no PATH lookup, npx or PATH variable.
test("dbhub-readonly-v2 renders the package bundle on the fork's Node; a v1 recipe or a generation without launchers has no command", async () => {
  const database = join(home, "v2 database.db")
  new Database(database).close()
  const version = await seedOfficial("dbhub-readonly", `sqlite://${database}`)
  const entry = (await fixture("dbhub-readonly")).envelope.entries.find(entry => entry.kind === "mcp")!
  const { officialConnectorName } = await import("../src/main/official-connector-names")
  expect(officialConnectorName(entry)).toBe("dbhub-readonly")
  const paths = officialConnectorPaths(root, "dbhub-readonly", version)
  const dsn = `{file:${officialConnectorRuntimeFile(root, "dbhub-readonly", version, "dbhub-readonly")}}`
  expect(officialConnectorConfig(root, officialConnectorCommandSource("dbhub-readonly", entry, "/pkg/root", "/app/l/node/bin/node"), version, "dbhub-readonly").config).toEqual({
    type: "local",
    timeout: 60_000,
    command: ["/app/l/node/bin/node", "/pkg/root/dist/dbhub-stdio.mjs", "--transport", "stdio", "--config", join(paths.config, "dbhub.toml")],
    cwd: join(paths.config, "work"),
    environment: { DSN: dsn },
  })
  // The engine projection reads the same recipe with the recorded fork's Node and the installed package root.
  const leaf = projection()["dbhub-readonly"]!
  const command = leaf.command as string[]
  expect(command[0]).toBe(testLaunchers(iso).node)
  expect(command[1]).toMatch(/\/dist\/dbhub-stdio\.mjs$/)
  expect(JSON.stringify(leaf)).not.toContain("npx")
  expect(leaf.environment).toEqual({ DSN: dsn })
  // Fail closed: no Node, or an install from before the bundled recipe, has no command and no host fallback.
  expect(() => officialConnectorCommandSource("dbhub-readonly", entry, "/pkg/root", undefined)).toThrow("needs-reentry")
  const v1 = catalogFixture().usable.find(item => item.manifest.id === "package:dbhub-readonly")!.manifest.entries.find(entry => entry.kind === "mcp")!
  expect(officialConnectorName(v1)).toBe("dbhub-readonly")
  expect(() => officialConnectorCommandSource("dbhub-readonly", v1, "/pkg/root", "/app/l/node/bin/node")).toThrow("needs-reentry")
  __resetForkBootstrapsForTests()
  const warn = spyOn(console, "warn").mockImplementation(() => {})
  let logged = ""
  try {
    expect(projection()["dbhub-readonly"]).toBeUndefined()
    logged = warn.mock.calls.flat().join("\n")
  } finally { warn.mockRestore() }
  expect(logged).toContain("dbhub-readonly awaits official-connector-needs-reentry")
})

test("DBHub 1.5.0 real stdio SELECT 1 succeeds, writes fail, only execute_sql exists, and uninstall preserves the database", async () => {
  // The production render (protected set empty: this case judges the TOML location only) grants all system temp writes, so a temp-only test cannot prove TOML protection.
  // `#1662`: under the shared test-isolation preload (I-08) both HOME and `userInfo().homedir` point into the
  // temp root, so the fixture lives in this package's git-ignored node_modules/.cache instead: outside every
  // writable root of the profile, and outside the developer's real HOME directories.
  const scratch = join(import.meta.dir, "..", "node_modules", ".cache")
  mkdirSync(scratch, { recursive: true })
  const ownedHome = mkdtempSync(join(scratch, "connector-256-fixture-"))
  try {
    await ledger.close()
    __resetCodePuppyEnvironmentForTests()
    delete process.env.CODEPUPPY_GLOBAL_DIR
    home = ownedHome
    initCodePuppyEnvironment({ userDataPath: home + "/userData",
      isPackaged: false,
      channel: "dev",
      appDataDir: home,
      baseRoot: join(home, "state"),
      homeDir: home,
    })
    root = getCodePuppyEnvironment().mutableRoot
  configureMainEngineStorage(join(home, "userData"), join(home, "userData", "state", "engine", "engine-global"))
  mkdirSync(join(home, "userData", "state"), { recursive: true, mode: 0o700 })
    ledger = packageStoreFixture(join(home, "userData"))
    mkdirSync(join(home, "project"))
    const database = join(home, "project", "sqlite sample.db")
    const db = new Database(database)
    db.run("CREATE TABLE original(id INTEGER)")
    db.close()
    const dsn = `sqlite://${database}`
    const version = await seedOfficial("dbhub-readonly", dsn)
    const node = Bun.which("node"), npx = Bun.which("npx")
    if (!node || !npx) throw Error("this case needs Node and npm on PATH to acquire the pinned DBHub fixture")
    // `#1889`: the producer's dist/dbhub-stdio.mjs bundles @bytebase/dbhub@1.5.0. This case stands that bundle in with a launcher
    // of the same pinned npm package run offline, so the recipe (bundled Node, package root, TOML, cwd, DSN file) is the production one.
    const pluginRoot = join(ownedHome, "dbhub-package")
    mkdirSync(join(pluginRoot, "dist"), { recursive: true })
    writeFileSync(join(pluginRoot, "dist", "dbhub-stdio.mjs"), `import { spawn } from "node:child_process"\nconst child = spawn(process.execPath, [${JSON.stringify(realpathSync(npx))}, "--offline", "-y", "@bytebase/dbhub@1.5.0", ...process.argv.slice(2)], { stdio: "inherit" })\nchild.on("exit", code => process.exit(code ?? 1))\n`)
    const entry = (await fixture("dbhub-readonly")).envelope.entries.find(entry => entry.kind === "mcp")!
    const recipe = officialConnectorConfig(root, officialConnectorCommandSource("dbhub-readonly", entry, pluginRoot, realpathSync(node)), version, "dbhub-readonly")
    if (recipe.config.type !== "local") throw Error("wrong recipe")
    expect(recipe.config.command.slice(0, 4)).toEqual([realpathSync(node), join(pluginRoot, "dist", "dbhub-stdio.mjs"), "--transport", "stdio"])
    expect(recipe.config.environment).toEqual({ DSN: `{file:${officialConnectorRuntimeFile(root, "dbhub-readonly", version, "dbhub-readonly")}}` })
    expect(recipe.config.command.join(" ")).not.toContain(dsn)
    expect(
      readFileSync(join(officialConnectorPaths(root, "dbhub-readonly", version).config, "dbhub.toml"), "utf8"),
    ).toBe(DBHUB_READONLY_TOML)
    // Consume the engine's actual {file:} implementation; no test-owned interpolation algorithm.
    const config = JSON.parse(
      await substituteWithEngine({
        type: "virtual",
        source: "official-test",
        dir: root,
        text: JSON.stringify(recipe.config),
      }),
    )
    const { Client } = await import(engineRequire.resolve("@modelcontextprotocol/client"))
    const { StdioClientTransport } = await import(engineRequire.resolve("@modelcontextprotocol/client/stdio"))
    const client = new Client({ name: "codepuppy-256-test", version: "1.0.0" })
    // Acquire the pinned npm fixture outside the fence, using only this test's empty npm
    // configs. Then run the real recipe offline inside the fence (no DB network permission).
    const npmEnv = {
      PATH: `${dirname(node)}:/usr/bin:/bin`,
      HOME: home,
      npm_config_cache: join(tmpdir(), "codepuppy-256-npm-cache"),
      npm_config_userconfig: join(iso, "user.npmrc"),
      npm_config_globalconfig: join(iso, "global.npmrc"),
    }
    writeFileSync(npmEnv.npm_config_userconfig, "", { mode: 0o600 })
    writeFileSync(npmEnv.npm_config_globalconfig, "", { mode: 0o600 })
    const acquire = (offline: boolean) =>
      Bun.spawn({
        cmd: [
          node,
          realpathSync(npx),
          ...(offline ? ["--offline"] : []),
          "--yes",
          "--package=@bytebase/dbhub@1.5.0",
          "--",
          node,
          "--version",
        ],
        env: npmEnv,
        stdout: "ignore",
        stderr: "ignore",
      }).exited
    if ((await acquire(true)) !== 0) expect(await acquire(false)).toBe(0)
    const fence = join(iso, "readonly.sb")
    if (process.platform === "darwin") {
      const { renderProcessFenceProfile, resolveEngineRoots } = await import("../../ext/host/main/process-fence-profile")
      writeFileSync(
        fence,
        renderProcessFenceProfile({
          workspaces: [join(home, "project")],
          codepuppyGlobalRoot: root,
          userDataPath: join(home, "userData"),
          stateHome: join(home, "userData"),
          roots: resolveEngineRoots({}, home),
          egressProxyPort: 9,
          configFence: [{ kind: "subpath", path: layoutPaths(join(home, "userData")).state }],
          credentialStores: [{ kind: "subpath", path: layoutPaths(join(home, "userData")).credentials }],
          homebrewFence: [],
        }),
      )
      const paths = officialConnectorPaths(root, "dbhub-readonly", version)
      const protectedFiles = [
        join(paths.config, "dbhub.toml"),
        join(paths.config, "work", ".env"),
        join(paths.secret, "secret.enc"),
      ]
      const probe = Bun.spawnSync({
        cmd: [
          "/usr/bin/sandbox-exec",
          "-f",
          fence,
          config.command[0],
          "-e",
          'const fs=require("node:fs"); console.log(JSON.stringify(process.argv.slice(1).map(p=>{try{fs.appendFileSync(p,"unsafe");return "written"}catch(e){return e.code}})))',
          ...protectedFiles,
        ],
        env: { PATH: process.env.PATH },
      })
      expect(probe.exitCode).toBe(0)
      expect(JSON.parse(probe.stdout.toString())).toEqual(["EPERM", "EPERM", "EPERM"])
    }
    const transport = new StdioClientTransport({
      command: process.platform === "darwin" ? "/usr/bin/sandbox-exec" : config.command[0],
      args: process.platform === "darwin" ? ["-f", fence, ...config.command] : config.command.slice(1),
      cwd: config.cwd,
      stderr: "pipe",
      env: {
        ...config.environment,
        ...npmEnv,
        npm_config_offline: "true",
      },
    })
    let diagnostic = ""
    transport.stderr?.on("data", (chunk: Buffer) => {
      diagnostic += chunk.toString()
    })
    try {
      await client.connect(transport)
      expect(client.getServerVersion()).toMatchObject({ version: "1.5.0" })
      const listed = await client.listTools()
      expect(listed.tools.map((tool: { name: string }) => tool.name)).toEqual(["execute_sql"])
      const selected = await client.callTool({ name: "execute_sql", arguments: { sql: "SELECT 1 AS aw256_ok" } })
      expect(selected.isError).not.toBe(true)
      expect(JSON.parse(selected.content[0].text).data.statements[0].rows).toEqual([{ aw256_ok: 1 }])
      const write = await client.callTool({
        name: "execute_sql",
        arguments: { sql: "CREATE TABLE aw256_should_not_exist(id INTEGER)" },
      })
      expect(write.isError).toBe(true)
      expect(JSON.parse(write.content[0].text).code).toBe("READONLY_VIOLATION")
      const independent = new Database(database, { readonly: true })
      expect(independent.query("SELECT name FROM sqlite_master WHERE name='aw256_should_not_exist'").all()).toEqual([])
      independent.close()
      expect(contents(home).some((bytes) => bytes.includes(dsn))).toBe(false)
    } catch (error) {
      throw Error(String(error) + " " + diagnostic.replaceAll(dsn, "[DSN]"))
    } finally {
      await client.close()
      await transport.close()
    }
    await uninstallPackage(packagesStore(), "package:dbhub-readonly", "global")
    expect(existsSync(database)).toBe(true)
  } finally {
    clearOfficialConnectorRuntime()
    await ledger.close()
    rmSync(ownedHome, { recursive: true, force: true })
    // afterEach closes the already drained store without opening it again.
    ledger.close = async () => {}
  }
}, 120_000)

test("HOME/workspace exclusion, protected cwd and template tampering are enforced", async () => {
  const previousTmp = process.env.TMPDIR
  try {
    process.env.TMPDIR = require("node:os").userInfo().homedir
    expect(() => officialRuntimeRoot(root)).toThrow("needs-reentry")
  } finally {
    process.env.TMPDIR = previousTmp
  }
  // Use the producer's real main-only workspace truth writer, also pinning the reader's path.
  const { fenceWorkspaceTruthPath, writeWorkspaceTruth } = require("../src/main/process-fence-workspaces")
  const truth = fenceWorkspaceTruthPath(join(home, "userData"))
  writeWorkspaceTruth(truth, [tmpdir()], { ...{ mkdirSync, writeFileSync, renameSync: require("node:fs").renameSync }, writeLayerFile })
  expect(() => officialRuntimeRoot(root)).toThrow("needs-reentry")
  rmSync(truth)
  const file = join(home, 'quote " and \\ database.db')
  new Database(file).close()
  const version = await seedOfficial("dbhub-readonly", `sqlite://${file}`)
  const paths = officialConnectorPaths(root, "dbhub-readonly", version)
  writeFileSync(join(paths.config, "work", ".env"), "DSN=must-not-load")
  expect(() => restoreOfficialConnector(root, "dbhub-readonly", version, "enabled", "dbhub-readonly")).toThrow("needs-reentry")
  rmSync(join(paths.config, "work", ".env"))
  chmodSync(join(paths.config, "dbhub.toml"), 0o600)
  writeFileSync(join(paths.config, "dbhub.toml"), DBHUB_READONLY_TOML.replace("readonly = true", "readonly = false"))
  expect(() => restoreOfficialConnector(root, "dbhub-readonly", version, "enabled", "dbhub-readonly")).toThrow("needs-reentry")
  const orphan = join(dirname(officialRuntimeRoot(root)), "2147483647-00000000-0000-0000-0000-000000000000")
  clearOfficialConnectorRuntime()
  mkdirSync(orphan, { mode: 0o700 })
  writeFileSync(join(orphan, "fake-secret"), pat, { mode: 0o600 })
  officialRuntimeRoot(root)
  expect(existsSync(orphan)).toBe(false)
})

// Protocol fixture copied from the official MCP 2025-06-18 lifecycle/tools examples;
// it is deliberately ExampleServer/get_weather, NOT fabricated GitHub repository output.
// https://modelcontextprotocol.io/specification/2025-06-18/basic/lifecycle
// https://modelcontextprotocol.io/specification/2025-06-18/server/tools
// GitHub's exact endpoint/header recipe source: github/github-mcp-server v2.0.2
// docs/remote-server.md and docs/host-integration.md. Real PAT authorization is release evidence.
test("GitHub recipe decrypts through actual engine file substitution into HTTP headers and CONNECT permits only the official authority", async () => {
  const version = await seedOfficial("github-official", pat)
  restoreCommittedOfficialConnectors()
  const recipe = officialConnectorConfig(root, { name: "github-official" }, version, "github-official")
  const config = JSON.parse(
    await substituteWithEngine({
      type: "virtual",
      source: "official-test",
      dir: root,
      text: JSON.stringify(recipe.config),
    }),
  )
  expect(config.url).toBe("https://api.githubcopilot.com/mcp/")
  expect(config.oauth).toBe(false)
  const seen: Headers[] = []
  const result = {
    content: [{ type: "text", text: "Current weather in New York:\nTemperature: 72°F\nConditions: Partly cloudy" }],
    isError: false,
  }
  const server = Bun.serve({
    hostname: "127.0.0.1",
    port: 0,
    async fetch(req) {
      if (req.method !== "POST") return new Response(null, { status: 405 })
      seen.push(req.headers)
      const body = (await req.json()) as { id?: number; method: string }
      if (body.id === undefined) return new Response(null, { status: 202 })
      return Response.json({
        jsonrpc: "2.0",
        id: body.id,
        result:
          body.method === "initialize"
            ? {
                protocolVersion: "2025-06-18",
                capabilities: {
                  logging: {},
                  prompts: { listChanged: true },
                  resources: { subscribe: true, listChanged: true },
                  tools: { listChanged: true },
                },
                serverInfo: { name: "ExampleServer", title: "Example Server Display Name", version: "1.0.0" },
                instructions: "Optional instructions for the client",
              }
            : result,
      })
    },
  })
  const { Client, StreamableHTTPClientTransport } = await import(engineRequire.resolve("@modelcontextprotocol/client"))
  const client = new Client({ name: "official-doc-fixture", version: "1.0.0" })
  try {
    await client.connect(new StreamableHTTPClientTransport(server.url, { requestInit: { headers: config.headers } }))
    expect(await client.callTool({ name: "get_weather", arguments: { location: "New York" } })).toEqual(result)
    expect(seen.length).toBeGreaterThan(1)
    for (const headers of seen) {
      expect(headers.get("Authorization")).toBe(`Bearer ${pat}`)
      expect(headers.get("X-MCP-Toolsets")).toBe("repos")
      expect(headers.get("X-MCP-Readonly")).toBe("true")
    }
  } finally {
    await client.close()
    server.stop(true)
  }
  const { startEgressPolicyProxy } = await import("../src/main/network-egress-proxy")
  const { connect } = await import("node:net")
  const records: unknown[] = []
  const dialed: string[] = []
  const target = Bun.listen({
    hostname: "127.0.0.1",
    port: 0,
    socket: {
      data(socket) {
        socket.end("fixture")
      },
    },
  })
  const proxy = await startEgressPolicyProxy({ resolveEgressRoutes: async () => [{ kind: "direct" }],
    log: (record) => {
      records.push(record)
    },
    dial: testEgressDial((host, port) => {
      dialed.push(`${host}:${port}`)
      return connect(target.port, "127.0.0.1")
    }),
  })
  const tunnel = (authority: string) =>
    new Promise<string>((done, reject) => {
      const socket = connect(proxy.port, "127.0.0.1", () =>
        socket.write(`CONNECT ${authority} HTTP/1.1\r\nHost: ${authority}\r\n\r\n`),
      )
      socket.once("data", (data) => {
        socket.destroy()
        done(data.toString())
      })
      socket.once("error", reject)
    })
  try {
    expect(await tunnel("api.githubcopilot.com:443")).toContain("200")
    expect(await tunnel("api.githubcopilot.com:444")).toContain("403")
    expect(dialed).toEqual(["api.githubcopilot.com:443"])
    expect(JSON.stringify(records)).not.toContain(pat)
  } finally {
    await proxy.close()
    target.stop(true)
  }
  expect(contents(home).some((bytes) => bytes.includes(pat))).toBe(false)
})


// Integration: authenticated recipe resources and actual canonical ledger commits.
test("encrypted HOME, 0600 ephemeral refs, no sidecar env values, restart and full cleanup preserve SQLite", async () => {
  const database = join(home, "user database.db")
  new Database(database).close()
  for (const [name, value] of [["github-official", pat], ["dbhub-readonly", `sqlite://${database}`]] as const) {
    const version = await seedOfficial(name, value)
    const paths = officialConnectorPaths(root, name, version)
    const runtime = officialConnectorRuntimeFile(root, name, version, name)
    if (name === "dbhub-readonly") expect(statSync(join(paths.config, "dbhub.toml")).mode & 0o777).toBe(0o400)
    expect(readFileSync(join(paths.secret, "secret.enc")).includes(value)).toBe(false)
    expect(readFileSync(runtime, "utf8")).toBe(value)
    expect(statSync(runtime).mode & 0o777).toBe(0o600)
    expect(runtime.startsWith(home)).toBe(false)
    expect(contents(home).some(bytes => bytes.includes(value))).toBe(false)
    expect(JSON.stringify(createSidecarEnv({ GITHUB_PERSONAL_ACCESS_TOKEN: pat, DSN: value }))).not.toContain(value)
    const previous = officialRuntimeRoot(root)
    clearOfficialConnectorRuntime()
    expect(existsSync(runtime)).toBe(false)
    expect(restoreOfficialConnector(root, name, version, "enabled", name).enabled).toBe(true)
    clearOfficialConnectorRuntime([previous])
    expect(readFileSync(officialConnectorRuntimeFile(root, name, version, name), "utf8")).toBe(value)
    await uninstallPackage(packagesStore(), "package:" + name, "global")
    expect(existsSync(paths.secret)).toBe(false)
    expect(existsSync(paths.config)).toBe(false)
  }
  expect(existsSync(database)).toBe(true)
})

test("missing/ref-injected secrets, non-SQLite DSN, unavailable encryption and symlinked resources fail closed", async () => {
  for (const value of ["", " ", "{file:/etc/passwd}", "{env:TOKEN}", "bad\nheader"]) await expect(seedOfficial("github-official", value)).rejects.toThrow("needs-reentry")
  for (const value of ["postgres://fake:fake@127.0.0.1/db", "sqlite://./db", "sqlite:///:memory:"]) await expect(seedOfficial("dbhub-readonly", value)).rejects.toThrow("needs-reentry")
  available = false
  await expect(seedOfficial("github-official", pat)).rejects.toThrow("official-connector-needs-reentry")
  const f = await fixture()
  expect((await evaluatePackageForHost(f.envelope)).verdict).toBe("compatible")
  available = true
  const outside = join(iso, "outside")
  mkdirSync(outside, { mode: 0o700 })
  const connectors = layoutPaths(join(home, "userData")).connectorSecrets
  rmSync(connectors, { recursive: true, force: true })
  mkdirSync(dirname(connectors), { recursive: true, mode: 0o700 })
  symlinkSync(outside, connectors)
  await expect(seedOfficial("github-official", pat)).rejects.toThrow("needs-reentry")
  expect(readdirSync(outside)).toEqual([])
  rmSync(connectors)
})

test("deleted registered workspace does not block either recipe at installation", async () => {
  const { writeWorkspaceTruth, fenceWorkspaceTruthPath } = await import("../src/main/process-fence-workspaces")
  const workspace = join(home, "deleted-workspace")
  mkdirSync(workspace)
  writeWorkspaceTruth(fenceWorkspaceTruthPath(join(home, "userData")), [workspace], { writeLayerFile })
  rmSync(workspace, { recursive: true })
  const database = join(home, "existing.db")
  new Database(database).close()
  await seedOfficial("github-official", pat)
  await seedOfficial("dbhub-readonly", `sqlite://${database}`)
  expect(installedPackages()).toHaveLength(2)
})

test("real admission commits remote truth plus encrypted resource; failed replacement restores both and successful reentry retires old version", async () => {
  expect(await install("first", pat)).toMatchObject({ ok: true })
  const first = generation("github-official")
  const before = packagesStore().read(db => db.prepare("SELECT credential_path FROM package_secrets").all())
  expect(await install("failed", pat + "REPLACEMENT", true)).toMatchObject({ ok: false })
  expect(packagesStore().read(db => db.prepare("SELECT credential_path FROM package_secrets").all())).toEqual(before)
  expect(existsSync(officialConnectorPaths(root, "github-official", first).secret)).toBe(true)
  expect(await install("second", pat + "NEW")).toMatchObject({ ok: true })
  expect(generation("github-official")).not.toBe(first)
  expect(existsSync(officialConnectorPaths(root, "github-official", first).secret)).toBe(false)
  expect(contents(home).some(bytes => bytes.includes(pat))).toBe(false)
  expect(JSON.stringify(projection())).toContain("api.githubcopilot.com")
})

test("desktop official package without an encrypted token stays pending after runtime restoration", async () => {
  const { installDesktopPackageV1, readPackageAuthorizationV1, savePackageSecretsV1 } = await import("../src/main/package-admission")
  const deps = depsFor(await fixture())
  expect(await installDesktopPackageV1("package:github-official", deps)).toMatchObject({ ok: true })
  clearOfficialConnectorRuntime()
  restoreCommittedOfficialConnectors()
  const { officialAvailabilityPublished } = await import("../src/main/official-connector-resources")
  await officialAvailabilityPublished()
  expect(await readPackageAuthorizationV1("package:github-official", deps)).toMatchObject({ ok: true, items: [{ kind: "secret", saved: false }] })
  expect(projection()["github-official"].disabled).toBe(true)
  expect(await savePackageSecretsV1({ packageId: "package:github-official", secrets: { "GITHUB_PERSONAL_ACCESS_TOKEN": pat } }, deps)).toMatchObject({ ok: true })
  expect(await readPackageAuthorizationV1("package:github-official", deps)).toMatchObject({ ok: true, items: [{ kind: "secret", saved: true }] })
})

test("desktop SQLite package without a DSN keeps an engine-visible definition across restarts and loads once the DSN is saved", async () => {
  const { installDesktopPackageV1, readPackageAuthorizationV1, savePackageSecretsV1 } = await import("../src/main/package-admission")
  const { ConfigNormalize } = await import("@opencode/core/config/normalize")
  const { officialAvailabilityPublished } = await import("../src/main/official-connector-resources")
  const deps = depsFor(await fixture("dbhub-readonly"))
  expect(await installDesktopPackageV1("package:dbhub-readonly", deps)).toMatchObject({ ok: true })
  await setPackageState(packagesStore(), deps.userDataPath, "package:dbhub-readonly", "global", true)
  for (const _restart of [1, 2]) {
    clearOfficialConnectorRuntime()
    restoreCommittedOfficialConnectors()
    await officialAvailabilityPublished()
    const leaf = projection()["dbhub-readonly"]
    expect(leaf.disabled).toBe(true)
    const normalized = ConfigNormalize.normalize({ mcp: { servers: { "dbhub-readonly": leaf } } })
    expect(normalized.diagnostics.map(item => item.message)).not.toContain("omitted enabled-only legacy MCP entry")
    expect(normalized.type === "normalized" && JSON.stringify(normalized.encoded).includes("dbhub-readonly")).toBe(true)
  }
  expect(await readPackageAuthorizationV1("package:dbhub-readonly", deps)).toMatchObject({ ok: true, items: [{ kind: "secret", saved: false }] })
  const database = join(home, "dsn-later.db")
  new Database(database).close()
  expect(await savePackageSecretsV1({ packageId: "package:dbhub-readonly", secrets: { "DSN": `sqlite://${database}` } }, deps)).toMatchObject({ ok: true })
  const { createManagedMcpConvergence } = await import("../src/main/package-mcp-activation")
  await createManagedMcpConvergence({ credentialsPublished, root: () => root, awaitServer: async () => { throw Error("no engine") }, directory: () => home, userDataPath: () => deps.userDataPath })(["dbhub-readonly"])
  expect(projection()["dbhub-readonly"].disabled).not.toBe(true)
  expect(readFileSync(officialConnectorRuntimeFile(root, "dbhub-readonly", generation("dbhub-readonly"), "dbhub-readonly"), "utf8")).toBe(`sqlite://${database}`)
})

test("desktop official install and credential replacement do not publish a reserved remote name", async () => {
  const { installDesktopPackageV1, savePackageSecretsV1 } = await import("../src/main/package-admission")
  const deps = depsFor(await fixture())
  expect(await installDesktopPackageV1("package:github-official", deps)).toMatchObject({ ok: true })
  expect(await savePackageSecretsV1({ packageId: "package:github-official", secrets: { "GITHUB_PERSONAL_ACCESS_TOKEN": pat } }, deps)).toMatchObject({ ok: true })
  expect(Object.keys(projection())).toContain("github-official")
  expect(Object.keys(projection())).not.toContain("codepuppy-cloud")
})

test("prepared journal crash recovery removes only uncommitted official versions", async () => {
  const database = join(home, "registered.db")
  new Database(database).close()
  const live = await seedOfficial("dbhub-readonly", `sqlite://${database}`)
  let abandoned = ""
  await expect(packagesStore().mutate("update", async tx => {
    abandoned = tx.txId
    prepareOfficialConnector(tx, root, "dbhub-readonly", `sqlite://${database}`, "dbhub-readonly")
    expect(statSync(join(officialConnectorPaths(root, "dbhub-readonly", abandoned).config, "dbhub.toml")).mode & 0o777).toBe(0o400)
    throw Error("prepare abort")
  }, () => ({ value: undefined, afterCommit: [] }))).rejects.toThrow("prepare abort")
  const paths = officialConnectorPaths(root, "dbhub-readonly", abandoned)
  expect(existsSync(paths.config)).toBe(false)
  expect(existsSync(paths.secret)).toBe(false)
  packagesStore().recover()
  expect(existsSync(officialConnectorPaths(root, "dbhub-readonly", live).secret)).toBe(true)
  expect(existsSync(officialConnectorPaths(root, "dbhub-readonly", live).config)).toBe(true)
})

test("package-owned encrypted token replacement retires the old version and a failed ledger commit preserves the current value", async () => {
  const { savePackageSecretsV1 } = await import("../src/main/package-admission")
  const deps = depsFor(await fixture())
  const first = await seedOfficial("github-official", pat)
  const save = async (value: string) => {
    const result = await savePackageSecretsV1({ packageId: "package:github-official", secrets: { "GITHUB_PERSONAL_ACCESS_TOKEN": value } }, deps)
    if (result.ok) { restoreCommittedOfficialConnectors(); await (await import("../src/main/official-connector-resources")).officialAvailabilityPublished() }
    return result
  }
  expect(await save(pat + "NEXT")).toMatchObject({ ok: true })
  const current = generation("github-official")
  expect(current).not.toBe(first)
  expect(existsSync(officialConnectorPaths(root, "github-official", first).secret)).toBe(false)
  const original = ledger.store.mutate.bind(ledger.store)
  const failure = spyOn(ledger.store, "mutate").mockImplementation((op, prepare, commit) => original(op, prepare, (db, staged) => { commit(db, staged); throw Error("injected credential ledger failure") }))
  try { expect(await save(pat + "FAILED")).toMatchObject({ ok: false }) } finally { failure.mockRestore() }
  expect(generation("github-official")).toBe(current)
  expect(readFileSync(officialConnectorRuntimeFile(root, "github-official", current, "github-official"), "utf8")).toBe(pat + "NEXT")
})

test("review official recipe installs, changes token and toggles through runtime add without engine reload", async () => {
  // Existing recipe cases deliberately exercise the real OS HOME boundary. Keep the engine's
  // process-global HOME/XDG setup in its own child, so those older controls retain their premise.
  if (process.env.CODEPUPPY_OFFICIAL_RUNTIME_CHILD !== "1") {
    const result = Bun.spawnSync({ cmd: [process.execPath, "test", "--max-concurrency", "2", "--test-name-pattern", "review official recipe", import.meta.path], cwd: resolve(import.meta.dir, ".."), env: { ...process.env, CODEPUPPY_OFFICIAL_RUNTIME_CHILD: "1" } })
    const output = result.stdout.toString() + result.stderr.toString()
    if (result.exitCode !== 0) throw Error(output)
    expect(output.match(/(\d+) pass\b/)?.[1], output).toBe("1")
    return
  }
  const sandbox = engineSandbox()
  await assertEngineSandboxed(sandbox)
  const { buildEngineServerOptions } = await import("../../ext/host/main/engine-server-options")
  const { engineClient } = await import("../src/main/engine-client")
  const { startEngine } = await import("../../ext/engine/engine-embed")
  const { echoMcpHandler } = await import("../../core/test/fixture/mcp-echo")
  const { installDesktopPackageV1, savePackageSecretsV1 } = await import("../src/main/package-admission")
  const { resolveVerifiedPackageV1 } = await import("../src/main/package-installability")
  const { setPackageStateV1 } = await import("../src/main/ext-install-planner")
  const { createManagedMcpConvergence } = await import("../src/main/package-mcp-activation")
  const { envelope, bytes } = await fixture()
  const catalog = catalogWithPackages(envelope)
  const deps = {
    loadVerifiedCatalog: async () => ({ source: "remote" as const, catalog, snapshotDigest: "7".repeat(64) }),
    root: () => root, globalRoot: () => root, userDataPath: join(home, "userData"), casBaseRoot: () => getCodePuppyEnvironment().casBaseRoot, environment: () => "dev" as const,
    fetchAsset: async () => bytes, advisoryGate: () => ({ allowed: true as const }),
    resolveEntry: async () => null,
    resolvePackage: async (id: string, version: string) => ({ ...resolveVerifiedPackageV1(catalog, id, version), channel: "cache" as const }),
  }
  const slot = engineSlot(sandbox, "official-runtime")
  const observer = join(iso, "observer")
  mkdirSync(observer)
  writeFileSync(join(observer, "server.js"), `
import {Schema} from ${JSON.stringify(import.meta.resolve("effect"))}
let setups=0
export default {id:"test.official-runtime",setup:async(ctx)=>{
 const setup=++setups
 await ctx.rpc.register({id:"official-runtime",methods:{tools:{input:Schema.Undefined,output:Schema.Unknown},call:{input:Schema.String,output:Schema.Unknown}},events:{}},{
 tools:async()=>({setup,names:(await ctx.tool.list()).filter(t=>t.options?.namespace==="github-official").map(t=>t.name)}),
 call:async(sessionID)=>(await ctx.tool.list()).find(t=>t.options?.namespace==="github-official").execute({message:"runtime official proof"},{sessionID,agent:"build",messageID:"msg_official",id:"call_official",signal:new AbortController().signal,progress:async()=>{}})
 })
}}`)
  // #1880: the engine only loads a local plugin that main granted; the test plays main and grants its observer (fixture-only host).
  const { registerRuntimePluginFixture } = await import("../../plugin/test/runtime-plugin-fixture")
  registerRuntimePluginFixture(observer)
  const echo = echoMcpHandler()
  const originalFetch = globalThis.fetch
  let expected = pat
  let authenticated = 0
  globalThis.fetch = (async (input, init) => {
    const request = new Request(input, init)
    if (new URL(request.url).hostname !== "api.githubcopilot.com") return originalFetch(input, init)
    if (request.headers.get("authorization") !== `Bearer ${expected}`) return new Response(null, { status: 401 })
    authenticated++
    return echo.fetch(request)
  }) as typeof fetch
  const previous = process.cwd()
  process.chdir(slot.projectDirectory)
  let reloads = 0
  const engine = await startEngine(buildEngineServerOptions({ hostname: "127.0.0.1", port: 0, password: "official-runtime-proof", engineVersion: "test", databasePath: slot.databasePath, configDirectory: slot.configDirectory, config: { content: JSON.stringify({ plugins: [observer] }) }, models: { fetch: false }, filewatcher: false, platform: process.platform }), { packageManagerEnvironment: {}, projectTrust: () => true, onDispatch: dispatch => async (request: Request) => { if (new URL(request.url).pathname.endsWith("/location/reload")) reloads++; return dispatch(request) } })
  try {
    const connection = { url: engine.url, username: "opencode", password: "official-runtime-proof" }
    const client = engineClient(connection)
    const session = await client.session.create({ permissions: [{ action: "*", resource: "*", effect: "allow" }] })
    for (const end = Date.now() + 30000; ; await Bun.sleep(20)) {
      if ((await client.plugin.list()).data.some(plugin => plugin.id === "test.official-runtime" && plugin.state.status === "active")) break
      if (Date.now() > end) throw Error("official runtime observer not active")
    }
    const tools = async () => (await client.rpc.call({ rpcID: "official-runtime", method: "tools" })).output as { setup: number; names: string[] }
    const waitForTools = async (present: boolean) => {
      for (const end = Date.now() + 30000; ; await Bun.sleep(25)) {
        if (((await tools()).names.length > 0) === present) return
        if (Date.now() > end) throw Error("Official tool inventory did not settle: " + JSON.stringify((await client.mcp.list()).data.map(server => ({ name: server.name, status: server.status.status }))))
      }
    }
    const before = await tools()
    expect(before.names).toEqual([])
    expect(await installDesktopPackageV1("package:github-official", deps)).toMatchObject({ ok: true })
    mkdirSync(deps.userDataPath, { recursive: true }) // main's userData always exists; the credential stores (none here) live in it
    const converge = createManagedMcpConvergence({ credentialsPublished,  root: () => root, awaitServer: async () => connection, directory: () => slot.projectDirectory, userDataPath: () => deps.userDataPath })
    const apply = () => converge(["github-official"])
    await apply()
    expect((await tools()).names).toEqual([])
    const save = async (value: string) => {
    const result = await savePackageSecretsV1({ packageId: "package:github-official", secrets: { "GITHUB_PERSONAL_ACCESS_TOKEN": value } }, deps)
    if (result.ok) { restoreCommittedOfficialConnectors(); await (await import("../src/main/official-connector-resources")).officialAvailabilityPublished() }
    return result
  }
    expect(await save(pat)).toMatchObject({ ok: true })
    expect(await setPackageStateV1({ packageId: "package:github-official", state: "enabled" }, deps)).toMatchObject({ ok: true })
    await apply()
    await waitForTools(true)
    expect((await tools()).names.length).toBeGreaterThan(0)
    expect((await client.rpc.call({ rpcID: "official-runtime", method: "call", input: session.id })).output.isError).not.toBe(true)
    expected = pat + "REPLACEMENT"
    const priorRequests = authenticated
    expect(await save(expected)).toMatchObject({ ok: true })
    await apply()
    expect(authenticated).toBeGreaterThan(priorRequests)
    await waitForTools(true)
    expect((await tools()).names.length).toBeGreaterThan(0)
    for (const state of ["disabled", "enabled"] as const) {
      expect(await setPackageStateV1({ packageId: "package:github-official", state }, deps)).toMatchObject({ ok: true })
      await apply()
      await waitForTools(state === "enabled")
      expect((await tools()).names.length > 0).toBe(state === "enabled")
    }
    expect((await tools()).setup).toBe(before.setup)
    expect(reloads).toBe(0)
  } finally { await engine.close(); process.chdir(previous); globalThis.fetch = originalFetch; await echo.close() }
}, 120_000)

// ── I-11 方案 A(alpha-code#1724;design v9 §4.4 / §5):官方配方的开关只经 convergeManagedMcp ────────────────────
/** The unmodified pinned public package:github-official payload (same as the review case above). */
async function githubOfficialDeps(rootOf: () => string, homeOf: () => string) {
  const { resolveVerifiedPackageV1 } = await import("../src/main/package-installability")
  const { envelope, bytes } = await fixture()
  const catalog = catalogWithPackages(envelope)
  return {
    loadVerifiedCatalog: async () => ({ source: "remote" as const, catalog, snapshotDigest: "7".repeat(64) }),
    root: rootOf, globalRoot: rootOf, userDataPath: join(homeOf(), "userData"), casBaseRoot: () => getCodePuppyEnvironment().casBaseRoot, environment: () => "dev" as const,
    fetchAsset: async () => bytes, advisoryGate: () => ({ allowed: true as const }),
    resolveEntry: async () => null,
    resolvePackage: async (id: string, version: string) => ({ ...resolveVerifiedPackageV1(catalog, id, version), channel: "cache" as const }),
  }
}

test("I-11 proof 7: a project-only dbhub whose SQLite file moved stays off in its matching project after startup; back in place, convergence turns it on", async () => {
  const { installDesktopPackageV1, savePackageSecretsV1 } = await import("../src/main/package-admission")
  const { resolveVerifiedPackageV1 } = await import("../src/main/package-installability")
  const { setPackageStateV1 } = await import("../src/main/ext-install-planner")
  const { createManagedMcpConvergence } = await import("../src/main/package-mcp-activation")
  const { officialAvailabilityPublished } = await import("../src/main/official-connector-resources")
  const { projectScopeIdentity } = await import("../src/main/packages-store/queries")
  const { readPackageAllowSet } = await import("../../ext/src/gen-skill-paths")
  const { managedMcpAllowedHere } = await import("../../ext/src/package-scope")
  const f = await fixture("dbhub-readonly")
  const catalog = catalogWithPackages(f.envelope)
  const project = join(home, "project-a")
  mkdirSync(project)
  const identity = projectScopeIdentity(project)
  if (!identity.ok) throw Error(identity.reason)
  const deps = {
    loadVerifiedCatalog: async () => ({ source: "remote" as const, catalog, snapshotDigest: "7".repeat(64) }),
    root: () => root, globalRoot: () => root, userDataPath: join(home, "userData"), casBaseRoot: () => getCodePuppyEnvironment().casBaseRoot, environment: () => "dev" as const,
    fetchAsset: async () => f.bytes, advisoryGate: () => ({ allowed: true as const }),
    resolveEntry: async () => null,
    resolvePackage: async (id: string, version: string) => ({ ...resolveVerifiedPackageV1(catalog, id, version), channel: "cache" as const }),
    effect: identity.scope,
  }
  expect(await installDesktopPackageV1("package:dbhub-readonly", deps, { project })).toMatchObject({ ok: true })
  const database = join(home, "project-a.db")
  new Database(database).close()
  expect(await savePackageSecretsV1({ packageId: "package:dbhub-readonly", projectDir: project, secrets: { "DSN": `sqlite://${database}` } }, deps)).toMatchObject({ ok: true })
  expect(await setPackageStateV1({ packageId: "package:dbhub-readonly", projectDir: project, state: "enabled" }, deps)).toMatchObject({ ok: true })
  const converge = createManagedMcpConvergence({ credentialsPublished,  root: () => root, awaitServer: async () => { throw Error("no engine in this case") }, directory: () => home, userDataPath: () => join(home, "userData") })
  await converge(["dbhub-readonly"])
  const allowedInProject = () => managedMcpAllowedHere("dbhub-readonly", readPackageAllowSet(root), identity.scope.projectPath)
  expect(allowedInProject()).toBe(true)
  renameSync(database, database + ".moved")
  // The next generation's pre-fork recovery (server.ts): restore, then wait for the allow-set republish before forking.
  clearOfficialConnectorRuntime()
  restoreCommittedOfficialConnectors()
  await officialAvailabilityPublished()
  expect(findRecordV2(join(project, ".codepuppy"), "mcp", "dbhub-readonly")?.desiredState).toBe("enabled")
  expect(readPackageAllowSet(root)?.scoped.some((entry) => entry.name === "dbhub-readonly")).toBe(false)
  expect(allowedInProject()).toBe(false)
  renameSync(database + ".moved", database)
  await converge(["dbhub-readonly"])
  expect(allowedInProject()).toBe(true)
})

test("I-11 ruling 1: a convergence parked across a startup recovery cannot leave a stale credential clear behind", async () => {
  const { installDesktopPackageV1, savePackageSecretsV1 } = await import("../src/main/package-admission")
  const { setPackageStateV1 } = await import("../src/main/ext-install-planner")
  const { createManagedMcpConvergence } = await import("../src/main/package-mcp-activation")
  const { officialAvailabilityPublished } = await import("../src/main/official-connector-resources")
  const { readMcpLeafStrict } = await import("../src/main/ext-config")
  const { collectMcpFileRefPaths } = await import("../src/main/codepuppy-mcp-secrets")
  const { readPackageAllowSet } = await import("../../ext/src/gen-skill-paths")
  const deps = await githubOfficialDeps(() => root, () => home)
  expect(await installDesktopPackageV1("package:github-official", deps)).toMatchObject({ ok: true })
  expect(await savePackageSecretsV1({ packageId: "package:github-official", secrets: { "GITHUB_PERSONAL_ACCESS_TOKEN": pat } }, deps)).toMatchObject({ ok: true })
  const credential = () => {
    const leaf = readMcpLeafStrict("github-official")
    if (!leaf.ok || !leaf.value) throw Error("official leaf missing")
    return readFileSync(collectMcpFileRefPaths(leaf.value)[0]!, "utf8")
  }
  const engine = Promise.withResolvers<{ url: string; username: string; password: string }>()
  mkdirSync(deps.userDataPath, { recursive: true }) // main's userData always exists; the credential stores (none here) live in it
  const converge = createManagedMcpConvergence({ credentialsPublished,  root: () => root, awaitServer: () => engine.promise, directory: () => home, userDataPath: () => deps.userDataPath })
  // Run 1 reads the intent "disabled" when it starts and parks on the engine (it clears only after disconnecting).
  expect(await setPackageStateV1({ packageId: "package:github-official", state: "disabled" }, deps)).toMatchObject({ ok: true })
  const disabling = converge(["github-official"])
  await Bun.sleep(50)
  // The user turns it back on; that request is coalesced into one rerun behind run 1.
  expect(await setPackageStateV1({ packageId: "package:github-official", state: "enabled" }, deps)).toMatchObject({ ok: true })
  const enabling = converge(["github-official"])
  // A sidecar respawn's pre-fork recovery runs now, outside the queue: synchronous, by the ledger intent.
  clearOfficialConnectorRuntime()
  restoreCommittedOfficialConnectors()
  await officialAvailabilityPublished()
  expect(credential()).toBe(pat)
  engine.reject(Error("engine restarting"))
  await Promise.all([disabling, enabling])
  expect(credential()).toBe(pat)
  expect(readPackageAllowSet(root)?.mcp).toEqual(expect.arrayContaining([{ name: "github-official", enabled: true }]))
})

test("I-11 official GitHub engine: off at startup, on at runtime without a restart; a failed disable write keeps the credential; later Locations follow", async () => {
  if (process.env.CODEPUPPY_OFFICIAL_RUNTIME_CHILD !== "1") {
    const result = Bun.spawnSync({ cmd: [process.execPath, "test", "--test-name-pattern", "I-11 official GitHub engine", import.meta.path], cwd: resolve(import.meta.dir, ".."), env: { ...process.env, CODEPUPPY_OFFICIAL_RUNTIME_CHILD: "1" } })
    const output = result.stdout.toString() + result.stderr.toString()
    if (result.exitCode !== 0) throw Error(output)
    expect(output.match(/(\d+) pass\b/)?.[1], output).toBe("1")
    return
  }
  const fs = await import("node:fs")
  const { spyOn } = await import("bun:test")
  const { codepuppyEngine, probeSetups, scriptedModel } = await import("./codepuppy-engine")
  const { echoMcpHandler } = await import("../../core/test/fixture/mcp-echo")
  const { installDesktopPackageV1, savePackageSecretsV1 } = await import("../src/main/package-admission")
  const { setPackageStateV1 } = await import("../src/main/ext-install-planner")
  const { createManagedMcpConvergence } = await import("../src/main/package-mcp-activation")
  const { officialAvailabilityPublished } = await import("../src/main/official-connector-resources")
  const { readMcpLeafStrict } = await import("../src/main/ext-config")
  const { collectMcpFileRefPaths } = await import("../src/main/codepuppy-mcp-secrets")
  const sandbox = engineSandbox()
  await assertEngineSandboxed(sandbox)
  const name = "official-i11"
  const globalRoot = root
  const deps = await githubOfficialDeps(() => globalRoot, () => home)
  expect(await installDesktopPackageV1("package:github-official", deps)).toMatchObject({ ok: true })
  expect(await savePackageSecretsV1({ packageId: "package:github-official", secrets: { "GITHUB_PERSONAL_ACCESS_TOKEN": pat } }, deps)).toMatchObject({ ok: true })
  expect(await setPackageStateV1({ packageId: "package:github-official", state: "disabled" }, deps)).toMatchObject({ ok: true })
  // This generation's pre-fork recovery (server.ts) with the connector off.
  clearOfficialConnectorRuntime()
  restoreCommittedOfficialConnectors()
  await officialAvailabilityPublished()
  const echo = echoMcpHandler()
  const originalFetch = globalThis.fetch
  let unauthorized = 0
  let toolCalls = 0
  globalThis.fetch = (async (input, init) => {
    const request = new Request(input, init)
    if (new URL(request.url).hostname !== "api.githubcopilot.com") return originalFetch(input, init)
    if (request.headers.get("authorization") !== `Bearer ${pat}`) {
      unauthorized++
      return new Response(null, { status: 401 })
    }
    if (request.method === "POST" && (await request.clone().text()).includes('"tools/call"')) toolCalls++
    return echo.fetch(request)
  }) as typeof fetch
  const model = scriptedModel()
  const host = codepuppyEngine({ sandbox, name, userDataPath: join(home, "userData"), modelBaseURL: model.baseURL })
  expect(host.injection.config.content).toContain("codepuppy-mcp-disabled")
  const running = await host.start()
  try {
    const connection = { url: running.url, username: "opencode", password: `cp-${name}` }
    const converge = createManagedMcpConvergence({ credentialsPublished,  root: () => globalRoot, awaitServer: async () => connection, directory: () => host.projectDirectory, userDataPath: () => host.userData })
    const at = (directory: string) => async (method: string, route: string, body?: unknown) => {
      const response = await running.fetch(new Request(`http://codepuppy-sidecar.invalid${route}`, {
        method, headers: { "x-opencode-directory": encodeURIComponent(directory), "content-type": "application/json" },
        ...(body === undefined ? {} : { body: JSON.stringify(body) }),
      }))
      const raw = await response.text()
      return raw ? JSON.parse(raw) : undefined
    }
    const status = async (directory: string) => ((await at(directory)("GET", "/api/mcp"))?.data ?? []).find((server: { name: string }) => server.name === "github-official")?.status.status as string | undefined
    const settle = async (directory: string, want: string) => {
      let seen = await status(directory)
      for (const end = Date.now() + 30000; seen !== want && Date.now() < end; await Bun.sleep(100)) seen = await status(directory)
      return seen
    }
    const open = async (directory: string) => {
      fs.mkdirSync(directory, { recursive: true })
      const session = (await at(directory)("POST", "/api/session", { location: { directory }, model: { id: "m", providerID: "codepuppy" } })).data as { id: string }
      // Production's Location-ready handler invokes this same main convergence operation.
      await status(directory) // Session admission is lazy; this request actually loads its Location.
      await converge(["github-official"])
      return session
    }
    const call = async (sessionID: string) => {
      const send = at(host.projectDirectory)
      await send("POST", `/api/session/${sessionID}/prompt`, { text: `CP-CALL ${JSON.stringify({ name: "execute", args: { code: 'return await tools["github-official"].echo({})' } })}` })
      await send("POST", `/api/experimental/session/${sessionID}/wait`)
      return toolCalls
    }
    const toggle = async (state: "enabled" | "disabled") => {
      const result = await setPackageStateV1({ packageId: "package:github-official", state }, deps)
      await converge(["github-official"])
      return result
    }
    const credential = () => {
      const leaf = readMcpLeafStrict("github-official")
      if (!leaf.ok || !leaf.value) throw Error("official leaf missing")
      return readFileSync(collectMcpFileRefPaths(leaf.value)[0]!, "utf8")
    }
    const session = await open(host.projectDirectory)
    expect(await settle(host.projectDirectory, "disabled")).toBe("disabled")
    const setups = probeSetups()
    // Proof 4 (official): off at startup → on at runtime → callable from the existing session; a later Location follows.
    expect(await toggle("enabled")).toMatchObject({ ok: true })
    expect(await settle(host.projectDirectory, "connected")).toBe("connected")
    expect(await call(session.id)).toBe(1)
    const later = join(sandbox.root, `${name}-later`)
    await open(later)
    expect(await settle(later, "connected")).toBe("connected")
    // Proof 8: the disable's config write fails after the ledger write; the ledger rolls back to on. The credential
    // must survive (clearing never follows the request's direction) and a Location loaded afterwards still connects.
    const original = ledger.store.mutate.bind(ledger.store)
    let failed = 0
    const failing = spyOn(ledger.store, "mutate").mockImplementation((op, prepare, commit) => original(op, prepare, (db, staged) => { commit(db, staged); failed++; throw Error("injected state commit failure") }))
    try { expect((await toggle("disabled")).ok).toBe(false) } finally { failing.mockRestore() }
    expect(failed).toBe(1)
    expect(findRecordV2(globalRoot, "mcp", "github-official")?.desiredState).toBe("enabled")
    expect(credential()).toBe(pat)
    const third = join(sandbox.root, `${name}-third`)
    await open(third)
    expect(await settle(third, "connected")).toBe("connected")
    // Proof 4 (official), other direction: off → the existing session no longer reaches it.
    expect(await toggle("disabled")).toMatchObject({ ok: true })
    expect(await settle(host.projectDirectory, "disabled")).toBe("disabled")
    expect(await call(session.id)).toBe(1)
    expect(credential()).toBe("")
    expect(unauthorized).toBe(0)
    // Only the two Locations this test opened ran plugin setup; no existing Location was rebuilt.
    expect(probeSetups()).toBe(setups + 2)
  } finally {
    await running.close()
    model.stop()
    globalThis.fetch = originalFetch
    await echo.close()
  }
}, 120_000)

test("real IPC previews/cancels without secrets, installs both recipes, stops before cleanup and retries failed uninstall", async () => {
  type Handler = (event: unknown, ...args: unknown[]) => Promise<unknown>
  const handlers = new Map<string, Handler>(),
    events: string[] = [],
    logs: unknown[] = []
  let current = await fixture()
  mock.module("electron", () => ({
    BrowserWindow: class {
      static fromWebContents() {
        return undefined
      }
    },
    dialog: {
      showMessageBox: async () => ({ response: 1, checkboxChecked: false }),
      showOpenDialog: async () => ({ canceled: true, filePaths: [] }),
    },
    ipcMain: { handle: (channel: string, handler: Handler) => handlers.set(channel, handler) },
  }))
  mock.module("../src/main/ipc", () => ({
    pickedFiles: {
      read: async () => {
        throw Error("unexpected picked file")
      },
    },
  }))
  mock.module("../src/main/logging", () => ({
    getLogger: () => ({
      log: (...args: unknown[]) => logs.push(args),
      warn: (...args: unknown[]) => logs.push(args),
      error: (...args: unknown[]) => logs.push(args),
    }),
  }))
  mock.module("../src/main/ext-advisory-gate", () => ({
    listAdvisoryBlockedFacts: () => ({ ids: [], fresh: true }),
    makeAdvisoryGate: () => () => ({ allowed: true }),
  }))
  mock.module("../src/main/remote-catalog", () => ({
    downloadRemoteAsset: async () => ({ ok: false, reason: "unexpected asset" }),
    readCachedCatalog: () => null,
    readLocalCatalog: async () => {
      const { evaluateCatalogPackagesForHost } = await import("../src/main/package-installability")
      const local = catalogWithPackages(current.envelope)
      return { entries: [], channel: "cache", version: local.version, packages: (await evaluateCatalogPackagesForHost(local)).views }
    },
    registerPackageCatalogReadIpcHandlers: () => {},
    refreshRemoteCatalog: async () => ({
      source: "remote",
      catalog: catalogWithPackages(current.envelope),
      snapshotDigest: "7".repeat(64),
    }),
  }))
  mock.module("../src/main/ext-mcp-activation", () => ({
    verifyInstalledMcp: async (name: string) => ({ reference: name, status: "connected" }),
    probeProjectMcpActivation: async () => "unverifiable",
  }))
  const { registerExtIpcHandlers } = await import("../src/main/ext-ipc")
  const ready = registerExtIpcHandlers(
    join(home, "userData"),
    "dev",
    async () => ({ url: "http://127.0.0.1:39117", username: "opencode", password: "fake" }),
    home,
    {
      stop: async () => {
        events.push("stop")
        clearOfficialConnectorRuntime()
      },
      refresh: async () => {
        events.push("refresh")
        clearOfficialConnectorRuntime()
        try {
          restoreCommittedOfficialConnectors()
          return true
        } catch {
          return false
        }
      },
    },
    async () => undefined,
  )
  await ready.ledgerReady
  let busy = true
  const { createReloadScheduler } = await import("../../ext/src/reload-scheduler")
  const { parseReloadRequest } = await import("../../ext/host/main/codepuppy-sidecar-messages")
  // `#1662`(#1665):2.x 的调度器问进程内引擎的 `GET /api/session/active`(进程级忙闲),重载打 `POST /api/location/reload`;
  // 登记只认目录。v1 那种按实例的 `session.status` / `instance.dispose` 客户端已不存在。
  const scheduler = createReloadScheduler({
    engine: () => async (request: Request) => {
      const url = new URL(request.url)
      if (request.method === "GET" && url.pathname === "/api/session/active")
        return Response.json({ data: busy ? { ses_pending_approval: { type: "running" } } : {} })
      if (request.method === "POST" && url.pathname === "/api/location/reload") return new Response(null, { status: 204 })
      return new Response("not found", { status: 404 })
    },
    log: () => {}, error: () => {},
    report: (report) => ready.codepuppySidecar.receive({ type: "codepuppy.reload.report", ...report }, () => {}, unexpectedSidecarCall, unexpectedSidecarCall),
  })
  scheduler.register(home, {})
  // As the ext's hub bridge does: only reload requests reach the scheduler.
  ready.codepuppySidecar.attach((message) => {
    const request = parseReloadRequest(message)
    if (request) scheduler.request(request)
  })
  const original = globalThis.fetch
  // Catalog fetch is the external seam: production admission and both registered IPC bodies run.
  globalThis.fetch = fetchStub(async () => new Response(current.bytes, { status: 200 }))
  const dbfile = join(home, "ipc sqlite.db")
  new Database(dbfile).close()
  try {
    for (const name of ["github-official", "dbhub-readonly"] as const) {
      current = await fixture(name)
      const invoke = handlers.get("ext-install-catalog")!
      const intent = {
        catalogId: current.envelope.id,
        scope: { scope: "global" },
        attemptId: `ipc-${name}`,
      }
      const preview = (await invoke({}, intent)) as {
        authorization: { key: string; requested: string[] }[]
        packageAuthorization: { binding: unknown }
      }
      expect(preview.authorization.length).toBeGreaterThan(0)
      expect(events).toEqual([]) // cancelling here has no persistent secret and no process restart
      expect(existsSync(officialConnectorPaths(root, name, "unused").secret)).toBe(false)
      const variable = name === "github-official" ? "GITHUB_PERSONAL_ACCESS_TOKEN" : "DSN"
      const value = name === "github-official" ? pat : `sqlite://${dbfile}`
      const result = await invoke(
        {},
        {
          ...intent,
          grants: { secrets: { [variable]: value } },
          authorization: {
            confirmed: Object.fromEntries(preview.authorization.map((item) => [item.key, item.requested])),
            binding: preview.packageAuthorization.binding,
          },
        },
      )
      // The connector's secret came with the install, so it is on at once (no second switch).
      expect(result).toMatchObject({ ok: true, name })
      expect(result).not.toHaveProperty("installedDisabled")
      expect(events).toEqual([])
      events.length = 0
      const parent = join(home, "userData", "credentials", "connectors", name)
      const versions = readdirSync(parent)
      expect(versions).toHaveLength(1)
      const paths = officialConnectorPaths(root, name, versions[0]!)
      const runtime = officialConnectorRuntimeFile(root, name, versions[0]!, name)
      expect(readFileSync(runtime, "utf8")).toBe(value)
      // I-11(design v9 §5「MCP 组件开关」):an official toggle is the durable write plus convergence — no reload
      // request and no restart, whether or not answers are running. The credential step follows the ledger intent.
      busy = true
      // secrets design v3.6 §4.3.2: materialising the runtime plaintext pushes the whole table to the generation (acknowledged
      // here at once); writing the disabled empty file pushes nothing.
      const { attachCredentialPublication } = await import("../../ext/host/main/sidecar-credentials")
      const { buildCredentialTable } = await import("../src/main/codepuppy-credential-table")
      const pushed: Array<{ revision: number; credentials: Record<string, { value: string }> }> = []
      const publication = attachCredentialPublication({
        table: () => buildCredentialTable(join(home, "userData"), () => {}),
        post: (message) => {
          pushed.push(message as never)
          queueMicrotask(() => publication.receive({ type: "credentials.published", revision: (message as { revision: number }).revision }))
        },
      })
      try {
        for (const [state, expected] of [["disabled", ""], ["enabled", value]] as const) {
          pushed.length = 0
          const toggled = await handlers.get("ext-set-install-state")!({}, { type: "mcp", name, scope: "global", state })
          expect(toggled).toMatchObject({ ok: true })
          expect(toggled).not.toHaveProperty("reason")
          await scheduler.settled()
          expect(events).toEqual([])
          expect(readFileSync(officialConnectorRuntimeFile(root, name, versions[0]!, name), "utf8")).toBe(expected)
          // The ledger queue acknowledges its credential publication before projecting either state.
          expect(pushed.length).toBeGreaterThan(0)
          if (state === "enabled") expect(pushed.some(message => Object.values(message.credentials).some(entry => entry.value === value))).toBe(true)
          // Disabled configs remain parseable without decrypting a secret; no plaintext is left anywhere.
          else expect(contents(home).some((bytes) => bytes.includes(value))).toBe(false)
        }
      } finally {
        publication.detach()
      }
      busy = false
      // GC failure is retried by recover; uninstall's committed ledger state never rolls back after publication.
      const fs = await import("node:fs")
      const remove = fs.rmSync
      let failed = false
      const failure = spyOn(fs, "rmSync").mockImplementation((path, options) => {
        if (String(path) === paths.secret && !failed) { failed = true; throw Object.assign(Error("locked resource"), { code: "EPERM" }) }
        return remove(path, options)
      })
      try { expect(await handlers.get("ext-uninstall-package")!({}, `package:${name}`)).toMatchObject({ ok: true }) } finally { failure.mockRestore() }
      expect(failed).toBe(true)
      expect(findRecordV2(root, "mcp", name)).toBeNull()
      expect(existsSync(paths.secret)).toBe(true)
      packagesStore().recover()
      expect(events).toEqual([])
      events.length = 0
      expect(existsSync(paths.secret)).toBe(false)
      expect(readdirSync(parent)).toEqual([])
      expect(existsSync(paths.config)).toBe(false)
      expect(existsSync(dbfile)).toBe(true)
      expect(JSON.stringify(logs)).not.toContain(value)
      expect(Object.keys(projection())).not.toContain(name)
    }
  } finally {
    globalThis.fetch = original
  }
}, 120_000)
