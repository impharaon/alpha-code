import { configureUserDataPath } from "../../../ext/host/main/user-data-path"
import { afterEach, expect, spyOn, test } from "bun:test"
import { parse } from "jsonc-parser"
import * as fs from "node:fs"
import * as os from "node:os"
import * as path from "node:path"
import { normalizeEngineConfigDocument } from "@opencode/core/config/codepuppy-document-check"
import { writeFactoryConfig, writeUserEngineConfig, writeEngineConfigFiles, watchExplicitSources, syncExplicitConfig, explicitConfigPath, engineModelsPath, type ExplicitLayer } from "./engine-explicit-config"
import { convertMcpServerDefinition, convertPluginTree, pluginTreeDigest, type PluginPackageV2 } from "@codepuppy/kernel"
import { captureStandardFixture } from "../../../ext/test-fixtures/plugin-helper/fixture"
import registry from "../../../ext/test-fixtures/plugin-helper/registry/github-registry-version.json"
import { openPackagesStore } from "./packages-store"
import { installPackage, uninstallPackage } from "./packages-store/packages"
import { writeRuntimeSnapshot } from "./packages-store/snapshot"
import { writeProjectPackageProjection } from "./packages-store/projections"
import { layoutPaths } from "../../../ext/host/main/user-data-layout"
import { writeCustomProviderTruth } from "./custom-provider-truth-write"
import { writeLayerFile } from "../../../ext/host/main/layer-file"
import { customProviderSecretName, secretFilePath } from "../../../ext/host/main/codepuppy-secret-files"
import { testBootstrap } from "../../test-component/codepuppy-bootstrap-fixture"
import { recordForkBootstrap, __resetForkBootstrapsForTests } from "../../../ext/host/main/fork-bootstrap"
import { pinAppliedCatalog, writeCatalogSnapshot } from "../../../ext/host/main/codepuppy-live-allowlist"
import { NEUTRALIZED_MCP_SERVER } from "../../../ext/host/main/mcp-default-deny"
const LAYER: ExplicitLayer = {
  policies: [
    { action: "provider.use", resource: "*", effect: "deny" },
    { action: "provider.use", resource: "codepuppy", effect: "allow" },
  ],
  commands: { init: { template: "factory init", description: "guided" }, review: { template: "factory review", subagent: true } },
  skills: ["/factory/a", "/state/engine/skills/package/entry"],
}

const dirs: string[] = []
afterEach(() => {
  __resetForkBootstrapsForTests()
  while (dirs.length) fs.rmSync(dirs.pop()!, { recursive: true, force: true })
})

test("main explicit writes do not adopt another recorded fork or overwrite its platform model table", () => {
  const input = setup()
  const bootstrap = testBootstrap({ globalRoot: input.root, userData: input.userDataPath, platform: { modelProxyBaseURL: "https://gateway.example.invalid/v1" } })
  recordForkBootstrap(bootstrap)
  writeLayerFile(secretFilePath(input.userDataPath, "CODEPUPPY_API_KEY"), "fixture-key")
  pinAppliedCatalog(input.userDataPath, 7)
  const file = explicitConfigPath(input.userDataPath)
  writeUserEngineConfig(file, undefined, input.normalize, input.root)
  expect(JSON.parse(fs.readFileSync(file, "utf8")).providers?.codepuppy).toBeUndefined()
  // The committed producer fixture is the V4 input, projected by the production mapper.
  const wire = JSON.parse(fs.readFileSync(new URL("../../../codepuppy-contracts-consumer/vendor/alpha-platform/contracts/v4/fixtures/producer/model-catalog.json", import.meta.url), "utf8")).value
  expect(writeCatalogSnapshot(input.userDataPath, { fetchedAt: "2026-12-03T00:00:00Z", pricingBasisModelId: wire.pricing_basis_model_id, models: wire.data.map((row: { id: string; display: { name: string; brand: string }; limits: { context_window: number; max_output_tokens: number }; pricing_multiplier: { input: number; output: number }; capabilities: { image_input: boolean } }) => ({ id: row.id, display: row.display, limits: { context: row.limits.context_window, output: row.limits.max_output_tokens }, pricing: row.pricing_multiplier, imageInput: row.capabilities.image_input })) })).toBe(true)
  pinAppliedCatalog(input.userDataPath, 7)
  writeUserEngineConfig(file, undefined, input.normalize, input.root)
  const refreshed = JSON.parse(fs.readFileSync(file, "utf8"))
  expect(refreshed.providers?.codepuppy).toBeUndefined()
  expect(fs.existsSync(engineModelsPath(input.userDataPath))).toBe(false)
})
const tempDir = () => {
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "cp-explicit-")))
  dirs.push(dir)
  return dir
}


