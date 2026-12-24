import { catalogWithCurrentRecipes, producerArchive } from "../test-fixtures/catalog-v2/fixture"
import { packageComponentId } from "../src/main/packages-store/names"
import { configureMainEngineStorage, publishTestBootstrap, testLaunchers } from "./codepuppy-bootstrap-fixture"
import { layoutPaths } from "../../ext/host/main/user-data-layout"
import { writeLayerFile } from "../../ext/host/main/layer-file"
import { normalizeEngineConfigDocument, checkEngineConfigDocument } from "./codepuppy-bootstrap-fixture"
import { afterEach, beforeEach, expect, mock, spyOn, test } from "bun:test"
import { createCipheriv, createDecipheriv, randomBytes } from "node:crypto"
import { EventEmitter } from "node:events"
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { dirname, join } from "node:path"
import { Database } from "bun:sqlite"
import { createElectronStub } from "./req053-electron-stub"

let home = "",
  root = "",
  scratch = ""
const warnings: string[] = []
const key = randomBytes(32)
mock.module("virtual:opencode-server", () => ({ normalizeEngineConfigDocument, checkEngineConfigDocument }))
mock.module("electron", () => createElectronStub({ userDataPath: () => join(home, "userData") }))
mock.module("../src/main/store", () => ({ getStore: () => ({ get: () => null, set: () => {}, delete: () => {} }) }))
mock.module("../src/main/logging", () => ({
  getLogger: () => ({ log: () => {}, warn: (line: string) => warnings.push(line), error: () => {} }),
  write: () => {},
  rotateServerLogs: () => {},
}))
// Only the OS keychain boundary is replaced; corrupted ciphertext fails actual authenticated decryption.
mock.module("../src/main/codepuppy-keychain-backend", () => ({
  keychainBackend: () => ({
    isEncryptionAvailable: () => true,
    encryptString: (value: string) => {
      const iv = randomBytes(12),
        cipher = createCipheriv("aes-256-gcm", key, iv)
      return Buffer.concat([iv, cipher.update(value), cipher.final(), cipher.getAuthTag()])
    },
    decryptString: (value: Buffer) => {
      const cipher = createDecipheriv("aes-256-gcm", key, value.subarray(0, 12))
      cipher.setAuthTag(value.subarray(-16))
      return Buffer.concat([cipher.update(value.subarray(12, -16)), cipher.final()]).toString()
    },
  }),
}))
const { initCodePuppyEnvironment, getCodePuppyEnvironment, __resetCodePuppyEnvironmentForTests } = await import(
  "../../ext/host/main/codepuppy-environment"
)
const {
  officialRuntimeRoot,
  officialConnectorConfig,
  officialConnectorPaths,
  prepareOfficialConnector,
  clearOfficialConnectorRuntime,
  clearOfficialConnectorRuntimeOnExit,
} = await import("../src/main/official-connector-resources")
const { findRecordV2 } = await import("../src/main/packages-store/queries")
const { packageStoreFixture } = await import("./package-store-fixture")
const { packagesStore } = await import("../src/main/packages-store/service")
const { prepareCatalogPackage } = await import("../src/main/packages-store/catalog")
const { installPackage } = await import("../src/main/packages-store/packages")
const { packageEngineDocument } = await import("../src/main/packages-store/projections")
const { readPackageAllowSet } = await import("../../ext/src/gen-skill-paths")
const { engineGlobalConfigDirectory } = await import("../src/main/engine-paths")
let ledger: ReturnType<typeof packageStoreFixture>
function projection() { return (packageEngineDocument(join(home, "userData"), "global").mcp as { servers: Record<string, Record<string, unknown>> }).servers }
function generation(name: string) { return packagesStore().read(db => String(db.prepare("SELECT tx_id FROM package_secrets JOIN packages USING(pkg) WHERE package_id = ?").get("package:" + name)!.tx_id)) }
const { writeWorkspaceTruth, fenceWorkspaceTruthPath } = await import("../src/main/process-fence-workspaces")
const { spawnLocalServer } = await import("../src/main/server")
const { creditDanglingSweepForSpawn } = await import("../src/main/dangling-sweep-latch")
const { collectMcpFileRefPaths } = await import("../src/main/codepuppy-mcp-secrets")
const { installGenerationFence } = await import("./generation-fence")
const saved: Record<string, string | undefined> = {}
const envKeys = ["SHELL", "CODEPUPPY_SECRETS_DISABLE", "CODEPUPPY_GLOBAL_DIR", "XDG_DATA_HOME", "XDG_STATE_HOME"]
beforeEach(() => {
  for (const name of envKeys) saved[name] = process.env[name]
  __resetCodePuppyEnvironmentForTests()
  delete process.env.CODEPUPPY_GLOBAL_DIR
  scratch = mkdtempSync(join(tmpdir(), "official-recovery-"))
  home = join(scratch, "home")
  mkdirSync(home)
  mkdirSync(join(home, "userData"), { mode: 0o700 })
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
  process.env.SHELL = "nu"
  process.env.CODEPUPPY_SECRETS_DISABLE = "1"
  process.env.XDG_DATA_HOME = join(home, "xdg-data")
  process.env.XDG_STATE_HOME = join(home, "xdg-state")
  warnings.length = 0
  installGenerationFence(scratch)
  ledger = packageStoreFixture(join(home, "userData"))
  // `#1889`: main projects DBHub with the bundled Node of this generation's bootstrap; the fixture's document has no launchers.
  const paths = layoutPaths(join(home, "userData"))
  publishTestBootstrap({ userData: join(home, "userData"), userConfig: paths.config, globalRoot: paths.engine, runtimeSnapshot: paths.runtimeSnapshot, registryChannel: "dev", launchers: testLaunchers(scratch) })
})
afterEach(async () => {
  await ledger.close()
  clearOfficialConnectorRuntime()
  __resetCodePuppyEnvironmentForTests()
  for (const name of envKeys) {
    if (saved[name] === undefined) delete process.env[name]
    else process.env[name] = saved[name]
  }
  rmSync(scratch, { recursive: true, force: true })
})
class Child extends EventEmitter {
  stdout = new EventEmitter()
  stderr = new EventEmitter()
  postMessage(message: { type: string }) {
    if (message.type === "start") queueMicrotask(() => this.emit("message", { type: "ready" }))
    if (message.type === "stop") queueMicrotask(() => this.emit("exit", 0))
  }
  kill() {
    queueMicrotask(() => this.emit("exit", 0))
  }
}
async function spawn(child: Child, observe: () => void, onExit?: (code: number) => void) {
  creditDanglingSweepForSpawn()
  const result = await spawnLocalServer("127.0.0.1", 39117, "fake", {
    userDataPath: join(home, "userData"),
    fork: (() => {
      observe()
      return child
    // A fake UtilityProcess (events, postMessage, kill only), typed as the other spawn cases type theirs.
    }) as unknown as NonNullable<Parameters<typeof spawnLocalServer>[3]["fork"]>,
    planFence: () => ({ profile: "(version 1)\n(allow default)", addonPath: "/nonexistent/fixture.node" }),
    egressProxy: async () => ({ port: 39118 }),
    healthCheck: async () => true,
    onExit,
  })
  await result.health.wait
  return result
}
async function seed(name: "github-official" | "dbhub-readonly", value: string) {
  // Signed package and its pinned public payload from the shipped corpus; DBHub at the current bundled-Node recipe (#1889).
  const catalog = catalogWithCurrentRecipes()
  const prepared = await prepareCatalogPackage({ catalog, packageId: "package:" + name, fetchAsset: producerArchive })
  await installPackage(packagesStore(), join(home, "userData"), { manifest: prepared.manifest, componentNames: prepared.componentNames, scope: "global", desiredState: "enabled", readFile: async path => prepared.files.get(path)!, secrets: new Map([[prepared.manifest.secrets[0]!.id, value]]) })
  const { restoreCommittedOfficialConnectors, officialAvailabilityPublished } = await import("../src/main/official-connector-resources")
  restoreCommittedOfficialConnectors()
  await officialAvailabilityPublished()
}
test.each(["deleted workspace", "moved SQLite", "decryption failure"])(
  "real spawn isolates %s and still forks with needs-reentry",
  async (failure) => {
    const workspace = join(home, "workspace")
    mkdirSync(workspace)
    const database = join(workspace, "fixture.db")
    new Database(database).close()
    await seed("github-official", "github_pat_FAKE_RECOVERY")
    await seed("dbhub-readonly", `sqlite://${database}`)
    const failed = failure === "decryption failure" ? "github-official" : "dbhub-readonly"
    const healthy = failed === "github-official" ? "dbhub-readonly" : "github-official"
    if (failure === "deleted workspace") {
      writeWorkspaceTruth(fenceWorkspaceTruthPath(join(home, "userData")), [workspace], { ...{
        mkdirSync,
        writeFileSync,
        renameSync,
        rmSync,
      }, writeLayerFile })
      rmSync(workspace, { recursive: true })
    }
    if (failure === "moved SQLite") renameSync(database, database + ".moved")
    if (failure === "decryption failure")
      writeFileSync(join(officialConnectorPaths(root, failed, generation(failed)).secret, "secret.enc"), "invalid ciphertext")
    const diagnostics = spyOn(console, "warn").mockImplementation((line) => warnings.push(String(line)))
    let forks = 0
    try {
      const result = await spawn(new Child(), () => {
        forks++
        const config = projection()
        expect(config[failed].disabled).toBe(true)
        expect(config[healthy].disabled).not.toBe(true)
        const refs = collectMcpFileRefPaths(config[failed])
        expect(refs).toHaveLength(1)
        expect(readFileSync(refs[0]!, "utf8")).toBe("")
        expect(readFileSync(collectMcpFileRefPaths(config[healthy])[0]!, "utf8").length).toBeGreaterThan(0)
        // I-11(v9-8):the failed connector keeps this version's complete definition and remote record (later Locations
        // never get a neutralized entry); the allow-set the forked Locations read keeps it off, the healthy one on,
        // and the ledger intent is untouched, so the next successful restore turns it back on by itself.
        expect(findRecordV2(root, "mcp", failed)?.id).toBe(packageComponentId("package:" + failed, "", "mcp:" + failed))
        expect(config[failed].type).toBe(failed === "github-official" ? "remote" : "local")
        const allowSet = readPackageAllowSet(root)!
        expect(allowSet.mcp).toEqual(expect.arrayContaining([{ name: failed, enabled: false }, { name: healthy, enabled: true }]))
        expect(findRecordV2(root, "mcp", failed)?.desiredState).toBe("enabled")
      })
      expect(forks).toBe(1)
      expect(warnings).toContain(`official-connector-needs-reentry: ${failed}`)
      expect(warnings.join("\n")).not.toContain("github_pat_FAKE_RECOVERY")
      await result.listener.stop()
    } finally {
      diagnostics.mockRestore()
    }
  },
)
// SPEC-engine-config-fence BR-03(片 ② 单元 A 审查 Major):每次 spawn 先清掉上一代的运行期目录,再由恢复建这一代的新目录并把新的
// {file:} 引用写进 codepuppy.jsonc;恢复之后派生的定义引用这一代的文件、文件在。
// DESIGN-v033-core-reliability §4.5 / R29(#1919):fork 那一刻 main 写的显式文件对托管包 MCP 只有中和形态、不带任何 DSN 引用 ——
// 连接只由托管收敛按恢复之后的定义打开,显式文件里不可能残留上一代被清掉的引用。
test("the explicit engine config at fork carries only the neutral form of the official connector; the restored definition references this generation's file", async () => {
  const database = join(home, "fixture.db")
  new Database(database).close()
  await seed("dbhub-readonly", `sqlite://${database}`)
  const refOf = (text: string) => /\{file:([^}]*dbhub-readonly[^}]*\/DSN)\}/.exec(text)?.[1]
  const first = await spawn(new Child(), () => {})
  const previous = refOf(JSON.stringify(projection()))
  expect(previous).toBeDefined()
  await first.listener.stop()
  let atFork: { ref?: string; neutral?: boolean; exists?: boolean; jsonc?: string } = {}
  const result = await spawn(new Child(), () => {
    const explicit = readFileSync(join(home, "userData", "state/engine", "user-last-good.jsonc"), "utf8")
    const jsonc = refOf(JSON.stringify(projection()))
    atFork = { ref: refOf(explicit), neutral: explicit.includes("http://127.0.0.1:1/codepuppy-mcp-disabled"), exists: jsonc !== undefined && existsSync(jsonc), jsonc }
  })
  expect(atFork.jsonc).not.toBe(previous)
  expect(atFork.ref).toBeUndefined()
  expect(atFork.neutral).toBe(true)
  expect(atFork.exists).toBe(true)
  await result.listener.stop()
})

