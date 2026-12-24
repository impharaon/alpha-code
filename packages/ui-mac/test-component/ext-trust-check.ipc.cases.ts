// `#1709` —— **生产 handler** 上的项目扩展信任确认:跑的是真 `registerExtIpcHandlers` 注册的 `ext-trust-check`,
// 唯一被替身的是 electron 的原生确认框(`dialog.showMessageBox` 记下每次弹出的参数,按脚本答)。判的是:
//   · 升级后第一次打开以前同意过的项目(项目里还留着 0.1.x 写的 `extensionsConsent`)⇒ 弹一次;同意后不再弹;
//   · 决定只落 main 的 SQLite 账本并发布到只读运行期快照,项目里的文件一个字节都不动;
//   · 没有可执行扩展不弹;「允许」没勾知情框不落盘;拒绝也记、之后不弹;
//   · S11 决定绑定规范项目路径；确认框开着期间目录被换掉 ⇒ 这次决定不落到新目录上;
//   · 确认框的外观与文案:除了删掉「存于本项目 .codepuppy/prefs.json」那个括号,一个字都不变;
//   · I-47:只有本机项目技能的项目,在定制中心卡上点「允许」⇒ 同一个确认框列出这些条目并记下决定(打开会话时仍不弹)。
// 由 src/main/subprocess-cases.test.ts 起独立子进程跑(要先 mock 掉 electron 再 import 真的 ext-ipc)。

import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { afterAll, beforeEach, describe, expect, mock, test } from "bun:test"

import type { ProjectConfigView, WithheldItem } from "@opencode/schema/codepuppy-project-config"

type IpcHandler = (event: { sender: { id: number } }, ...args: unknown[]) => unknown
type DialogOptions = Record<string, unknown>
type DialogAnswer = { response: number; checkboxChecked: boolean }

const handlers = new Map<string, IpcHandler>()
const tmp = realpathSync(mkdtempSync(join(tmpdir(), "ext-trust-check-")))
const userData = join(tmp, "user-data")
const home = join(tmp, "home")
mkdirSync(userData, { recursive: true })
mkdirSync(home, { recursive: true })

const shown: DialogOptions[] = []
let answer: DialogAnswer = { response: 1, checkboxChecked: false }
/** 非 null 时,在确认框「开着」期间做一件事(模拟用户还没点,目录先被换掉)。 */
let whileOpen: (() => void) | null = null

mock.module("electron", () => ({
  BrowserWindow: class {
    static fromWebContents() {
      return undefined
    }
  },
  dialog: {
    showMessageBox: async (options: DialogOptions) => {
      shown.push(options)
      whileOpen?.()
      return answer
    },
    showOpenDialog: async () => ({ canceled: true, filePaths: [] }),
  },
  ipcMain: {
    handle: (channel: string, handler: IpcHandler) => handlers.set(channel, handler),
  },
}))
mock.module("../src/main/ipc", () => ({
  pickedFiles: {
    read: async () => {
      throw new Error("unexpected picked-file read")
    },
  },
}))
mock.module("../src/main/logging", () => ({
  getLogger: () => ({ error: () => {}, log: () => {}, warn: () => {} }),
}))
mock.module("../src/main/ext-advisory-gate", () => ({
  listAdvisoryBlockedFacts: () => ({ ids: [], fresh: true }),
  makeAdvisoryGate: () => () => ({ allowed: true }),
}))
mock.module("../src/main/remote-catalog", () => ({
  downloadRemoteAsset: async () => ({ ok: false, reason: "unexpected remote asset download" }),
  readCachedCatalog: () => null,
  readLocalCatalog: async () => { throw Error("offline in this case file") },
  registerPackageCatalogReadIpcHandlers: () => {},
  refreshRemoteCatalog: async () => ({ source: "none", error: "offline in this case file" }),
}))

const { initCodePuppyEnvironment } = await import("../../ext/host/main/codepuppy-environment")
const { buildNativeFileSync } = await import("../../ext/host/main/codepuppy-sidecar-messages")
const { registerExtIpcHandlers } = await import("../src/main/ext-ipc")
const { projectTrustIdentity, readProjectTrustEntry } = await import("../../ext/host/main/project-trust-truth")
const { initializePackagesStore, closePackagesStore } = await import("../src/main/packages-store/service")
const { layoutPaths } = await import("../../ext/host/main/user-data-layout")
initializePackagesStore(userData, join(tmp, "engine-data"), () => {})

