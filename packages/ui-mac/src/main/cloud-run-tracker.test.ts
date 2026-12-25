// REQ-236 alpha-code#1551 —— 宿主交付 tracker 的行为判据。真临时目录 + 真 saveCloudRun + 真 artifact-service
// (登记 / 现盘 sha256 复核都是生产实现);只有网络(状态 / 列表 / SSE / 字节下载)与广播是注入的假件。
// 夹具形状取自平台契约 producer 夹具(vendor/alpha-platform contracts v1 cloud-job-status.json / artifact-list.json),
// 只把 size / sha256 换成本测试写盘内容的真实值。

import { afterEach, beforeEach, describe, expect, test } from "bun:test"
import * as crypto from "node:crypto"
import * as fs from "node:fs"
import * as os from "node:os"
import * as path from "node:path"
import type { ArtifactDownloadOutcome } from "./codepuppy-artifact-download"
import type { SaveRunDeps } from "./codepuppy-workdir"
import { readArtifactManifest } from "./artifact-manifest"
import { recordRunOrigin, registerDownloadedArtifact, registeredArtifactNameOwner } from "./artifact-service"
import {
  createCloudRunTracker,
  DELIVERY_QUICK_ATTEMPTS,
  DELIVERY_SLOW_GAP_MS,
  deliveryRetryDelayMs,
  type AwaitingCloudRun,
  type CloudRunNote,
  type CloudRunState,
  type CloudRunTrackerDeps,
} from "./cloud-run-tracker"
import type { CloudArtifactDescriptor, CloudArtifactList, CloudJobEvent, CloudJobStatus, CloudResult } from "../preload/types"
import { PROJECT_HIDDEN_DIR } from "../../../ext/host/shared/project-hidden-dir"

const producer = path.join(import.meta.dir, "../../../codepuppy-contracts-consumer/vendor/alpha-platform/contracts/v1/fixtures/producer")
const STATUS_FIXTURE = (await Bun.file(path.join(producer, "cloud-job-status.json")).json()).value as CloudJobStatus
const LIST_FIXTURE = (await Bun.file(path.join(producer, "artifact-list.json")).json()).value as CloudArtifactList
const RUN = STATUS_FIXTURE.job_id
const CONTENT = "image-bytes!"
const sha = (data: string) => crypto.createHash("sha256").update(data).digest("hex")
const DESCRIPTOR: CloudArtifactDescriptor = { ...LIST_FIXTURE.artifacts[0]!, size: CONTENT.length, sha256: sha(CONTENT) }
const LIST: CloudArtifactList = { ...LIST_FIXTURE, artifacts: [DESCRIPTOR], artifact_ids: [DESCRIPTOR.id] }
const status = (s: CloudJobStatus["status"]): CloudJobStatus => ({ ...STATUS_FIXTURE, status: s })

let projectDir: string
beforeEach(() => {
  projectDir = fs.mkdtempSync(path.join(os.tmpdir(), "cloud-run-tracker-"))
})
afterEach(() => {
  fs.rmSync(projectDir, { recursive: true, force: true })
})

const savedFile = () => path.join(projectDir, PROJECT_HIDDEN_DIR, "runs", RUN, "artifacts", DESCRIPTOR.name!)

async function until(cond: () => boolean, label: string) {
  for (let i = 0; i < 15_000; i++) {
    if (cond()) return
    await Bun.sleep(2)
  }
  throw new Error(`timed out waiting for ${label}`)
}

type Download = (targetPath: string, signal: AbortSignal) => Promise<ArtifactDownloadOutcome>
const writeOk =
  (content = CONTENT, claimedSha = sha(content)): Download =>
  async (targetPath) => {
    fs.writeFileSync(targetPath, content)
    return { ok: true, path: targetPath, bytes: content.length, sha256: claimedSha, verification: "verified", via: "stream" }
  }

