import { expect, test } from "bun:test"
import * as fs from "node:fs"
import * as os from "node:os"
import * as path from "node:path"
import { mockElectron } from "../../test-component/electron-mock"

mockElectron(() => ({ ipcMain: { handle: () => {} }, BrowserWindow: { getAllWindows: () => [] } }))
const { createRuntimes } = await import("./runtimes-ipc")
const { createActivityHub } = await import("./activity-ipc")
const { documentRuntimeLocations } = await import("./document-runtime")
const { createCliInstaller, launcherScript } = await import("./cli-installer")
import { spawnSync } from "node:child_process"
import type { PinnedFiles } from "../../../util/src/codepuppy-pinned-files"

const pin = (id: string, family: "libreoffice" | "speech-model", target: "darwin-arm64" | "any", bytes: number) =>
  ({ id, family, target, version: "1.0", originUrl: `https://example.com/${id.split("/").at(-1)}`, sha256: "a".repeat(64), bytes, provenanceUrl: "https://example.com" }) as PinnedFiles["files"][number]
const MANIFEST: PinnedFiles = {
  schemaVersion: 1,
  files: [pin("libreoffice/darwin-arm64/lo-1", "libreoffice", "darwin-arm64", 10), pin("speech-model/any/sensevoice-2024-07-17-int8", "speech-model", "any", 4)],
}

const APP_EXE = "/Applications/Code Puppy.app/Contents/MacOS/Code Puppy"

function setup(osPlatform: NodeJS.Platform = "darwin", cliEnv: { executable?: string; pathEnv?: string } = {}, now?: () => number) {
  const userData = fs.mkdtempSync(path.join(os.tmpdir(), "cp-runtimes-"))
  const home = path.join(userData, "home")
  const cli = createCliInstaller({ platform: osPlatform, executable: () => cliEnv.executable ?? APP_EXE, home: () => home, pathEnv: () => cliEnv.pathEnv })
  const hub = createActivityHub({ schedule: () => () => {}, ...(now ? { now } : {}) })
  let release: (ok: boolean) => void = () => {}
  const calls: string[] = []
  const files = {
    targetPath: (id: string) => path.join(userData, "pinned", id),
    ensureFile: (id: string, signal: AbortSignal, progress: (received: number, total: number) => void) => {
      calls.push(id)
      progress(2, 4)
      return new Promise<never>((resolve) => {
        signal.addEventListener("abort", () => resolve({ result: { ok: false, error: "cancelled" } } as never))
        release = (ok) => {
          if (ok) {
            fs.mkdirSync(path.dirname(files.targetPath(id)), { recursive: true })
            fs.writeFileSync(files.targetPath(id), "abcd")
          }
          resolve((ok ? { result: { ok: true, path: files.targetPath(id), via: "origin" } } : { result: { ok: false, error: "network" }, failure: { kind: "network", detail: "relay refused" } }) as never)
        }
      })
    },
  }
  const runtimes = createRuntimes({ manifest: MANIFEST, launcherPlatform: "darwin-arm64", osPlatform, userData, files: () => files as never, hub, cli })
  return { runtimes, hub, userData, home, calls, cli, finish: (ok: boolean) => release(ok) }
}

const byId = (list: Array<{ id: string }>, id: string) => list.find((entry) => entry.id === id)