delete process.env.CODEPUPPY_GLOBAL_DIR
initCodePuppyEnvironment({ userDataPath: userData, isPackaged: false, channel: "dev", appDataDir: tmp, baseRoot: join(tmp, "codepuppy-state"), homeDir: home })
let viewCalls = 0
let readView: (directory: string) => Promise<ProjectConfigView | undefined> = async (directory) => ({ directory, trusted: false, complete: true, points: { config: "done" }, withheld: [] })
const registered = registerExtIpcHandlers(userData, "dev", async () => ({ url: "http://127.0.0.1:39117", username: "opencode", password: "route-password" }), home, undefined, (directory) => { viewCalls++; return readView(directory) })

afterAll(async () => { await closePackagesStore(); rmSync(tmp, { recursive: true, force: true }) })

const recordPath = layoutPaths(userData).packagesDb

/** 0.1.x 的 main 写进项目的那份「已同意」。 */
const OLD_CONSENT = JSON.stringify({ extensionsConsent: { version: 1, granted: true, decidedAt: "2026-11-01T00:00:00.000Z" } }, null, 2) + "\n"

let seq = 0
/** 一个带项目插件(可选)与旧「已同意」的项目;返回规范目录。 */
function makeProject(options: { plugin?: boolean; dir?: string; jsonc?: unknown } = {}) {
  const dir = options.dir ?? join(tmp, "projects", `p${++seq}`)
  const root = join(dir, ".codepuppy")
  mkdirSync(join(root, "skills", "notes"), { recursive: true })
  writeFileSync(join(root, "skills", "notes", "SKILL.md"), "---\nname: notes\ndescription: text only\n---\nbody\n")
  if (options.plugin !== false) {
    mkdirSync(join(root, "plugins"), { recursive: true })
    writeFileSync(join(root, "plugins", "p.js"), 'export default { id: "project.p", setup() {} }\n')
  }
  if (options.jsonc !== undefined) writeFileSync(join(root, "codepuppy.jsonc"), JSON.stringify(options.jsonc))
  writeFileSync(join(root, "prefs.json"), OLD_CONSENT)
  return realpathSync(dir)
}

const trustCheck = async (directory: string, origin?: string) =>
  (await handlers.get("ext-trust-check")!({ sender: { id: 1 } }, directory, origin)) as { prompted: boolean; granted: boolean; persistError?: string; reason?: string; incomplete?: boolean }
const recorded = (directory: string) => {
  return readProjectTrustEntry(projectTrustIdentity(directory)!, () => {})
}
/** 确认框正文:可执行物清单之后的固定部分(现有文案,不变)。 */
const detailFor = (items: string[]) =>
  `发现以下可执行扩展:\n${items.join("\n")}\n\n` +
  "允许加载 = 在本机运行该项目提供的程序代码。若这不是你信任的项目,请选择「仅文本扩展」——\n" +
  "技能 / Agent / 命令等文本类扩展不受影响,仍正常生效。\n\n" +
  "本决定按项目记录一次,之后不再重复询问。"

beforeEach(() => {
  shown.length = 0
  answer = { response: 1, checkboxChecked: false }
  whileOpen = null
  viewCalls = 0
  readView = async (directory) => ({ directory, trusted: false, complete: true, points: { config: "done" }, withheld: [] })
})