function harness(over: {
  statuses?: CloudResult<CloudJobStatus>[]
  status?: (runId: string) => Promise<CloudResult<CloudJobStatus>>
  lists?: CloudResult<CloudArtifactList>[]
  downloads?: Download[]
  register?: SaveRunDeps["register"]
  wait?: (attempt: number) => Promise<void>
  /** 跨「重启」共用的待取清单(生产 = 设置文件里的一个键)。 */
  pending?: { runs: unknown }
  /** #1897:跨「重启」共用的待会话受理清单(生产 = 同一个状态文件的另一个键)。 */
  awaiting?: { runs: unknown }
  account?: string
} = {}) {
  const states: CloudRunState[] = []
  const notes: CloudRunNote[] = []
  const calls: string[] = []
  const waits: number[] = []
  const signals: AbortSignal[] = []
  const sinks: ((ev: CloudJobEvent) => void)[] = []
  const statuses = [...(over.statuses ?? [status("completed")])]
  const lists = [...(over.lists ?? [LIST])]
  const downloads = [...(over.downloads ?? [writeOk()])]
  const ref = { identity: "1:acct-a" }
  const pending = over.pending ?? { runs: undefined }
  const awaiting = over.awaiting ?? { runs: undefined }
  const ready: AwaitingCloudRun[] = []
  const deps: CloudRunTrackerDeps = {
    identity: () => ref.identity,
    account: () => over.account ?? "acct-a",
    pending: {
      read: () => pending.runs,
      write: (runs) => {
        pending.runs = structuredClone(runs)
      },
    },
    awaiting: {
      read: () => awaiting.runs,
      write: (runs) => {
        awaiting.runs = structuredClone(runs)
      },
    },
    ready: (run) => void ready.push(structuredClone(run)),
    status:
      over.status ??
      (async (runId) => {
        calls.push(`status:${runId}`)
        return statuses.length > 1 ? statuses.shift()! : statuses[0]!
      }),
    artifacts: async (runId) => {
      calls.push(`list:${runId}`)
      return lists.length > 1 ? lists.shift()! : lists[0]!
    },
    subscribe: (runId, sink) => {
      calls.push(`subscribe:${runId}`)
      sinks.push(sink)
      return () => calls.push(`unsubscribe:${runId}`)
    },
    saveDeps: (directory, runId, signal) => ({
      download: (_artifact, targetPath) => {
        calls.push("download")
        signals.push(signal)
        const next = downloads.length > 1 ? downloads.shift()! : downloads[0]!
        return next(targetPath, signal)
      },
      register: over.register ?? ((input) => registerDownloadedArtifact(directory, runId, input)),
      artifactNameOwner: (name) => registeredArtifactNameOwner(directory, runId, name),
    }),
    afterSave: () => calls.push("afterSave"),
    broadcast: (state, note) => {
      states.push(structuredClone(state))
      notes.push(structuredClone(note))
    },
    wait:
      over.wait ??
      (async (attempt) => {
        waits.push(attempt)
      }),
    log: () => {},
  }
  const tracker = createCloudRunTracker(deps)
  const last = () => states.at(-1)
  const settled = () => until(() => !tracker.isDelivering(projectDir, RUN), "delivery to settle")
  const emit = (ev: CloudJobEvent) => sinks.at(-1)?.(ev)
  return { tracker, states, notes, calls, waits, signals, ref, last, settled, emit, sinks, ready }
}

describe("AC1 the host follows an accepted dispatch to disk without the model awaiting", () => {
  test("受理后不 await 也落盘:queued → SSE 终态 → 列表 → 下载 → 现盘复核 → saved", async () => {
    const h = harness({ statuses: [status("queued"), status("completed")] })
    h.tracker.track({ directory: projectDir, runId: RUN, origin: { sessionID: "ses_a", messageID: "msg_1", partID: "prt_1" } })
    await until(() => h.sinks.length === 1, "SSE subscription")
    h.emit({ event: "job.running", data: {} })
    h.emit({ event: "job.completed", data: { kind: "image-generation" } })
    await h.settled()

    expect(h.last()).toEqual({
      directory: projectDir,
      runId: RUN,
      sessionID: "ses_a",
      job: { status: "completed" },
      delivery: { status: "saved" },
    })
    expect(h.states.map((s) => `${s.job.status}/${s.delivery.status}`)).toEqual([
      "unknown/pending",
      "queued/pending",
      "running/pending",
      "completed/downloading",
      "completed/saved",
    ])
    // #2000:活动面板按任务种类起名;种类来自状态回包,SSE 帧不带它也不丢,冻结的广播载荷里没有它。
    expect(h.notes.map((note) => note.kind ?? "")).toEqual(["", "code-review", "code-review", "code-review", "code-review"])
    expect(fs.readFileSync(savedFile(), "utf8")).toBe(CONTENT)
    const manifest = readArtifactManifest(projectDir, RUN)
    expect(manifest.ok && manifest.manifest?.artifacts.map((e) => [e.descriptor.id, e.local.state])).toEqual([[DESCRIPTOR.id, "verified"]])
    expect(h.calls).toContain(`unsubscribe:${RUN}`)
  })
})

