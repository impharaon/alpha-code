// DESIGN-v033-plugins-preview-office §4.10:交付集合 = 本机写成 ∪ 运行产物 ∪ 云清单。纯函数与读取编排的判据。
import { describe, expect, test } from "bun:test"
import { deriveCards } from "../../codepuppy-ui/artifact-workbench/workbench-core"
import type { LocalArtifact } from "../../codepuppy-ui/session-rail/artifacts/local-artifacts"
import type { WorkspaceFileDigestResult } from "../../../shared/file-viewer"
import { artifactTarget, checkedOf, deliveriesEmpty, readLocalDeliveries, runDeliveries, type TurnDeliveries } from "./turn-deliveries"

const B = "b".repeat(64)
const C = "c".repeat(64)
const item = (path: string, receipt?: LocalArtifact["receipt"]): LocalArtifact => ({
  path,
  name: path.split("/").at(-1)!,
  writtenAt: 10,
  sessionID: "ses",
  partID: `prt_${path}`,
  ...(receipt ? { receipt } : {}),
})

describe("「已检查」只认核实过的成功检查", () => {
  test("成功结局且回执摘要等于当前摘要才算;失败 / 待定 / 缺结局 / 内容变了 / 读不出摘要 / 没有回执都不算", () => {
    const ok: WorkspaceFileDigestResult = { ok: true, sha256: B }
    expect(checkedOf({ outcome: "rendered", sha256: B }, ok)).toBe(true)
    expect(checkedOf({ outcome: "rendered", sha256: B }, { ok: true, sha256: C })).toBe(false)
    expect(checkedOf({ outcome: "failed", sha256: B }, ok)).toBe(false)
    expect(checkedOf({ outcome: "pending", sha256: B }, ok)).toBe(false)
    expect(checkedOf({ sha256: B }, ok)).toBe(false)
    expect(checkedOf({ outcome: "rendered", sha256: B }, { ok: false, code: "not-found" })).toBe(false)
    expect(checkedOf({ outcome: "rendered", sha256: B }, undefined)).toBe(false)
    expect(checkedOf(undefined, ok)).toBe(false)
  })
})

describe("本机写成", () => {
  test("逐条带上「已检查」;摘要按条目同序一次问 main", async () => {
    const asked: string[][] = []
    const local = await readLocalDeliveries(
      async () => [item("out/deck.pptx", { outcome: "rendered", sha256: B }), item("notes.md"), item("gone.pptx", { outcome: "rendered", sha256: B })],
      async (paths) => {
        asked.push(paths)
        return [{ ok: true, sha256: B }, { ok: true, sha256: C }, { ok: false, code: "not-found" }]
      },
    )
    expect(asked).toEqual([["out/deck.pptx", "notes.md", "gone.pptx"]])
    expect(local).toEqual({
      status: "ok",
      entries: [
        { origin: "local-write", path: "out/deck.pptx", name: "deck.pptx", writtenAt: 10, sessionID: "ses", partID: "prt_out/deck.pptx", checked: true },
        { origin: "local-write", path: "notes.md", name: "notes.md", writtenAt: 10, sessionID: "ses", partID: "prt_notes.md", checked: false },
        { origin: "local-write", path: "gone.pptx", name: "gone.pptx", writtenAt: 10, sessionID: "ses", partID: "prt_gone.pptx", checked: false },
      ],
    })
  })

  test("#1922 R1 摘要通道当场抛错(没装上、不是 Promise)同样只让条目算未检查,不让整份失败", async () => {
    const local = await readLocalDeliveries(
      async () => [item("a.pptx", { outcome: "rendered", sha256: B })],
      (() => {
        throw new TypeError("window.api.workspaceFile.digest is not a function")
      }) as never,
    )
    expect(local).toMatchObject({ status: "ok", entries: [{ path: "a.pptx", checked: false }] })
  })

  test("摘要读不出(通道抛错)只让条目算未检查,清单照列;会话读不出 = 整份失败;一条都没有就不问摘要", async () => {
    const broken = await readLocalDeliveries(
      async () => [item("a.pptx", { outcome: "rendered", sha256: B })],
      async () => {
        throw new Error("ipc down")
      },
    )
    expect(broken).toMatchObject({ status: "ok", entries: [{ path: "a.pptx", checked: false }] })
    const failed = await readLocalDeliveries(
      async () => {
        throw new Error("session lookup failed")
      },
      async () => [],
    )
    expect(failed).toEqual({ status: "failed", message: "session lookup failed" })
    let asked = 0
    expect(
      await readLocalDeliveries(
        async () => [],
        async () => {
          asked += 1
          return []
        },
      ),
    ).toEqual({ status: "ok", entries: [] })
    expect(asked).toBe(0)
  })
})

