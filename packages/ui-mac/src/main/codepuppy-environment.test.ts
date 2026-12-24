import { layoutPaths } from "../../../ext/host/main/user-data-layout"
// REQ-098 单测:唯一环境映射(prod→stable / beta→preview / dev→dev)、环境 mutable root 分域、
// updater feed 对齐 loud-fail 判定(AC#2)、跨环境不可见(AC#1)、renderer 不可伪造(AC#6,
// 含 grep 守卫:CODEPUPPY_GLOBAL_DIR 赋值点收敛 + 环境 IPC 零参数只读)。

import { publishTestBootstrap, unpublishTestBootstrap } from "../../test-component/codepuppy-bootstrap-fixture"
import { afterEach, beforeEach, describe, expect, test } from "bun:test"
import * as fs from "node:fs"
import * as os from "node:os"
import * as path from "node:path"
import { __resetCodePuppyEnvironmentForTests, assertCodePuppyEnvironmentIdentity, catalogRegistryChannel, defaultCodePuppyBaseRoot, environmentMutableRoot, getCodePuppyEnvironment, initCodePuppyEnvironment, parseAppUpdateYml, registryChannelFor, resolveCodePuppyGlobalRoot, resolveAppEnvironment, updaterFeedChannelFor, verifyUpdaterFeed } from "../../../ext/host/main/codepuppy-environment"
import { createSidecarEnv } from "../../../ext/host/main/sidecar-env"
import { PACKAGES_DB_VERSION } from "./packages-store/schema"
import { codepuppyGlobalRoot } from "../../../ext/host/main/engine-config-truth"
import { openPackagesStore } from "./packages-store/index"
import { PACKAGES_DB_VERSION } from "./packages-store/schema"
import { installPackage } from "./packages-store/packages"
import { writeRuntimeSnapshot } from "./packages-store/snapshot"
import { convertMcpServerDefinition } from "@codepuppy/kernel"
import registryFixture from "../../../ext/test-fixtures/plugin-helper/registry/github-registry-version.json"
import { DatabaseSync } from "node:sqlite"


let base = ""
let appData = ""
let home = ""
const prevCodePuppy = process.env.CODEPUPPY_GLOBAL_DIR
const prevBase = process.env.CODEPUPPY_ENV_BASE_DIR
const prevHome = process.env.CODEPUPPY_OPENCODE_HOME
const prevConfigDir = process.env.OPENCODE_CONFIG_DIR

beforeEach(() => {
  __resetCodePuppyEnvironmentForTests()
  // 环境根含空格 + Unicode(AC#5):路径逻辑不得对字符集/空格做任何假设
  base = fs.mkdtempSync(path.join(os.tmpdir(), "alpha 环境-"))
  appData = path.join(base, "App Data α")
  home = path.join(base, "home α")
  fs.mkdirSync(appData, { recursive: true })
  fs.mkdirSync(home, { recursive: true })
  delete process.env.CODEPUPPY_GLOBAL_DIR
  delete process.env.CODEPUPPY_ENV_BASE_DIR
  process.env.CODEPUPPY_OPENCODE_HOME = path.join(base, "opencode-home")
  process.env.OPENCODE_CONFIG_DIR = path.join(base, "xdg")
})
afterEach(() => {
  __resetCodePuppyEnvironmentForTests()
  if (prevCodePuppy === undefined) delete process.env.CODEPUPPY_GLOBAL_DIR
  else process.env.CODEPUPPY_GLOBAL_DIR = prevCodePuppy
  if (prevBase === undefined) delete process.env.CODEPUPPY_ENV_BASE_DIR
  else process.env.CODEPUPPY_ENV_BASE_DIR = prevBase
  if (prevHome === undefined) delete process.env.CODEPUPPY_OPENCODE_HOME
  else process.env.CODEPUPPY_OPENCODE_HOME = prevHome
  if (prevConfigDir === undefined) delete process.env.OPENCODE_CONFIG_DIR
  else process.env.OPENCODE_CONFIG_DIR = prevConfigDir
  fs.rmSync(base, { recursive: true, force: true })
})