describe("AC2 saved means the full listed set is registered and re-verified on disk", () => {
  test("列表失败判 failed(范围 list),不说 saved", async () => {
    const h = harness({ lists: [{ error: "forbidden" }] })
    h.tracker.track({ directory: projectDir, runId: RUN })
    await h.settled()
    expect(h.last()?.delivery).toEqual({ status: "failed", failure: { scope: "list", code: "forbidden" } })
    expect(h.states.some((s) => s.delivery.status === "saved")).toBe(false)
  })

  test("下载失败判 failed(范围 download,带产物 id)", async () => {
    const h = harness({ downloads: [async () => ({ ok: false, error: "not-found" })] })
    h.tracker.track({ directory: projectDir, runId: RUN })
    await h.settled()
    expect(h.last()?.delivery).toEqual({ status: "failed", failure: { scope: "download", artifactId: DESCRIPTOR.id, code: "not-found" } })
  })

  test("登记失败判 failed(范围 register),即使字节已在盘上", async () => {
    const h = harness({ register: () => ({ ok: false, reason: "manifest is read-only: corrupt (x)" }) })
    h.tracker.track({ directory: projectDir, runId: RUN })
    await h.settled()
    expect(fs.existsSync(savedFile())).toBe(true)
    expect(h.last()?.delivery).toEqual({ status: "failed", failure: { scope: "register", artifactId: DESCRIPTOR.id, code: "register-failed" } })
  })

  test("本地文件改坏后不判 saved:落盘内容与声称的摘要不符 → 现盘复核失败", async () => {
    // 下载器声称写下了 descriptor 的摘要,盘上实际是另一份同长度内容 —— 只有现盘 sha256 复核能拦住。
    const h = harness({ downloads: [writeOk("image-bytes?", DESCRIPTOR.sha256)] })
    h.tracker.track({ directory: projectDir, runId: RUN })
    await h.settled()
    expect(h.last()?.delivery).toEqual({ status: "failed", failure: { scope: "verify", artifactId: DESCRIPTOR.id, code: "sha256-mismatch" } })
  })

  test("本地文件改坏后不判 saved:已 saved 的 run 文件被改,重新核验即翻成 failed", async () => {
    const h = harness()
    h.tracker.track({ directory: projectDir, runId: RUN })
    await h.settled()
    expect(h.last()?.delivery.status).toBe("saved")
    fs.writeFileSync(savedFile(), "image-bytes?") // 同长度改内容(stat 级 reconcile 看不出来)
    await h.tracker.reverify(projectDir, RUN)
    expect(h.last()?.delivery).toEqual({ status: "failed", failure: { scope: "verify", artifactId: DESCRIPTOR.id, code: "sha256-mismatch" } })
  })
})