test("startup sweeps stale runtime roots even with no installed connector", async () => {
  const parent = dirname(officialRuntimeRoot(root))
  clearOfficialConnectorRuntime()
  const stale = [process.pid, process.ppid, 2147483647].map((pid) =>
    join(parent, `${pid}-00000000-0000-0000-0000-000000000000`),
  )
  for (const dir of stale) {
    mkdirSync(dir, { mode: 0o700 })
    writeFileSync(join(dir, "fake-secret"), "FAKE_ORPHAN_PAT", { mode: 0o600 })
  }
  const result = await spawn(new Child(), () => stale.forEach((dir) => expect(existsSync(dir)).toBe(false)))
  await result.listener.stop()
})
test("runtime cleanup failure cannot interrupt sidecar exit, pending probes or onExit", async () => {
  await seed("github-official", "github_pat_FAKE_EXIT")
  const child = new Child(),
    exits: number[] = []
  const result = await spawn(
    child,
    () => {},
    (code) => exits.push(code),
  )
  const run = officialRuntimeRoot(root)
  const pending = result.listener.probeWrite(home)
  chmodSync(run, 0o755)
  const diagnostics = spyOn(console, "warn").mockImplementation((line) => warnings.push(String(line)))
  try {
    expect(() => child.emit("exit", 0)).not.toThrow()
    expect((await pending).outcome).toBe("unknown")
    // Failure reconciliation precedes onExit; pending probes still close immediately.
    await Promise.resolve()
    expect(exits).toEqual([0])
    expect(warnings).toContain("official connector runtime cleanup failed on exit")
    await result.listener.stop()
  } finally {
    chmodSync(run, 0o700)
    diagnostics.mockRestore()
  }
})

// index.ts will-quit and the real child-exit path above share this exact cleanup boundary.
test("application exit cleanup logs failure and returns so remaining quit handlers can run", () => {
  const run = officialRuntimeRoot(root)
  chmodSync(run, 0o755)
  const diagnostics = spyOn(console, "warn").mockImplementation((line) => warnings.push(String(line)))
  try {
    expect(() => clearOfficialConnectorRuntimeOnExit()).not.toThrow()
    expect(warnings).toEqual(["official connector runtime cleanup failed on exit"])
    expect(existsSync(run)).toBe(true)
  } finally {
    chmodSync(run, 0o700)
    diagnostics.mockRestore()
  }
})