test("status: missing until installed; LibreOffice is ready only when the verified marker matches the pin and soffice is in place", () => {
  const { runtimes, userData } = setup()
  // #2000 运行环境:钉版组件带上包的大小(给「SenseVoice · 230 MB」那一格);命令行工具与 WSL 没有。
  expect(byId(runtimes.status(), "libreoffice")).toEqual({ id: "libreoffice", state: "missing", version: "1.0", bytes: 10, actions: ["install"] })
  expect(byId(runtimes.status(), "sensevoice")).toEqual({ id: "sensevoice", state: "missing", version: "1.0", bytes: 4, actions: ["install"] })
  expect(byId(runtimes.status(), "cli")).toEqual({ id: "cli", state: "missing", actions: ["install"] })
  expect(byId(runtimes.status(), "wsl")).toMatchObject({ state: "unsupported", actions: [] })
  const programs = path.join(documentRuntimeLocations(userData).programs, "darwin-arm64")
  const old = path.join(programs, "0.9")
  fs.mkdirSync(old, { recursive: true })
  fs.writeFileSync(path.join(old, "document-runtime.json"), JSON.stringify({ pinId: "libreoffice/darwin-arm64/lo-0", pinSha256: "b".repeat(64) }))
  expect(byId(runtimes.status(), "libreoffice")).toMatchObject({ state: "missing", version: "0.9", actions: ["update"] })
  // 只下载了归档、还没解压核验:用户这边没有要做的事了(首次生成文档时引擎解压),设置页与「已就绪」提示一致,说就绪;
  // 高保真预览仍只认解压核验过的那一份(libreofficeReady,下一条测试)。
  const archive = path.join(userData, "pinned", "libreoffice/darwin-arm64/lo-1")
  fs.mkdirSync(path.dirname(archive), { recursive: true })
  fs.writeFileSync(archive, "0123456789")
  fs.rmSync(old, { recursive: true })
  expect(byId(runtimes.status(), "libreoffice")).toEqual({ id: "libreoffice", state: "ready", version: "1.0", bytes: 10, actions: [] })
  fs.rmSync(archive)
  // 标记对得上但 soffice 不在:不算就绪。
  const current = path.join(programs, "1.0")
  fs.mkdirSync(current, { recursive: true })
  fs.writeFileSync(path.join(current, "document-runtime.json"), JSON.stringify({ pinId: "libreoffice/darwin-arm64/lo-1", pinSha256: "a".repeat(64) }))
  expect(byId(runtimes.status(), "libreoffice")).toMatchObject({ state: "missing" })
  fs.mkdirSync(path.join(current, "LibreOffice/Contents/MacOS"), { recursive: true })
  fs.writeFileSync(path.join(current, "LibreOffice/Contents/MacOS/soffice"), "x".repeat(200))
  fs.mkdirSync(path.join(current, "LibreOffice/Contents/Frameworks"), { recursive: true })
  fs.writeFileSync(path.join(current, "LibreOffice/Contents/Frameworks/lib.dylib"), "y".repeat(300))
  // #2000 样张 #settings-memory-storage「LibreOffice 7.6.2 · 412 MB」:装好了写盘上实占(解压出来的整个目录),不是下载包的大小。
  const marker = fs.statSync(path.join(current, "document-runtime.json")).size
  expect(byId(runtimes.status(), "libreoffice")).toEqual({ id: "libreoffice", state: "ready", version: "1.0", bytes: marker + 500, actions: [] })
  // 归档还留着:一起算(它也占着盘)。
  fs.writeFileSync(archive, "0123456789")
  expect(byId(runtimes.status(), "libreoffice")).toMatchObject({ bytes: marker + 500 + 10 })
  expect(byId(setup("win32").runtimes.status(), "wsl")).toMatchObject({ actions: ["open-settings"] })
})

test("libreofficeReady: the same verdict as status, plus soffice and the pin; never a download or extraction", () => {
  const { runtimes, userData, calls } = setup()
  expect(runtimes.libreofficeReady()).toBeUndefined()
  const archive = path.join(userData, "pinned", "libreoffice/darwin-arm64/lo-1")
  fs.mkdirSync(path.dirname(archive), { recursive: true })
  fs.writeFileSync(archive, "0123456789")
  // 「已下载、未解压」仍不就绪:高保真预览不在打开文件时触发解压。
  expect(runtimes.libreofficeReady()).toBeUndefined()
  const current = path.join(documentRuntimeLocations(userData).programs, "darwin-arm64", "1.0")
  fs.mkdirSync(path.join(current, "LibreOffice/Contents/MacOS"), { recursive: true })
  fs.writeFileSync(path.join(current, "document-runtime.json"), JSON.stringify({ pinId: "libreoffice/darwin-arm64/lo-1", pinSha256: "a".repeat(64) }))
  expect(runtimes.libreofficeReady()).toBeUndefined()
  fs.writeFileSync(path.join(current, "LibreOffice/Contents/MacOS/soffice"), "")
  expect(runtimes.libreofficeReady()).toEqual({ executable: path.join(current, "LibreOffice/Contents/MacOS/soffice"), pinSha256: "a".repeat(64) })
  expect(byId(runtimes.status(), "libreoffice")).toMatchObject({ state: "ready" })
  expect(calls).toEqual([])
})