describe("AC3 transient failures retry (bounded), deterministic ones do not, and nothing is re-dispatched", () => {
  test("瞬态重试:network 两次后成功,共 3 次尝试;重试只重取与重下,不调用派发", async () => {
    const network = async (): Promise<ArtifactDownloadOutcome> => ({ ok: false, error: "network", detail: "reset" })
    const h = harness({ downloads: [network, network, writeOk()] })
    h.tracker.track({ directory: projectDir, runId: RUN })
    await h.settled()
    expect(h.last()?.delivery.status).toBe("saved")
    expect(h.waits).toEqual([1, 2])
    expect(h.calls.filter((c) => c === "download")).toHaveLength(3)
    // 交付只走注入的状态 / 列表 / 下载三条通道;没有任何派发入口可调。
    expect(h.calls.every((c) => /^(status|list|download|afterSave)/.test(c))).toBe(true)
  })

  // 0.2.4 owner 报告「云任务结果回流失败 / job_…: network」;owner 2026-11-19:「不要给那么多重试按钮什么的，就是失败自动退避的规则应该合理」。
  // 任务在云端已完成并计费,只是下载在不稳的网络上失败(本机实测网关 13/20、云 10/20 在 10 秒内成功,失败是连接 / 首字节超时):
  // 瞬态失败不判终局,先快后慢地一直自动重取,直到落盘或云端明确说没有了。
  const network = async (): Promise<ArtifactDownloadOutcome> => ({ ok: false, error: "network", detail: "Connect Timeout Error" })

  test("瞬态不判终局:快速重试用完后转慢速重取,宣布「正在重新获取」,最后落盘 saved", async () => {
    const failures = DELIVERY_QUICK_ATTEMPTS + 2
    const h = harness({ downloads: [...Array.from({ length: failures }, () => network), writeOk()] })
    h.tracker.track({ directory: projectDir, runId: RUN })
    await h.settled()
    expect(h.last()?.delivery.status).toBe("saved")
    expect(h.calls.filter((c) => c === "download")).toHaveLength(failures + 1)
    expect(h.waits).toEqual(Array.from({ length: failures }, (_, i) => i + 1))
    // 交付从没被宣布失败;快速阶段安静,转慢速之后才对外说「还在取」(pending + 这次的瞬态原因)。
    expect(h.states.some((state) => state.delivery.status === "failed")).toBe(false)
    const refetching = h.states.filter((state) => state.delivery.status === "pending" && state.delivery.failure)
    expect(refetching.length).toBeGreaterThan(0)
    expect(refetching[0]!.delivery.failure).toEqual({ scope: "download", artifactId: DESCRIPTOR.id, code: "network" })
    const firstRefetch = h.states.indexOf(refetching[0]!)
    expect(h.states.slice(0, firstRefetch).filter((state) => state.delivery.failure)).toHaveLength(0)
  })

  test("瞬态之后云端说没有了(not-found)⇒ 终局 failed,不再重取", async () => {
    const h = harness({ downloads: [network, network, async () => ({ ok: false, error: "not-found" })] })
    h.tracker.track({ directory: projectDir, runId: RUN })
    await h.settled()
    expect(h.calls.filter((c) => c === "download")).toHaveLength(3)
    expect(h.last()?.delivery).toEqual({ status: "failed", failure: { scope: "download", artifactId: DESCRIPTOR.id, code: "not-found" } })
  })

  test("慢速等待中再次 track(助手又查了一次 / 卡片挂载)⇒ 立刻重取,不等满慢速间隔", async () => {
    const waits: number[] = []
    const h = harness({
      downloads: [...Array.from({ length: DELIVERY_QUICK_ATTEMPTS }, () => network), writeOk()],
      // 快速阶段立即返回;慢速间隔永不到点 —— 只有叫醒能让交付继续。
      wait: (attempt) => {
        waits.push(attempt)
        return attempt < DELIVERY_QUICK_ATTEMPTS ? Promise.resolve() : new Promise(() => {})
      },
    })
    h.tracker.track({ directory: projectDir, runId: RUN })
    await until(() => waits.includes(DELIVERY_QUICK_ATTEMPTS), "slow wait")
    expect(h.tracker.isDelivering(projectDir, RUN)).toBe(true)
    h.tracker.track({ directory: projectDir, runId: RUN })
    await h.settled()
    expect(h.last()?.delivery.status).toBe("saved")
  })

  test("退避规则:先快(指数,1 秒起)后慢(固定低频间隔)", () => {
    const quick = Array.from({ length: DELIVERY_QUICK_ATTEMPTS - 1 }, (_, i) => deliveryRetryDelayMs(i + 1, 1))
    expect(quick).toEqual([1000, 2000, 4000, 8000].slice(0, DELIVERY_QUICK_ATTEMPTS - 1))
    expect(deliveryRetryDelayMs(DELIVERY_QUICK_ATTEMPTS, 1)).toBe(DELIVERY_SLOW_GAP_MS)
    expect(deliveryRetryDelayMs(DELIVERY_QUICK_ATTEMPTS + 10, 0)).toBe(DELIVERY_SLOW_GAP_MS)
    expect(DELIVERY_SLOW_GAP_MS).toBeGreaterThanOrEqual(60_000)
  })

  test.each(["sha256-mismatch", "unverifiable", "over-limit", "not-found", "forbidden", "unauthorized"])(
    "确定性不重试:%s 只尝试一次",
    async (code) => {
      const h = harness({ downloads: [async () => ({ ok: false, error: code })] })
      h.tracker.track({ directory: projectDir, runId: RUN })
      await h.settled()
      expect(h.calls.filter((c) => c === "download")).toHaveLength(1)
      expect(h.waits).toEqual([])
      expect(h.last()?.delivery.failure?.code).toBe(code)
    },
  )

  test("列表的瞬态失败同样重试(retryable → 成功)", async () => {
    const h = harness({ lists: [{ error: "retryable" }, LIST] })
    h.tracker.track({ directory: projectDir, runId: RUN })
    await h.settled()
    expect(h.waits).toEqual([1])
    expect(h.last()?.delivery.status).toBe("saved")
  })
})

