// 云产物下载与复核(spec 文件与产物保留映射):进度只认本产物、落盘后必复核、只有 verified 说「已校验」、
// 失败可重试、取消后晚到的结果不覆盖。
import { describe, expect, test } from "bun:test"
import type { ArtifactInspectResult, CloudArtifactDownloadResult, CloudArtifactProgress } from "../../../preload/types"
import { createArtifactDelivery, phaseOfVerify, type DeliveryApi, type DeliveryPhase } from "./artifact-delivery"

const target = { directory: "/p", runId: "run-1", artifact: { id: "a1", name: "报告.pdf", size: 2048 } }

function entry(state: "verified" | "unverified" | "mismatch" | "missing"): ArtifactInspectResult {
  return { ok: true, entry: { descriptor: { id: "a1", name: "报告.pdf" }, local: { state } } } as unknown as ArtifactInspectResult
}

function fakeApi(downloads: Array<CloudArtifactDownloadResult | Promise<CloudArtifactDownloadResult>>, verify: ArtifactInspectResult = entry("verified")) {
  const calls = { download: 0, cancel: 0, verify: 0 }
  let progress: ((p: CloudArtifactProgress) => void) | undefined
  const api: DeliveryApi = {
    downloadArtifact: async () => downloads[calls.download++]!,
    cancelArtifactDownload: async () => (calls.cancel++, { ok: true }),
    onArtifactProgress: (listener) => ((progress = listener), () => (progress = undefined)),
    verify: async () => (calls.verify++, verify),
  }
  return { api, calls, emit: (p: CloudArtifactProgress) => progress?.(p) }
}

const ok: CloudArtifactDownloadResult = { ok: true, path: "x", bytes: 2048, sha256: "s", verification: "verified", via: "stream" }

describe("phaseOfVerify", () => {
  test("只有 verified 是已校验;unverified 如实说未校验;不一致与缺失是失败", () => {
    expect(phaseOfVerify(entry("verified"))).toEqual({ status: "ready", verification: "verified" })
    expect(phaseOfVerify(entry("unverified"))).toEqual({ status: "ready", verification: "unverified" })
    expect(phaseOfVerify(entry("mismatch"))).toMatchObject({ status: "failed", stage: "verify" })
    expect(phaseOfVerify(entry("missing"))).toMatchObject({ status: "failed", stage: "verify" })
    expect(phaseOfVerify({ ok: false, reason: "artifact not found" })).toEqual({ status: "failed", stage: "verify", message: "artifact not found" })
  })
})

describe("createArtifactDelivery", () => {
  test("下载 → 进度(只认本产物)→ 复核 → 已校验", async () => {
    let release!: (value: CloudArtifactDownloadResult) => void
    const { api, calls, emit } = fakeApi([new Promise((resolve) => (release = resolve))])
    const delivery = createArtifactDelivery(api, target)
    const seen: DeliveryPhase[] = []
    delivery.subscribe((phase) => seen.push(phase))
    const done = delivery.start()
    emit({ runId: "run-1", artifactId: "other", bytes: 999 })
    emit({ runId: "run-1", artifactId: "a1", bytes: 1024, total: 2048, percent: 50 })
    release(ok)
    expect(await done).toEqual({ status: "ready", verification: "verified" })
    expect(calls.verify).toBe(1)
    expect(seen.map((phase) => phase.status)).toEqual(["downloading", "downloading", "verifying", "ready"])
    expect(seen[1]).toEqual({ status: "downloading", bytes: 1024, total: 2048, percent: 50 })
  })

  test("下载通道说已校验,复核说不一致 ⇒ 失败,不显示已校验", async () => {
    const { api } = fakeApi([ok], entry("mismatch"))
    const delivery = createArtifactDelivery(api, target)
    expect(await delivery.start()).toMatchObject({ status: "failed", stage: "verify" })
  })

  test("下载失败带原因,重试走同一条路并成功", async () => {
    // 原因按失败码给一句用户读得懂的话;main 的 detail 只进日志,不上界面(#1969)。
    const { api, calls } = fakeApi([{ ok: false, error: "network", detail: "socket hang up" }, ok])
    const delivery = createArtifactDelivery(api, target)
    expect(await delivery.start()).toEqual({ status: "failed", stage: "download", message: "网络中断了,可以重试" })
    expect(calls.verify).toBe(0)
    expect(await delivery.start()).toEqual({ status: "ready", verification: "verified" })
    expect(calls.download).toBe(2)
  })

  test("在途时再点不另起;取消后晚到的成功不覆盖「已取消」", async () => {
    let release!: (value: CloudArtifactDownloadResult) => void
    const { api, calls } = fakeApi([new Promise((resolve) => (release = resolve))])
    const delivery = createArtifactDelivery(api, target)
    const first = delivery.start()
    await delivery.start()
    expect(calls.download).toBe(1)
    await delivery.cancel()
    expect(calls.cancel).toBe(1)
    release(ok)
    await first
    expect(delivery.phase()).toEqual({ status: "cancelled" })
    expect(calls.verify).toBe(0)
  })

  test("main 回报的用户取消 ⇒ 已取消,不是失败", async () => {
    const { api } = fakeApi([{ ok: false, error: "cancelled", cancelled: true }])
    expect(await createArtifactDelivery(api, target).start()).toEqual({ status: "cancelled" })
  })
})