function setup() {
  const base = tempDir()
  const root = path.join(base, "state", "env", "dev")
  const userDataPath = path.join(base, "userdata")
  const configDirectory = path.join(userDataPath, "state", "engine", "engine-global")
  configureUserDataPath(userDataPath)
  fs.mkdirSync(root, { recursive: true })
  return { root, userDataPath, userConfig: path.join(root, "codepuppy.jsonc"), configDirectory, normalize: normalizeEngineConfigDocument }
}
const MODELS = { enabled_providers: ["codepuppy"], provider: { codepuppy: { name: "Code Puppy", npm: "@ai-sdk/openai-compatible", options: { baseURL: "https://gateway.example.invalid/v1" }, models: { m: { name: "M" } } } } }

// Integration: real normalizer/schema and main's actual file writers.
test("main keeps factory and user documents in separate global/explicit layers", () => {
  const input = setup()
  fs.mkdirSync(path.dirname(explicitConfigPath(input.userDataPath)), {recursive:true, mode:0o755})
  fs.chmodSync(path.dirname(explicitConfigPath(input.userDataPath)), 0o755)
  const text = `{ // user comment
 "commands": {"init":{"template":"my init"}}, "skills":["/user/skill"], "policies":[{"action":"provider.use","resource":"rogue","effect":"deny"}] }`
  fs.writeFileSync(input.userConfig, text)
  const files = writeEngineConfigFiles({ ...input, layer: LAYER, models: MODELS })
  expect(fs.readFileSync(files.explicitConfig, "utf8")).toBe(text)
  expect(JSON.parse(fs.readFileSync(path.join(input.configDirectory, "opencode.jsonc"), "utf8"))).toEqual({ $schema: "https://opencode.ai/config.json", commands: LAYER.commands, skills: LAYER.skills, policies: LAYER.policies })
  expect(fs.readFileSync(input.userConfig, "utf8")).toBe(text)
  expect(files.explicitConfig).toBe(path.join(input.userDataPath, "state/engine/user-last-good.jsonc"))
  expect(files.models).toBe(engineModelsPath(input.userDataPath))
  expect(fs.statSync(path.dirname(files.explicitConfig)).mode & 0o777).toBe(0o700)
})

test("malformed and non-object input preserve last-good across restart; empty first input never becomes an invalid explicit file", () => {
  const input = setup()
  fs.writeFileSync(input.userConfig, '{"commands":{"one":{"template":"1"}}}')
  const original = writeEngineConfigFiles({ ...input, layer: LAYER, models: undefined })
  const good = fs.readFileSync(original.explicitConfig, "utf8")
  for (const text of ["{ broken", 'null']) {
    fs.writeFileSync(input.userConfig, text)
    const files = writeEngineConfigFiles({ ...input, layer: LAYER, models: undefined })
    expect(files.userError).toBeDefined()
    expect(fs.readFileSync(files.explicitConfig, "utf8")).toBe(good)
  }
  const fresh = setup()
  fs.writeFileSync(fresh.userConfig, "[]")
  expect(writeEngineConfigFiles({ ...fresh, layer: LAYER, models: undefined }).userError).toBeDefined()
  expect(fs.existsSync(explicitConfigPath(fresh.userDataPath))).toBe(false)
})

