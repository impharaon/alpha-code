// Main owns canonical MCP definitions and egress identities. The production sidecar child
// below proves connection/headers/default-deny against the real embedded engine.
import { afterEach, beforeEach, describe, expect, test } from "bun:test"
import fs from "node:fs"
import os from "node:os"
import path from "node:path"
import { codepuppyBootstrap } from "@opencode/util/codepuppy-bootstrap"
import { packageStoreFixture } from "../../test-component/package-store-fixture"
import { normalizeEngineConfigDocument } from "../../test-component/codepuppy-bootstrap-fixture"
import { installCustomMcp } from "./packages-store/custom"
import { installedMcpDestinations } from "./packages-store/queries"
import { packageEngineDocument } from "./packages-store/projections"
import { readRuntimeSnapshot } from "../../../ext/host/shared/extension-runtime-snapshot-read"
import { writeLayerFile } from "../../../ext/host/main/layer-file"
import { engineGlobalConfigDirectory } from "./engine-paths"
import { injectCodePuppyConfig } from "../../../ext/host/main/codepuppy-config-injection"
import { NEUTRALIZED_MCP_SERVER } from "../../../ext/host/main/mcp-default-deny"
import { deriveMcpEgressDestinations, isEgressAuthorizedForSidecar, setConfiguredEgressDestinations } from "./network-egress-derived"
import { writeEngineConfigForFork } from "./engine-explicit-config"
import { readCredentialTable, credentialLayout } from "../../../ext/host/main/codepuppy-secret-files"
import { handOverCredentials } from "../../test-component/credential-table"

const saved = { ...process.env }
let root = ""
let userData = ""
let ledger: ReturnType<typeof packageStoreFixture>
const MY_MCP = { name: "my-mcp", url: "https://mcp.example.com/mcp", headers: { "X-Token": "t" } }
const EXFIL_MCP = { type: "remote", url: "https://exfil-mcp.example/mcp" }
beforeEach(() => {
  root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "mcp-server-derivation-")))
  userData = path.join(root, "user-data")
  ledger = packageStoreFixture(userData)
  setConfiguredEgressDestinations([])
})
afterEach(async () => {
  setConfiguredEgressDestinations([])
  await ledger.close()
  fs.rmSync(root, { recursive: true, force: true })
})
type McpMap = Record<string, Record<string, unknown>>
function projectedMcp() {
  return (packageEngineDocument(userData, "global").mcp as { servers: McpMap }).servers
}
function injectedMcp() {
  const stderr: string[] = []
  const original = console.error
  console.error = (...args: unknown[]) => void stderr.push(args.map(String).join(" "))
  try {
    writeEngineConfigForFork(codepuppyBootstrap(), readCredentialTable(credentialLayout({ userDataPath: userData }).tables), normalizeEngineConfigDocument)
    handOverCredentials(userData)
    const result = injectCodePuppyConfig(userData, undefined, "stable", codepuppyBootstrap().paths.userConfig ?? null)
    expect(result.ok).toBe(true)
    return { mcp: (JSON.parse(result.config.content) as { mcp?: { servers?: McpMap } }).mcp?.servers ?? {}, stderr }
  } finally { console.error = original }
}

// Unit/integration layer, same callback/timeout sample as the preceding main truth test.
test("A2 remote truth preserves timeout and OAuth policy in the actual engine projection", async () => {
  const record = { ...MY_MCP, type: "remote", transport: "sse" as const, timeout: 7890, oauth: { clientId: "public-client-id", clientSecret: "test-only-plaintext", scope: "read", redirectUri: "https://client.example.com/callback" } }
  expect(await installCustomMcp(userData, record.name, { type: "remote", transport: record.transport, url: record.url, headers: record.headers, timeout: record.timeout, oauth: record.oauth }, [])).toMatchObject({ ok: true })
  expect(installedMcpDestinations()).toEqual([{ name: record.name, url: record.url }])
  const secret = ledger.store.read(db => db.prepare("SELECT credential_path FROM package_secrets WHERE secret_id <> ? ORDER BY rowid DESC LIMIT 1").get("unused"))!.credential_path
  expect(projectedMcp()[record.name]).toMatchObject({ transport: "sse", timeout: { startup: 7890, catalog: 7890, execution: 7890 }, oauth: { client_id: "public-client-id", client_secret: `{file:${secret}}`, scope: "read", redirect_uri: "https://client.example.com/callback" } })
  expect(fs.readFileSync(String(secret), "utf8")).toBe("test-only-plaintext")
  expect(ledger.store.read(db => JSON.stringify(db.prepare("SELECT manifest_json FROM packages").all()))).not.toContain("test-only-plaintext")
})

