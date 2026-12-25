// #660 裁决 A1 —— cloud-save-run 的「run 已落盘」广播接线闸门(子进程跑,mock.module 不污染主进程)。
//
// 断言的是可观察调用序,不是源码文本:
//   · saved.ok 且 Outputs 镜像跑完之后,「全部存活窗口」的 webContents.send 都收到
//     ("cloud-run-saved", { directory, runId }) —— 不是只有发起窗口(cloud-artifact-progress
//     的单窗口 wc.send 范式在这里是错的,发起派发的窗口与产物面板可能在不同窗口);
//   · 广播严格发生在 mirrorRunArtifacts 之后(收到事件时盘上已 settle);
//   · saved.ok=false 不广播;已销毁窗口跳过不炸。
//
// 这层 stub 掉了网络与磁盘,证明的是接线不是端到端 —— 端到端归 #660 的 L1 核验清单。

import { beforeEach, describe, expect, mock, test } from "bun:test"
import { mkdtempSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"

type SentRecord = { window: string; channel: string; payload: unknown }
const order: string[] = []
const sent: SentRecord[] = []
const opened: string[] = []
// #1895 U1:显式上传的文件选择框被打开了几次(未知 kind 必须在它之前就被拒)。
let pickerOpens = 0
const walletLoads: string[] = []
let authLoggedIn = false
let authEpoch = 1
let desktopRefreshToken = "rt1.fixture.0.secret"
let desktopRefreshes = 0
const walletCookies: Record<string, unknown>[] = []
let desktopExchange = async () => new Response(JSON.stringify({ ok: true, expiresAt: "2027-01-01T00:00:00Z" }), { headers: { "set-cookie": "alpha_session=desktop-session; Path=/; HttpOnly; Secure; SameSite=Lax" } })

const walletWindows: WalletBrowserWindow[] = []
/** 被清空存储的会话分区名(session.fromPartition(name).clearStorageData())。 */
const clearedPartitions: string[] = []
class WalletBrowserWindow {
  options: { webPreferences?: Record<string, unknown> }
  popup?: (details: { url: string }) => { action: string }
  navigate?: (event: { preventDefault: () => void }, url: string) => void
  redirect?: WalletBrowserWindow["navigate"]
  closed?: () => void
  destroyed = false
  constructor(options: WalletBrowserWindow["options"]) {
    this.options = options
    walletWindows.push(this)
  }
  static getAllWindows() {
    return windows
  }
  static fromWebContents() {
    return undefined
  }
  webContents = {
    setWindowOpenHandler: (handler: NonNullable<WalletBrowserWindow["popup"]>) => { this.popup = handler },
    on: (event: string, handler: NonNullable<WalletBrowserWindow["navigate"]>) => {
      if (event === "will-navigate") this.navigate = handler
      if (event === "will-redirect") this.redirect = handler
    },
  }
  loadURL(url: string) {
    order.push("wallet:load")
    walletLoads.push(url)
  }
  isDestroyed() {
    return this.destroyed
  }
  destroy() {
    this.destroyed = true
    this.closed?.()
  }
  isMinimized() {
    return false
  }
  restore() {}
  show() {}
  focus() {}
  on(event: string, handler: () => void) {
    if (event === "closed") this.closed = handler
    return this
  }
}

function fakeWindow(name: string, destroyed = false) {
  return {
    webContents: {
      id: name,
      isDestroyed: () => destroyed,
      send: (channel: string, payload: unknown) => {
        order.push(`send:${name}`)
        sent.push({ window: name, channel, payload })
      },
      once: () => {},
      removeListener: () => {},
    },
  }
}

let windows: ReturnType<typeof fakeWindow>[] = []
const handlers = new Map<string, (...args: unknown[]) => unknown>()
let saveResult: { ok: boolean; dir?: string; files?: string[]; warnings?: string[]; failures?: unknown[]; reason?: string } = {
  ok: true,
}
/** #1551:tracker 经由的状态 / 列表 / 现盘复核 / 登记(逐条用例改写)。 */
let statusImpl: () => Promise<unknown> = async () => ({ error: "unused" })
let listResult: unknown = { error: "unused" }
let verifyResult: unknown = { ok: false, reason: "artifact not found" }
/** 逐次消费的复核结果(空 = 回落 verifyResult);tracker 成功路径需要「落盘前没有、落盘后通过」。 */
const verifyQueue: unknown[] = []
let registerResult: unknown = { ok: false, reason: "unused in this harness" }
let downloadCalls = 0
/** `#970`:cloud-artifact-download handler 这一跳要转发的下载结局(逐条用例改写)。 */
let downloadOutcome: unknown = { ok: false, error: "unused" }
/** #1112:handler 每次预约名字的实参捕获(含账本占用谓词)。 */
const reserveCalls: { desiredName: string; disambiguator: string; claimedByOther?: (candidateName: string) => boolean }[] = []

mock.module("electron", () => ({
  BrowserWindow: WalletBrowserWindow,
  // #420:cloud-ipc 现在静态 import cloud-job-notify(它 import electron.Notification);本 harness 里
  // isTerminalCloudEvent 恒 false、saveCloudRun 被桩掉 ⇒ 永远走不到 new Notification,这里只需让 import 解析。
  // 通知本身的接线判据在 cloud-job-notify.cases.ts。
  Notification: class {
    on() {
      return this
    }
    show() {}
  },
  ipcMain: {
    handle: (channel: string, handler: (...args: unknown[]) => unknown) => {
      handlers.set(channel, handler)
    },
  },
  session: {
    fromPartition: (name: string) => ({
      cookies: { set: async (cookie: Record<string, unknown>) => { order.push("wallet:cookie"); walletCookies.push(cookie) } },
      clearStorageData: async () => {
        clearedPartitions.push(name)
      },
    }),
  },
  dialog: {
    showOpenDialog: async () => {
      pickerOpens++
      return { canceled: true, filePaths: [] }
    },
  },
  shell: { openExternal: async (url: string) => { opened.push(url) } },
}))
mock.module("./logging", () => ({
  getLogger: () => ({ log: () => {}, warn: () => {}, error: () => {} }),
}))
/** #1112:账本归属 stub(name → owner artifactId);接线用例逐条改写。 */
const ledgerOwners = new Map<string, string>()
mock.module("./artifact-service", () => ({
  finalizeArtifactWithQuota: () => ({ ok: false, reason: "unused in this harness" }),
  registerDownloadedArtifact: () => registerResult,
  registeredArtifactNameOwner: (_dir: string, _run: string, name: string) => ledgerOwners.get(name),
  recordRunOrigin: () => ({ ok: true }),
  verifyArtifact: async () => (verifyQueue.length > 0 ? verifyQueue.shift() : verifyResult),
}))
/** #1897 G3:表单派发经 cloud-dispatch 走到的那一跳(平台受理 / 拒绝,逐条用例改写)。 */
let dispatchImpl: (envelope: unknown) => Promise<unknown> = async () => ({ error: "unused" })
mock.module("./codepuppy-cloud-jobs", () => ({
  dispatchCloudJob: (envelope: unknown) => dispatchImpl(envelope),
  getCloudAccountStatus: async () => ({ error: "unused" }), // alpha-code#1686:只让 cloud-ipc 的 import 解析
  dispatchExplicitCloudUpload: async () => ({ error: "unused" }),
  getVideoModels: async () => ({ error: "unused" }),
  getVideoCloudJobStatus: async () => ({ error: "unused" }),
  getCloudJobStatus: () => statusImpl(),
  cancelCloudJob: async () => ({ error: "unused" }),
  listCloudArtifacts: async () => listResult,
  downloadCloudArtifactTo: async () => {
    downloadCalls++
    return downloadOutcome
  },
}))
mock.module("./codepuppy-cloud-events", () => ({
  isTerminalCloudEvent: () => false,
  subscribeCloudJobEvents: () => () => {},
}))
/** #1897:run 的 artifacts.json 落在哪(回流读发起会话);默认指向不存在的文件 = 没有 manifest。 */
let manifestPath = "/tmp/unused"
mock.module("./codepuppy-workdir", () => ({
  ensureCodePuppyScaffold: () => true,
  isSafeRunId: (id: unknown) => typeof id === "string" && /^job_[a-z0-9]+$/.test(id),
  safeResolveInCodePuppy: () => manifestPath,
  sanitizeArtifactName: (name?: string) => name ?? "artifact",
  reserveArtifactSavedName: (
    _artifactsDir: string,
    desiredName: string,
    disambiguator: string,
    taken?: Set<string>,
    claimedByOther?: (candidateName: string) => boolean,
  ) => {
    reserveCalls.push({ desiredName, disambiguator, claimedByOther })
    return desiredName
  },
  saveCloudRun: async () => {
    order.push("save")
    return saveResult
  },
}))
mock.module("./codepuppy-user-workspace", () => ({
  mirrorRunArtifacts: () => {
    order.push("mirror")
    return { ok: true, mirroredFiles: [] }
  },
}))
mock.module("./codepuppy-auth", () => ({
  getAccessTokenIdentity: async () => ({ error: "unused" }),
  getDesktopRefreshToken: () => desktopRefreshToken,
  refreshTokens: async () => { desktopRefreshes++; desktopRefreshToken = "rt1.fixture.1.secret"; return { outcome: "refreshed", generation: 2 } },
  getAuthState: () => ({ status: authLoggedIn ? "logged-in" : "logged-out" }),
  getAuthIdentityEpoch: () => authEpoch,
  getAuthIdentityTag: () => "acct",
  // #1897:cloud-ipc 的原生云工具执行面读云能力就绪态(本 harness 不跑原生云工具,只需让 import 解析)。
  cloudAccessState: () => "logged-out",
}))
mock.module("./codepuppy-web-upload-consent", () => ({
  requestUploadConsent: async () => ({ error: "unused" }),
}))
mock.module("./codepuppy-upload", () => ({
  assertSafeUploadResult: (value: unknown) => value,
  createMainUploadService: () => ({
    prepare: async () => ({ status: "cancelled" }),
    confirm: async () => ({ status: "cancelled" }),
    cancel: () => ({ status: "cancelled" }),
    clear: () => {},
  }),
}))

mock.module("./main-cloud-http", () => ({
  mainCloudHttp: () => ({ send: async (auth: unknown, url: string, init: RequestInit) => {
    order.push("wallet:exchange")
    expect(auth).toEqual({ tokenDomain: "none", expectedEpoch: authEpoch })
    expect(new Headers(init.headers).get("content-type")).toBe("application/json")
    expect(JSON.parse(String(init.body))).toEqual({ refresh_token: desktopRefreshToken })
    expect(new URL(url).pathname).toBe("/api/auth/desktop-session")
    expect(init.method).toBe("POST")
    return desktopExchange()
  } }),
}))

const { registerCloudIpcHandlers } = await import("./cloud-ipc")
const { resetWalletSession } = await import("./wallet-window")
registerCloudIpcHandlers()
const saveRun = handlers.get("cloud-save-run")!
const artifactDownload = handlers.get("cloud-artifact-download")!

test("#1895 U1: cloud-upload refuses a kind outside the pipeline registry before opening a picker; a registry kind reaches the picker", async () => {
  const upload = handlers.get("cloud-upload")!
  const event = { sender: { id: 41, once: () => {} } }
  pickerOpens = 0
  expect(await upload(event, { kind: "made-up-pipeline" })).toEqual({ status: "failed", error: "upload-kind-unsupported" })
  expect(await upload(event, { kind: "video-understanding" })).toEqual({ status: "failed", error: "upload-kind-unsupported" })
  expect(pickerOpens).toBe(0)
  expect(await upload(event, { kind: "docs" })).toEqual({ status: "cancelled" })
  expect(pickerOpens).toBe(1)
})

test("REQ-232 AC5 billing actions open the resolved portal pages in the in-app wallet window", async () => {
  const previous = process.env.CODEPUPPY_WEB_URL
  process.env.CODEPUPPY_WEB_URL = "https://portal.invalid"
  try {
    await handlers.get("cloud-open-billing-page")!({}, "recharge")
    await handlers.get("cloud-open-billing-page")!({}, "overflow")
    await handlers.get("cloud-open-billing-page")!({}, "subscription")
    await handlers.get("cloud-open-billing-page")!({}, "account")
    await handlers.get("cloud-open-billing-page")!({}, "https://evil.example")
    expect(walletLoads).toEqual([
      "https://portal.invalid/wallet?tab=recharge",
      "https://portal.invalid/account",
      "https://portal.invalid/wallet?tab=subscription",
      "https://portal.invalid/account",
    ])
    expect(opened).toEqual([])
  } finally {
    if (previous === undefined) delete process.env.CODEPUPPY_WEB_URL
    if (previous !== undefined) process.env.CODEPUPPY_WEB_URL = previous
  }
})

beforeEach(() => {
  authLoggedIn = false
  walletCookies.length = 0
  walletWindows.splice(0).forEach((win) => win.closed?.())
  opened.length = 0
  order.length = 0
  sent.length = 0
  walletLoads.length = 0
  clearedPartitions.length = 0
  reserveCalls.length = 0
  ledgerOwners.clear()
  saveResult = { ok: true, dir: "/proj/.alpha/runs/job_abc", files: ["artifacts/a.md"], warnings: [], failures: [] }
  downloadOutcome = { ok: false, error: "unused" }
  downloadCalls = 0
  windows = [fakeWindow("A"), fakeWindow("B")]
})

describe("#660 A1 cloud-run-saved broadcast wiring", () => {
  test("落盘成功 → 全部窗口(不只发起者)收到最小载荷,且严格在镜像之后", async () => {
    const event = { sender: windows[0]!.webContents } // 发起窗口 = A;B 也必须收到
    const result = await saveRun(event, "/proj", "job_abc")
    expect((result as { ok: boolean }).ok).toBe(true)

    const saved = sent.filter((s) => s.channel === "cloud-run-saved")
    expect(saved.map((s) => s.window).sort()).toEqual(["A", "B"])
    for (const record of saved) expect(record.payload).toEqual({ directory: "/proj", runId: "job_abc" })

    // 调用序:save → mirror → send…(镜像 settle 之前不许广播)
    expect(order[0]).toBe("save")
    expect(order[1]).toBe("mirror")
    expect(order.slice(2).sort()).toEqual(["send:A", "send:B"])
  })

  test("落盘失败 → 零广播", async () => {
    saveResult = { ok: false, reason: "network" }
    await saveRun({ sender: windows[0]!.webContents }, "/proj", "job_abc")
    expect(sent.filter((s) => s.channel === "cloud-run-saved")).toEqual([])
  })

  test("已销毁的窗口被跳过,其余照常收到", async () => {
    windows = [fakeWindow("A"), fakeWindow("gone", true), fakeWindow("C")]
    await saveRun({ sender: windows[0]!.webContents }, "/proj", "job_abc")
    const saved = sent.filter((s) => s.channel === "cloud-run-saved")
    expect(saved.map((s) => s.window).sort()).toEqual(["A", "C"])
  })
})

// `#970`:main → renderer 之间隔着**两跳有逻辑的转发**,这里钉的是靠上的那一跳
// (cloud-artifact-download 的真 handler);低一层的 downloadCloudArtifactTo 由
// src/main/codepuppy-cloud-jobs.cases.ts 钉同样两个方向。
// 判据不能在两端各自绿而中间没人跑 —— 今天这一跳是原样直传,但它正是最容易长出
// 「规整返回形状 / 只挑白名单字段」的地方(同文件上方已经在自己铸造 invalid-request /
// invalid-artifact / unsafe-path 信封)。哪天有人加个 normalizer 把结构槽挑掉,用户可观察的
// 缺陷(服务端拒绝显示成「你取消了」)就静默回来,而两端的判据全绿。
// 更下游的 preload 那一跳是无逻辑的 ipcRenderer.invoke 直传,不另设判据(见 PR 正文)。
describe("#970 cloud-artifact-download 这一跳既不吞掉、也不凭空造出结构槽", () => {
  const invoke = () =>
    artifactDownload({ sender: windows[0]!.webContents }, "/proj", "job_abc", { id: "art_1", name: "a.md" })

  test("本地取消的结构槽原样穿过 handler", async () => {
    downloadOutcome = { ok: false, error: "cancelled", cancelled: true }
    expect(await invoke()).toEqual({ ok: false, error: "cancelled", cancelled: true })
  })

  test("平台伪造的 cancelled 分类码穿过 handler 之后仍然没有结构槽", async () => {
    downloadOutcome = { ok: false, error: "cancelled" }
    const result = (await invoke()) as Record<string, unknown>
    expect(result).toEqual({ ok: false, error: "cancelled" })
    expect("cancelled" in result).toBe(false)
  })

  // #1112:handler 必须把「账本占用 + 自身 id」组合成占用谓词交给预约 ——
  // 归他人的名字算占用、归自己的与无主的名字不算(同件重下的原地覆盖因此保留)。
  // 谓词语义的机械正确性在 codepuppy-workdir/artifact-service 各自的真测试里;这里钉的是
  // 这一跳真的把两者接上了(漏传谓词 = 预约退回只读目录,C5.5 静默覆盖原样回来)。
  test("#1112 预约收到账本占用谓词:他人名字 → 占用;自己/无主 → 放行", async () => {
    ledgerOwners.set("owned-by-other.md", "art_someone_else")
    ledgerOwners.set("owned-by-self.md", "art_1")
    downloadOutcome = { ok: false, error: "network" }
    await invoke() // artifact id = art_1
    expect(reserveCalls.length).toBe(1)
    const { disambiguator, claimedByOther } = reserveCalls[0]!
    expect(disambiguator).toBe("art_1")
    expect(claimedByOther).toBeDefined()
    expect(claimedByOther!("owned-by-other.md")).toBe(true)
    expect(claimedByOther!("owned-by-self.md")).toBe(false)
    expect(claimedByOther!("unowned.md")).toBe(false)
  })
})

// ---- REQ-236 #1551:cloud-save-run 不吞失败;tracker 与面板单件下载共用一个协调者 ----

const producer = new URL("../../../codepuppy-contracts-consumer/vendor/alpha-platform/contracts/v1/fixtures/producer/", import.meta.url)
const DESCRIPTOR = (await Bun.file(new URL("artifact-list.json", producer)).json()).value.artifacts[0]
const COMPLETED = { ...(await Bun.file(new URL("cloud-job-status.json", producer)).json()).value, job_id: "job_abc" }
const runStates = () => sent.filter((s) => s.channel === "cloud-run-state").map((s) => s.payload as { delivery: { status: string } })

describe("#1551 AC2/AC5 cloud IPC wiring", () => {
  test("cloud-save-run 把 failures 原样交给调用方(不折成成功)", async () => {
    saveResult = { ...saveResult, failures: [{ scope: "download", artifactId: "art_1", code: "network" }] }
    const result = (await saveRun({ sender: windows[0]!.webContents }, "/proj", "job_abc")) as { failures: unknown[] }
    expect(result.failures).toEqual([{ scope: "download", artifactId: "art_1", code: "network" }])
  })

  test("tracker 交付在途时,面板单件下载返回 already-downloading,不发下载", async () => {
    statusImpl = () => new Promise(() => {}) // 状态回包永不到:交付一直在途
    expect(await handlers.get("cloud-run-track")!({}, "/proj-inflight", "job_abc")).toEqual({ ok: true })
    const result = await artifactDownload({ sender: windows[0]!.webContents }, "/proj-inflight", "job_abc", DESCRIPTOR)
    expect(result).toEqual({ ok: false, error: "already-downloading" })
    expect(downloadCalls).toBe(0)
  })

  test("单件下载成功登记后,宿主重新核验并向全部窗口广播 cloud-run-state saved", async () => {
    statusImpl = async () => COMPLETED
    listResult = { schema_version: 1, job_id: "job_abc", status: "completed", artifacts: [DESCRIPTOR], artifact_ids: [DESCRIPTOR.id], result: null }
    verifyResult = { ok: false, reason: "artifact not found" }
    saveResult = { ...saveResult, failures: [{ scope: "download", artifactId: DESCRIPTOR.id, code: "not-found" }] }
    await handlers.get("cloud-run-track")!({}, "/proj-manual", "job_abc")
    for (let i = 0; i < 15_000 && runStates().at(-1)?.delivery.status !== "failed"; i++) await Bun.sleep(2)
    expect(runStates().at(-1)?.delivery.status).toBe("failed")

    // 用户在面板手动补下:下载成功、登记成功、现盘复核此刻通过。
    downloadOutcome = { ok: true, path: "/tmp/unused", bytes: 12, sha256: DESCRIPTOR.sha256, verification: "verified", via: "stream" }
    registerResult = { ok: true, entry: {} }
    verifyResult = { ok: true, entry: { descriptor: DESCRIPTOR, local: { state: "verified" } } }
    sent.length = 0
    await artifactDownload({ sender: windows[0]!.webContents }, "/proj-manual", "job_abc", DESCRIPTOR)
    for (let i = 0; i < 15_000 && runStates().length < 2; i++) await Bun.sleep(2)
    const saved = sent.filter((s) => s.channel === "cloud-run-state")
    expect(saved.map((s) => s.window).sort()).toEqual(["A", "B"])
    expect(saved[0]!.payload).toMatchObject({ directory: "/proj-manual", runId: "job_abc", delivery: { status: "saved" } })
    expect(await handlers.get("cloud-run-state-get")!({}, "/proj-manual", "job_abc")).toMatchObject({ delivery: { status: "saved" } })
  })

  test("trackRun 拒绝形状不对的 origin(归属只收会话 id 等字符串)", async () => {
    statusImpl = () => new Promise(() => {})
    expect(await handlers.get("cloud-run-track")!({}, "/proj-origin", "job_abc", { sessionID: 7 })).toEqual({ ok: false })
    expect(await handlers.get("cloud-run-track")!({}, "/proj-origin", "../evil")).toEqual({ ok: false })
    expect(await handlers.get("cloud-run-track")!({}, "/proj-origin", "job_abc", { sessionID: "ses_a", partID: "prt_1" })).toEqual({ ok: true })
  })
})

// r1 审计 Major:产物面板据 cloud-run-saved 提示「有一次新的云任务结果已回到本地」;交付有失败就不得广播。
describe("#1551 r1 cloud-run-saved only for a complete delivery", () => {
  const savedTo = () => sent.filter((s) => s.channel === "cloud-run-saved")
  const settle = async (directory: string, status: string) => {
    for (let i = 0; i < 15_000; i++) {
      const last = sent.filter((s) => s.channel === "cloud-run-state" && (s.payload as { directory: string }).directory === directory).at(-1)
      if ((last?.payload as { delivery?: { status: string } } | undefined)?.delivery?.status === status) return
      await Bun.sleep(2)
    }
    throw new Error(`delivery for ${directory} never reached ${status}`)
  }

  test("cloud-save-run:落盘有 failures ⇒ 零 cloud-run-saved 广播", async () => {
    saveResult = { ...saveResult, failures: [{ scope: "download", artifactId: "art_1", code: "network" }] }
    await saveRun({ sender: windows[0]!.webContents }, "/proj", "job_abc")
    expect(savedTo()).toEqual([])
  })

  test("tracker:一轮下载失败 ⇒ 不广播;全部落盘并复核通过 ⇒ 向全部窗口广播", async () => {
    statusImpl = async () => COMPLETED
    listResult = { schema_version: 1, job_id: "job_abc", status: "completed", artifacts: [DESCRIPTOR], artifact_ids: [DESCRIPTOR.id], result: null }
    verifyResult = { ok: false, reason: "artifact not found" }
    saveResult = { ...saveResult, failures: [{ scope: "download", artifactId: DESCRIPTOR.id, code: "not-found" }] }
    await handlers.get("cloud-run-track")!({}, "/proj-r1-failed", "job_abc")
    await settle("/proj-r1-failed", "failed")
    expect(savedTo()).toEqual([])

    saveResult = { ...saveResult, failures: [] }
    verifyQueue.push({ ok: false, reason: "artifact not found" }, { ok: true, entry: { descriptor: DESCRIPTOR, local: { state: "verified" } } })
    await handlers.get("cloud-run-track")!({}, "/proj-r1-saved", "job_abc")
    await settle("/proj-r1-saved", "saved")
    expect(savedTo().map((s) => s.window).sort()).toEqual(["A", "B"])
    expect(savedTo()[0]!.payload).toEqual({ directory: "/proj-r1-saved", runId: "job_abc" })
  })
})

// #1897(AC-02 N5):产物完整核验落盘、且是某个会话发起的云任务 ⇒ 交给 sidecar 回流到那个会话;
// 有 failures、或 manifest 里没有发起会话(表单 / 面板派发)⇒ 不回流。
describe("#1897 N5 run return leaves main only for a complete, session-dispatched run", () => {
  test("origin.sessionID + zero failures ⇒ exactly one run-ready; failures or no origin ⇒ none", async () => {
    const { onCloudRunReady } = await import("./cloud-ipc")
    const runs: unknown[] = []
    const stop = onCloudRunReady((run) => void runs.push(run))
    const dir = mkdtempSync(join(tmpdir(), "cloud-run-ready-"))
    manifestPath = join(dir, "artifacts.json")
    const manifest = (origin?: object) =>
      writeFileSync(manifestPath, JSON.stringify({ schemaVersion: 1, runId: "job_abc", updatedAt: "2026-12-03T00:00:00Z", artifacts: [], ...(origin ? { origin } : {}) }))
    try {
      manifest({ sessionID: "ses_a", recordedAt: "2026-12-03T00:00:00Z" })
      await saveRun({ sender: windows[0]!.webContents }, "/proj", "job_abc")
      expect(runs).toEqual([{ directory: "/proj", sessionID: "ses_a", runId: "job_abc", dir: "/proj/.alpha/runs/job_abc", files: ["artifacts/a.md"] }])
      saveResult = { ...saveResult, failures: [{ scope: "download", artifactId: "art_1", code: "network" }] }
      await saveRun({ sender: windows[0]!.webContents }, "/proj", "job_abc")
      saveResult = { ...saveResult, failures: [] }
      manifest()
      await saveRun({ sender: windows[0]!.webContents }, "/proj", "job_abc")
      expect(runs).toHaveLength(1)
    } finally {
      stop()
      manifestPath = "/tmp/unused"
      rmSync(dir, { recursive: true, force: true })
    }
  })
})

// #1897 G3(ADR-037 生产入口闸,ADR-055):表单从 cloud-dispatch IPC 派发 ⇒ 平台受理即由 main 的 tracker 跟踪,产物由 main
// 下载、落盘、复核(渲染层不再调 cloud-save-run);平台拒绝 ⇒ 不跟踪。表单这条路不经引擎,所以它在这里而不在 engine 宿主里。
describe("#1897 G3 form dispatch: accepted at the cloud-dispatch IPC ⇒ tracked by main and saved; refused ⇒ not tracked", () => {
  const statesFor = (directory: string) =>
    sent.filter((s) => s.channel === "cloud-run-state" && (s.payload as { directory: string }).directory === directory).map((s) => (s.payload as { delivery: { status: string } }).delivery.status)
  const ENVELOPE = { autonomy: "pipeline", kind: "research", input: { question: "lighthouses" } }

  test("accepted ⇒ one tracked delivery that reaches saved through main's own save; refused ⇒ no delivery at all", async () => {
    const dispatch = handlers.get("cloud-dispatch")!
    const sentEnvelopes: unknown[] = []
    dispatchImpl = async (envelope) => {
      sentEnvelopes.push(envelope)
      return { schema_version: 1, job_id: "job_abc", status: "queued" }
    }
    statusImpl = async () => COMPLETED
    listResult = { schema_version: 1, job_id: "job_abc", status: "completed", artifacts: [DESCRIPTOR], artifact_ids: [DESCRIPTOR.id], result: null }
    verifyQueue.push({ ok: false, reason: "artifact not found" }, { ok: true, entry: { descriptor: DESCRIPTOR, local: { state: "verified" } } })
    try {
      expect(await dispatch({}, ENVELOPE, "/proj-g3")).toEqual({ schema_version: 1, job_id: "job_abc", status: "queued" })
      expect(sentEnvelopes).toEqual([ENVELOPE])
      for (let i = 0; i < 15_000 && !statesFor("/proj-g3").includes("saved"); i++) await Bun.sleep(2)
      expect(statesFor("/proj-g3").at(-1)).toBe("saved")
      expect(order).toContain("save")

      dispatchImpl = async () => ({ error: "account_allowance_exhausted" })
      expect(await dispatch({}, ENVELOPE, "/proj-g3-refused")).toEqual({ error: "account_allowance_exhausted" })
      await Bun.sleep(20)
      expect(statesFor("/proj-g3-refused")).toEqual([])
    } finally {
      dispatchImpl = async () => ({ error: "unused" })
    }
  })
})

// Integration layer: drive the real wallet window's Electron event handlers through the existing IPC harness.
describe("wallet window security", () => {
  const withWeb = async (web: string, check: () => void) => {
    const previous = process.env.CODEPUPPY_WEB_URL
    process.env.CODEPUPPY_WEB_URL = web
    try {
      await handlers.get("cloud-open-billing-page")!({}, "recharge")
      check()
    } finally {
      if (previous === undefined) delete process.env.CODEPUPPY_WEB_URL
      if (previous !== undefined) process.env.CODEPUPPY_WEB_URL = previous
    }
  }
  test("wallet has a dedicated persistent session and no privileged web features", async () => {
    await withWeb("https://codepuppy.cn", () => {
      expect(walletWindows[0]!.options.webPreferences).toEqual({
        partition: "persist:codepuppy-wallet",
        contextIsolation: true,
        nodeIntegration: false,
        sandbox: true,
        webviewTag: false,
      })
    })
  })
  test("resetWalletSession closes the open wallet window and clears the wallet partition (logout / account switch / clear data)", async () => {
    await withWeb("https://codepuppy.cn", () => {})
    const win = walletWindows[0]!
    expect(win.destroyed).toBe(false)
    resetWalletSession()
    expect(win.destroyed).toBe(true)
    expect(clearedPartitions).toEqual(["persist:codepuppy-wallet"])
    // 没有打开的窗口时同样清分区,不抛错;下一次充值开出的是新窗口,不复用已销毁的那一个
    resetWalletSession()
    expect(clearedPartitions).toEqual(["persist:codepuppy-wallet", "persist:codepuppy-wallet"])
    await withWeb("https://codepuppy.cn", () => {})
    expect(walletWindows).toHaveLength(2)
  })
  test("wallet confines navigation and popups to the configured HTTPS origin", async () => {
    await withWeb("https://codepuppy.cn", () => {
      const win = walletWindows[0]!
      for (const url of ["https://codepuppy.cn/wallet?tab=recharge", "https://codepuppy.cn/login?next=%2Fwallet"]) {
        let blocked = false
        win.navigate!({ preventDefault: () => { blocked = true } }, url)
        expect(blocked, url).toBe(false)
        expect(win.popup!({ url })).toEqual({ action: "deny" })
        expect(walletLoads.at(-1)).toBe(url)
      }
      expect(opened).toEqual([])
      for (const url of ["https://evil.example/pay", "http://codepuppy.cn/pay", "http://127.0.0.1:12345/pay", "javascript:alert(1)", "file:///tmp/wallet.html", "data:text/html,evil", "not a URL"]) {
        const loaded = walletLoads.length
        let blocked = false
        win.navigate!({ preventDefault: () => { blocked = true } }, url)
        expect(blocked, url).toBe(true)
        expect(win.popup!({ url })).toEqual({ action: "deny" })
        expect(walletLoads.length, url).toBe(loaded)
      }
      expect(opened).toEqual(["https://evil.example/pay", "https://evil.example/pay", "http://codepuppy.cn/pay", "http://codepuppy.cn/pay", "http://127.0.0.1:12345/pay", "http://127.0.0.1:12345/pay"])
    })
  })
  test("wallet applies the same origin boundary to server redirects", async () => {
    await withWeb("https://codepuppy.cn", () => {
      const win = walletWindows[0]!
      expect(win.redirect).toBeFunction()
      let blocked = false
      win.redirect!({ preventDefault: () => { blocked = true } }, "https://codepuppy.cn/login")
      expect(blocked).toBe(false)
      win.redirect!({ preventDefault: () => { blocked = true } }, "https://evil.example/pay")
      expect(blocked).toBe(true)
      expect(opened).toEqual(["https://evil.example/pay"])
    })
  })
  test("wallet allows HTTP only at the configured loopback development origin", async () => {
    for (const host of ["localhost", "127.0.0.1"]) {
      walletWindows.splice(0).forEach((win) => win.closed?.())
      await withWeb(`http://${host}:12345`, () => {
        const win = walletWindows[0]!
        const url = `http://${host}:12345/login`
        let blocked = false
        win.navigate!({ preventDefault: () => { blocked = true } }, url)
        expect(blocked).toBe(false)
        expect(win.popup!({ url })).toEqual({ action: "deny" })
        expect(walletLoads.at(-1)).toBe(url)
        win.navigate!({ preventDefault: () => { blocked = true } }, `http://${host}:12346/login`)
        expect(blocked).toBe(true)
      })
    }
  })
})

test("wallet exchanges desktop login before loading and ignores an identity changed during exchange", async () => {
  authLoggedIn = true
  await handlers.get("cloud-open-billing-page")!({}, "recharge")
  expect(order.slice(-3)).toEqual(["wallet:exchange", "wallet:cookie", "wallet:load"])
  expect(walletCookies[0]).toMatchObject({ name: "alpha_session", value: "desktop-session", httpOnly: true, sameSite: "lax", path: "/", secure: true, expirationDate: 1798761600 })
  desktopExchange = async () => desktopRefreshes === 0 ? new Response("", { status: 401 }) : new Response('{"ok":true}', { headers: { "set-cookie": "alpha_session=rotated" } })
  await handlers.get("cloud-open-billing-page")!({}, "account")
  expect(desktopRefreshes).toBe(1)
  expect(walletCookies.at(-1)?.value).toBe("rotated")
  walletCookies.length = 0
  desktopExchange = async () => {
    authEpoch++
    return new Response('{"ok":true}', { headers: { "set-cookie": "alpha_session=late" } })
  }
  await handlers.get("cloud-open-billing-page")!({}, "account")
  expect(walletCookies).toEqual([])
  desktopExchange = async () => new Response("", { status: 401 })
  await handlers.get("cloud-open-billing-page")!({}, "recharge")
  expect(walletLoads.at(-1)).toContain("wallet?tab=recharge")
  expect(desktopRefreshes).toBe(2)
  walletWindows.at(-1)!.closed?.()
  expect(sent.filter(item => item.channel === "account-refresh")).toHaveLength(2)
})


// Integration: the awaiting payload is the production N5 fixture asserted above.
test("cloud completion ignores deleted and foreign session lookup failures", async () => {
  const { resumeCloudRunDelivery, waitForSessionCloudRuns } = await import("./cloud-ipc")
  const awaiting = ["ses_deleted", "ses_foreign_child"].map(sessionID => ({ directory: "/proj", sessionID, runId: "job_abc", dir: "/proj/.alpha/runs/job_abc", files: ["artifacts/a.md"] }))
  const stores = { pending: { read: () => [], write: () => {} }, awaiting: { read: () => awaiting, write: () => {} } }
  resumeCloudRunDelivery(stores)
  const queried: string[] = []
  const client = { session: { get: async ({ sessionID }: { sessionID: string }) => {
    queried.push(sessionID)
    if (sessionID === "ses_foreign_child") return { parentID: "ses_wsl_parent" }
    throw Error("session unavailable")
  } } } as unknown as Parameters<typeof waitForSessionCloudRuns>[0]
  try {
    expect(await waitForSessionCloudRuns(client, "ses_scheduled")).toBe(false)
    expect(queried.toSorted()).toEqual(["ses_deleted", "ses_foreign_child", "ses_wsl_parent"])
  } finally {
    resumeCloudRunDelivery({ ...stores, awaiting: { read: () => [], write: () => {} } })
  }
})