test("relative file refs keep their original origin and runner handshake rules remain intact", () => {
  const input = setup()
  fs.writeFileSync(input.userConfig, JSON.stringify({ instructions: ["{file:./note.md}"], mcp: { servers: { git: {transport:"stdio",command:"uvx",args:["mcp-server-git"]}, browser:{transport:"stdio",command:"/usr/local/bin/npx",args:["-y","@playwright/mcp"]}, bun:{transport:"stdio",command:"bunx",args:["tool"]}, own:{transport:"stdio",command:"bunx",args:["tool"],timeout:{startup:9000}} } } }))
  const file = explicitConfigPath(input.userDataPath)
  expect(writeUserEngineConfig(file, input.userConfig, normalizeEngineConfigDocument, input.root)).toEqual({})
  const actual = JSON.parse(fs.readFileSync(file,"utf8"))
  expect(actual.instructions).toEqual([`{file:${path.join(input.root,"note.md")}}`])
  expect(actual.mcp.servers.git.command).toBe("uvx")
  expect(actual.mcp.servers.browser.command).toBe("/usr/local/bin/npx")
  expect(actual.mcp.servers.browser.timeout).toBeUndefined()
  expect(actual.mcp.servers.bun.timeout).toEqual({startup:300000})
  expect(actual.mcp.servers.own.timeout).toEqual({startup:9000})
})

test("missing user input is seeded; disabling models removes stale data; no userConfig writes no seed", () => {
  const input=setup()
  writeEngineConfigFiles({...input,layer:LAYER,models:MODELS})
  expect(JSON.parse(fs.readFileSync(input.userConfig,"utf8"))).toEqual({$schema:"https://opencode.ai/config.json"})
  expect(fs.existsSync(engineModelsPath(input.userDataPath))).toBe(true)
  writeEngineConfigFiles({...input,layer:LAYER,models:undefined})
  expect(fs.existsSync(engineModelsPath(input.userDataPath))).toBe(false)
  writeEngineConfigFiles({...input,layer:LAYER,models:MODELS})
  expect(writeEngineConfigFiles({...input,layer:LAYER,models:{enabled_providers:["user-file-provider"],provider:{}}}).models).toBeUndefined()
  expect(fs.existsSync(engineModelsPath(input.userDataPath))).toBe(false)
  const hatch=setup()
  writeEngineConfigFiles({...hatch,userConfig:undefined,layer:{...LAYER,policies:[]},models:undefined})
  expect(fs.existsSync(hatch.userConfig)).toBe(false)
  expect(JSON.parse(fs.readFileSync(path.join(hatch.configDirectory,"opencode.jsonc"),"utf8")).policies).toBeUndefined()
})

test("main watcher updates user last-good and factory skills separately; malformed input and stop retain prior projection", async () => {
  const input=setup()
  fs.writeFileSync(input.userConfig,'{"commands":{"one":{"template":"1"}}}')
  const files=writeEngineConfigFiles({...input,layer:LAYER,models:undefined})
  const factory=path.join(input.configDirectory,"opencode.jsonc")
  let skills=["/gen/one"]
  const logs:string[]=[]
  const stop=watchExplicitSources({file:factory,userFile:files.explicitConfig,normalize:normalizeEngineConfigDocument,root:input.root,userConfig:input.userConfig,layer:LAYER,skills:()=>skills,log:line=>logs.push(line)})
  const until=async(check:()=>boolean,tries=1_200)=>{for(let n=0;n<tries;n++){if(check())return true;await Bun.sleep(25)}return false}
  const atomic=(file:string,text:string)=>{fs.writeFileSync(file+".tmp",text);fs.renameSync(file+".tmp",file)}
  try {
    // fs.watch can return before the OS has finished registering the directory (macOS FSEvents under load), so a write made
    // right after it may produce no event. Re-issue the same write until the first event is observed; later steps need no retry.
    let seen=false
    for(let attempt=0;attempt<15&&!seen;attempt++){
      atomic(input.userConfig,'{"commands":{"two":{"template":"2"}}}')
      seen=await until(()=>fs.readFileSync(files.explicitConfig,"utf8").includes('"two"'),80)
    }
    expect(seen).toBe(true)
    const good=fs.readFileSync(files.explicitConfig,"utf8")
    atomic(input.userConfig,"{broken")
    expect(await until(()=>logs.some(line=>line.includes("keeping the previous engine config")))).toBe(true)
    expect(fs.readFileSync(files.explicitConfig,"utf8")).toBe(good)
    skills=["/gen/two"]
    syncExplicitConfig()
    expect(await until(()=>JSON.parse(fs.readFileSync(factory,"utf8")).skills[0]==="/gen/two")).toBe(true)
    stop()
    atomic(input.userConfig,'{"commands":{"three":{"template":"3"}}}')
    await Bun.sleep(150)
    expect(fs.readFileSync(files.explicitConfig,"utf8")).toBe(good)
  } finally {stop()}
})