describe("环境判定与唯一映射(REQ-098 交付①)", () => {
  test("packaged × channel → 环境;未打包一律 dev", () => {
    expect(resolveAppEnvironment({ isPackaged: true, channel: "prod" })).toBe("prod")
    expect(resolveAppEnvironment({ isPackaged: true, channel: "beta" })).toBe("beta")
    expect(resolveAppEnvironment({ isPackaged: true, channel: "dev" })).toBe("dev")
    expect(resolveAppEnvironment({ isPackaged: false, channel: "prod" })).toBe("dev")
    expect(resolveAppEnvironment({ isPackaged: false, channel: "beta" })).toBe("dev")
  })

  test("registry 通道:prod→stable、beta→preview、dev→dev", () => {
    expect(registryChannelFor("prod")).toBe("stable")
    expect(registryChannelFor("beta")).toBe("preview")
    expect(registryChannelFor("dev")).toBe("dev")
  })

  test("updater feed:prod→latest、beta→beta(preview,休眠)、dev→禁用", () => {
    expect(updaterFeedChannelFor("prod")).toBe("latest")
    expect(updaterFeedChannelFor("beta")).toBe("beta")
    expect(updaterFeedChannelFor("dev")).toBeNull()
  })

  test("mutable roots 恒为 <base>/env/{dev,prod,beta} 三兄弟", () => {
    expect(environmentMutableRoot("prod", "/b/state")).toBe(path.join("/b/state", "env", "prod"))
    expect(environmentMutableRoot("beta", "/b/state")).toBe(path.join("/b/state", "env", "beta"))
    expect(environmentMutableRoot("dev", "/b/state")).toBe(path.join("/b/state", "env", "dev"))
  })
})

describe("initCodePuppyEnvironment — channel selection and independent desktop state", () => {
  test("selects current userData without creating legacy roots or any directory", () => {
    const userData = path.join(appData, "new desktop")
    const before = fs.readdirSync(appData)
    const info = initCodePuppyEnvironment({ userDataPath: userData, isPackaged: true, channel: "prod", appDataDir: appData })
    expect(info.mutableRoot).toBe(layoutPaths(fs.realpathSync(appData) + "/new desktop").engine)
    expect(info.casBaseRoot).toBe(layoutPaths(info.userDataPath).state)
    expect(process.env.CODEPUPPY_GLOBAL_DIR).toBe(info.mutableRoot)
    expect(fs.readdirSync(appData)).toEqual(before)
    expect(fs.existsSync(defaultCodePuppyBaseRoot(appData))).toBe(false)
    expect(() => assertCodePuppyEnvironmentIdentity()).not.toThrow()
  })
  test("channel mapping remains the only registry/updater selection", () => {
    for (const channel of ["prod", "beta", "dev"] as const) {
      __resetCodePuppyEnvironmentForTests()
      delete process.env.CODEPUPPY_GLOBAL_DIR
      const info = initCodePuppyEnvironment({ userDataPath: path.join(appData, channel), isPackaged: true, channel, appDataDir: appData })
      expect(catalogRegistryChannel()).toBe(registryChannelFor(channel))
      expect(info.updaterFeedChannel).toBe(updaterFeedChannelFor(channel))
      expect(fs.existsSync(info.mutableRoot)).toBe(false)
    }
  })
  test("stale base inputs never redirect current desktop files or recreate a shared base", () => {
    process.env.CODEPUPPY_ENV_BASE_DIR = path.join(base, "retired override")
    const userData = path.join(appData, "desktop")
    const info = initCodePuppyEnvironment({ userDataPath: userData, isPackaged: false, channel: "prod", appDataDir: appData, baseRoot: path.join(base, "retired internal") })
    expect(info.mutableRoot).toBe(layoutPaths(fs.realpathSync(appData) + "/desktop").engine)
    expect(info.environment).toBe("dev")
    expect(fs.existsSync(process.env.CODEPUPPY_ENV_BASE_DIR)).toBe(false)
    expect(fs.existsSync(path.join(base, "retired internal"))).toBe(false)
  })
  test("external global override and invalid desktop roots fail before publishing", () => {
    process.env.CODEPUPPY_GLOBAL_DIR = path.join(base, "outside")
    expect(() => initCodePuppyEnvironment({ userDataPath: path.join(appData, "desktop"), isPackaged: true, channel: "prod", appDataDir: appData })).toThrow()
    delete process.env.CODEPUPPY_GLOBAL_DIR
    for (const userDataPath of ["", "relative/desktop"]) {
      expect(() => initCodePuppyEnvironment({ userDataPath, isPackaged: true, channel: "prod", appDataDir: appData })).toThrow()
      expect(() => getCodePuppyEnvironment()).toThrow()
    }
    const other = path.join(base, "other")
    fs.mkdirSync(other)
    const alias = path.join(appData, "alias")
    fs.symlinkSync(other, alias)
    expect(() => initCodePuppyEnvironment({ userDataPath: alias, isPackaged: true, channel: "prod", appDataDir: appData })).toThrow()
  })
  test("frozen desktop state replaced by a symlink is refused", () => {
    const info = initCodePuppyEnvironment({ userDataPath: path.join(appData, "desktop"), isPackaged: true, channel: "prod", appDataDir: appData })
    fs.mkdirSync(path.dirname(info.mutableRoot), { recursive: true })
    const other = path.join(base, "other")
    fs.mkdirSync(other)
    fs.symlinkSync(other, info.mutableRoot)
    expect(() => assertCodePuppyEnvironmentIdentity()).toThrow()
  })
  test("unpublished relative and retired global roots are refused", () => {
    delete process.env.CODEPUPPY_GLOBAL_DIR
    expect(() => codepuppyGlobalRoot()).toThrow()
    process.env.CODEPUPPY_GLOBAL_DIR = "relative/root"
    expect(() => codepuppyGlobalRoot()).toThrow()
    process.env.CODEPUPPY_GLOBAL_DIR = path.join(home, ".alpha", "child")
    expect(() => resolveCodePuppyGlobalRoot(process.env, home)).toThrow()
  })
})