// 编排 2026-11-19:退出重开之后,还没取回的云任务结果(任何任务种类)要在启动时按同一退避自动接着取。
describe("pending results survive a restart", () => {
  const network = async (): Promise<ArtifactDownloadOutcome> => ({ ok: false, error: "network", detail: "Connect Timeout Error" })
  const stuck = () => new Promise<void>(() => {})

  test("退出前还在重取 ⇒ 重开后 resume 接着取并落盘;落盘后从待取清单里去掉", async () => {
    const store = { runs: undefined as unknown }
    const before = harness({ pending: store, downloads: [network], wait: stuck })
    before.tracker.track({ directory: projectDir, runId: RUN })
    await until(() => before.calls.includes("download"), "first download")
    expect(store.runs).toEqual([{ directory: projectDir, runId: RUN, account: "acct-a" }])

    // 「重开」:新的 tracker,同一份待取清单,网络好了。没有任何卡片或助手调用 track。
    const after = harness({ pending: store })
    after.tracker.resume()
    await after.settled()
    expect(after.last()?.delivery.status).toBe("saved")
    expect(fs.readFileSync(savedFile(), "utf8")).toBe(CONTENT)
    expect(store.runs).toEqual([])
  })

  test("云端说没有了 ⇒ 去掉;登录问题(not-authenticated)⇒ 留着,等登录好了再接着取", async () => {
    const gone = { runs: undefined as unknown }
    const h = harness({ pending: gone, downloads: [async () => ({ ok: false, error: "not-found" })] })
    h.tracker.track({ directory: projectDir, runId: RUN })
    await h.settled()
    expect(gone.runs).toEqual([])

    const signedOut = { runs: undefined as unknown }
    const cold = harness({ pending: signedOut, statuses: [{ error: "not-authenticated" }] })
    cold.tracker.track({ directory: projectDir, runId: RUN })
    await cold.settled()
    expect(cold.last()?.delivery.status).toBe("failed")
    expect(signedOut.runs).toEqual([{ directory: projectDir, runId: RUN, account: "acct-a" }])
  })

  test("只接着取当前账户的;清单坏了不崩", async () => {
    const other = harness({ pending: { runs: [{ directory: projectDir, runId: RUN, account: "acct-b" }] } })
    other.tracker.resume()
    expect(other.tracker.isDelivering(projectDir, RUN)).toBe(false)
    expect(other.calls).toEqual([])

    for (const runs of [undefined, "x", [null, 3, { directory: projectDir }]]) {
      const h = harness({ pending: { runs } })
      expect(() => h.tracker.resume()).not.toThrow()
      expect(h.calls).toEqual([])
    }
  })
})

