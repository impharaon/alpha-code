import { scheduler } from "node:timers/promises"
import type { EnginePurpose } from "../../../ext/host/shared/host-code"
import { createMainVideoService } from "./codepuppy-video-cloud"
import { dispatchVideoUpload } from "./codepuppy-video-transport"
import { videoCacheRoot } from "./codepuppy-video-environment"
import { getVideoModels, getVideoCloudJobStatus } from "./codepuppy-cloud-jobs"
import type { VideoCall, VideoBridgeRequest, VideoBridgeReply } from "../../../ext/host/shared/video-understanding"
import type { UploadPreview } from "../preload/types"
// alpha cloud jobs IPC (main process). Mirrors account-ipc.ts: thin handlers dispatching/polling cloud
// jobs on the alpha-platform (B) `cloud` worker using the main-held JWT (codepuppy-cloud-jobs.ts). The
// renderer receives only the resolved result, never the token.
//
// 阶段二:+ artifact 列表/下载(codepuppy-cloud-jobs)+ SSE 进度订阅(codepuppy-cloud-events)。SSE 事件经
// event.sender.send("cloud-job-event", …) 推给对应 renderer;订阅按 (webContents, jobId) 记账,窗口销毁自动清。

import { finalizeArtifactWithQuota, registerDownloadedArtifact, registeredArtifactNameOwner } from "./artifact-service"
import { validateArtifactDescriptor } from "../shared/cloud-artifact-descriptor"
import { BrowserWindow, dialog, ipcMain, type IpcMainInvokeEvent, type OpenDialogOptions } from "electron"
import { execFile } from "node:child_process"
import { underGenerationFence } from "./shell-env"
import * as fs from "node:fs"
import * as path from "node:path"
import { dispatchCloudJob, dispatchExplicitCloudUpload, getCloudJobStatus, cancelCloudJob, listCloudArtifacts, downloadCloudArtifactTo, getCloudAccountStatus } from "./codepuppy-cloud-jobs"
import { isTerminalCloudEvent, subscribeCloudJobEvents } from "./codepuppy-cloud-events"
import { createCloudRunTracker, deliveryRetryDelayMs, type CloudRunOrigin, type CloudRunTrackerDeps } from "./cloud-run-tracker"
// #420(REQ-115):云任务 completed / failed 终态 → 系统通知的唯一咽喉(去重、取消不通知都在里面)。
import { noticeFromCloudEvent, noticeFromCloudStatus, notifyCloudJobFinished } from "./cloud-job-notify"
import {
  ensureCodePuppyScaffold,
  isSafeRunId,
  reserveArtifactSavedName,
  safeResolveInCodePuppy,
  sanitizeArtifactName,
  saveCloudRun,
  type CloudRunManifest,
  type SaveRunDeps,
} from "./codepuppy-workdir"
import { mirrorRunArtifacts } from "./codepuppy-user-workspace"
import { getLogger } from "./logging"
import type { CloudJobEnvelope, CloudUploadIntent } from "../preload/types"
import { getAccessTokenIdentity, getAuthIdentityEpoch, getAuthIdentityTag } from "./codepuppy-auth"
import { requestUploadConsent } from "./codepuppy-web-upload-consent"
import { mainCloudHttp } from "./main-cloud-http"
import { assertSafeUploadResult, createMainUploadService } from "./codepuppy-upload"
import { isExplicitUploadKind } from "./codepuppy-upload-manifest"
import { resolveEndpoints } from "./codepuppy-endpoints"
import { CODEPUPPY_PATHS } from "../../../ext/host/shared/codepuppy-config"
import { openWalletWindow } from "./wallet-window"
import { createCloudNativeTools, viaMainCloudHttp } from "./cloud-native-tools"
import { cloudAccessState } from "./codepuppy-auth"
import { activityHub, cloudRunActivity, cloudRunCancellable } from "./activity-ipc"
import type { CloudRunReady } from "../../../ext/host/shared/cloud-native-bridge"