// SPEC-computer-use BR-08:包提交后 main 调 syncExplicitConfig;身份文件按当下的快照重写(桌面操控随包包启停),内容不变不写。
test("computer use: a package commit rewrites the identity file through the running watch, and only when it changed", () => {
  const input=setup()
  const files=writeEngineConfigFiles({...input,layer:LAYER,models:undefined})
  const identity=path.join(input.userDataPath,"identity.md")
  fs.mkdirSync(path.dirname(identity),{recursive:true})
  fs.writeFileSync(identity,"off\n")
  let enabled=false
  let renders=0
  const stop=watchExplicitSources({file:path.join(input.configDirectory,"opencode.jsonc"),userFile:files.explicitConfig,normalize:normalizeEngineConfigDocument,root:input.root,userConfig:input.userConfig,layer:LAYER,skills:()=>LAYER.skills,
    identity:{file:identity,render:()=>{renders++;return enabled?"on\n":"off\n"}},log:()=>{}})
  try {
    const before=fs.statSync(identity,{bigint:true})
    syncExplicitConfig()
    const after=fs.statSync(identity,{bigint:true})
    expect(fs.readFileSync(identity,"utf8")).toBe("off\n")
    expect([after.ino,after.mtimeNs]).toEqual([before.ino,before.mtimeNs])
    enabled=true
    syncExplicitConfig()
    expect(fs.readFileSync(identity,"utf8")).toBe("on\n")
    expect(renders).toBe(2)
  } finally {stop()}
})

test("main write failures expose only path and errno, and watcher errors have a listener", () => {
  const input=setup()
  fs.mkdirSync(input.userDataPath,{recursive:true})
  fs.writeFileSync(path.join(input.userDataPath,"state"),"sensitive sentinel")
  let error: unknown
  try {writeEngineConfigFiles({...input,layer:LAYER,models:MODELS})} catch(cause) {error=cause}
  expect(error).toBeInstanceOf(Error)
  expect((error as NodeJS.ErrnoException).code).toMatch(/^E[A-Z]+$/)
  expect((error as Error).message).toContain(path.join(input.userDataPath,"state"))
  expect((error as Error).message).not.toContain("sensitive sentinel")
  const blocked=setup()
  fs.mkdirSync(path.join(engineModelsPath(blocked.userDataPath),"occupied"),{recursive:true})
  expect(()=>writeEngineConfigFiles({...blocked,layer:LAYER,models:undefined})).toThrow(engineModelsPath(blocked.userDataPath))
})

// Integration: a real watcher error remains handled in main.
test("FSWatcher error logs its path and stops without an unhandled error", () => {
  const input=setup()
  const files=writeEngineConfigFiles({...input,layer:LAYER,models:undefined})
  const real=fs.watch
  let watcher: fs.FSWatcher | undefined
  const spy=spyOn(fs,"watch").mockImplementation(((...args:Parameters<typeof fs.watch>) => (watcher=real(...args))) as typeof fs.watch)
  const logs:string[]=[]
  const stop=watchExplicitSources({file:path.join(input.configDirectory,"opencode.jsonc"),userFile:files.explicitConfig,normalize:normalizeEngineConfigDocument,root:input.root,userConfig:input.userConfig,layer:LAYER,skills:()=>LAYER.skills,log:line=>logs.push(line)})
  spy.mockRestore()
  try {
    expect(watcher).toBeDefined()
    expect(()=>watcher!.emit("error",new Error("EMFILE: too many open files, watch"))).not.toThrow()
    expect(logs).toEqual([`Stopped watching ${path.join(input.userDataPath,"state")} for engine config inputs: EMFILE: too many open files, watch`])
  } finally {stop()}
})

