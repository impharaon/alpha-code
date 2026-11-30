import { afterEach, expect, spyOn, test } from "bun:test"
import * as fs from "node:fs"
import * as os from "node:os"
import * as path from "node:path"
import { normalizeEngineConfigDocument } from "@opencode/core/config/codepuppy-document-check"
import { writeFactoryConfig, writeUserEngineConfig, writeEngineConfigFiles, watchExplicitSources, explicitConfigPath, engineModelsPath, type ExplicitLayer } from "./engine-explicit-config"
const LAYER: ExplicitLayer = {
  policies: [
    { action: "provider.use", resource: "*", effect: "deny" },
    { action: "provider.use", resource: "codepuppy", effect: "allow" },
  ],
  commands: { init: { template: "factory init", description: "guided" }, review: { template: "factory review", subagent: true } },
  skills: ["/factory/a", "/root/ext-store/skill--a/generations/gen-000001-aaaaaa"],
}

const dirs: string[] = []
afterEach(() => {
  while (dirs.length) fs.rmSync(dirs.pop()!, { recursive: true, force: true })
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
  fs.writeFileSync(input.userConfig, JSON.stringify({ instructions: ["{file:./note.md}"], mcp: { git: {type:"local",command:["uvx","mcp-server-git"]}, browser:{type:"local",command:["/usr/local/bin/npx","-y","@playwright/mcp"]}, bun:{type:"local",command:["bunx","tool"]}, own:{type:"local",command:["bunx","tool"],timeout:9000} } }))
  const file = explicitConfigPath(input.userDataPath)
  expect(writeUserEngineConfig(file, input.userConfig, normalizeEngineConfigDocument, input.root)).toEqual({})
  const actual = JSON.parse(fs.readFileSync(file,"utf8"))
  expect(actual.instructions).toEqual([`{file:${path.join(input.root,"note.md")}}`])
  expect(actual.mcp.git.command).toEqual(["uvx","mcp-server-git"])
  expect(actual.mcp.browser.command).toEqual(["/usr/local/bin/npx","-y","@playwright/mcp"])
  expect(actual.mcp.browser.timeout).toBeUndefined()
  expect(actual.mcp.servers.bun.timeout).toEqual({startup:300000})
  expect(actual.mcp.own.timeout).toBe(9000)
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
  const until=async(check:()=>boolean)=>{for(let n=0;n<80;n++){if(check())return true;await Bun.sleep(25)}return false}
  const atomic=(file:string,text:string)=>{fs.writeFileSync(file+".tmp",text);fs.renameSync(file+".tmp",file)}
  try {
    atomic(input.userConfig,'{"commands":{"two":{"template":"2"}}}')
    expect(await until(()=>fs.readFileSync(files.explicitConfig,"utf8").includes('"two"'))).toBe(true)
    const good=fs.readFileSync(files.explicitConfig,"utf8")
    atomic(input.userConfig,"{broken")
    expect(await until(()=>logs.some(line=>line.includes("keeping the previous engine config")))).toBe(true)
    expect(fs.readFileSync(files.explicitConfig,"utf8")).toBe(good)
    skills=["/gen/two"]
    atomic(path.join(input.root,"skills-enabled.json"),"{}")
    expect(await until(()=>JSON.parse(fs.readFileSync(factory,"utf8")).skills[0]==="/gen/two")).toBe(true)
    stop()
    atomic(input.userConfig,'{"commands":{"three":{"template":"3"}}}')
    await Bun.sleep(150)
    expect(fs.readFileSync(files.explicitConfig,"utf8")).toBe(good)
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
  const stop=watchExplicitSources({file:path.join(input.configDirectory,"opencode.jsonc"),userFile:files.explicitConfig,normalize:normalizeEngineConfigDocument,root:input.root,layer:LAYER,skills:()=>LAYER.skills,log:line=>logs.push(line)})
  spy.mockRestore()
  try {
    expect(watcher).toBeDefined()
    expect(()=>watcher!.emit("error",new Error("EMFILE: too many open files, watch"))).not.toThrow()
    expect(logs).toEqual([`[alpha-code#1667] stopped watching ${input.root} for engine config inputs: EMFILE: too many open files, watch`])
  } finally {stop()}
})