// REQ-020 T4(ADR-021 §1 diff-only):hub 的 code-review dispatch 入口只送 diff,不送全库。
// 工作树有变更 → `git diff HEAD`(含 staged);干净 → 回退最近一次 commit 的 diff(e2e 常在干净树上跑)。
// 只读操作(git diff 无副作用);超 8MB 直接砍 buffer 报错 —— 上限最终由 dispatch 的 256KiB 信封帽把关。
function gitDiff(directory: string): Promise<{ ok: true; diff: string; source: "worktree" | "last-commit" } | { ok: false; reason: string }> {
  // git and the repository's own hooks/config (e.g. core.fsmonitor) run under the generation fence, not as main.
  const run = (args: string[]) =>
    new Promise<{ ok: boolean; out: string }>((resolve) => {
      const command = underGenerationFence("git", args)
      if (!command) return resolve({ ok: false, out: "" })
      execFile(command.file, command.args, { cwd: directory, maxBuffer: 8 * 1024 * 1024, ...(command.env ? { env: command.env } : {}) }, (err, stdout) =>
        resolve({ ok: !err, out: stdout ?? "" }),
      )
    })
  return (async () => {
    try {
      if (!fs.statSync(directory).isDirectory()) return { ok: false as const, reason: "not a directory" }
    } catch {
      return { ok: false as const, reason: "not a directory" }
    }
    const worktree = await run(["diff", "HEAD"])
    if (!worktree.ok) return { ok: false as const, reason: "git diff failed(不是 git 仓库?)" }
    if (worktree.out.trim()) return { ok: true as const, diff: worktree.out, source: "worktree" as const }
    const last = await run(["diff", "HEAD~1..HEAD"])
    if (last.ok && last.out.trim()) return { ok: true as const, diff: last.out, source: "last-commit" as const }
    return { ok: false as const, reason: "no-diff" }
  })()
}

// 活跃订阅:key = `${webContentsId}:${jobId}` → unsubscribe。
const subs = new Map<string, () => void>()
// 进行中的 artifact 下载:key = `${webContentsId}:${artifactId}` → abort(取消 IPC + 窗口销毁自动清)。
const downloads = new Map<string, AbortController>()

// 下载 / 登记 / 名字归属:cloud-save-run 与 tracker 同一套装配(REQ-092 流式落盘 + REQ-093 登记 + #1112 账本让路)。
function runSaveDeps(
  directory: string,
  runId: string,
  signal?: AbortSignal,
): Pick<SaveRunDeps, "download" | "register" | "artifactNameOwner"> {
  return {
    download: (artifact, targetPath, jobId) =>
      downloadCloudArtifactTo(
        { artifact, targetPath, jobId, signal },
        (input) => finalizeArtifactWithQuota(directory, runId, input),
      ),
    register: (input) => registerDownloadedArtifact(directory, runId, input),
    artifactNameOwner: (name) => registeredArtifactNameOwner(directory, runId, name),
  }
}

function broadcast(channel: string, payload: unknown) {
  for (const win of BrowserWindow.getAllWindows()) {
    if (!win.webContents.isDestroyed()) win.webContents.send(channel, payload)
  }
}

/**
 * #1897:带会话来源的云任务产物核验落盘后,交给已连接的 sidecar 回流到发起会话(index.ts 订阅)。
 * 交出之前 tracker 已把它记进待会话受理清单;会话答复(cloudRunAdmissionSettled)才去掉,退出重开后再交一次。
 */
const cloudRunReadyListeners = new Set<(run: CloudRunReady["run"]) => void>()
export function onCloudRunReady(listener: (run: CloudRunReady["run"]) => void): () => void {
  cloudRunReadyListeners.add(listener)
  return () => cloudRunReadyListeners.delete(listener)
}

function afterRunSaved(directory: string, runId: string, saved: CloudRunManifest) {
  if (!saved.ok) return
  // REQ-071/ADR-025:目标项目 = ~/Alpha 时,交付物镜像到可见区 Outputs(best-effort,真源不变)。
  const mirrored = mirrorRunArtifacts(directory, runId, saved)
  if (!mirrored.ok && mirrored.reason !== "not the user workspace" && mirrored.reason !== "no files")
    getLogger().warn(`cloud: outputs mirror failed for ${runId}: ${mirrored.reason}`)
  // #660 裁决 A1:落盘 settle(镜像也跑完)之后,向「全部存活窗口」广播一条最小提示事件。
  // 刻意不同于 cloud-artifact-progress 的单窗口 wc.send:发起派发的那个窗口不一定是
  // 关心这次结果的产物面板所在的窗口 —— 单窗口发送会漏掉跨窗口那一半。
  // 载荷只有 directory + runId:这是「去重读」的提示,不是数据源(面板收到后仍走
  // projectUsage / list 重新取真相),多带任何字段都会变成第二份会漂移的真相。
  // #1551:面板据它提示「有一次新的云任务结果已回到本地」—— 列表 / 下载 / 登记有任何失败都不是这句话。
  if (saved.failures.length > 0) return
  broadcast("cloud-run-saved", { directory, runId })
}