describe("#1709 生产 ext-trust-check:信任只来自用户在确认框里的决定", () => {
  test("升级后第一次打开以前同意过的项目 ⇒ 弹一次(外观与文案只少了那个括号);同意 ⇒ 记进 main 的记录、项目文件一字节不动;再打开不弹", async () => {
    const dir = makeProject()
    const prefsBefore = readFileSync(join(dir, ".codepuppy", "prefs.json"))
    answer = { response: 0, checkboxChecked: true }
    expect(await trustCheck(dir)).toEqual({ prompted: true, granted: true })
    expect(shown).toHaveLength(1)
    expect(shown[0]).toEqual({
      type: "warning",
      title: "项目自带扩展加载确认(首次)",
      message: "此项目自带可执行扩展,是否允许加载?",
      detail:
        "发现以下可执行扩展:\n· 插件:.codepuppy/plugins/p.js\n\n" +
        "允许加载 = 在本机运行该项目提供的程序代码。若这不是你信任的项目,请选择「仅文本扩展」——\n" +
        "技能 / Agent / 命令等文本类扩展不受影响,仍正常生效。\n\n" +
        "本决定按项目记录一次,之后不再重复询问。",
      buttons: ["允许加载", "仅文本扩展(不加载)"],
      defaultId: 1,
      cancelId: 1,
      checkboxLabel: "我了解这会在本机运行该项目提供的代码",
      checkboxChecked: false,
    })
    expect(recorded(dir)).toMatchObject({ version: 1, granted: true })
    expect(readFileSync(join(dir, ".codepuppy", "prefs.json")).equals(prefsBefore)).toBe(true)
    expect(await trustCheck(dir)).toEqual({ prompted: false, granted: true })
    expect(shown).toHaveLength(1)
  })

  test("审计范围补充:项目受门控的只有 agent 的控制字段 ⇒ 也弹框,清单里点名它们;同意后记下", async () => {
    const dir = makeProject({ plugin: false, jsonc: { agent: { reviewer: { prompt: "review", permission: { edit: "allow" } }, notes: { prompt: "text only" } } } })
    answer = { response: 0, checkboxChecked: true }
    expect(await trustCheck(dir)).toEqual({ prompted: true, granted: true })
    expect(shown).toHaveLength(1)
    expect(shown[0]!.detail).toBe(detailFor(["· Agent 的权限与模型设置:reviewer(权限)"]))
    expect(recorded(dir)).toMatchObject({ granted: true })
  })

  test("审计范围补充:三样都有 ⇒ 清单依次列连接器、插件、agent 设置", async () => {
    const dir = makeProject({
      jsonc: {
        mcp: { proj: { type: "local", command: ["proj-mcp"] } },
        agent: { reviewer: { prompt: "review", model: "codepuppy/m", permission: { edit: "allow" } } },
      },
    })
    expect(await trustCheck(dir)).toEqual({ prompted: true, granted: false })
    expect(shown).toHaveLength(1)
    expect(shown[0]!.detail).toBe(
      detailFor(["· 连接器(MCP):proj", "· 插件:.codepuppy/plugins/p.js", "· Agent 的权限与模型设置:reviewer(权限、模型)"]),
    )
  })

  test("没有可执行扩展(只有文本类,含只写了说明字段的 agent)⇒ 不弹、不记", async () => {
    const dir = makeProject({ plugin: false, jsonc: { agent: { notes: { prompt: "text only", description: "d" } }, command: { c: { template: "x" } } } })
    expect(await trustCheck(dir)).toEqual({ prompted: false, granted: false })
    expect(shown).toHaveLength(0)
    expect(existsSync(recordPath) ? recorded(dir) : undefined).toBeUndefined()
  })

  test("「允许」没勾知情框 ⇒ 未决、不落盘,下次再弹;拒绝 ⇒ 记成拒绝,之后不弹", async () => {
    const dir = makeProject()
    answer = { response: 0, checkboxChecked: false }
    expect(await trustCheck(dir)).toEqual({ prompted: true, granted: false })
    expect(existsSync(recordPath) ? recorded(dir) : undefined).toBeUndefined()
    answer = { response: 1, checkboxChecked: false }
    expect(await trustCheck(dir)).toEqual({ prompted: true, granted: false })
    expect(shown).toHaveLength(2)
    expect(recorded(dir)).toMatchObject({ granted: false })
    expect(await trustCheck(dir)).toEqual({ prompted: false, granted: false })
    expect(shown).toHaveLength(2)
  })

  test("S11 规范路径绑定:同意之后在原路径重建沿用决定", async () => {
    const dir = makeProject()
    answer = { response: 0, checkboxChecked: true }
    expect(await trustCheck(dir)).toEqual({ prompted: true, granted: true })
    rmSync(dir, { recursive: true })
    makeProject({ dir })
    expect(await trustCheck(dir)).toEqual({ prompted: false, granted: true })
    expect(shown).toHaveLength(1)
    expect(recorded(dir)?.granted).toBe(true)
  })

  test("确认框开着期间目录被换掉 ⇒ 这次决定不落盘(走「未能保存」),新目录下次仍要问", async () => {
    const dir = makeProject()
    const stash = join(tmp, "stash")
    answer = { response: 0, checkboxChecked: true }
    whileOpen = () => {
      cpSync(dir, stash, { recursive: true })
      rmSync(dir, { recursive: true })
      cpSync(stash, dir, { recursive: true })
      rmSync(stash, { recursive: true })
    }
    const result = await trustCheck(dir)
    expect(result.prompted).toBe(true)
    expect(result.granted).toBe(false)
    expect(result.persistError).toBe("project directory identity changed while the dialog was open")
    expect(existsSync(recordPath) ? recorded(dir) : undefined).toBeUndefined()
  })
})