describe("AC#1 channel ledgers and credentials are independent", () => {
  const open = (userData: string) => openPackagesStore({ userDataPath: userData, pluginDataHome: path.join(userData,"data"), credentialPush: async () => {}, runtimeSnapshot: db => writeRuntimeSnapshot(db,userData,path.join(userData,"data")), engineProjection: () => {}, projectProjection: () => {}, engineReload: () => {}, log: () => {} })
  test("the same package can have different versions and private credentials in two channel databases", async () => {
    const userDataA=path.join(base,"userData-prod"), userDataB=path.join(base,"userData-beta")
    const stores=[open(userDataA),open(userDataB)]
    try {
      for(const store of stores)store.recover()
      const converted=convertMcpServerDefinition(registryFixture.server,{kind:"mcp-registry",locator:"https://registry.modelcontextprotocol.io"},{id:"created:shared-connector",ownership:{authored:"recorded upstream",curated:false,distributed:"third-party",supportTier:"community"}})
      const inputs=[[userDataA,"1.0.0","secret-of-prod"],[userDataB,"2.0.0","secret-of-beta"]] as const
      for(const [index,[userData,version,value]] of inputs.entries()) await installPackage(stores[index]!,userData,{manifest:{...converted.package,version},scope:"global",readFile:async file=>converted.replacements.get(file)!,secrets:new Map(converted.package.secrets.map(need=>[need.id,value]))})
      expect(stores.map(store=>store.read(db=>JSON.parse(String(db.prepare("SELECT manifest_json FROM packages").get()!.manifest_json)).version))).toEqual(["1.0.0","2.0.0"])
      const files=stores.map(store=>store.read(db=>String(db.prepare("SELECT credential_path FROM package_secrets").get()!.credential_path)))
      expect(files[0]!.startsWith(userDataA+path.sep)).toBe(true)
      expect(files[1]!.startsWith(userDataB+path.sep)).toBe(true)
      expect(files.map(file=>fs.readFileSync(file,"utf8"))).toEqual(["secret-of-prod","secret-of-beta"])
    } finally { for(const store of stores) { await store.mutate("uninstall",async()=>{},db=>{db.prepare("DELETE FROM packages").run();return {value:undefined,afterCommit:[{kind:"gc"}]}});await store.close() } }
  })
  test("an unknown database version in one channel does not affect another channel", async () => {
    const userDataA=path.join(base,"corrupt-channel"), userDataB=path.join(base,"valid-channel")
    fs.mkdirSync(layoutPaths(userDataA).state,{recursive:true})
    const raw=new DatabaseSync(layoutPaths(userDataA).packagesDb);raw.exec("PRAGMA user_version=42");raw.close()
    expect(()=>open(userDataA)).toThrow("version 42")
    const store=open(userDataB)
    try { store.recover();expect(store.read(db=>db.prepare("PRAGMA user_version").get()!.user_version)).toBe(PACKAGES_DB_VERSION) } finally { await store.close() }
  })
})