/** 等该会话及其子会话派发的云任务交付、回流受理完成。 */
export async function waitForSessionCloudRuns(client: import("./engine-client").EngineClient, sessionID: string, signal?: AbortSignal) {
  let waited = false
  const parents = new Map<string, string | undefined>()
  async function belongs(candidate: string) {
    const seen = new Set<string>()
    while (!seen.has(candidate)) {
      if (candidate === sessionID) return true
      seen.add(candidate)
      if (!parents.has(candidate)) parents.set(candidate, (await client.session.get({ sessionID: candidate }, { signal }).catch(() => undefined))?.parentID)
      const parent = parents.get(candidate)
      if (!parent) return false
      candidate = parent
    }
    return false
  }
  while (true) {
    signal?.throwIfAborted()
    const pending = await Promise.all(tracker.pendingSessions().map(belongs))
    if (!pending.some(Boolean)) return waited
    waited = true
    await scheduler.wait(250, { signal })
  }
}

let pendingStore: CloudRunTrackerDeps["pending"] | undefined
let awaitingStore: CloudRunTrackerDeps["awaiting"] | undefined

// REQ-236 #1551:宿主自己跟住云任务直到产物落盘并核验(cloud-run-tracker.ts)。
// 身份代 = 登入/登出推进的 epoch + 稳定账户标签;不比较含原始 accessToken 的 getAccessTokenIdentity 返回值。
const tracker = createCloudRunTracker({
  identity: () => `${getAuthIdentityEpoch()}:${getAuthIdentityTag() ?? ""}`,
  account: () => getAuthIdentityTag() ?? "",
  // 跨退出重开存活的待取清单(I9);存储由 index.ts 在启动时交进来(resumeCloudRunDelivery),本模块不碰 electron-store。
  pending: {
    read: () => pendingStore?.read(),
    write: (runs) => pendingStore?.write(runs),
  },
  // #1897:已落盘、还没被发起会话受理的回流;同一个状态文件里的另一个键,也由 index.ts 在启动时交进来。
  awaiting: {
    read: () => awaitingStore?.read(),
    write: (runs) => awaitingStore?.write(runs),
  },
  ready: (run) => {
    for (const listener of cloudRunReadyListeners) listener(run)
  },
  // #420:助手经原生 `cloud_dispatch` 派发的任务没有界面订阅,tracker 的状态查询与 SSE 是 main 侧看得见它终态的地方,通知从这里发
  // (与界面派发两路都到时由 notify 的 jobId+终态去重只弹一次)。
  status: async (id) => {
    const status = await getCloudJobStatus(id)
    notifyCloudJobFinished(noticeFromCloudStatus(status))
    return status
  },
  artifacts: listCloudArtifacts,
  subscribe: (id, sink) =>
    subscribeCloudJobEvents(id, (ev) => {
      notifyCloudJobFinished(noticeFromCloudEvent(id, ev))
      sink(ev)
    }),
  saveDeps: runSaveDeps,
  afterSave: afterRunSaved,
  broadcast: (state, note) => {
    broadcast("cloud-run-state", state)
    // 活动胶囊(spec BR-06):取消转发给既有的云任务取消口;服务端已不可取消的状态不给取消。
    activityHub.upsert(
      cloudRunActivity(state, note),
      cloudRunCancellable(state)
        ? async () => {
            const result = await cancelCloudJob(state.runId)
            // 取消没成功:原因码只进日志,活动面板说「没能取消，请稍后再试」。
            if ("error" in result) getLogger().warn(`cloud cancel of ${state.runId} failed: ${result.error}`)
            return "error" in result ? { ok: false, code: "failed" } : { ok: true }
          }
        : undefined,
    )
  },
  wait: (attempt) => new Promise((resolve) => setTimeout(resolve, deliveryRetryDelayMs(attempt))),
  log: (message) => getLogger().warn(message),
})

/**
 * #1897(ADR-055):原生云工具在 main 的执行面。受理的云任务与表单同一个 tracker,带发起会话;生图产物走同一个
 * 流式下载与 SHA-256 校验。
 */
export const cloudNativeTools = createCloudNativeTools({
  access: () => cloudAccessState(),
  endpoints: () => resolveEndpoints(),
  request: viaMainCloudHttp(mainCloudHttp),
  download: (input, finalize) => downloadCloudArtifactTo(input, finalize),
  track: (input) => tracker.track(input),
  runArtifactPath: (directory, runId, name) => safeResolveInCodePuppy(directory, "runs", runId, "artifacts", name),
  log: (line) => getLogger().warn(line),
})