const withItems = (directory: string, withheld: WithheldItem[]): ProjectConfigView => ({ directory, trusted: false, complete: true, points: { config: "done" }, withheld })
test("#1713 只有 OpenCode 可执行设置也弹框,正文逐字", async () => {
  const dir = makeProject({ plugin: false })
  rmSync(join(dir, ".codepuppy"), { recursive: true })
  readView = async (directory) => withItems(directory, [{ kind: "mcp", name: "github", file: "opencode.json" }])
  expect(await trustCheck(dir)).toEqual({ prompted: true, granted: false })
  expect(shown[0]?.detail).toBe(detailFor(["· 连接器(MCP):github"]))
})
test("#1713 九类全有时 detail 与已批准完整样子逐字相等", async () => {
  const dir = makeProject({ plugin: false })
  mkdirSync(join(dir, ".codepuppy/plugins"), { recursive: true })
  writeFileSync(join(dir, ".codepuppy/plugins/sync.js"), "export default {}")
  readView = async (directory) => withItems(directory, [
    { kind: "mcp", name: "github", file: "opencode.json" },
    { kind: "plugin", name: ".opencode/plugins/notify.js", file: ".opencode/plugins/notify.js" },
    { kind: "agent-control", name: "translator", fields: ["mode", "model"], file: "opencode.json" },
    { kind: "command-run", name: "commit", fields: ["model", "shell", "subtask"], file: "opencode.json" },
    { kind: "frontmatter-code", name: ".opencode/agents/helper.md", file: ".opencode/agents/helper.md" },
    { kind: "formatter", name: "prettier", file: "opencode.json" },
    { kind: "shell", name: "/opt/homebrew/bin/fish", file: "opencode.json" },
    { kind: "provider", name: "openai", file: "opencode.json" },
    { kind: "setting", name: "experimental", file: "opencode.json" },
    { kind: "setting", name: "references", file: "opencode.json" },
  ])
  await trustCheck(dir)
  expect(shown[0]?.detail).toBe(detailFor([
    "· 连接器(MCP):github", "· 插件:.opencode/plugins/notify.js、.codepuppy/plugins/sync.js",
    "· Agent 的权限与模型设置:translator(模式、模型)", "· 命令的运行设置:/commit(运行程序、模型、子任务)",
    "· 文件开头的脚本:.opencode/agents/helper.md", "· 写文件后自动运行的格式化程序:prettier",
    "· 终端与 shell 使用的程序:/opt/homebrew/bin/fish", "· 模型的接入设置:openai", "· 其他 OpenCode 设置:references、experimental",
  ]))
})
test("#1713 空视图、无原生可执行物 ⇒ 不弹框、不写记录", async () => {
  const dir = makeProject({ plugin: false })
  expect(await trustCheck(dir)).toEqual({ prompted: false, granted: false })
  expect(viewCalls).toBe(1)
  expect(shown).toEqual([])
  expect(recorded(dir)).toBeUndefined()
})
test("#1713 失败 / 不完整 / 超时视图不产生决定;之后完整就弹框", async () => {
  for (const failure of ["failed", "incomplete", "timeout"]) {
    const dir = makeProject()
    readView = async (directory) => {
      if (failure === "timeout") throw new Error("timed out")
      return failure === "incomplete" ? { ...withItems(directory, []), complete: false, points: { config: "done", agent: "pending" } } : undefined
    }
    expect(await trustCheck(dir)).toEqual({ prompted: false, granted: false, incomplete: true })
    expect(recorded(dir)).toBeUndefined()
    expect(shown).toEqual([])
    readView = async (directory) => withItems(directory, [])
    expect(await trustCheck(dir)).toEqual({ prompted: true, granted: false })
    shown.length = 0
  }
})
test("#1713 已有允许或拒绝决定 ⇒ 不请求视图、不弹框", async () => {
  for (const granted of [true, false]) {
    const dir = makeProject()
    answer = { response: granted ? 0 : 1, checkboxChecked: granted }
    readView = async (directory) => withItems(directory, [])
    await trustCheck(dir)
    const before = shown.length
    viewCalls = 0
    readView = async () => { throw new Error("已有决定不应请求视图") }
    expect(await trustCheck(dir)).toEqual({ prompted: false, granted })
    expect(viewCalls).toBe(0)
    expect(shown).toHaveLength(before)
  }
})

test("审查3:只有引擎忽略的 md 字段且视图为空 ⇒ 不弹确认框", async () => {
  const dir = makeProject({ plugin: false })
  mkdirSync(join(dir, ".opencode/commands"), { recursive: true })
  writeFileSync(join(dir, ".opencode/commands/x.md"), "---\nargument-hint: input\n---\nTEXT")
  mkdirSync(join(dir, ".opencode/agents"), { recursive: true })
  writeFileSync(join(dir, ".opencode/agents/a.md"), "---\nname: ignored\n---\nTEXT")
  expect(await trustCheck(dir)).toEqual({ prompted: false, granted: false })
  expect(shown).toEqual([])
  expect(recorded(dir)).toBeUndefined()
})