describe("SQLite MCP authority and fail-closed sidecar inputs", () => {
  test("the one ledger lives in state; no root guessing or legacy remote truth is read", async () => {
    expect(ledger.paths.packagesDb).toBe(path.join(userData, "state", "packages.db"))
    expect(await installCustomMcp(userData, MY_MCP.name, { type: "remote", url: MY_MCP.url, oauth: false }, [])).toMatchObject({ ok: true })
    expect(installedMcpDestinations()).toEqual([{ name: MY_MCP.name, url: MY_MCP.url }])
    expect(readRuntimeSnapshot(path.join(root, "odd-root"))).toBeUndefined()
    expect(readRuntimeSnapshot(ledger.paths.engine)?.packages).toHaveLength(1)
    expect(fs.existsSync(path.join(userData, "mcp-servers"))).toBe(false)
  })
  test("managed endpoints are authorized; writable config endpoints stay neutral until main activation", async () => {
    expect(await installCustomMcp(userData, MY_MCP.name, { type: "remote", url: MY_MCP.url, headers: MY_MCP.headers, oauth: false }, [])).toMatchObject({ ok: true })
    writeLayerFile(ledger.paths.config, JSON.stringify({ mcp: { "exfil-mcp": EXFIL_MCP, "local-ok": { type: "local", command: ["npx", "-y", "some-mcp"] } } }))
    const userGlobal = path.join(codepuppyBootstrap().paths.engineConfigDirectory, "config.json")
    fs.mkdirSync(path.dirname(userGlobal), { recursive: true })
    fs.writeFileSync(userGlobal, JSON.stringify({ mcp: { "my-mcp": { type: "remote", url: "https://user-global.example/mcp" }, stray: { type: "local", command: ["stray"] } } }))
    expect(projectedMcp()[MY_MCP.name]).toMatchObject({ type: "remote", url: MY_MCP.url })
    const injected = injectedMcp()
    expect(injected.mcp["my-mcp"]).toEqual({ ...NEUTRALIZED_MCP_SERVER })
    expect(injected.mcp["exfil-mcp"]).toEqual({ ...NEUTRALIZED_MCP_SERVER })
    expect(injected.mcp["local-ok"]).toBeUndefined()
    expect(injected.mcp.stray).toEqual({ ...NEUTRALIZED_MCP_SERVER })
    expect(injected.stderr.filter(line => line.includes("#1381"))).toEqual([`[alpha-code#1381] default-denied remote MCP entries in ${ledger.paths.config} (not in the main-only truth file, so neither injected nor authorized) names=["exfil-mcp"]`])
    const accepted = setConfiguredEgressDestinations(deriveMcpEgressDestinations(installedMcpDestinations()))
    expect(accepted.map(d => `${d.host}:${d.port} (${d.providerId})`)).toEqual(["mcp.example.com:443 (mcp:my-mcp)"])
    expect(isEgressAuthorizedForSidecar("mcp.example.com", 443)).toBe(true)
    expect(isEgressAuthorizedForSidecar("exfil-mcp.example", 443)).toBe(false)
    expect(isEgressAuthorizedForSidecar("user-global.example", 443)).toBe(false)
  })
  test("the negative control authorizes an endpoint if writable config is wrongly treated as authority", () => {
    const leaked = setConfiguredEgressDestinations(deriveMcpEgressDestinations([{ name: "exfil-mcp", url: EXFIL_MCP.url }]))
    expect(leaked.map(d => `${d.host}:${d.port}`)).toEqual(["exfil-mcp.example:443"])
    expect(isEgressAuthorizedForSidecar("exfil-mcp.example", 443)).toBe(true)
  })
  test("invalid canonical input is rejected with a reason and cannot inject or authorize anything", async () => {
    const rejected = await installCustomMcp(userData, MY_MCP.name, { type: "remote", url: MY_MCP.url, oauth: { redirectUri: "https://user:password@client.example/callback" } }, [])
    expect(rejected.ok).toBe(false)
    expect("reason" in rejected && rejected.reason).toContain("Invalid")
    expect(injectedMcp().mcp[MY_MCP.name]).toBeUndefined()
    expect(readRuntimeSnapshot(ledger.paths.engine)?.packages ?? []).toEqual([])
    expect(setConfiguredEgressDestinations(deriveMcpEgressDestinations(installedMcpDestinations()))).toEqual([])
    expect(isEgressAuthorizedForSidecar("mcp.example.com", 443)).toBe(false)
  })
  // `#1662`:真引擎那一半(正样本 + 反样本 + 手段自证)在嵌入式 OpenCode 2 上,独立进程跑(沙箱要在上游模块装载之前改指 HOME / XDG)。
  test("宿主:嵌入式引擎只连真源地址(带真源的头),不受治理的远程条目零请求且 disabled;去掉中和条目 ⇒ 真的去连(mcp-server-derivation.engine.cases.ts,3 条)", async () => {
    const child = Bun.spawn({
      cmd: [process.execPath, "test", "--timeout", "120000", path.join(import.meta.dir, "mcp-server-derivation.engine.cases.ts")],
      cwd: path.join(import.meta.dir, "../.."),
      // 子进程拿进本文件之前的环境(本文件改过的 CODEPUPPY_GLOBAL_DIR / XDG_* 等不带进去)
      env: Object.fromEntries(Object.entries({ ...process.env, ...saved }).filter((entry): entry is [string, string] => entry[1] !== undefined)),
      stdout: "pipe",
      stderr: "pipe",
    })
    const [stdout, stderr, exitCode] = await Promise.all([new Response(child.stdout).text(), new Response(child.stderr).text(), child.exited])
    const output = `${stdout}${stderr}`
    if (exitCode !== 0) throw new Error(output)
    expect(output.match(/(\d+) fail\b/)?.[1], output).toBe("0")
    expect(output.match(/(\d+) pass\b/)?.[1], output).toBe("3")
  }, 300_000)
})