/** #1897:原生云工具的就绪态 + 位置(工具卡的「在哪执行」;云地址解析不出就不给 host)。 */
export function cloudNativeAccess(): { state: ReturnType<typeof cloudAccessState>; host?: string } {
  const state = cloudAccessState()
  try {
    const cloud = resolveEndpoints().cloud
    return cloud ? { state, host: new URL(cloud).hostname } : { state }
  } catch {
    return { state }
  }
}

/** main/index.ts 既有 onChanged 回调里调用:身份代变化 ⇒ 作废在途交付;然后接着取当前账户还没取回的结果
 *  (冷启动令牌换好、换回原账户都走这里)。在途的交付不受打扰。 */
export function onCloudAuthChanged() {
  tracker.onAuthChanged()
  tracker.resume()
}

/**
 * main/index.ts 启动时调用一次(在订阅 onCloudRunReady 之后):交进两份清单的存储。上次退出时还没取回的云任务结果
 * (任何任务种类)按同一退避接着取;已落盘、还没被会话受理的回流再交给 sidecar 一次。
 */
export function resumeCloudRunDelivery(stores: { pending: CloudRunTrackerDeps["pending"]; awaiting: CloudRunTrackerDeps["awaiting"] }) {
  pendingStore = stores.pending
  awaitingStore = stores.awaiting
  tracker.resume()
  tracker.replayAwaitingAdmission()
}

/** #1897:某个引擎答复了一次回流(admitted / missing),它不必再推了;elsewhere 不调。 */
export function cloudRunAdmissionSettled(directory: string, runId: string) {
  tracker.admissionSettled(directory, runId)
}

function isRunOrigin(value: unknown): value is CloudRunOrigin {
  if (!value || typeof value !== "object") return false
  const origin = value as Record<string, unknown>
  return (
    typeof origin.sessionID === "string" &&
    origin.sessionID.length > 0 &&
    (origin.messageID === undefined || typeof origin.messageID === "string") &&
    (origin.partID === undefined || typeof origin.partID === "string")
  )
}

const runRequest = (directory: unknown, runId: unknown) =>
  typeof directory === "string" && directory.length > 0 && typeof runId === "string" && isSafeRunId(runId)
    ? { directory, runId }
    : null

/** #1897:定制中心受理的任务交给 tracker(无会话来源,不回流到对话);目录或 run id 不合法 ⇒ 不跟踪。 */
function trackAccepted(directory: unknown, runId: unknown) {
  const run = runRequest(directory, runId)
  if (run) tracker.track(run)
}
function trackSent<T extends { status: string; job?: { job_id: string }; directory?: string }>(result: T): T {
  if (result.status === "sent") trackAccepted(result.directory, result.job?.job_id)
  return result
}

const uploadService = createMainUploadService({
  identity: () => getAccessTokenIdentity("cloud.dispatch"),
  // #1895:上传同意的签发请求经 MainCloudHttpClient,令牌钉死在 prepare 时那一张(同意绑定在它上面)。
  issue: (input) =>
    requestUploadConsent(input, {
      fetcher: ((url: string | URL | Request, init?: RequestInit) =>
        mainCloudHttp().send(
          { tokenDomain: "platform_access", purpose: "cloud.dispatch", token: input.accessToken },
          url,
          { ...init, signal: init?.signal ?? undefined },
        )) as typeof fetch,
    }),
  dispatch: dispatchExplicitCloudUpload,
  log: (message) => getLogger().warn(message),
})
// Display routing is bound by the existing renderer session identity, never by connector arguments.
const videoSenders = new Map<string, number>()
const videoRouteListeners = new Set<() => void>()
const videoRouteKey = (call: Pick<VideoCall, "sessionID" | "directory">) =>
  JSON.stringify([call.sessionID, call.directory])