// #1897(AC-02 N5):产物落盘之后、会话受理之前退出 ⇒ 重开后回流还在,只重推、不重下;只有会话的答复才去掉。
describe("a saved run awaiting its session survives a restart", () => {
  const origin = { sessionID: "ses_a", messageID: "msg_1", partID: "prt_1" }
  // 载荷 = saveCloudRun 的落盘结果(run 目录 + 相对它的文件),与 sidecar 收到的那份同形。
  const run = () => ({
    directory: projectDir,
    sessionID: "ses_a",
    runId: RUN,
    dir: path.join(projectDir, PROJECT_HIDDEN_DIR, "runs", RUN),
    files: ["status.json", `artifacts/${DESCRIPTOR.name!}`],
  })

  test("落盘后先记进清单再交出;退出前没受理 ⇒ 重开后再交一次(不重下);会话答复后去掉,再重开不再交", async () => {
    const pending = { runs: undefined as unknown }
    const awaiting = { runs: undefined as unknown }
    const before = harness({ pending, awaiting })
    before.tracker.track({ directory: projectDir, runId: RUN, origin })
    expect(before.tracker.pendingSessions()).toEqual([origin.sessionID])
    await before.settled()
    expect(before.tracker.pendingSessions()).toEqual([origin.sessionID])
    expect(before.last()?.delivery.status).toBe("saved")
    expect(before.ready).toEqual([run()])
    expect(awaiting.runs).toEqual([run()])
    expect(pending.runs).toEqual([])

    // 「重开」:新的 tracker,同一份状态文件;sidecar 还没答复。没有任何网络调用,产物不重下。
    const after = harness({ pending, awaiting })
    after.tracker.resume()
    after.tracker.replayAwaitingAdmission()
    expect(after.ready).toEqual([run()])
    expect(after.calls).toEqual([])
    expect(fs.readFileSync(savedFile(), "utf8")).toBe(CONTENT)

    // 另一个项目的答复不动它;会话答复(admitted / missing)才去掉。
    after.tracker.admissionSettled("/elsewhere", RUN)
    expect(awaiting.runs).toEqual([run()])
    after.tracker.admissionSettled(projectDir, RUN)
    expect(after.tracker.pendingSessions()).toEqual([])
    expect(awaiting.runs).toEqual([])
    const third = harness({ pending, awaiting })
    third.tracker.replayAwaitingAdmission()
    expect(third.ready).toEqual([])
  })

  test("不带会话来源、或交付有失败的 run 不进清单;清单坏了不崩", async () => {
    const plain = harness()
    plain.tracker.track({ directory: projectDir, runId: RUN })
    await plain.settled()
    expect(plain.ready).toEqual([])

    fs.rmSync(path.join(projectDir, PROJECT_HIDDEN_DIR), { recursive: true, force: true })
    const failing = harness({ downloads: [async () => ({ ok: false, error: "not-found", detail: "gone" })] })
    failing.tracker.track({ directory: projectDir, runId: RUN, origin })
    await failing.settled()
    expect(failing.last()?.delivery.status).toBe("failed")
    expect(failing.ready).toEqual([])

    for (const runs of [undefined, "x", [null, 3, { directory: projectDir, runId: RUN }]]) {
      const h = harness({ awaiting: { runs } })
      expect(() => h.tracker.replayAwaitingAdmission()).not.toThrow()
      expect(h.ready).toEqual([])
    }
  })
})

describe("AC4 attribution comes only from an accepted dispatch", () => {
  test("status/await 命中不写归属:不带 origin 的 track 不建归属,也不改已有归属", async () => {
    const h = harness()
    h.tracker.track({ directory: projectDir, runId: RUN })
    await h.settled()
    const plain = readArtifactManifest(projectDir, RUN)
    expect(plain.ok && plain.manifest && "origin" in plain.manifest).toBe(false)
    expect(h.last()?.sessionID).toBeNull()

    const other = fs.mkdtempSync(path.join(os.tmpdir(), "cloud-run-tracker-origin-"))
    try {
      expect(recordRunOrigin(other, RUN, { sessionID: "ses_dispatcher" }).ok).toBe(true)
      const h2 = harness()
      h2.tracker.track({ directory: other, runId: RUN })
      await until(() => !h2.tracker.isDelivering(other, RUN), "second delivery")
      const read = readArtifactManifest(other, RUN)
      expect(read.ok && read.manifest?.origin?.sessionID).toBe("ses_dispatcher")
      expect(h2.last()?.sessionID).toBe("ses_dispatcher")
    } finally {
      fs.rmSync(other, { recursive: true, force: true })
    }
  })

  test("dispatch 的 origin 先写者胜:另一会话的 origin 不覆盖", async () => {
    const h = harness()
    h.tracker.track({ directory: projectDir, runId: RUN, origin: { sessionID: "ses_first" } })
    h.tracker.track({ directory: projectDir, runId: RUN, origin: { sessionID: "ses_second" } })
    await h.settled()
    const read = readArtifactManifest(projectDir, RUN)
    expect(read.ok && read.manifest?.origin?.sessionID).toBe("ses_first")
  })
})