describe("AC#2 updater feed 对齐(loud-fail 判定核)", () => {
  test("正确映射:prod+latest / beta+beta(含打包元数据一致)→ ok", () => {
    expect(verifyUpdaterFeed({ environment: "prod", runtimeChannel: "latest", packaged: null }).ok).toBe(true)
    expect(
      verifyUpdaterFeed({
        environment: "prod",
        runtimeChannel: "latest",
        packaged: { provider: "github", owner: "impharaon", repo: "alpha-code" },
      }).ok,
    ).toBe(true)
    expect(
      verifyUpdaterFeed({
        environment: "beta",
        runtimeChannel: "beta",
        packaged: { provider: "github", owner: "impharaon", repo: "alpha-code", channel: "beta" },
      }).ok,
    ).toBe(true)
  })

  test("错误映射 loud-fail:beta 查 latest / prod 查 beta / dev 查任何 feed", () => {
    expect(verifyUpdaterFeed({ environment: "beta", runtimeChannel: "latest", packaged: null }).ok).toBe(false)
    expect(verifyUpdaterFeed({ environment: "prod", runtimeChannel: "beta", packaged: null }).ok).toBe(false)
    expect(verifyUpdaterFeed({ environment: "dev", runtimeChannel: "latest", packaged: null }).ok).toBe(false)
  })

  test("构建发布 channel 与环境不符 → loud-fail(打包 yml 声明 beta 但运行时是 prod)", () => {
    const v = verifyUpdaterFeed({
      environment: "prod",
      runtimeChannel: "latest",
      packaged: { owner: "impharaon", repo: "alpha-code", channel: "beta" },
    })
    expect(v.ok).toBe(false)
    if (!v.ok) expect(v.reason).toContain("beta")
  })

  test("feed 指向非自有仓(B9 wrong-owner)→ loud-fail", () => {
    expect(
      verifyUpdaterFeed({
        environment: "prod",
        runtimeChannel: "latest",
        packaged: { owner: "anomalyco", repo: "opencode" },
      }).ok,
    ).toBe(false)
  })

  test("parseAppUpdateYml:提取 provider/owner/repo/channel,容忍引号与 CRLF", () => {
    const parsed = parseAppUpdateYml("provider: github\r\nowner: 'jinjunnn'\r\nrepo: alpha-code\r\nchannel: \"beta\"\r\n")
    expect(parsed).toEqual({ provider: "github", owner: "jinjunnn", repo: "alpha-code", channel: "beta" })
    expect(parseAppUpdateYml("provider: github\nowner: jinjunnn\nrepo: alpha-code\n").channel).toBeUndefined()
  })
})

