import { expect, test } from "bun:test"
import * as fs from "node:fs"
import * as os from "node:os"
import * as path from "node:path"
import { mockElectron } from "../../test-component/electron-mock"

mockElectron(() => ({ ipcMain: { handle: () => {} }, BrowserWindow: { getAllWindows: () => [] } }))
const { createRuntimes } = await import("./runtimes-ipc")
const { createActivityHub } = await import("./activity-ipc")
const { documentRuntimeLocations } = await import("./document-runtime")
import type { PinnedFiles } from "../../../util/src/codepuppy-pinned-files"

const pin = (id: string, family: "libreoffice" | "speech-model", target: "darwin-arm64" | "any", bytes: number) =>
  ({ id, family, target, version: "1.0", originUrl: `https://example.com/${id.split("/").at(-1)}`, sha256: "a".repeat(64), bytes, provenanceUrl: "https://example.com" }) as PinnedFiles["files"][number]
const MANIFEST: PinnedFiles = {
  schemaVersion: 1,
  files: [pin("libreoffice/darwin-arm64/lo-1", "libreoffice", "darwin-arm64", 10), pin("speech-model/any/sensevoice-2024-07-17-int8", "speech-model", "any", 4)],
}

function setup(osPlatform: NodeJS.Platform = "darwin") {
  const userData = fs.mkdtempSync(path.join(os.tmpdir(), "cp-runtimes-"))
  const hub = createActivityHub({ schedule: () => () => {} })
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
  const runtimes = createRuntimes({ manifest: MANIFEST, launcherPlatform: "darwin-arm64", osPlatform, userData, files: () => files as never, hub })
  return { runtimes, hub, userData, calls, finish: (ok: boolean) => release(ok) }
}

const byId = (list: Array<{ id: string }>, id: string) => list.find((entry) => entry.id === id)

test("status: missing until installed; LibreOffice is ready only when its extracted marker matches the pinned build", () => {
  const { runtimes, userData } = setup()
  expect(byId(runtimes.status(), "libreoffice")).toEqual({ id: "libreoffice", state: "missing", version: "1.0", actions: ["install"] })
  expect(byId(runtimes.status(), "sensevoice")).toEqual({ id: "sensevoice", state: "missing", version: "1.0", actions: ["install"] })
  expect(byId(runtimes.status(), "cli")).toMatchObject({ state: "unsupported", actions: [] })
  expect(byId(runtimes.status(), "wsl")).toMatchObject({ state: "unsupported", actions: [] })
  const marker = path.join(documentRuntimeLocations(userData).programs, "darwin-arm64", "0.9")
  fs.mkdirSync(marker, { recursive: true })
  fs.writeFileSync(path.join(marker, "document-runtime.json"), JSON.stringify({ pinId: "libreoffice/darwin-arm64/lo-0", pinSha256: "b".repeat(64) }))
  expect(byId(runtimes.status(), "libreoffice")).toMatchObject({ state: "missing", version: "0.9", actions: ["update"] })
  fs.writeFileSync(path.join(marker, "document-runtime.json"), JSON.stringify({ pinId: "libreoffice/darwin-arm64/lo-1", pinSha256: "a".repeat(64) }))
  expect(byId(runtimes.status(), "libreoffice")).toEqual({ id: "libreoffice", state: "ready", version: "1.0", actions: [] })
  expect(byId(setup("win32").runtimes.status(), "wsl")).toMatchObject({ actions: ["open-settings"] })
})

test("install reuses the pinned-file authority, reports progress to the activity pill, refuses a second run, and lands ready", async () => {
  const { runtimes, hub, calls, finish } = setup()
  const running = runtimes.installOrUpdate("sensevoice")
  expect(calls).toEqual(["speech-model/any/sensevoice-2024-07-17-int8"])
  expect(byId(runtimes.status(), "sensevoice")).toEqual({ id: "sensevoice", state: "installing", version: "1.0", progress: { done: 2, total: 4 }, actions: [] })
  expect(hub.snapshot().items[0]).toMatchObject({ kind: "runtime-download", status: "running", progress: { done: 2, total: 4, unit: "bytes" }, cancellable: true })
  expect(await runtimes.installOrUpdate("sensevoice")).toEqual({ ok: false, code: "busy" })
  finish(true)
  expect(await running).toEqual({ ok: true })
  expect(byId(runtimes.status(), "sensevoice")).toMatchObject({ state: "ready" })
  expect(hub.snapshot().items[0]).toMatchObject({ status: "success", cancellable: false })
  expect(await runtimes.installOrUpdate("cli")).toMatchObject({ ok: false, code: "unsupported" })
})

test("a failed download shows repair; cancelling from the activity pill aborts the real download", async () => {
  const failed = setup()
  const attempt = failed.runtimes.installOrUpdate("libreoffice")
  failed.finish(false)
  expect(await attempt).toEqual({ ok: false, code: "failed", message: "relay refused" })
  expect(byId(failed.runtimes.status(), "libreoffice")).toMatchObject({ state: "error", detail: "relay refused", actions: ["repair"] })

  const cancelled = setup()
  const pending = cancelled.runtimes.installOrUpdate("libreoffice")
  expect(await cancelled.hub.cancel("runtime-download:libreoffice")).toEqual({ ok: true })
  expect(await pending).toMatchObject({ ok: false, code: "failed" })
  expect(cancelled.hub.snapshot().items[0]).toMatchObject({ status: "cancelled" })
  expect(byId(cancelled.runtimes.status(), "libreoffice")).toMatchObject({ state: "missing" })
})
