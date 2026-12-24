import { writeLayerFile } from "../../../ext/host/main/layer-file"
// `#1394` —— 围栏工作区清单的真源:位置、严格读、原子写、播种(AC3 / AC4④)、检疫(伪造条目经 renderer 写回也进不了真源)。
// 全平台、electron-free、真文件系统(临时目录)。期望值手写字面量;每条「不会写」的断言都先证明手段测得出「会写」。

import { describe, expect, test } from "bun:test"
import * as fs from "node:fs"
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, realpathSync, rmSync, statSync, symlinkSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join, relative, resolve } from "node:path"
import {
  bootFenceWorkspaceTruth,
  fenceWorkspaceTruthPath,
  writableLocationTruthPath,
  readWritableLocationTruth,
  writeWritableLocationTruth,
  readWorkspaceTruth,
  readWorkspaceTruthOrThrow,
  workspacesFromRendererTabs,
  writeWorkspaceTruth,
} from "./process-fence-workspaces"
import { environmentMutableRoot } from "../../../ext/host/main/codepuppy-environment"
import { GLOBAL_RENDERER_STORE, TABS_INFO_KEY, TABS_KEY, TABS_RECENT_KEY, processFenceRulesCover, processFenceWriteRules, renderProcessFenceProfile, resolvePackageManagerLocations } from "../../../ext/host/main/process-fence-profile"
import { createDeepLinkQueue } from "./deep-link-queue"
import { relativeImportClosure } from "./process-fence-write-sites"
import { createTabsState, TABS_STORAGE } from "../renderer/stores/tabs"

const STATE_ROOT = "/Users/alpha/Library/Application Support/codepuppy-state"
const eligibilityFixture = {
  eligibility: { homeDir: "/Users/alpha", appStateRoot: STATE_ROOT, configFenceRoots: () => [] as string[], realpath: (p: string) => resolve(p), stat: (p: string) => ({ dev: "fixture", ino: resolve(p) }), isDirectory: () => true },
  onWritableChanged: () => {},
}