// Integration: raw user JSONC and the real engine schema; deprecated keys never abort startup.
test("singular configuration keys report source lines while valid plural keys still load", () => {
  const input = setup()
  const text = `{
 "agent": {"old":{"prompt":"old"}},
 "command": {"old":{"template":"old"}},
 "agents": {"own":{"prompt":"mine"}},
 "mcp": {"old":{"type":"local","command":["tool"]},"servers":{"own":{"transport":"stdio","command":"tool"}}}
}`
  fs.writeFileSync(input.userConfig, text)
  const result = writeEngineConfigFiles({ ...input, layer: LAYER, models: undefined })
  expect(result.userError).toBeUndefined()
  expect(result.diagnostics).toHaveLength(3)
  expect(result.diagnostics![0]).toContain(input.userConfig + " 第 2 行")
  expect(result.diagnostics![1]).toContain("第 3 行")
  const actual = JSON.parse(fs.readFileSync(result.explicitConfig, "utf8"))
  expect(actual.agent).toBeUndefined()
  expect(actual.command).toBeUndefined()
  expect(actual.agents.own.prompt).toBe("mine")
  expect(Object.keys(actual.mcp.servers)).toEqual(["own"])
  expect(fs.readFileSync(input.userConfig, "utf8")).toBe(text)
})

// Integration: pinned feature-dev archive + GitHub registry sample, the same sources as store.test.ts.
test("ledger projects global agent and MCP together and removes the final project MCP without touching user truth", async () => {
  const input = setup()
  const userText = '// personal configuration\n{"agents":{"personal":{"prompt":"mine"}}}\n'
  fs.writeFileSync(input.userConfig, userText)
  const project = path.join(input.userDataPath, "project")
  const projectFile = path.join(project, ".codepuppy", "codepuppy.jsonc")
  fs.mkdirSync(path.dirname(projectFile), { recursive: true })
  const projectText = '// keep this comment\n{"agents":{"personal":{"prompt":"project"}},"mcp":{"servers":{"personal":{"transport":"stdio","command":"tool"}}}}\n'
  fs.writeFileSync(projectFile, projectText)
  const capture = await captureStandardFixture("claude:feature-dev")
  const identity = { id: "claude-code:projection-sample", ownership: { authored: "recorded upstream", curated: false, distributed: "third-party" as const, supportTier: "community" as const } }
  const agent = await convertPluginTree(capture, identity)
  const mcp = convertMcpServerDefinition(registry.server, { kind: "mcp-registry", locator: "https://registry.modelcontextprotocol.io" }, identity)
  if (agent.package.materialization !== "copy" || mcp.package.materialization !== "copy") throw Error("Expected copied samples")
  const bytes = new Map<string, Uint8Array>()
  for (const node of agent.package.tree) if (node.kind === "file") bytes.set(node.path, agent.replacements.get(node.path) ?? await capture.readFile(node.path))
  for (const [file, data] of mcp.replacements) bytes.set(file, data)
  const tree = [...agent.package.tree, ...mcp.package.tree]
  const manifest: PluginPackageV2 = { ...agent.package, entries: [...agent.package.entries, ...mcp.package.entries], tree, treeDigest: pluginTreeDigest(tree), secrets: mcp.package.secrets }
  const logs: string[] = []
  const file = explicitConfigPath(input.userDataPath)
  const store = openPackagesStore({ userDataPath: input.userDataPath, pluginDataHome: path.join(input.userDataPath, "engine-data"), credentialPush: async () => {}, runtimeSnapshot: db => writeRuntimeSnapshot(db, input.userDataPath, path.join(input.userDataPath, "engine-data")),
    engineProjection: () => { writeUserEngineConfig(file, input.userConfig, input.normalize, layoutPaths(input.userDataPath).engine) },
    projectProjection: (_db, key, savedPath) => { expect(savedPath).toBe(project); writeProjectPackageProjection(input.userDataPath, key, savedPath!) }, engineReload: () => {}, log: line => logs.push(line) })
  store.recover()
  try {
    const install = { manifest, scope: "global" as const, readFile: async (file: string) => bytes.get(file)!, secrets: new Map(manifest.secrets.map(need => [need.id, "fixture-token"])) }
    await installPackage(store, input.userDataPath, install)
    let document = parse(fs.readFileSync(file, "utf8"))
    expect(Object.keys(document.agents).length).toBeGreaterThan(1)
    // DESIGN-v033-core-reliability §4.5 / R29(#1919):托管包 MCP 在热层只写中和形态 —— 显式文件监视不得先于托管收敛启动它(唯一启动方)。
    const server = Object.keys(document.mcp.servers)[0]!
    expect(document.mcp.servers[server]).toEqual(NEUTRALIZED_MCP_SERVER)
    expect(JSON.stringify(document)).not.toContain("fixture-token")
    expect(fs.readFileSync(input.userConfig, "utf8")).toBe(userText)
    await uninstallPackage(store, manifest.id, "global")
    document = parse(fs.readFileSync(file, "utf8"))
    expect(document.agents).toEqual({ personal: { prompt: "mine" } })
    expect(document.mcp).toBeUndefined()
    await installPackage(store, input.userDataPath, { ...install, scope: { project } })
    const projected = fs.readFileSync(projectFile, "utf8")
    expect(projected).toContain("// keep this comment")
    const parsed = parse(projected)
    expect(parsed.agents).toEqual({ personal: { prompt: "project" } })
    expect(Object.keys(parsed.mcp.servers)).toHaveLength(2)
    expect(Object.entries(parsed.mcp.servers).filter(([name]) => name !== "personal").map(([, server]) => server)).toEqual([NEUTRALIZED_MCP_SERVER])
    expect(parsed.commands).toBeUndefined()
    await uninstallPackage(store, manifest.id, { project })
    expect(parse(fs.readFileSync(projectFile, "utf8")).mcp.servers).toEqual({ personal: { transport: "stdio", command: "tool" } })
    expect(logs.some(line => line.includes("config busy"))).toBe(false)
  } finally { await store.close() }
})