test("cli: install writes an executable ~/.local/bin/codepuppy that opens this app; app moved ⇒ repair; a foreign file is never overwritten", async () => {
  const { runtimes, home } = setup("darwin", { pathEnv: "/usr/bin" })
  expect(await runtimes.installOrUpdate("cli")).toEqual({ ok: true })
  const file = path.join(home, ".local", "bin", "codepuppy")
  expect(fs.readFileSync(file, "utf8")).toBe(launcherScript("/Applications/Code Puppy.app"))
  expect(fs.statSync(file).mode & 0o111).toBe(0o111)
  expect(byId(runtimes.status(), "cli")).toMatchObject({ state: "ready", actions: [] })
  expect(byId(runtimes.status(), "cli")!.detail).toContain("PATH")
  expect(setup("darwin", { pathEnv: path.join(home, ".local", "bin") }).cli.state()).toMatchObject({ state: "missing" })

  const moved = setup("darwin", { executable: "/Users/x/Applications/Code Puppy.app/Contents/MacOS/Code Puppy" })
  fs.mkdirSync(path.join(moved.home, ".local", "bin"), { recursive: true })
  fs.writeFileSync(path.join(moved.home, ".local", "bin", "codepuppy"), launcherScript("/Applications/Code Puppy.app"), { mode: 0o755 })
  expect(byId(moved.runtimes.status(), "cli")).toMatchObject({ state: "missing", actions: ["repair"] })
  expect(await moved.runtimes.installOrUpdate("cli")).toEqual({ ok: true })
  expect(byId(moved.runtimes.status(), "cli")).toMatchObject({ state: "ready" })

  const foreign = setup()
  fs.mkdirSync(path.join(foreign.home, ".local", "bin"), { recursive: true })
  fs.writeFileSync(path.join(foreign.home, ".local", "bin", "codepuppy"), "#!/bin/sh\necho mine\n")
  expect(byId(foreign.runtimes.status(), "cli")).toMatchObject({ state: "error", actions: [] })
  expect(await foreign.runtimes.installOrUpdate("cli")).toMatchObject({ ok: false, code: "failed" })
  expect(fs.readFileSync(path.join(foreign.home, ".local", "bin", "codepuppy"), "utf8")).toBe("#!/bin/sh\necho mine\n")

  expect(byId(setup("darwin", { executable: "/repo/node_modules/electron/dist/Electron" }).runtimes.status(), "cli")).toMatchObject({ state: "unsupported" })
  expect(await setup("win32").runtimes.installOrUpdate("cli")).toMatchObject({ ok: false, code: "unsupported" })
})

test("cli launcher: a directory argument becomes the existing open-project deep link, byte-exact for any path", () => {
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "cp cli 目录 'q&a#")))
  // 生产脚本里编码那一行原样跑一遍(open 换成 echo),再用 decodeURIComponent 还原。
  const script = launcherScript("/Applications/Code Puppy.app").replaceAll("exec /usr/bin/open -a \"$APP\"", "echo")
  const run = spawnSync("/bin/sh", ["-c", script, "codepuppy", dir], { encoding: "utf8" })
  expect(run.status).toBe(0)
  const link = run.stdout.trim()
  expect(link.startsWith("opencode://open-project?directory=")).toBe(true)
  expect(decodeURIComponent(link.slice("opencode://open-project?directory=".length))).toBe(dir)
  expect(spawnSync("/bin/sh", ["-c", script, "codepuppy", path.join(dir, "nope")], { encoding: "utf8" }).status).toBe(1)
})