function withTemp<T>(run: (dir: string) => T): T {
  const dir = realpathSync(mkdtempSync(join(tmpdir(), "fence-ws-")))
  try {
    return run(dir)
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
}

const draft = (id: string, directory: string, server = "sidecar") => ({ type: "draft", draftID: id, server, directory })

describe("writable location truth", () => {
  test("independent schema round-trips atomically beside workspace truth", () => {
    withTemp((dir) => {
      const file = writableLocationTruthPath(dir)
      expect(file).toBe(join(dir, "state", "fence", "write-locations.json"))
      const entries = [{ sourcePath: "/home/puppy/.bun/bin", targetPath: "/tools/bun/bin", kind: "directory" as const }]
      expect(readWritableLocationTruth(file, fs)).toMatchObject({ ok: false, absent: true })
      writeWritableLocationTruth(file, { v: 1, entries }, { ...fs, writeLayerFile })
      expect(readWritableLocationTruth(file, fs)).toEqual({ ok: true, entries })
      expect(readFileSync(file, "utf8")).toBe('{"v":1,"entries":[{"sourcePath":"/home/puppy/.bun/bin","targetPath":"/tools/bun/bin","kind":"directory"}]}\n')
      expect(readdirSync(join(dir, "state", "fence"))).toEqual(["write-locations.json"])
      writeWorkspaceTruth(fenceWorkspaceTruthPath(dir), ["/project"], { ...fs, writeLayerFile })
      expect(readWorkspaceTruth(fenceWorkspaceTruthPath(dir), fs)).toEqual({ ok: true, workspaces: ["/project"] })
      expect(readWritableLocationTruth(file, fs)).toEqual({ ok: true, entries })
    })
  })

  test("bad records and unreadable truth fail without being treated as a first binding", () => {
    withTemp((dir) => {
      const file = join(dir, "truth.json")
      const entry = { sourcePath: "/source", targetPath: "/target", kind: "file" }
      for (const value of [
        "not json", "[]", '{"v":2,"entries":[]}', '{"v":1,"entries":{}}',
        JSON.stringify({ v: 1, entries: [{ ...entry, sourcePath: "relative" }] }),
        JSON.stringify({ v: 1, entries: [{ ...entry, targetPath: "relative" }] }),
        JSON.stringify({ v: 1, entries: [{ ...entry, kind: "subpath" }] }),
        JSON.stringify({ v: 1, entries: [entry, entry] }),
      ]) {
        writeFileSync(file, value)
        expect(readWritableLocationTruth(file, fs), value).toMatchObject({ ok: false, absent: false })
        expect(readFileSync(file, "utf8")).toBe(value)
      }
      expect(readWritableLocationTruth(dir, fs)).toMatchObject({ ok: false, absent: false })
    })
  })

  test("write and rename failures preserve the committed truth and remove temporary files", () => {
    withTemp((dir) => {
      const file = join(dir, "truth.json")
      writeWritableLocationTruth(file, { v: 1, entries: [] }, { ...fs, writeLayerFile })
      const before = readFileSync(file, "utf8")
      for (const api of ["writeFileSync", "renameSync"] as const) {
        expect(() => writeWritableLocationTruth(file, { v: 1, entries: [{ sourcePath: "/a", targetPath: "/b", kind: "file" }] }, { writeLayerFile: () => { throw new Error("EROFS") } })).toThrow("EROFS")
        expect(readFileSync(file, "utf8")).toBe(before)
        expect(readdirSync(dir)).toEqual(["truth.json"])
      }
    })
  })

  test("the identity writer and planner stay outside the sidecar import closure", () => {
    const closure = relativeImportClosure(join(import.meta.dir, "../../../ext/host/main/sidecar.ts"))
    expect(closure).not.toContain(join(import.meta.dir, "process-fence-workspaces.ts"))
    expect(closure).not.toContain(join(import.meta.dir, "process-fence-plan.ts"))
  })
})

describe("真源文件:位置、严格读、原子写", () => {
  test("workspace truth uses the independent desktop state path", () => {
    expect(fenceWorkspaceTruthPath("/desktop/prod")).toBe("/desktop/prod/state/fence/workspaces.json")
    expect(fenceWorkspaceTruthPath("/desktop/dev")).toBe("/desktop/dev/state/fence/workspaces.json")
  })

  test("写 → 读往返;落盘文本是固定字面量;写完目录里没有临时文件残留", () => {
    withTemp((dir) => {
      const path = join(dir, "fence-workspaces", "prod.json")
      writeWorkspaceTruth(path, ["/Users/alpha/proj-a", "/Users/alpha/proj-b"], { ...fs, writeLayerFile })
      expect(readFileSync(path, "utf8")).toBe('{"v":1,"workspaces":["/Users/alpha/proj-a","/Users/alpha/proj-b"]}\n')
      expect(readdirSync(join(dir, "fence-workspaces"))).toEqual(["prod.json"])
      expect(readWorkspaceTruth(path, fs)).toEqual({ ok: true, workspaces: ["/Users/alpha/proj-a", "/Users/alpha/proj-b"] })
      expect(readWorkspaceTruthOrThrow(path, fs)).toEqual(["/Users/alpha/proj-a", "/Users/alpha/proj-b"])
      // 覆盖写也是原子的:内容整份换,不残留
      writeWorkspaceTruth(path, [], { ...fs, writeLayerFile })
      expect(readFileSync(path, "utf8")).toBe('{"v":1,"workspaces":[]}\n')
      expect(readdirSync(join(dir, "fence-workspaces"))).toEqual(["prod.json"])
    })
  })

  test("缺失单独标出(absent:true,播种只认这一档);读错 / 不是 JSON / 形状不对 ⇒ 整份拒,原因点名文件与哪一项", () => {
    withTemp((dir) => {
      const path = join(dir, "dev.json")
      expect(readWorkspaceTruth(path, fs)).toEqual({ ok: false, absent: true, reason: `absent: ${path}` })
      expect(() => readWorkspaceTruthOrThrow(path, fs)).toThrow(`workspace truth absent: ${path}`)

      const bad: Array<[string, string]> = [
        ["{not json", "not JSON"],
        ["[]", "not a JSON object"],
        ['{"v":2,"workspaces":[]}', "unsupported version 2 (expected 1)"],
        ['{"v":1,"workspaces":"/x"}', "`workspaces` is not an array"],
        ['{"v":1,"workspaces":["/ok","relative/path"]}', 'workspaces[1] is not an absolute path: "relative/path"'],
        ['{"v":1,"workspaces":[42]}', "workspaces[0] is not an absolute path: 42"],
        ['{"v":1,"workspaces":[null]}', "workspaces[0] is not an absolute path: null"],
      ]
      for (const [text, reason] of bad) {
        writeFileSync(path, text)
        const read = readWorkspaceTruth(path, fs)
        expect(read.ok, text).toBe(false)
        if (read.ok) continue
        expect(read.absent, text).toBe(false)
        expect(read.reason, text).toContain(`${path}: ${reason}`)
        expect(() => readWorkspaceTruthOrThrow(path, fs), text).toThrow(reason)
      }
      // 正样本:空清单是合法的(用户没开过任何项目)
      writeFileSync(path, '{"v":1,"workspaces":[]}')
      expect(readWorkspaceTruth(path, fs)).toEqual({ ok: true, workspaces: [] })
    })
  })

  test("写失败:临时文件被收走、错误原样抛出(调用方决定怎么出声)", () => {
    withTemp((dir) => {
      const path = join(dir, "x", "prod.json")
      const failing = {
        ...fs,
        renameSync: () => {
          throw new Error("EROFS: read-only file system")
        },
      }
      expect(() => writeWorkspaceTruth(path, ["/a"], { writeLayerFile: () => { throw new Error("EROFS") } })).toThrow("EROFS")
      expect(fs.existsSync(join(dir, "x"))).toBe(false)
    })
  })
})

describe("workspacesFromRendererTabs —— renderer tab 状态 → 清单(与 planner 此前直接吃 store 时同序)", () => {
  test("顺序 recent → tab 栏 draft → info session;只认本地 sidecar;相对路径丢;resolve 后去重", () => {
    const list = workspacesFromRendererTabs({
      tabs: JSON.stringify([
        draft("a", "/Users/alpha/proj-a"),
        draft("r", "/home/u/remote", "wsl:ubuntu"),
        draft("b", "/Users/alpha/proj-b/"),
        draft("rel", "relative/path"),
        { type: "session", server: "sidecar", sessionID: "s1" },
      ]),
      recent: { key: "draft:b" },
      info: { "sidecar\n/session/s1": { directory: "/Users/alpha/proj-c" }, "sidecar\n/session/s2": { directory: "/Users/alpha/proj-a" } },
    })
    expect(list).toEqual(["/Users/alpha/proj-b", "/Users/alpha/proj-a", "/Users/alpha/proj-c"])
    expect(workspacesFromRendererTabs({ tabs: undefined, recent: undefined, info: undefined })).toEqual([])
    expect(workspacesFromRendererTabs({ tabs: "{not json", recent: 42, info: null })).toEqual([])
  })
})

describe("bootFenceWorkspaceTruth —— 播种 / 装载 + 检疫 / 坏文件不动", () => {
  const seedStore = {
    tabs: JSON.stringify([draft("a", "/Users/alpha/proj-a"), draft("b", "/Users/alpha/proj-b")]),
    recent: JSON.stringify({ key: "draft:b" }),
    info: { "sidecar\n/session/s1": { directory: "/Users/alpha/proj-c" } },
  }

  test("AC4④ 播种:真源缺失 ⇒ 从 store 的 3 条写出等价的 3 条(同序),日志一行点名条数与路径;没有检疫", () => {
    withTemp((dir) => {
      const truthPath = join(dir, "fence-workspaces", "prod.json")
      const logs: string[] = []
      const tracker = bootFenceWorkspaceTruth({ ...eligibilityFixture, truthPath, store: seedStore, fs: { ...fs, writeLayerFile }, log: (l) => void logs.push(l) })
      expect(readFileSync(truthPath, "utf8")).toBe('{"v":1,"workspaces":["/Users/alpha/proj-b","/Users/alpha/proj-a","/Users/alpha/proj-c"]}\n')
      expect(tracker.quarantined).toEqual([])
      expect(logs).toEqual([
        `process fence: workspace truth seeded from the renderer tab store (first launch with #1394) — 3 workspace(s) written to ${truthPath}: /Users/alpha/proj-b, /Users/alpha/proj-a, /Users/alpha/proj-c`,
      ])
    })
  })

  test("播种:store 空 / 不可读 ⇒ 写出空清单(不是不写 —— 下次启动不再算「首次」)", () => {
    withTemp((dir) => {
      const truthPath = join(dir, "prod.json")
      const logs: string[] = []
      bootFenceWorkspaceTruth({ ...eligibilityFixture, truthPath, store: { tabs: undefined, recent: undefined, info: undefined }, fs: { ...fs, writeLayerFile }, log: (l) => void logs.push(l) })
      expect(readFileSync(truthPath, "utf8")).toBe('{"v":1,"workspaces":[]}\n')
      expect(logs[0]).toBe(`process fence: workspace truth seeded from the renderer tab store (first launch with #1394) — 0 workspace(s) written to ${truthPath}`)
    })
  })

  test("装载 + 检疫:真源在 ⇒ 一个字节不动;store 里多出来的那条(伪造)进检疫名单并写进日志", () => {
    withTemp((dir) => {
      const truthPath = join(dir, "prod.json")
      writeWorkspaceTruth(truthPath, ["/Users/alpha/proj-a"], { ...fs, writeLayerFile })
      const before = statSync(truthPath).mtimeMs
      const logs: string[] = []
      const tracker = bootFenceWorkspaceTruth({ ...eligibilityFixture,
        truthPath,
        store: { tabs: [draft("a", "/Users/alpha/proj-a"), draft("forged", "/Users/alpha/Library/LaunchAgents")], recent: { key: "draft:forged" }, info: {} },
        fs: { ...fs, writeLayerFile },
        log: (l) => void logs.push(l),
      })
      expect(readFileSync(truthPath, "utf8")).toBe('{"v":1,"workspaces":["/Users/alpha/proj-a"]}\n')
      expect(statSync(truthPath).mtimeMs).toBe(before)
      expect(tracker.quarantined).toEqual(["/Users/alpha/Library/LaunchAgents"])
      expect(logs).toEqual([
        `process fence: workspace truth loaded — 1 workspace(s) from ${truthPath}`,
        "process fence: 1 workspace(s) are in the renderer tab store but not in the workspace truth — quarantined for this session, they never enter the truth even if the renderer persists them back (#1394): /Users/alpha/Library/LaunchAgents",
      ])
    })
  })

  test("检疫真的挡得住 renderer 写回:tabs 整份经 IPC 写回(含伪造条 + 一条这一会话新开的目录)⇒ 真源只多新开的那条;伪造条永不进", () => {
    withTemp((dir) => {
      const truthPath = join(dir, "prod.json")
      writeWorkspaceTruth(truthPath, ["/Users/alpha/proj-a"], { ...fs, writeLayerFile })
      const logs: string[] = []
      const forgedTabs = [draft("a", "/Users/alpha/proj-a"), draft("forged", "/Users/alpha/Library/LaunchAgents")]
      const tracker = bootFenceWorkspaceTruth({ ...eligibilityFixture, truthPath, store: { tabs: JSON.stringify(forgedTabs), recent: undefined, info: undefined }, fs: { ...fs, writeLayerFile }, log: (l) => void logs.push(l) })
      // 对照臂:具体打开动作先登记,tab 写回才可进真源。
      tracker.userOpened.register({ server: "sidecar", directory: "/Users/alpha/proj-new" })
      tracker.noteRendererStoreSet(GLOBAL_RENDERER_STORE, TABS_KEY, JSON.stringify([...forgedTabs, draft("n", "/Users/alpha/proj-new")]))
      expect(readFileSync(truthPath, "utf8")).toBe('{"v":1,"workspaces":["/Users/alpha/proj-a","/Users/alpha/proj-new"]}\n')
      expect(logs.at(-1)).toBe(
        `process fence: workspace truth updated from the renderer tab store — 2 workspace(s); added: /Users/alpha/proj-new (takes effect at the next engine generation)`,
      )
      // recent 指向伪造条也没用:它不在候选里,排序只在真源成员之间
      tracker.noteRendererStoreSet(GLOBAL_RENDERER_STORE, TABS_RECENT_KEY, JSON.stringify({ key: "draft:forged" }))
      expect(readFileSync(truthPath, "utf8")).toBe('{"v":1,"workspaces":["/Users/alpha/proj-a","/Users/alpha/proj-new"]}\n')
      // recent 指向新开的那条 ⇒ 它排到最前(裁剪从尾丢,最近的最后丢)
      tracker.noteRendererStoreSet(GLOBAL_RENDERER_STORE, TABS_RECENT_KEY, JSON.stringify({ key: "draft:n" }))
      expect(readFileSync(truthPath, "utf8")).toBe('{"v":1,"workspaces":["/Users/alpha/proj-new","/Users/alpha/proj-a"]}\n')
      // 关掉 proj-a 的 tab ⇒ 真源跟着减(与今天「关掉的项目下次不可写」同语义)
      tracker.noteRendererStoreSet(GLOBAL_RENDERER_STORE, TABS_KEY, JSON.stringify([draft("forged", "/Users/alpha/Library/LaunchAgents"), draft("n", "/Users/alpha/proj-new")]))
      expect(readFileSync(truthPath, "utf8")).toBe('{"v":1,"workspaces":["/Users/alpha/proj-new"]}\n')
      expect(logs.at(-1)).toContain("removed: /Users/alpha/proj-a")
      // session tab 的目录经 tabs.info 进来,同样要求已登记、受检疫。
      tracker.userOpened.register({ server: "sidecar", directory: "/Users/alpha/proj-s" })
      tracker.noteRendererStoreSet(
        GLOBAL_RENDERER_STORE,
        TABS_INFO_KEY,
        JSON.stringify({ "sidecar\n/session/s1": { directory: "/Users/alpha/proj-s" }, "sidecar\n/session/s2": { directory: "/Users/alpha/Library/LaunchAgents" } }),
      )
      expect(readFileSync(truthPath, "utf8")).toBe('{"v":1,"workspaces":["/Users/alpha/proj-new","/Users/alpha/proj-s"]}\n')
      expect(tracker.quarantined).toEqual(["/Users/alpha/Library/LaunchAgents"])
    })
  })

  test("现行窗口外壳的页签 store(renderer/stores/tabs.tsx)写进的就是这个文件这个键;会话页签自带目录,开过的项目进真源,关掉就出", async () => {
    const dir = realpathSync(mkdtempSync(join(tmpdir(), "fence-ws-")))
    try {
      const truthPath = join(dir, "prod.json")
      const tracker = bootFenceWorkspaceTruth({ ...eligibilityFixture, truthPath, store: { tabs: undefined, recent: undefined, info: undefined }, fs: { ...fs, writeLayerFile }, log: () => {} })
      // renderer 的宿主存储 = 一个桶名下的 key/value;IPC store-set 落到 main 后就是 noteRendererStoreSet(桶, 键, 值)。
      const bucket = (name: string) => ({
        getItem: async () => null,
        setItem: async (key: string, value: string) => void tracker.noteRendererStoreSet(name, key, value),
        removeItem: async (key: string) => void tracker.noteRendererStoreDelete(name, key),
      })
      const tabs = createTabsState(bucket(TABS_STORAGE.bucket), () => "d1")
      await new Promise((resolve) => setTimeout(resolve, 0))
      tracker.userOpened.register({ server: "sidecar", directory: "/Users/alpha/proj-s" })
      tracker.userOpened.register({ server: "sidecar", directory: "/Users/alpha/proj-d" })
      tabs.addSessionTab({ server: "sidecar", sessionId: "ses_1", directory: "/Users/alpha/proj-s" })
      tabs.newDraft({ server: "sidecar", directory: "/Users/alpha/proj-d" })
      expect(readFileSync(truthPath, "utf8")).toBe('{"v":1,"workspaces":["/Users/alpha/proj-s","/Users/alpha/proj-d"]}\n')
      // 草稿发出:目录随草稿转到会话页签,不丢
      tabs.promoteDraft("d1", { server: "sidecar", sessionId: "ses_2" })
      expect(readFileSync(truthPath, "utf8")).toBe('{"v":1,"workspaces":["/Users/alpha/proj-s","/Users/alpha/proj-d"]}\n')
      tabs.removeTab("sidecar\nses_1")
      expect(readFileSync(truthPath, "utf8")).toBe('{"v":1,"workspaces":["/Users/alpha/proj-d"]}\n')
      // 对照臂:同样的页签写进别的桶(此前的 default.dat)⇒ 真源一个字都不动
      const stray = createTabsState(bucket("default.dat"), () => "d2")
      await new Promise((resolve) => setTimeout(resolve, 0))
      stray.addSessionTab({ server: "sidecar", sessionId: "ses_3", directory: "/Users/alpha/proj-s" })
      expect(readFileSync(truthPath, "utf8")).toBe('{"v":1,"workspaces":["/Users/alpha/proj-d"]}\n')
    } finally {
      rmSync(dir, { recursive: true, force: true })
    }
  })

  test("旧版本留在同一个键里的页签形状(会话页签目录在 tabs.info)照旧读", () => {
    expect(workspacesFromRendererTabs({ tabs: JSON.stringify([{ type: "session", server: "sidecar", sessionID: "s1" }]), recent: undefined, info: JSON.stringify({ "sidecar\n/session/s1": { directory: "/Users/alpha/legacy" } }) })).toEqual(["/Users/alpha/legacy"])
    expect(workspacesFromRendererTabs({ tabs: JSON.stringify([{ type: "session", server: "sidecar", sessionId: "s1", directory: "/Users/alpha/now" }, { type: "session", server: "wsl:x", sessionId: "s2", directory: "/Users/alpha/remote" }]), recent: undefined, info: undefined })).toEqual(["/Users/alpha/now"])
  })

  test("只认 opencode.global.dat 的三个 tab 键:别的 store / 别的键 / 内容没变 ⇒ 一个字节不写", () => {
    withTemp((dir) => {
      const truthPath = join(dir, "prod.json")
      const logs: string[] = []
      const tracker = bootFenceWorkspaceTruth({ ...eligibilityFixture, truthPath, store: seedStore, fs: { ...fs, writeLayerFile }, log: (l) => void logs.push(l) })
      const before = statSync(truthPath).mtimeMs
      const seededLogs = logs.length
      tracker.noteRendererStoreSet("default.dat", TABS_KEY, JSON.stringify([draft("x", "/Users/alpha/elsewhere")]))
      tracker.noteRendererStoreSet(GLOBAL_RENDERER_STORE, "language", "zh")
      tracker.noteRendererStoreSet(GLOBAL_RENDERER_STORE, TABS_KEY, seedStore.tabs) // 内容相同
      tracker.noteRendererStoreDelete("default.dat", TABS_KEY)
      tracker.noteRendererStoreClear("default.dat")
      expect(statSync(truthPath).mtimeMs).toBe(before)
      expect(logs.length).toBe(seededLogs)
      // 对照臂:同一个 tracker、正确的 store + 键 ⇒ 会写
      tracker.noteRendererStoreDelete(GLOBAL_RENDERER_STORE, TABS_KEY)
      expect(readFileSync(truthPath, "utf8")).toBe('{"v":1,"workspaces":["/Users/alpha/proj-c"]}\n')
      tracker.noteRendererStoreClear(GLOBAL_RENDERER_STORE)
      expect(readFileSync(truthPath, "utf8")).toBe('{"v":1,"workspaces":[]}\n')
    })
  })

  test("真源坏了(不是缺失):不改写、不重新播种、出声;下一次 renderer 写回按当时状态重建(检疫为空)", () => {
    withTemp((dir) => {
      const truthPath = join(dir, "prod.json")
      writeFileSync(truthPath, '{"v":1,"workspaces":"oops"}')
      const logs: string[] = []
      const tracker = bootFenceWorkspaceTruth({ ...eligibilityFixture, truthPath, store: seedStore, fs: { ...fs, writeLayerFile }, log: (l) => void logs.push(l) })
      expect(readFileSync(truthPath, "utf8")).toBe('{"v":1,"workspaces":"oops"}')
      expect(tracker.quarantined).toEqual([])
      expect(logs).toEqual([
        `process fence: workspace truth is unreadable — ${truthPath}: \`workspaces\` is not an array; leaving it untouched, the planner falls back to the default workspace only until the renderer's next tab change rewrites it`,
      ])
      expect(() => readWorkspaceTruthOrThrow(truthPath, fs)).toThrow("`workspaces` is not an array")
      for (const directory of ["/Users/alpha/proj-a", "/Users/alpha/proj-b", "/Users/alpha/proj-c"]) tracker.userOpened.register({ server: "sidecar", directory })
      tracker.noteRendererStoreSet(GLOBAL_RENDERER_STORE, TABS_RECENT_KEY, JSON.stringify({ key: "draft:a" }))
      expect(readFileSync(truthPath, "utf8")).toBe('{"v":1,"workspaces":["/Users/alpha/proj-a","/Users/alpha/proj-b","/Users/alpha/proj-c"]}\n')
    })
  })

  test("写不出去:播种失败 / 更新失败都不抛,日志说清后果;下一次写回再试", () => {
    withTemp((dir) => {
      const truthPath = join(dir, "prod.json")
      let fail = true
      const flaky = {
        ...fs,
        writeLayerFile: (file: string, data: string | Buffer) => {
          if (fail) throw new Error("ENOSPC: no space left on device")
          writeLayerFile(file, data)
        },
      }
      const logs: string[] = []
      const tracker = bootFenceWorkspaceTruth({ ...eligibilityFixture, truthPath, store: seedStore, fs: flaky, log: (l) => void logs.push(l) })
      expect(fs.existsSync(truthPath)).toBe(false)
      for (const directory of ["/Users/alpha/proj-a", "/Users/alpha/proj-b", "/Users/alpha/proj-c"]) tracker.userOpened.register({ server: "sidecar", directory })
      expect(logs[0]).toBe(
        `process fence: FAILED to seed the workspace truth at ${truthPath} — the planner falls back to the default workspace only until the renderer's next tab change writes it: ENOSPC: no space left on device`,
      )
      tracker.noteRendererStoreSet(GLOBAL_RENDERER_STORE, TABS_KEY, JSON.stringify([draft("a", "/Users/alpha/proj-a")]))
      expect(fs.existsSync(truthPath)).toBe(false)
      expect(logs[1]).toBe(
        `process fence: FAILED to write the workspace truth at ${truthPath} — the next engine generation keeps the previous list: ENOSPC: no space left on device`,
      )
      fail = false
      tracker.noteRendererStoreSet(GLOBAL_RENDERER_STORE, TABS_KEY, JSON.stringify([draft("a", "/Users/alpha/proj-a"), draft("b", "/Users/alpha/proj-b")]))
      expect(readFileSync(truthPath, "utf8")).toBe('{"v":1,"workspaces":["/Users/alpha/proj-b","/Users/alpha/proj-a","/Users/alpha/proj-c"]}\n')
    })
  })
})


describe("用户打开登记是两个消费者的共同资格", () => {
  test("启动默认工作区已经在 W1:unknown 探针不谎称它未被用户打开", async () => {
    const base = resolve(import.meta.dir, "../../../../node_modules/.cache/project-writable")
    mkdirSync(base, { recursive: true })
    const dir = realpathSync(mkdtempSync(join(base, "default-workspace-")))
    const previous = process.env.CODEPUPPY_USER_WORKSPACE_DIR
    try {
      for (const name of ["home", "state", "workspace"]) mkdirSync(join(dir, name))
      process.env.CODEPUPPY_USER_WORKSPACE_DIR = join(dir, "workspace")
      const tracker = bootFenceWorkspaceTruth({ truthPath: join(dir, "truth.json"), store: { tabs: [], recent: undefined, info: undefined }, fs: { ...fs, writeLayerFile }, log: () => {}, onWritableChanged: () => {}, eligibility: {
        homeDir: join(dir, "home"), appStateRoot: join(dir, "state"), configFenceRoots: () => [], realpath: realpathSync.native, isDirectory: (path) => statSync(path).isDirectory(),
      } })
      const result = await tracker.probeWrite({ server: "sidecar", directory: join(dir, "workspace") }, {
        fenced: true, grantWrite: async () => ({ outcome: "granted" }), probeWrite: async () => ({ outcome: "unknown" }), generationWrites: (directory: string) => directory === join(dir, "workspace"),
      } as unknown as Parameters<typeof tracker.probeWrite>[1])
      expect(result).toEqual({ outcome: "unknown", grant: "failed", reason: "grant-failed" })
      expect(tracker.userOpened.has("sidecar", join(dir, "workspace"))).toBe(true)
    } finally {
      if (previous === undefined) delete process.env.CODEPUPPY_USER_WORKSPACE_DIR
      if (previous !== undefined) process.env.CODEPUPPY_USER_WORKSPACE_DIR = previous
      rmSync(dir, { recursive: true, force: true })
    }
  })
  test("恢复/SSE 的新目录不进真源;tab 先写回再登记也能立即重算;清 tab 不撤销本次运行资格", () => withTemp((dir) => {
    const truthPath = join(dir, "truth.json")
    writeWorkspaceTruth(truthPath, ["/Users/alpha/proj-a"], { ...fs, writeLayerFile })
    const changes: unknown[] = []
    const tracker = bootFenceWorkspaceTruth({ ...eligibilityFixture, truthPath, store: { tabs: undefined, recent: undefined, info: undefined }, fs: { ...fs, writeLayerFile }, log: () => {}, onWritableChanged: (change) => { changes.push(change) } })
    expect(tracker.userOpened.has("sidecar", "/Users/alpha/proj-a")).toBe(true)
    tracker.noteRendererStoreSet(GLOBAL_RENDERER_STORE, TABS_INFO_KEY, { "sidecar\n/session/s": { directory: "/Users/alpha/rewritten" } })
    expect(readWorkspaceTruthOrThrow(truthPath, fs)).toEqual([])
    expect(tracker.userOpened.has("sidecar", "/Users/alpha/rewritten")).toBe(false)
    expect(tracker.userOpened.register({ server: "sidecar", directory: "/Users/alpha/rewritten/../rewritten" })).toEqual({ eligible: true, server: "sidecar", directory: "/Users/alpha/rewritten" })
    expect(readWorkspaceTruthOrThrow(truthPath, fs)).toEqual(["/Users/alpha/rewritten"])
    tracker.userOpened.register({ server: "sidecar", directory: "/Users/alpha/rewritten" })
    expect(changes).toEqual([{ server: "sidecar", directory: "/Users/alpha/rewritten" }])
    tracker.noteRendererStoreClear(GLOBAL_RENDERER_STORE)
    expect(tracker.userOpened.has("sidecar", "/Users/alpha/rewritten")).toBe(true)
    expect(readWorkspaceTruthOrThrow(truthPath, fs)).toEqual([])
  }))

  test("深链交付和 tab 写回只消费资格,不登记目录;具体打开后同一目录才进真源", () => withTemp((dir) => {
    const truthPath = join(dir, "truth.json")
    writeWorkspaceTruth(truthPath, [], { ...fs, writeLayerFile })
    const tracker = bootFenceWorkspaceTruth({ ...eligibilityFixture, truthPath, store: { tabs: [], recent: undefined, info: undefined }, fs: { ...fs, writeLayerFile }, log: () => {} })
    const queue = createDeepLinkQueue({ consumeAuth: () => false, deliver: () => false, schedule: () => {} })
    // Wire samples OPEN_PROJECT / NEW_SESSION; fixture provenance is recorded in the slice plan.
    queue.ingest(["opencode://open-project?directory=/Users/alpha/link-target", "opencode://new-session?directory=/Users/alpha/link-target"])
    const batches = queue.consumeInitial(1)
    expect(batches.flatMap((batch) => batch.links).map((link) => link.directory)).toEqual(["/Users/alpha/link-target", "/Users/alpha/link-target"])
    for (const batch of batches) queue.acknowledge(1, batch.id)
    tracker.noteRendererStoreSet(GLOBAL_RENDERER_STORE, TABS_KEY, [draft("linked", "/Users/alpha/link-target")])
    expect(tracker.userOpened.has("sidecar", "/Users/alpha/link-target")).toBe(false)
    expect(readWorkspaceTruthOrThrow(truthPath, fs)).toEqual([])
    tracker.userOpened.register({ server: "sidecar", directory: "/Users/alpha/link-target" })
    expect(tracker.userOpened.has("sidecar", "/Users/alpha/link-target")).toBe(true)
    expect(readWorkspaceTruthOrThrow(truthPath, fs)).toEqual(["/Users/alpha/link-target"])
  }))

  test("登记冻结当时的 canonical 目录;别名改指未打开目录后 has 和真源都不接受它", () => withTemp((dir) => {
    for (const name of ["home", "state", "project", "other"]) mkdirSync(join(dir, name))
    const alias = join(dir, "alias")
    symlinkSync(join(dir, "project"), alias)
    const truthPath = join(dir, "truth.json")
    writeWorkspaceTruth(truthPath, [], { ...fs, writeLayerFile })
    const tracker = bootFenceWorkspaceTruth({ truthPath, store: { tabs: [], recent: undefined, info: undefined }, fs: { ...fs, writeLayerFile }, log: () => {}, onWritableChanged: () => {}, eligibility: {
      homeDir: join(dir, "home"), appStateRoot: join(dir, "state"), configFenceRoots: () => [], realpath: realpathSync.native, isDirectory: (path) => statSync(path).isDirectory(),
    } })
    // The alias is not quarantined: it arrives after boot, before the concrete open.
    tracker.noteRendererStoreSet(GLOBAL_RENDERER_STORE, TABS_KEY, [draft("alias", alias)])
    expect(tracker.userOpened.register({ server: "sidecar", directory: alias })).toEqual({ eligible: true, server: "sidecar", directory: join(dir, "project") })
    expect(tracker.userOpened.has("sidecar", join(dir, "project"))).toBe(true)
    expect(readWorkspaceTruthOrThrow(truthPath, fs)).toEqual([join(dir, "project")])
    rmSync(alias)
    symlinkSync(join(dir, "other"), alias)
    expect(tracker.userOpened.has("sidecar", alias)).toBe(false)
    tracker.noteRendererStoreSet(GLOBAL_RENDERER_STORE, TABS_KEY, [draft("alias", alias)])
    expect(readWorkspaceTruthOrThrow(truthPath, fs)).toEqual([])
    rmSync(alias)
    symlinkSync(join(dir, "home"), alias)
    expect(tracker.userOpened.register({ server: "sidecar", directory: alias })).toEqual({ eligible: false, reason: "home-or-app-state" })
  }))

  test("资格顺序:远端不查本机;HOME/祖先/根/状态相关路径和软链不能登记;目录检查失败不抛", () => withTemp((dir) => {
    const checked: string[] = []
    const tracker = bootFenceWorkspaceTruth({ ...eligibilityFixture, truthPath: join(dir, "truth.json"), store: { tabs: undefined, recent: undefined, info: undefined }, fs: { ...fs, writeLayerFile }, log: () => {}, eligibility: {
      ...eligibilityFixture.eligibility,
      realpath: (p) => p === "/Users/alpha/alias" ? STATE_ROOT : p,
      isDirectory: (p) => { checked.push(p); if (p.endsWith("missing")) throw new Error("ENOENT"); return true },
    } })
    const startupChecks = [...checked]
    expect(tracker.userOpened.register({ server: "remote", directory: "/Users/alpha/project" })).toEqual({ eligible: false, reason: "not-local" })
    for (const directory of ["/", "/Users", "/Users/alpha", STATE_ROOT, `${STATE_ROOT}/env/dev`, "/Users/alpha/Library", "/Users/alpha/alias"]) {
      expect(tracker.userOpened.register({ server: "sidecar", directory }), directory).toEqual({ eligible: false, reason: "home-or-app-state" })
      expect(tracker.userOpened.has("sidecar", directory)).toBe(false)
    }
    expect(checked).toEqual(startupChecks)
    for (const directory of ["relative", "", "/Users/alpha/missing"]) expect(tracker.userOpened.register({ server: "sidecar", directory })).toEqual({ eligible: false, reason: "not-a-directory" })
    expect(tracker.userOpened.has("remote", "/Users/alpha/proj-a")).toBe(false)
  }))

  // SPEC-engine-config-fence BR-05 / DESIGN §4.3:受保护配置位置本身与其内的文件夹不合格,原因是专属的 protected-config(界面据此显示那一句);
  // 状态根之内仍是 home-or-app-state(既有判定在前);包含受保护位置的文件夹照常登记并签发。真源里已有的这类条目在装载时被排除。
  test("BR-05:受保护位置本身 / 其内 ⇒ register 与 probe 都回 protected-config、零签发;包含它 ⇒ 照常签发;状态根之内仍是 home-or-app-state;真源里的旧条目装载时排除", async () => {
    const dir = realpathSync(mkdtempSync(join(tmpdir(), "fence-ws-")))
    try {
      const CONFIG = "/Users/alpha/.config/opencode"
      const truthPath = join(dir, "truth.json")
      writeWorkspaceTruth(truthPath, [`${CONFIG}/old-project`, "/Users/alpha/proj-a"], { ...fs, writeLayerFile })
      const logs: string[] = []
      const issued: string[] = []
      const tracker = bootFenceWorkspaceTruth({ ...eligibilityFixture, truthPath, store: { tabs: undefined, recent: undefined, info: undefined }, fs: { ...fs, writeLayerFile }, log: (line) => void logs.push(line), eligibility: {
        ...eligibilityFixture.eligibility, configFenceRoots: () => [CONFIG, `${STATE_ROOT}/env/dev`],
      } })
      expect(logs).toContain(`process fence: workspace ${CONFIG}/old-project excluded — inside the protected engine configuration location ${CONFIG}`)
      expect(tracker.userOpened.has("sidecar", `${CONFIG}/old-project`)).toBe(false)
      const sidecar = {
        fenced: true,
        grantWrite: async (directory: string) => { issued.push(directory); return { outcome: "granted" as const } },
        probeWrite: async () => ({ outcome: "writable" as const }),
        generationWrites: () => false,
      } as unknown as Parameters<typeof tracker.probeWrite>[1]
      for (const directory of [CONFIG, `${CONFIG}/plugin`]) {
        expect(tracker.userOpened.register({ server: "sidecar", directory }), directory).toEqual({ eligible: false, reason: "protected-config" })
        expect(await tracker.probeWrite({ server: "sidecar", directory }, sidecar), directory).toMatchObject({ grant: "ineligible", reason: "protected-config" })
        expect(await tracker.grantWrite({ server: "sidecar", directory }, sidecar), directory).toEqual({ grant: "ineligible", reason: "protected-config" })
      }
      expect(tracker.userOpened.register({ server: "sidecar", directory: `${STATE_ROOT}/env/dev/x` })).toEqual({ eligible: false, reason: "home-or-app-state" })
      expect(tracker.userOpened.register({ server: "sidecar", directory: "/Users/alpha/.config" })).toEqual({ eligible: true, server: "sidecar", directory: "/Users/alpha/.config" })
      expect(await tracker.probeWrite({ server: "sidecar", directory: "/Users/alpha/.config" }, sidecar)).toMatchObject({ outcome: "writable", grant: "granted" })
      expect(issued).toEqual(["/Users/alpha/.config"])
    } finally {
      rmSync(dir, { recursive: true, force: true })
    }
  })

  // SPEC v8 BR-08 (design v7 NP4): a new path in HOME is issued as itself only while it is still new and nothing of this run
  // writes it already; it is carried as a new path, never as a workspace, and nothing is created.
  test("grantNewPath issues a new path in HOME once, as itself; an existing entry, a parent that is not HOME, or a path this run already writes is not issued", async () => {
    const root = realpathSync(mkdtempSync(join(tmpdir(), "fence-new-path-")))
    try {
      const home = join(root, "home"), state = join(root, "state")
      for (const directory of [home, state, join(home, "sub")]) mkdirSync(directory)
      writeFileSync(join(home, "existing.txt"), "keep")
      const eligibility = { homeDir: home, appStateRoot: state, configFenceRoots: () => [], realpath: realpathSync.native, isDirectory: (path: string) => statSync(path).isDirectory() }
      const tracker = bootFenceWorkspaceTruth({ truthPath: join(state, "truth.json"), eligibility, store: {}, fs: { ...fs, writeLayerFile }, log: () => {}, onWritableChanged: () => {} })
      const issued: [string, string | undefined][] = []
      let covered = new Set<string>()
      const generation = () => ({ fenced: true, generationWrites: (path: string) => covered.has(path), grantWrite: async (path: string, kind?: string) => { issued.push([path, kind]); return { outcome: "granted" as const } } }) as unknown as Parameters<typeof tracker.grantNewPath>[1]
      const first = generation()
      expect(await tracker.grantNewPath({ server: "sidecar", path: join(home, "note.txt") }, first)).toEqual({ grant: "granted" })
      expect(await tracker.grantNewPath({ server: "sidecar", path: join(home, "existing.txt") }, first)).toEqual({ grant: "ineligible", reason: "home-or-app-state" })
      expect(await tracker.grantNewPath({ server: "sidecar", path: join(home, "sub", "new") }, first)).toEqual({ grant: "ineligible", reason: "not-opened-by-you" })
      expect(await tracker.grantNewPath({ server: "remote", path: join(home, "x") }, first)).toEqual({ grant: "not-local" })
      covered = new Set([join(home, "covered")])
      expect(await tracker.grantNewPath({ server: "sidecar", path: join(home, "covered") }, first)).toEqual({ grant: "granted" })
      // Another generation of this run had note.txt: it is never issued again (a survivor keeps that sandbox) — in any spelling
      // the file system treats as that name. This generation does not write it (its profile does not carry it, e.g. trimmed by
      // the byte wall), so the request fails rather than reading as granted (code review R1 #1, #3; design v7 §5).
      const second = generation()
      tracker.noteGeneration(second, [], [join(home, "later.txt")])
      for (const spelled of ["note.txt", "NOTE.TXT"]) expect(await tracker.grantNewPath({ server: "sidecar", path: join(home, spelled) }, second), spelled).toEqual({ grant: "failed", reason: "grant-failed" })
      // An NFD spelling of a path carried in NFC is the same entry on APFS: not issued either.
      expect(await tracker.grantNewPath({ server: "sidecar", path: join(home, "caf\u00e9.txt") }, first)).toEqual({ grant: "granted" })
      expect(await tracker.grantNewPath({ server: "sidecar", path: join(home, "cafe\u0301.txt") }, second)).toEqual({ grant: "failed", reason: "grant-failed" })
      expect(issued).toEqual([[join(home, "note.txt"), "new-path"], [join(home, "caf\u00e9.txt"), "new-path"]])
      expect(tracker.carriedNewPaths()).toEqual([join(home, "note.txt"), join(home, "later.txt"), join(home, "caf\u00e9.txt")])
      expect(tracker.carriedWorkspaces()).toEqual([])
      expect(readdirSync(home).sort()).toEqual(["existing.txt", "sub"])
    } finally {
      rmSync(root, { recursive: true, force: true })
    }
  })

  // DESIGN-engine-config-fence D22 ⑤ (I-88): a new path whose node alone this generation can rewrite (no ancestor) is issued —
  // the rule is written for this path; only an ancestor that can be rewritten stops it, as in settle.
  test("D22 ⑤: grantNewPath issues a new path whose node alone this generation covers; a covered ancestor is still refused", async () => {
    const root = realpathSync(mkdtempSync(join(tmpdir(), "fence-new-path-node-")))
    try {
      const home = join(root, "home"), state = join(root, "state")
      for (const directory of [home, state]) mkdirSync(directory)
      const eligibility = { homeDir: home, appStateRoot: state, configFenceRoots: () => [], realpath: realpathSync.native, isDirectory: (path: string) => statSync(path).isDirectory() }
      const tracker = bootFenceWorkspaceTruth({ truthPath: join(state, "truth.json"), eligibility, store: {}, fs: { ...fs, writeLayerFile }, log: () => {}, onWritableChanged: () => {} })
      const issued: [string, string | undefined][] = []
      const node = join(home, "node-only")
      let covers = (path: string, kind = "directory") => path === node && kind === "file"
      const sidecar = { fenced: true, generationWrites: (path: string, kind?: string) => covers(path, kind), grantWrite: async (path: string, kind?: string) => { issued.push([path, kind]); return { outcome: "granted" as const } } } as unknown as Parameters<typeof tracker.grantNewPath>[1]
      expect(await tracker.grantNewPath({ server: "sidecar", path: node }, sidecar)).toEqual({ grant: "granted" })
      expect(issued).toEqual([[node, "new-path"]])
      // Control: the same injection one level up (HOME as a node) is an ancestor ⇒ not issued.
      const other = join(home, "other")
      covers = (path, kind = "directory") => path === home && kind === "file"
      expect(await tracker.grantNewPath({ server: "sidecar", path: other }, sidecar)).toEqual({ grant: "failed", reason: "grant-failed" })
      expect(issued).toEqual([[node, "new-path"]])
      expect(readdirSync(home)).toEqual([])
    } finally {
      rmSync(root, { recursive: true, force: true })
    }
  })

  // D22 (I-88): the approval path registers the folder it created as itself (exact ⇒ the stored rule): a link is not followed.
  // The default open keeps following links (R12, unchanged).
  test("D22: register exact refuses a link (not-a-directory) and registers the folder itself; the open rule still follows the link", () => withTemp((dir) => {
    const home = join(dir, "home"), state = join(dir, "state"), outside = join(dir, "outside"), folder = join(home, "folder"), link = join(home, "link")
    for (const directory of [home, state, outside, folder]) mkdirSync(directory)
    symlinkSync(outside, link)
    const eligibility = { homeDir: home, appStateRoot: state, configFenceRoots: () => [], realpath: realpathSync.native, isDirectory: (path: string) => statSync(path).isDirectory() }
    const tracker = bootFenceWorkspaceTruth({ truthPath: join(state, "truth.json"), eligibility, store: {}, fs: { ...fs, writeLayerFile }, log: () => {}, onWritableChanged: () => {} })
    expect(tracker.userOpened.register({ server: "sidecar", directory: link, exact: true })).toEqual({ eligible: false, reason: "not-a-directory" })
    expect(tracker.userOpened.has("sidecar", outside)).toBe(false)
    // Code review r1 M1: a link swapped in is refused as not that folder whatever it points at — HOME, or a protected
    // configuration location — never with the sentence for the place it points to.
    const config = join(home, ".config", "opencode"), toHome = join(dir, "to-home"), toConfig = join(dir, "to-config")
    mkdirSync(config, { recursive: true })
    symlinkSync(home, toHome)
    symlinkSync(config, toConfig)
    const guarded = bootFenceWorkspaceTruth({ truthPath: join(state, "guarded.json"), eligibility: { ...eligibility, configFenceRoots: () => [config] }, store: {}, fs: { ...fs, writeLayerFile }, log: () => {}, onWritableChanged: () => {} })
    expect([toHome, toConfig].map((directory) => guarded.userOpened.register({ server: "sidecar", directory, exact: true }))).toEqual([{ eligible: false, reason: "not-a-directory" }, { eligible: false, reason: "not-a-directory" }])
    expect(tracker.userOpened.register({ server: "sidecar", directory: folder, exact: true })).toEqual({ eligible: true, server: "sidecar", directory: folder })
    expect(tracker.userOpened.register({ server: "sidecar", directory: link })).toEqual({ eligible: true, server: "sidecar", directory: outside })
  }))

  test("检疫仍挡真源重播;用户具体打开可登记,不会把恢复本身误算成打开", () => withTemp((dir) => {
    const truthPath = join(dir, "truth.json")
    writeWorkspaceTruth(truthPath, [], { ...fs, writeLayerFile })
    const tracker = bootFenceWorkspaceTruth({ ...eligibilityFixture, truthPath, store: { tabs: [draft("x", "/Users/alpha/quarantined")], recent: undefined, info: undefined }, fs: { ...fs, writeLayerFile }, log: () => {} })
    tracker.noteRendererStoreSet(GLOBAL_RENDERER_STORE, TABS_RECENT_KEY, { key: "draft:x" })
    expect(tracker.userOpened.has("sidecar", "/Users/alpha/quarantined")).toBe(false)
    expect(tracker.userOpened.register({ server: "sidecar", directory: "/Users/alpha/quarantined" }).eligible).toBe(true)
    expect(tracker.userOpened.has("sidecar", "/Users/alpha/quarantined")).toBe(true)
    expect(readWorkspaceTruthOrThrow(truthPath, fs)).toEqual([])
  }))
})


// Integration: task eligibility uses the same directory identity and grant owner as explicit opens.
test("disabled task directories lose grant eligibility while user-opened directories remain", async () => {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "fence-automations-")))
  try {
    const tracker = bootFenceWorkspaceTruth({ ...eligibilityFixture, truthPath: join(root, "truth.json"), store: {}, fs: { ...fs, writeLayerFile }, log: () => {} })
    const task = { server: "sidecar", directory: "/Users/alpha/task-target" }
    const opened = { server: "sidecar", directory: "/Users/alpha/open-target" }
    const sidecar = { fenced: true, generationWrites: () => false, grantWrite: async () => ({ outcome: "granted" as const }) } as unknown as Parameters<typeof tracker.grantWrite>[1]
    tracker.userOpened.register(opened)
    tracker.setAutomationDirectories([task.directory, opened.directory])
    expect(tracker.userOpened.has(task.server, task.directory)).toBe(false)
    expect(await tracker.grantWrite(task, sidecar)).toEqual({ grant: "granted" })
    tracker.setAutomationDirectories([])
    expect(await tracker.grantWrite(task, sidecar)).toEqual({ grant: "ineligible", reason: "not-opened-by-you" })
    expect(await tracker.grantWrite(opened, sidecar)).toEqual({ grant: "granted" })
    expect(tracker.carriedWorkspaces()).toContain(task.directory)
  } finally { rmSync(root, { recursive: true, force: true }) }
})