describe("运行产物与云清单", () => {
  const cards = deriveCards({ entries: [], legacyFiles: [], cloudArtifacts: [{ id: "art_2", name: "表.xlsx", size: 3 }] })

  test("云清单取不到:本地卡片照列,云端单独记失败并可重试;本地清单读不出与云端失败分开", () => {
    let retried = 0
    const run = runDeliveries({ runId: "run-1", cards, failure: "manifest unreadable", cloudFailure: "offline" }, () => (retried += 1))
    expect(run.runId).toBe("run-1")
    expect(run.entries).toEqual([{ origin: "run", runId: "run-1", card: cards[0]! }])
    expect(run.localFailure).toBe("manifest unreadable")
    expect(run.cloud.status).toBe("failed")
    if (run.cloud.status !== "failed") throw new Error("expected failed")
    expect(run.cloud.message).toBe("offline")
    run.cloud.retry()
    expect(retried).toBe(1)
    expect(runDeliveries({ runId: "run-2", cards: [] }, () => {}).cloud).toEqual({ status: "ok" })
  })

  test("空态只在本地与云都答了、都成功且都为空时成立", () => {
    const okEmpty: TurnDeliveries = { local: { status: "ok", entries: [] }, runs: [{ runId: "r", entries: [], cloud: { status: "ok" } }] }
    expect(deliveriesEmpty(okEmpty)).toBe(true)
    expect(deliveriesEmpty({ local: { status: "ok", entries: [] }, runs: [] })).toBe(true)
    expect(deliveriesEmpty({ ...okEmpty, runs: [{ runId: "r", entries: [], cloud: { status: "failed", message: "x", retry: () => {} } }] })).toBe(false)
    expect(deliveriesEmpty({ ...okEmpty, runs: [{ runId: "r", entries: [], localFailure: "x", cloud: { status: "ok" } }] })).toBe(false)
    expect(deliveriesEmpty({ ...okEmpty, local: { status: "failed", message: "x" } })).toBe(false)
    expect(deliveriesEmpty({ ...okEmpty, local: { status: "ok", entries: [{ origin: "local-write", path: "a.md", name: "a.md", writtenAt: 1, sessionID: "s", partID: "p", checked: false }] } })).toBe(false)
  })
})

describe("#1967 未落盘的产物带上清单描述符", () => {
  test("missing 卡与纯云卡都带下载描述;已在盘上的卡不带", () => {
    const descriptor = { schemaVersion: 1, id: "art_1", name: "图.png", size: 10, sha256: B } as never
    const [missing, onDisk] = deriveCards({
      entries: [
        { descriptor, local: { state: "missing", warnings: [] } } as never,
        { descriptor: { schemaVersion: 1, id: "art_3", name: "x.md", size: 1, sha256: B }, local: { state: "verified", bytesOnDisk: 1, savedPath: "x.md", warnings: [] } } as never,
      ],
      legacyFiles: [],
    })
    expect(artifactTarget("run-1", missing!)).toEqual({ kind: "RunArtifact", runId: "run-1", artifactId: "art_1", cloudMeta: descriptor })
    expect(artifactTarget("run-1", onDisk!)).toEqual({ kind: "RunArtifact", runId: "run-1", artifactId: "art_3" })
    const [cloudOnly] = deriveCards({ entries: [], legacyFiles: [], cloudArtifacts: [{ id: "art_2", name: "表.xlsx", size: 3 }] })
    expect(artifactTarget("run-2", cloudOnly!)).toEqual({ kind: "RunArtifact", runId: "run-2", artifactId: "art_2", cloudMeta: { id: "art_2", name: "表.xlsx", size: 3 } })
  })
})