describe("AC5 one coordinator per run", () => {
  test("单飞:在途时再次 track / retry 不另起交付", async () => {
    let release: (value: CloudResult<CloudJobStatus>) => void = () => {}
    let statusCalls = 0
    const h = harness({
      status: () => {
        statusCalls++
        return new Promise((resolve) => (release = resolve))
      },
    })
    h.tracker.track({ directory: projectDir, runId: RUN })
    h.tracker.track({ directory: projectDir, runId: RUN })
    h.tracker.retry(projectDir, RUN)
    expect(h.tracker.isDelivering(projectDir, RUN)).toBe(true)
    expect(statusCalls).toBe(1)
    release(status("completed"))
    await h.settled()
    expect(statusCalls).toBe(1)
    expect(h.calls.filter((c) => c === "download")).toHaveLength(1)
    expect(h.last()?.delivery.status).toBe("saved")
  })

  test("单件下载成功后 reverify 广播 saved", async () => {
    const h = harness({ downloads: [async () => ({ ok: false, error: "not-found" })] })
    h.tracker.track({ directory: projectDir, runId: RUN })
    await h.settled()
    expect(h.last()?.delivery.status).toBe("failed")
    // 面板单件下载(cloud-ipc 的 cloud-artifact-download)落盘并登记成功之后:
    fs.mkdirSync(path.dirname(savedFile()), { recursive: true })
    fs.writeFileSync(savedFile(), CONTENT)
    expect(
      registerDownloadedArtifact(projectDir, RUN, { descriptor: DESCRIPTOR, savedPath: `artifacts/${DESCRIPTOR.name}`, verifiedSha256: sha(CONTENT) }).ok,
    ).toBe(true)
    await h.tracker.reverify(projectDir, RUN)
    expect(h.last()).toMatchObject({ runId: RUN, job: { status: "completed" }, delivery: { status: "saved" } })
    expect(h.tracker.get(projectDir, RUN)?.delivery.status).toBe("saved")
  })

  // r1 审计:SSE 被代理缓冲或建不起来时(订阅端对 401/404 以外的失败无限重连),单飞不能把之后的补救吞成空操作。
  test("等 SSE 时再次 trackRun 叫醒在途交付:SSE 永不出帧、状态已终态 ⇒ 重查一次状态后落盘 saved", async () => {
    const h = harness({ statuses: [status("queued"), status("completed")] })
    h.tracker.track({ directory: projectDir, runId: RUN })
    await until(() => h.sinks.length === 1, "SSE subscription")
    await Bun.sleep(10)
    expect(h.tracker.isDelivering(projectDir, RUN)).toBe(true)
    h.tracker.track({ directory: projectDir, runId: RUN }) // 模型又一次 cloud_await 的终态命中
    await h.settled()
    expect(h.last()?.delivery.status).toBe("saved")
    expect(h.calls).toContain(`unsubscribe:${RUN}`)
    expect(fs.readFileSync(savedFile(), "utf8")).toBe(CONTENT)
  })

  test("retry 叫醒时状态仍未终态 ⇒ 回去接着等 SSE,不提前列表或下载", async () => {
    const h = harness({ statuses: [status("queued"), status("running"), status("completed")] })
    h.tracker.track({ directory: projectDir, runId: RUN })
    await until(() => h.sinks.length === 1, "first SSE subscription")
    h.tracker.retry(projectDir, RUN)
    await until(() => h.sinks.length === 2, "second SSE subscription")
    expect(h.calls.some((c) => c.startsWith("list") || c === "download")).toBe(false)
    h.emit({ event: "job.completed", data: {} })
    await h.settled()
    expect(h.last()?.delivery.status).toBe("saved")
  })

  test("retry 在交付落定之后另起一轮(时间线「重新下载」)", async () => {
    const h = harness({ downloads: [async () => ({ ok: false, error: "not-found" }), writeOk()] })
    h.tracker.track({ directory: projectDir, runId: RUN })
    await h.settled()
    expect(h.last()?.delivery.status).toBe("failed")
    h.tracker.retry(projectDir, RUN)
    await h.settled()
    expect(h.last()?.delivery.status).toBe("saved")
  })
})