// DESIGN-engine-config-fence D20 (R3 M1), revised by D22 (I-88): a folder right under a row that covers one level only (W21,
// pnpm's `^<pnpm>/[^/]+$`) can be created, renamed or replaced as a node by this generation, but none of its ancestors can: the
// rule is written for this path, and the node swapped for a link afterwards is refused on every write (FI/k88 A3), so it is
// signed. A folder below it has an ancestor fenced code can rewrite ⇒ never signed, grant-failed. A folder whose node a CF
// ancestor literal freezes (XDG_CONFIG_HOME inside it) is signed and survives server.ts's post-compile check. Real rendered
// profile; generationWrites as server.ts wires it.
describe("signing under a one-level writable row (D20)", () => {
  const home = "/Users/alpha"
  const pnpm = `${home}/Library/pnpm`
  const project = join(pnpm, "proj")
  const store = join(pnpm, "store")
  const config = join(store, "opencode")
  const userData = `${home}/Library/Application Support/ai.codepuppy.desktop`
  const roots = { home, dataHome: `${home}/.local/share`, cacheHome: `${home}/.cache`, configHome: store }
  const pnpmRows = resolvePackageManagerLocations({ platform: "darwin", home, userDataPath: userData, configHome: store, appData: `${home}/Library/Application Support`, localAppData: `${home}/Library/Caches`, goInstallBin: null, xdgCacheHome: null, bunInstall: null })
    .writable.filter((entry) => entry.manager === "pnpm" && entry.purpose === "global-install").map((entry) => entry.rule)
  const rulesFor = (workspaces: string[], newPaths: string[] = []) => processFenceWriteRules(renderProcessFenceProfile({
    workspaces, newPaths, codepuppyGlobalRoot: `${STATE_ROOT}/env/dev`, userDataPath: userData, stateHome: userData, roots, egressProxyPort: 4443,
    configFence: [{ kind: "subpath", path: config }], homebrewFence: [], credentialStores: [], userWritableLocations: pnpmRows,
  }))
  const generation = (issued: [string, string | undefined][]) => {
    const rules = rulesFor([])
    return {
      fenced: true,
      generationWrites: (path: string, kind: "directory" | "file" | "reach" = "directory") => processFenceRulesCover(rules, path, kind),
      grantWrite: async (path: string, kind?: string) => { issued.push([path, kind]); return { outcome: "granted" as const } },
      probeWrite: async () => ({ outcome: "unknown" as const }),
    }
  }

  test("<pnpm>/proj ⇒ issued (only its node is rewritable, D22); <pnpm>/proj/sub ⇒ grant-failed; <pnpm>/store ⇒ issued; the revised profile covers inside", async () => {
    const root = realpathSync(mkdtempSync(join(tmpdir(), "fence-d20-")))
    try {
      const tracker = bootFenceWorkspaceTruth({ ...eligibilityFixture, eligibility: { ...eligibilityFixture.eligibility, configFenceRoots: () => [config] }, truthPath: join(root, "truth.json"), store: {}, fs: { ...fs, writeLayerFile }, log: () => {} })
      const issued: [string, string | undefined][] = []
      const sidecar = generation(issued) as unknown as Parameters<typeof tracker.grantWrite>[1]
      const writes = (sidecar as unknown as ReturnType<typeof generation>).generationWrites
      const below = join(project, "sub")
      for (const directory of [project, below, store]) expect(tracker.userOpened.register({ server: "sidecar", directory }).eligible, directory).toBe(true)
      // Premises: the W21 row lets this generation replace <pnpm>/proj as a node but not write inside it; the CF ancestor literal
      // freezes <pnpm>/store as a node, and nothing covers inside it.
      expect([writes(project, "file"), writes(project, "directory"), writes(store, "file"), writes(store, "directory")]).toEqual([true, false, false, false])
      // D22 ①: no ancestor of <pnpm>/proj is rewritable as a node ⇒ signed (ccc94c7f13: grant-failed).
      expect(await tracker.grantWrite({ server: "sidecar", directory: project }, sidecar)).toEqual({ grant: "granted" })
      expect(issued).toEqual([[project, undefined]])
      // D22 ④ at the unit layer: its parent <pnpm>/proj is rewritable as a node ⇒ never signed.
      expect(await tracker.grantWrite({ server: "sidecar", directory: below }, sidecar)).toEqual({ grant: "failed", reason: "grant-failed" })
      expect(await tracker.grantWrite({ server: "sidecar", directory: store }, sidecar)).toEqual({ grant: "granted" })
      expect(issued).toEqual([[project, undefined], [store, undefined]])
      // server.ts's post-compile check: the profile revised with the grants covers inside both folders; the CF location inside stays refused.
      const revised = rulesFor([project, store])
      expect(processFenceRulesCover(revised, project, "directory")).toBe(true)
      expect(processFenceRulesCover(revised, store, "directory")).toBe(true)
      expect(processFenceRulesCover(revised, config, "directory")).toBe(false)
    } finally {
      rmSync(root, { recursive: true, force: true })
    }
  })

  // PNPM_HOME itself (R4). The W21 row makes every name one level under it writable, so a one-level probe would call its
  // contents writable and answer granted without signing; "directory" asks two levels deep, so it is signed as before E9.
  test("~/Library/pnpm itself ⇒ not covered inside, no component rewritable ⇒ issued", async () => {
    const root = realpathSync(mkdtempSync(join(tmpdir(), "fence-d20-")))
    try {
      const tracker = bootFenceWorkspaceTruth({ ...eligibilityFixture, eligibility: { ...eligibilityFixture.eligibility, configFenceRoots: () => [config] }, truthPath: join(root, "truth.json"), store: {}, fs: { ...fs, writeLayerFile }, log: () => {} })
      const issued: [string, string | undefined][] = []
      const sidecar = generation(issued) as unknown as Parameters<typeof tracker.grantWrite>[1]
      const writes = (sidecar as unknown as ReturnType<typeof generation>).generationWrites
      expect(tracker.userOpened.register({ server: "sidecar", directory: pnpm }).eligible).toBe(true)
      expect([writes(pnpm, "file"), writes(join(pnpm, "x"), "file"), writes(pnpm, "directory")]).toEqual([false, true, false])
      expect(await tracker.grantWrite({ server: "sidecar", directory: pnpm }, sidecar)).toEqual({ grant: "granted" })
      expect(issued).toEqual([[pnpm, undefined]])
    } finally {
      rmSync(root, { recursive: true, force: true })
    }
  })

  // A path that does not exist yet (real disk: a new path is judged against what is on disk). Nothing of this generation covers
  // it or any of its components ⇒ issued as a new path; the profile revised with it lets the engine create the node and write
  // inside it (server.ts's post-compile check for a new path).
  test("a new path in HOME under the same profile ⇒ issued; the revised profile makes the node and writes inside it", async () => {
    // Not under the temp directory: /private/var/folders is always writable (W12), so a path there would be covered already.
    const parent = resolve(import.meta.dir, "../../../../node_modules/.cache/project-writable")
    mkdirSync(parent, { recursive: true })
    const root = realpathSync(mkdtempSync(join(parent, "fence-d20-new-")))
    try {
      const realHome = join(root, "home"), state = join(root, "state")
      for (const directory of [realHome, state]) mkdirSync(directory)
      const tracker = bootFenceWorkspaceTruth({ truthPath: join(state, "truth.json"), store: {}, fs: { ...fs, writeLayerFile }, log: () => {}, onWritableChanged: () => {}, eligibility: {
        homeDir: realHome, appStateRoot: state, configFenceRoots: () => [], realpath: realpathSync.native, isDirectory: (path: string) => statSync(path).isDirectory(),
      } })
      const issued: [string, string | undefined][] = []
      const rules = rulesFor([])
      const sidecar = { fenced: true, generationWrites: (path: string, kind: "directory" | "file" | "reach" = "directory") => processFenceRulesCover(rules, path, kind), grantWrite: async (path: string, kind?: string) => { issued.push([path, kind]); return { outcome: "granted" as const } } } as unknown as Parameters<typeof tracker.grantNewPath>[1]
      const fresh = join(realHome, "new-folder")
      expect([processFenceRulesCover(rules, fresh, "file"), processFenceRulesCover(rules, fresh, "directory")]).toEqual([false, false])
      expect(await tracker.grantNewPath({ server: "sidecar", path: fresh }, sidecar)).toEqual({ grant: "granted" })
      expect(issued).toEqual([[fresh, "new-path"]])
      const revised = rulesFor([], [fresh])
      expect([processFenceRulesCover(revised, fresh, "file"), processFenceRulesCover(revised, fresh, "directory")]).toEqual([true, true])
      expect(readdirSync(realHome)).toEqual([])
    } finally {
      rmSync(root, { recursive: true, force: true })
    }
  })
})