const createVideoCloudService = (purpose: EnginePurpose) => createMainVideoService({
  root: () => videoCacheRoot(purpose),
  identity: () => getAccessTokenIdentity("cloud.dispatch"),
  models: getVideoModels,
  upload: uploadService,
  endpoint: () => `${resolveEndpoints().cloud}/v1/cloud/jobs`,
  dispatch: dispatchVideoUpload,
  status: getVideoCloudJobStatus,
  cancel: cancelCloudJob,
  sender: (call, signal) =>
    new Promise<number>((resolve, reject) => {
      const check = () => {
        const id = videoSenders.get(videoRouteKey(call))
        if (id !== undefined) {
          cleanup()
          resolve(id)
        }
      }
      const abort = () => {
        cleanup()
        reject(signal.reason)
      }
      const cleanup = () => {
        videoRouteListeners.delete(check)
        signal.removeEventListener("abort", abort)
      }
      videoRouteListeners.add(check)
      signal.addEventListener("abort", abort, { once: true })
      if (signal.aborted) abort()
      else check()
    }),
  artifact: async (jobId, artifactId, call, signal) => {
    const list = await listCloudArtifacts(jobId)
    if ("error" in list) throw new Error(list.error)
    const artifact = list.artifacts.find((item) => item.id === artifactId)
    if (!artifact) throw new Error("not-registered")
    const saved = await saveCloudRun(call.directory, jobId, {
      ...runSaveDeps(call.directory, jobId, signal),
      status: getCloudJobStatus,
      artifacts: async () => ({ ...list, artifacts: [artifact] }),
    })
    if (!saved.ok || saved.failures.length) throw new Error("artifact-read-failed")
    const file = saved.files.find((file) => file.startsWith(`artifacts${path.sep}`) || file.startsWith("artifacts/"))
    if (!file) throw new Error("artifact-read-failed")
    return JSON.parse(await fs.promises.readFile(path.join(saved.dir, file), "utf8"))
  },
})
export const videoCloudService = createVideoCloudService("interactive")
const automationVideoCloudService = createVideoCloudService("automation")
export const disconnectVideoCloud = (purpose: EnginePurpose) => (purpose === "automation" ? automationVideoCloudService : videoCloudService).disconnect()
export async function handleVideoCloudRequest(request: VideoBridgeRequest, referencePath?:string, purpose: EnginePurpose = "interactive"): Promise<VideoBridgeReply> {
  const service = purpose === "automation" ? automationVideoCloudService : videoCloudService
  try {
    if(request.action === "start" && !referencePath)throw new Error("video_request_invalid")
    const result =
      request.action === "start"
        ? await service.start(request.call, request.request, referencePath!)
        : request.action === "prepare"
          ? await service.prepare(request.requestId, request.call, request.request)
          : request.action === "cancel"
            ? await service.cancel(request.requestId, request.call)
            : await service.query(request.requestId, request.call)
    return { type: "codepuppy.video.understand.reply", id: request.id, ok: true, ...result }
  } catch (error) {
    return {
      type: "codepuppy.video.understand.reply",
      id: request.id,
      ok: false,
      error: error instanceof Error && /^[a-z][a-z0-9_-]+$/.test(error.message) ? error.message : "cloud_failed",
    }
  }
}

const uploadCleanupSenders = new Set<number>()

async function pickExplicitUpload(event: IpcMainInvokeEvent) {
  const parent = BrowserWindow.fromWebContents(event.sender) ?? undefined
  const projectOptions: OpenDialogOptions = { title: "选择项目目录", properties: ["openDirectory"] }
  const project = parent
    ? await dialog.showOpenDialog(parent, projectOptions)
    : await dialog.showOpenDialog(projectOptions)
  if (project.canceled || project.filePaths.length !== 1) return null
  const fileOptions: OpenDialogOptions = {
    title: "选择本次上传的文件",
    defaultPath: project.filePaths[0],
    properties: ["openFile", "multiSelections"],
  }
  const files = parent ? await dialog.showOpenDialog(parent, fileOptions) : await dialog.showOpenDialog(fileOptions)
  if (files.canceled || !files.filePaths.length) return null
  return { projectDirectory: project.filePaths[0], files: files.filePaths }
}