describe("AC6 every delivery is bound to the login identity it started under", () => {
  test("换代后迟到帧被丢弃:换号后到达的 SSE 终态不再推进、不再广播", async () => {
    const h = harness({ statuses: [status("queued"), status("completed")] })
    h.tracker.track({ directory: projectDir, runId: RUN })
    await until(() => h.sinks.length === 1, "SSE subscription")
    const before = h.states.length
    h.ref.identity = "2:acct-b"
    h.tracker.onAuthChanged()
    h.emit({ event: "job.completed", data: {} })
    await Bun.sleep(20)
    expect(h.states.length).toBe(before)
    expect(h.calls.filter((c) => c.startsWith("status"))).toHaveLength(1)
    expect(h.calls).toContain(`unsubscribe:${RUN}`)
    expect(h.tracker.isDelivering(projectDir, RUN)).toBe(false)
    expect(h.tracker.get(projectDir, RUN)).toBeNull()
  })

  test("每个回调点自己比对身份代:换代通知还没到,迟到的 SSE 终态也不推进", async () => {
    const h = harness({ statuses: [status("queued"), status("completed")] })
    h.tracker.track({ directory: projectDir, runId: RUN })
    await until(() => h.sinks.length === 1, "SSE subscription")
    const before = h.states.length
    h.ref.identity = "2:acct-b" // 身份已变,onAuthChanged 尚未调用
    h.emit({ event: "job.completed", data: {} })
    await Bun.sleep(20)
    expect(h.states.length).toBe(before)
    expect(h.calls.filter((c) => c.startsWith("status"))).toHaveLength(1)
  })

  test("换代后迟到的状态回包被丢弃", async () => {
    let release: (value: CloudResult<CloudJobStatus>) => void = () => {}
    const h = harness({ status: () => new Promise((resolve) => (release = resolve)) })
    h.tracker.track({ directory: projectDir, runId: RUN })
    const before = h.states.length
    h.ref.identity = "2:acct-b"
    h.tracker.onAuthChanged()
    release(status("completed"))
    await Bun.sleep(20)
    expect(h.states.length).toBe(before)
    expect(h.calls.some((c) => c.startsWith("list") || c === "download")).toBe(false)
  })

  test("换代后待醒的重试被丢弃", async () => {
    let wake: () => void = () => {}
    const h = harness({
      downloads: [async () => ({ ok: false, error: "network" }), writeOk()],
      wait: () => new Promise<void>((resolve) => (wake = resolve)),
    })
    h.tracker.track({ directory: projectDir, runId: RUN })
    await until(() => h.calls.includes("download"), "first download")
    await Bun.sleep(5)
    const before = h.states.length
    h.ref.identity = "2:acct-b"
    h.tracker.onAuthChanged()
    wake()
    await Bun.sleep(20)
    expect(h.calls.filter((c) => c === "download")).toHaveLength(1)
    expect(h.states.length).toBe(before)
  })

  test("换代时在途下载被 abort", async () => {
    let aborted = false
    const h = harness({
      downloads: [
        (_target, signal) =>
          new Promise((resolve) =>
            signal.addEventListener("abort", () => {
              aborted = true
              resolve({ ok: false, error: "cancelled", cancelled: true })
            }),
          ),
      ],
    })
    h.tracker.track({ directory: projectDir, runId: RUN })
    await until(() => h.calls.includes("download"), "download start")
    h.ref.identity = "2:acct-b"
    h.tracker.onAuthChanged()
    await until(() => aborted, "abort")
    expect(h.signals[0]?.aborted).toBe(true)
    await Bun.sleep(10)
    expect(h.states.some((s) => s.delivery.status === "failed" || s.delivery.status === "saved")).toBe(false)
  })

  test("同账户续期不打断:身份代不变时 onAuthChanged 不 abort,交付照常 saved", async () => {
    let finish: () => void = () => {}
    const h = harness({
      downloads: [
        async (targetPath, signal) => {
          await new Promise<void>((resolve) => (finish = resolve))
          if (signal.aborted) return { ok: false, error: "cancelled", cancelled: true }
          return writeOk()(targetPath, signal)
        },
      ],
    })
    h.tracker.track({ directory: projectDir, runId: RUN })
    await until(() => h.calls.includes("download"), "download start")
    h.tracker.onAuthChanged() // 续期:epoch 与账户标签都没变
    finish()
    await h.settled()
    expect(h.signals[0]?.aborted).toBe(false)
    expect(h.last()?.delivery.status).toBe("saved")
  })
})