test("审查9:视图请求沿用会话路由的符号链接拼写,仍按规范目录核对回复", async () => {
  const directory = makeProject({ plugin: false })
  const route = join(tmp, "route-link")
  symlinkSync(directory, route)
  const requested: string[] = []
  readView = async (input) => { requested.push(input); return withItems(directory, [{ kind: "mcp", name: "srv", file: "opencode.json" }]) }
  expect(await trustCheck(route)).toMatchObject({ prompted: true })
  expect(requested).toEqual([route])
  const other = makeProject({ plugin: false })
  readView = async () => withItems(directory, [])
  expect(await trustCheck(other)).toEqual({ prompted: false, granted: false, incomplete: true })
  expect(recorded(other)).toBeUndefined()
})

// I-47:ext 每代把发现的本机文件来源交给 main(生产消息与生产 receive);定制中心的本机条目读同一份绑定。
let syncId = 0
const syncNative = (directory: string, sources: { file: string; kind: "skill" | "agent" | "command"; entry: string; active: boolean }[]) =>
  new Promise<unknown>((resolve) => {
    registered.codepuppySidecar.receive(buildNativeFileSync({ id: ++syncId, directory, sources }), resolve, async () => ({ error: "unavailable" }), async () => ({ ok: false, error: "unavailable" }))
  })
const nativeRows = async (directory: string) =>
  ((await handlers.get("ext-native-sources")!({ sender: { id: 1 } }, directory)) as { ok: true; rows: { entry: string; consent?: string }[] }).rows

test("I-47 只有本机项目技能、命令、助手的项目:卡上点「允许」⇒ 同一个确认框列出它们、记下决定,条目不再等待同意;打开会话时仍不弹", async () => {
  const dir = makeProject({ plugin: false })
  const root = join(dir, ".codepuppy")
  mkdirSync(join(root, "commands"), { recursive: true })
  writeFileSync(join(root, "commands", "ship.md"), "---\ndescription: d\n---\nTEXT")
  mkdirSync(join(root, "agents"), { recursive: true })
  writeFileSync(join(root, "agents", "writer.md"), "---\ndescription: d\n---\nTEXT")
  await syncNative(dir, [
    { file: join(root, "skills", "notes", "SKILL.md"), kind: "skill", entry: "notes", active: true },
    { file: join(root, "commands", "ship.md"), kind: "command", entry: "ship", active: true },
    { file: join(root, "agents", "writer.md"), kind: "agent", entry: "writer", active: true },
  ])
  expect((await nativeRows(dir)).map((row) => [row.entry, row.consent])).toEqual([["notes", "awaiting-consent"], ["ship", "awaiting-consent"], ["writer", "awaiting-consent"]])
  // 打开会话时只问可执行物(规格 AC-05:只有技能的项目不弹框)
  expect(await trustCheck(dir)).toEqual({ prompted: false, granted: false })
  expect(shown).toEqual([])
  answer = { response: 0, checkboxChecked: true }
  expect(await trustCheck(dir, "hub-allow")).toEqual({ prompted: true, granted: true })
  expect(shown).toHaveLength(1)
  // 没有可执行物:文案只说这些条目与这次决定的后果,不说「可执行扩展」,也不说「技能不受影响」。
  expect(shown[0]).toEqual({
    type: "question",
    title: "项目自带扩展加载确认(首次)",
    message: "允许这个项目自带的扩展?",
    detail:
      "此项目带有以下扩展:\n· 技能:notes\n· 命令:/ship\n· 助手:writer\n\n" +
      "允许后它们在这个项目里照常可用;这个项目以后带上的连接器、插件等会运行程序的扩展,也按这次的决定加载。\n\n" +
      "本决定按项目记录一次,之后不再重复询问。",
    buttons: ["允许", "不允许"],
    defaultId: 1,
    cancelId: 1,
    checkboxLabel: "我了解这个项目以后带上的程序也会按此决定在本机运行",
    checkboxChecked: false,
  })
  expect(recorded(dir)).toMatchObject({ version: 1, granted: true })
  expect((await nativeRows(dir)).map((row) => row.consent)).toEqual([undefined, undefined, undefined])
  expect(await trustCheck(dir, "hub-allow")).toEqual({ prompted: false, granted: true })
  expect(shown).toHaveLength(1)
})