export function registerCloudIpcHandlers() {
  ipcMain.handle(
    "cloud-video-upload-state",
    (event: IpcMainInvokeEvent, identity: unknown): Array<{ requestId: string; preview: UploadPreview }> => {
      if (
        identity &&
        typeof identity === "object" &&
        "sessionID" in identity &&
        "directory" in identity &&
        typeof identity.sessionID === "string" &&
        typeof identity.directory === "string"
      ) {
        videoSenders.set(videoRouteKey({ sessionID: identity.sessionID, directory: identity.directory }), event.sender.id)
        for (const listener of videoRouteListeners) listener()
      }
      if (!uploadCleanupSenders.has(event.sender.id)) {
        const senderId = event.sender.id
        uploadCleanupSenders.add(senderId)
        event.sender.once("destroyed", () => {
          uploadCleanupSenders.delete(senderId)
          uploadService.clear(senderId)
          for (const [key, id] of videoSenders) if (id === senderId) videoSenders.delete(key)
        })
      }
      return uploadService.videoPreviews(event.sender.id)
    },
  )

  // 充值 / 会员页 / 余额扣费开关都进同一个应用内钱包窗口（门户页面，不是系统浏览器）。
  // 溢出开关在门户账户页，不在钱包充值 tab 上。
  ipcMain.handle("cloud-open-billing-page", (_event, page: unknown) => {
    if (page !== "recharge" && page !== "overflow" && page !== "subscription" && page !== "account") return
    const web = resolveEndpoints().web
    // 「管理账户」(#2000)与余额溢出处理是同一张网页账户页。
    const url =
      page === "overflow" || page === "account"
        ? new URL("/account", web).href
        : new URL(`${CODEPUPPY_PATHS.wallet}?tab=${page === "subscription" ? "subscription" : "recharge"}`, web).href
    return openWalletWindow(url)
  })
  // The existing input.diff/code-review route is grandfathered and does not mint an upload manifest.
  // #1897:定制中心派发带上结果目录,受理即由主进程跟踪到产物落盘(与原生 `cloud_dispatch` 同一个 tracker),
  // 窗口关掉也照样回到本地;界面只读 `cloud-run-state`,不再自己 saveRun。
  ipcMain.handle("cloud-dispatch", async (_event: IpcMainInvokeEvent, envelope: CloudJobEnvelope, directory?: unknown) => {
    const result = await dispatchCloudJob(envelope)
    if (!("error" in result)) trackAccepted(directory, result.job_id)
    return result
  })
  ipcMain.handle("cloud-upload", async (event: IpcMainInvokeEvent, intent: CloudUploadIntent) => {
    // #1895:不认识的管线 kind 不弹文件选择框,直接具名拒绝(prepare 里还会再判一次)。
    if (!isExplicitUploadKind(intent?.kind))
      return assertSafeUploadResult({ status: "failed" as const, error: "upload-kind-unsupported" })
    const selection = await pickExplicitUpload(event)
    if (!selection) return assertSafeUploadResult({ status: "cancelled" as const })
    if (!uploadCleanupSenders.has(event.sender.id)) {
      const senderId = event.sender.id
      uploadCleanupSenders.add(senderId)
      event.sender.once("destroyed", () => {
        uploadCleanupSenders.delete(senderId)
        uploadService.clear(senderId)
        for (const [key, id] of videoSenders) if (id === senderId) videoSenders.delete(key)
      })
    }
    return trackSent(assertSafeUploadResult(await uploadService.prepare(event.sender.id, intent, selection)))
  })
  ipcMain.handle("cloud-upload-confirm", async (event: IpcMainInvokeEvent, requestId: string) =>
    trackSent(assertSafeUploadResult(await uploadService.confirm(event.sender.id, requestId))),
  )
  ipcMain.handle("cloud-upload-cancel", (event: IpcMainInvokeEvent, requestId: string) =>
    assertSafeUploadResult(uploadService.cancel(event.sender.id, requestId)),
  )
  ipcMain.handle("cloud-status", (_e: IpcMainInvokeEvent, jobId: string) => getCloudJobStatus(jobId))
  ipcMain.handle("cloud-cancel", (_e: IpcMainInvokeEvent, jobId: string) => cancelCloudJob(jobId))
  ipcMain.handle("cloud-artifacts", (_e: IpcMainInvokeEvent, jobId: string) => listCloudArtifacts(jobId))
  // #1686:表单提交前的只读预检;task 只收字符串,其余归 renderer 的「查不到」。
  ipcMain.handle("cloud-account-status", (_e: IpcMainInvokeEvent, task: unknown) =>
    typeof task === "string" && task ? getCloudAccountStatus(task) : { error: "invalid-task" },
  )

  // REQ-092:descriptor-only IPC —— renderer 只送 descriptor(或旧部署 meta),main 流式写入
  // <directory>/.codepuppy/runs/<runId>/artifacts/(ADR-019 守卫复用:isSafeRunId + sanitizeArtifactName +
  // safeResolveInCodePuppy)。进度经 "cloud-artifact-progress" 推回发起窗口;字节永不过 IPC。
  ipcMain.handle("cloud-artifact-download", async (e: IpcMainInvokeEvent, directory: string, runId: string, artifact: unknown) => {
    if (typeof directory !== "string" || !directory || typeof runId !== "string" || !isSafeRunId(runId))
      return { ok: false, error: "invalid-request" }
    const a = artifact && typeof artifact === "object" ? (artifact as { id?: unknown; name?: unknown }) : null
    const artifactId = a && typeof a.id === "string" && a.id ? a.id : null
    if (!artifactId) return { ok: false, error: "invalid-artifact" }
    // #1551 AC5:同一 run 只有一个协调者 —— 宿主交付在途时,面板手动下载让路。
    if (tracker.isDelivering(directory, runId)) return { ok: false, error: "already-downloading" }
    if (!ensureCodePuppyScaffold(directory)) return { ok: false, error: "invalid-directory" }
    const desiredName = sanitizeArtifactName(typeof a?.name === "string" ? a.name : undefined, `artifact-${artifactId}`)
    const artifactsDir = safeResolveInCodePuppy(directory, "runs", runId, "artifacts")
    if (!artifactsDir) return { ok: false, error: "unsafe-path" }
    // #901: 折叠比较(NFC + toLowerCase)预约名字,挡住与既有产物只差大小写的静默覆盖——
    // 每次读盘决定,跨"分开下载"的多次 IPC 调用成立,不是单次内存 set。
    // #1112: 目录之外再问账本 —— 精确同名但归属另一个 artifactId 时让路(id 前缀消歧),
    // 同 id 重下照旧覆盖。缺这一问的实测形态:字节先被覆盖、register 事后拒绝,
    // manifest 仍为旧件断言已不成立的尺寸/摘要,而 renderer 两次都收到成功(#402 格 5 C5.5)。
    const name = reserveArtifactSavedName(artifactsDir, desiredName, artifactId, undefined, (candidate) => {
      const owner = registeredArtifactNameOwner(directory, runId, candidate)
      return owner !== undefined && owner !== artifactId
    })
    const target = safeResolveInCodePuppy(directory, "runs", runId, "artifacts", name)
    if (!target) return { ok: false, error: "unsafe-path" }
    const wc = e.sender
    const key = `${wc.id}:${artifactId}`
    if (downloads.has(key)) return { ok: false, error: "already-downloading" }
    const ctrl = new AbortController()
    downloads.set(key, ctrl)
    const onDestroyed = () => ctrl.abort()
    wc.once("destroyed", onDestroyed)
    // 活动胶囊(spec BR-06):在途下载可从胶囊取消,取消口就是本次下载自己的 AbortController。
    const activityId = `artifact-download:${directory}:${runId}:${artifactId}`
    const activity = (status: "running" | "success" | "error" | "cancelled", progress?: { done: number; total?: number }, error?: string) =>
      activityHub.upsert(
        { id: activityId, kind: "artifact-download", title: desiredName, status, origin: { directory }, ...(progress ? { progress: { ...progress, unit: "bytes" as const } } : {}), ...(error ? { error } : {}) },
        () => {
          ctrl.abort()
          return { ok: true }
        },
      )
    activity("running")
    try {
      fs.mkdirSync(path.dirname(target), { recursive: true })
      const outcome = await downloadCloudArtifactTo(
        {
          artifact,
          targetPath: target,
          jobId: runId,
          signal: ctrl.signal,
          onProgress: (p) => {
            if (!wc.isDestroyed()) wc.send("cloud-artifact-progress", { runId, artifactId, ...p })
            activity("running", { done: p.bytes, ...(p.total !== undefined ? { total: p.total } : {}) })
          },
        },
        (input) => finalizeArtifactWithQuota(directory, runId, input),
      )
      // REQ-093/#186:单件下载与 saveRun 同纪律 —— 完整 descriptor 才入 manifest(legacy meta 不合成
      // 假 descriptor,盘上文件由 legacyFiles 只读发现兜底);登记失败只留痕,不推翻已落盘的下载结果。
      if (outcome.ok) {
        const check = validateArtifactDescriptor(artifact)
        if (check.ok) {
          const reg = registerDownloadedArtifact(directory, runId, {
            descriptor: check.value,
            savedPath: `artifacts/${name}`,
            verifiedSha256: outcome.sha256,
          })
          if (!reg.ok) getLogger().warn(`cloud: artifact ${artifactId} downloaded but manifest register failed: ${reg.reason}`)
          // #1551 AC5:手动补下成功后,宿主对这个 run 重新核验并广播新的交付状态。
          if (reg.ok) void tracker.reverify(directory, runId)
        }
      }
      activity(outcome.ok ? "success" : ctrl.signal.aborted ? "cancelled" : "error", undefined, outcome.ok ? undefined : outcome.error)
      return outcome
    } catch (error) {
      // downloadCloudArtifactTo 自身不抛;这里兜底 mkdir 等本地失败(错误文案不含 token)。
      activity("error", undefined, "disk")
      return { ok: false, error: "disk", detail: error instanceof Error ? error.message : "local failure" }
    } finally {
      downloads.delete(key)
      wc.removeListener("destroyed", onDestroyed)
    }
  })
  ipcMain.handle("cloud-artifact-download-cancel", (e: IpcMainInvokeEvent, artifactId: string) => {
    const ctrl = typeof artifactId === "string" ? downloads.get(`${e.sender.id}:${artifactId}`) : undefined
    if (ctrl) ctrl.abort()
    return { ok: !!ctrl }
  })

  ipcMain.handle("cloud-git-diff", (_e: IpcMainInvokeEvent, directory: string) =>
    typeof directory === "string" && directory ? gitDiff(directory) : { ok: false, reason: "invalid directory" })

  // B3/ADR-019:把一个终态 run 回流写进 <directory>/.codepuppy/runs/<runId>/(status/contract/artifacts)。
  // renderer 提供 directory(main 不知道当前项目目录);字节在 main 侧取,bearer 不进 renderer。
  // 界面派发(定制中心表单)仍走这里;返回值原样带 `failures`,由调用方判定是否交付完整(#1551 AC2)。
  ipcMain.handle("cloud-save-run", async (_e: IpcMainInvokeEvent, directory: string, runId: string, contract?: CloudJobEnvelope) => {
    const saved = await saveCloudRun(
      directory,
      runId,
      {
        ...runSaveDeps(directory, runId),
        // #420:界面派发的任务 SSE 与这次状态查询两路都到,由 notify 的 jobId+终态去重只弹一次。
        status: async (id) => {
          const status = await getCloudJobStatus(id)
          notifyCloudJobFinished(noticeFromCloudStatus(status))
          return status
        },
        artifacts: listCloudArtifacts,
      },
      contract,
    )
    afterRunSaved(directory, runId, saved)
    // #1897:会话发起的 run 从这条路落盘时,同样记进待会话受理清单再交给 sidecar。
    tracker.awaitAdmission(directory, runId, saved)
    return saved
  })

  // REQ-236 #1551 冻结面:trackRun / retry / 状态快照;状态变化经 `cloud-run-state` 广播到全部窗口。
  ipcMain.handle("cloud-run-track", (_e: IpcMainInvokeEvent, directory: unknown, runId: unknown, origin?: unknown) => {
    const run = runRequest(directory, runId)
    if (!run || (origin !== undefined && !isRunOrigin(origin))) return { ok: false }
    tracker.track(isRunOrigin(origin) ? { ...run, origin } : run)
    return { ok: true }
  })
  ipcMain.handle("cloud-run-retry", (_e: IpcMainInvokeEvent, directory: unknown, runId: unknown) => {
    const run = runRequest(directory, runId)
    if (!run) return { ok: false }
    tracker.retry(run.directory, run.runId)
    return { ok: true }
  })
  ipcMain.handle("cloud-run-state-get", (_e: IpcMainInvokeEvent, directory: unknown, runId: unknown) => {
    const run = runRequest(directory, runId)
    return run ? tracker.get(run.directory, run.runId) : null
  })

  // 订阅 job 进度(SSE)→ 推 "cloud-job-event" 给发起的 renderer。幂等(同 wc+job 只订一次)。
  ipcMain.handle("cloud-subscribe", (e: IpcMainInvokeEvent, jobId: string) => {
    const wc = e.sender
    const key = `${wc.id}:${jobId}`
    if (subs.has(key)) return { ok: true }
    const unsub = subscribeCloudJobEvents(jobId, (ev) => {
      if (!wc.isDestroyed()) wc.send("cloud-job-event", { jobId, ...ev })
      // #420:终态帧 → 系统通知(取消 / 非终态在 notice 层滤掉;重连重放与多窗口订阅经去重只弹一次)。
      notifyCloudJobFinished(noticeFromCloudEvent(jobId, ev))
      // REQ-003(C23/NEW-2 修):终态后流已自停,但账簿条目原本一直留着 → 每个跑完的 job 泄一条。
      // 终态即清账;renderer 重订已结束的 job 也不空转(新流重放到终态即自停自清)。
      if (isTerminalCloudEvent(ev)) subs.delete(key)
    })
    subs.set(key, unsub)
    wc.once("destroyed", () => { unsub(); subs.delete(key) })
    return { ok: true }
  })

  ipcMain.handle("cloud-unsubscribe", (e: IpcMainInvokeEvent, jobId: string) => {
    const key = `${e.sender.id}:${jobId}`
    const unsub = subs.get(key)
    if (unsub) { unsub(); subs.delete(key) }
    return { ok: true }
  })
}