describe("AC#6 renderer 不可伪造环境", () => {
  test("快照冻结:init 后不可变;重复 init(哪怕换渠道)返回同一快照", () => {
    const info = initCodePuppyEnvironment({ userDataPath: path.join(base, "userData prod α"), isPackaged: true, channel: "prod", appDataDir: appData, homeDir: home })
    expect(Object.isFrozen(info)).toBe(true)
    const again = initCodePuppyEnvironment({ userDataPath: path.join(base, "userData beta β"), isPackaged: true, channel: "beta", appDataDir: appData, homeDir: home })
    expect(again).toBe(info)
    expect(getCodePuppyEnvironment().environment).toBe("prod")
  })

  test("运行期改 env 变量不改变已解析快照(环境解析只发生在启动)", () => {
    const info = initCodePuppyEnvironment({ userDataPath: path.join(base, "userData prod α"), isPackaged: true, channel: "prod", appDataDir: appData, homeDir: home })
    process.env.CODEPUPPY_GLOBAL_DIR = "/tmp/spoofed"
    expect(getCodePuppyEnvironment().mutableRoot).toBe(info.mutableRoot)
  })

  test("REQ-098 #301:消费者(codepuppyGlobalRoot)读冻结快照,post-init env 漂移不改变其根", () => {
    const info = initCodePuppyEnvironment({ userDataPath: path.join(base, "userData prod α"), isPackaged: true, channel: "prod", appDataDir: appData, homeDir: home })
    const before = codepuppyGlobalRoot()
    expect(before).toBe(info.mutableRoot)
    // 模拟 shell env 后台刷新在冻结后覆盖 process.env —— 消费者必须仍用冻结根,而非漂移值。
    process.env.CODEPUPPY_GLOBAL_DIR = "/tmp/drifted-after-freeze"
    expect(codepuppyGlobalRoot()).toBe(info.mutableRoot)
  })

  // `#1698`(design §4.3、§10 R31):引擎与 main 同根靠启动文档的 paths.globalRoot,不靠环境 —— sidecar env 里没有这个键,
  // sidecar(无快照)里读到的是已发布的文档,哪怕环境里摆着别的值。
  test("sidecar env 不再带 CODEPUPPY_GLOBAL_DIR;sidecar 里无快照时读已发布文档的根,环境里的值读不到", () => {
    const env = createSidecarEnv({
      PATH: "/usr/bin",
      CODEPUPPY_GLOBAL_DIR: "/tmp/env root",
      CODEPUPPY_ENV_BASE_DIR: "/tmp/must-not-cross-sidecar",
    })
    expect(env.CODEPUPPY_GLOBAL_DIR).toBeUndefined()
    expect(env.CODEPUPPY_ENV_BASE_DIR).toBeUndefined()
    const documentRoot = path.join(base, "doc-root", "env", "dev")
    publishTestBootstrap({ globalRoot: documentRoot })
    try {
      expect(resolveCodePuppyGlobalRoot({ CODEPUPPY_GLOBAL_DIR: path.join(base, "env-root", "env", "dev") })).toBe(documentRoot)
    } finally {
      unpublishTestBootstrap()
    }
    // 没有文档(只剩无快照的单测)才读环境
    expect(resolveCodePuppyGlobalRoot({ CODEPUPPY_GLOBAL_DIR: path.join(base, "env-root", "env", "dev") })).toEndWith(path.join("env-root", "env", "dev"))
  })

  test("grep 守卫:CODEPUPPY_GLOBAL_DIR 赋值只允许在 codepuppy-environment.ts 与 index.ts(测试隔离入口)", () => {
    const dirs = [import.meta.dir, path.join(import.meta.dir, "../../../ext/host/main")]
    const allowed = new Set(["codepuppy-environment.ts", "index.ts"])
    const offenders: string[] = []
    for (const [dir, f] of dirs.flatMap((dir) => fs.readdirSync(dir).map((f) => [dir, f] as const))) {
      // 测试代码不进产物:`*.cases.ts` 与 `*.test.ts` 同被 tsconfig.json 排除(子进程宿主跑的用例在沙箱里自置环境根)
      if (!f.endsWith(".ts") || f.endsWith(".test.ts") || f.endsWith(".cases.ts")) continue
      const src = fs.readFileSync(path.join(dir, f), "utf8")
      if (/\.CODEPUPPY_GLOBAL_DIR\s*=[^=]/.test(src) && !allowed.has(f)) offenders.push(f)
    }
    expect(offenders).toEqual([])
  })

  test("grep 守卫:环境 IPC 只读 —— main 侧 handler 零参数,preload 侧 invoke 不带参数", () => {
    const ipcSrc = fs.readFileSync(path.join(import.meta.dir, "ipc.ts"), "utf8")
    expect(ipcSrc).toMatch(/ipcMain\.handle\("codepuppy-environment", \(\) => getCodePuppyEnvironment\(\)\)/)
    const preloadSrc = fs.readFileSync(path.join(import.meta.dir, "..", "preload", "index.ts"), "utf8")
    expect(preloadSrc).toMatch(/environment: \(\) => ipcRenderer\.invoke\("codepuppy-environment"\)/)
    // 不存在任何环境写面 IPC
    expect(ipcSrc).not.toMatch(/codepuppy-environment-set|set-codepuppy-environment/)
    expect(preloadSrc).not.toMatch(/codepuppy-environment-set|set-codepuppy-environment/)
  })
})