test("state custom providers merge into the explicit image with private key references", () => {
  const input = setup()
  // Existing CustomProviderRecord sample from custom-provider-derivation.test.ts.
  writeCustomProviderTruth(layoutPaths(input.userDataPath).customProviders, [{ id: "my-openai", name: "My OpenAI", compat: "openai", baseURL: "https://api.openai.com/v1", models: ["gpt-4.1"] }], writeLayerFile)
  writeLayerFile(secretFilePath(input.userDataPath, customProviderSecretName("my-openai")), "fixture-key")
  const text = '{"providers":{"mine":{"name":"Personal"}}}'
  fs.writeFileSync(input.userConfig, text)
  const result = writeEngineConfigFiles({ ...input, layer: LAYER, models: undefined })
  expect(result.userError).toBeUndefined()
  const document = JSON.parse(fs.readFileSync(result.explicitConfig, "utf8"))
  expect(document.providers["my-openai"].settings.baseURL).toBe("https://api.openai.com/v1")
  expect(document.providers["my-openai"].settings.apiKey).toBe(`{file:${secretFilePath(input.userDataPath, customProviderSecretName("my-openai"))}}`)
  expect(document.providers.mine.name).toBe("Personal")
  expect(JSON.stringify(document)).not.toContain("fixture-key")
  expect(fs.readFileSync(input.userConfig, "utf8")).toBe(text)
})

// Module layer: project projection uses the existing hidden-root and artifact-path admission.
test("package project projection refuses redirected hidden roots and configuration leaves", () => {
  for (const redirect of ["root", "leaf"]) {
    const input = setup()
    const project = path.join(input.userDataPath, "project")
    const foreign = path.join(input.userDataPath, "foreign")
    fs.mkdirSync(project, { recursive: true })
    fs.mkdirSync(foreign, { recursive: true })
    const file = path.join(project, ".codepuppy", "codepuppy.jsonc")
    const victim = path.join(foreign, "codepuppy.jsonc")
    fs.writeFileSync(victim, '{"private":"untouched"}')
    if (redirect === "root") fs.symlinkSync(foreign, path.dirname(file), "dir")
    if (redirect === "leaf") { fs.mkdirSync(path.dirname(file)); fs.symlinkSync(victim, file) }
    expect(() => writeProjectPackageProjection(input.userDataPath, "project", project)).toThrow()
    expect(fs.readFileSync(victim, "utf8")).toBe('{"private":"untouched"}')
  }
})