test("install reuses the pinned-file authority, reports progress to the activity pill, refuses a second run, and lands ready", async () => {
  const { runtimes, hub, calls, finish } = setup()
  const running = runtimes.installOrUpdate("sensevoice")
  expect(calls).toEqual(["speech-model/any/sensevoice-2024-07-17-int8"])
  expect(byId(runtimes.status(), "sensevoice")).toEqual({ id: "sensevoice", state: "installing", version: "1.0", bytes: 4, progress: { done: 2, total: 4 }, actions: [] })
  expect(hub.snapshot().items[0]).toMatchObject({ kind: "runtime-download", source: "sensevoice", status: "running", progress: { done: 2, total: 4, unit: "bytes" }, cancellable: true })
  expect(await runtimes.installOrUpdate("sensevoice")).toEqual({ ok: false, code: "busy" })
  finish(true)
  expect(await running).toEqual({ ok: true })
  expect(byId(runtimes.status(), "sensevoice")).toMatchObject({ state: "ready" })
  expect(hub.snapshot().items[0]).toMatchObject({ status: "success", cancellable: false })
})

test("a failed download shows repair; cancelling from the activity pill aborts the real download and reports cancelled, not failed", async () => {
  const failed = setup()
  const attempt = failed.runtimes.installOrUpdate("libreoffice")
  failed.finish(false)
  expect(await attempt).toEqual({ ok: false, code: "failed", message: "relay refused" })
  expect(byId(failed.runtimes.status(), "libreoffice")).toMatchObject({ state: "error", detail: "relay refused", actions: ["repair"] })

  const cancelled = setup()
  const pending = cancelled.runtimes.installOrUpdate("libreoffice")
  expect(await cancelled.hub.cancel("runtime-download:libreoffice:1")).toEqual({ ok: true })
  // DESIGN-v033-shell-layout-a11y §4.16(`#1974`):用户主动取消不是失败 —— 结果单独一种,不记失败、不出「重试」。
  expect(await pending).toEqual({ ok: false, code: "cancelled" })
  expect(cancelled.hub.snapshot().items[0]).toMatchObject({ status: "cancelled" })
  expect(byId(cancelled.runtimes.status(), "libreoffice")).toMatchObject({ state: "missing", actions: ["install"] })

  // 设置页行内的取消与活动胶囊是同一个下载:中止它,结果同样是 cancelled;没有在途下载时不做事。
  const inline = setup()
  expect(inline.runtimes.cancel("sensevoice")).toBe(false)
  const download = inline.runtimes.installOrUpdate("sensevoice")
  expect(inline.runtimes.cancel("sensevoice")).toBe(true)
  expect(await download).toEqual({ ok: false, code: "cancelled" })
  expect(inline.hub.snapshot().items[0]).toMatchObject({ status: "cancelled" })
  expect(byId(inline.runtimes.status(), "sensevoice")).toMatchObject({ state: "missing", actions: ["install"] })
})

// DESIGN-v033-shell-layout-a11y §4.16(`#1976`):每次尝试是独立的活动条目 —— 取消后重下,新任务的用时从这一次算起,
// 不沿用上一轮的开始时间;取消的那一次以 cancelled 终态留在「最近完成」。
test("a retry after cancelling is its own activity with its own start time; the cancelled attempt stays as cancelled", async () => {
  let clock = 1_000
  const { runtimes, hub, finish } = setup("darwin", {}, () => clock)
  const first = runtimes.installOrUpdate("libreoffice")
  clock = 61_000
  expect(await hub.cancel("runtime-download:libreoffice:1")).toEqual({ ok: true })
  expect(await first).toEqual({ ok: false, code: "cancelled" })

  clock = 90_000
  const second = runtimes.installOrUpdate("libreoffice")
  expect(hub.get("runtime-download:libreoffice:1")).toMatchObject({ status: "cancelled", startedAt: 1_000, cancellable: false })
  expect(hub.get("runtime-download:libreoffice:2")).toMatchObject({ status: "running", startedAt: 90_000, cancellable: true })
  clock = 95_000
  finish(true)
  expect(await second).toEqual({ ok: true })
  expect(hub.get("runtime-download:libreoffice:2")).toMatchObject({ status: "success", startedAt: 90_000 })
  expect(hub.snapshot().items.map((item) => item.id).sort()).toEqual(["runtime-download:libreoffice:1", "runtime-download:libreoffice:2"])
})
