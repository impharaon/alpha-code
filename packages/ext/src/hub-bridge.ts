import { buildPackageLanguageStatus, parsePackageLanguageOpen, parsePackageSessionMessage, parseRuntimeSnapshotChanged, type PackageLanguageOpenMessage, type PackageLanguageStatusMessage, type PackageSessionMessage } from "../host/main/codepuppy-sidecar-messages"
import { parseVideoBridgeReply, type VideoBridgeRequest, type VideoBridgeReply } from "../host/shared/video-understanding"
import {
  parseCloudOutbound,
  type CloudAccessMessage,
  type CloudCallContext,
  type CloudCallReply,
  type CloudCallTool,
  type CloudRunAdmissionStatus,
  type CloudRunReady,
} from "../host/shared/cloud-native-bridge"
import { createNetworkEgress } from "./network-egress"
import { notifyRuntimeSnapshot } from "../host/shared/extension-runtime-snapshot-read"
import type { ExtensionDiagnosticsReport } from "../host/shared/extension-status-projection"
import { parseNetworkOutbound } from "../host/shared/network-egress-wire"
import type { InstallSubjectV1, PackageAuthorizationResultV1, SourceSearchResultV1 } from "../host/shared/plugin-source-wire"
import { PLUGIN_SOURCE_SEARCH_REPLY_TIMEOUT_MS } from "../host/shared/plugin-source-timing"
// hub-bridge — REQ-234 `#1531`(基线 docs/design/2026-10-14-req234-hub-agent-install-baseline.md §2.2 / §2.6)。
//
// ext 这一侧的 parentPort 请求簿记:agent 的三个定制中心工具经它向 main 问「这个目录的三档视图」与「某次安装请求走到哪一步」,
// main 经它把重载请求交给 ext 调度器、ext 经它把重载结局报回去。合同只有一份 —— ui-mac 的 codepuppy-sidecar-messages.ts
// (相对路径 import,与 context-injection.ts 引 ui-mac 内容模块同一先例;该文件不依赖 electron / node:fs)。
//
// 形制同 main 侧的 workspace-write-probe:请求带自增 id、应答按 id 结算、超时答「无法判断」。三条纪律:
//   · 监听在**模块装载时**就挂上(createHubBridge 的同步部分)—— main 只在 sidecar ready 那一刻重发排队的重载代际,
//     监听晚挂一步,那一批就丢了;
//   · 只认 `codepuppy.*`,其余原样不理(sidecar.ts 的 start / stop / write-probe 照旧由它自己处理,两边互不改对方的分支);
//   · 应答形状不对 = 丢弃 + 记一行,请求按超时结算 —— 不带着半个视图去回答 agent。
// 取不到 parentPort(CLI / 测试宿主)⇒ `available: false`,三个工具如实说「本宿主不可用」,不猜。

import { createUnattendedState } from "./policy/unattended"
import { parseDocumentHostReply, isDeferredDocumentCheck, type DocumentHostRequest, type DocumentHostReplyMessage, type DeferredDocumentCheck, type DocumentCheckAdmission } from "../../util/src/codepuppy-document"
import type { ToolPolicyWriter } from "./policy/resolver"
import type { PackageFoldersQuestion, PackageManagerAuthorization, PackageManagerExecutionLease, PackageManagerHelperLease, PackageInstallOutcome, PreparedShellExecution, PreparedShellDelegate } from "@opencode/plugin/codepuppy-package-manager"
import type { PackageManagerCommand, packageManagerExecutionSource } from "../engine/package-manager-plan"
import { mayLeaveFence } from "../host/shared/software-install-command"
import { recordInstallOutcome, takeInstallApproval } from "./policy/install-approval"
import {
  buildModelSuggestionRequest,
  parseModelSuggestionReply,
  buildPackageManagerControlRequest,
  parsePackageManagerControlReply,
  type PackageManagerControl,
  buildWriteScopeRequest,
  parseWriteScopeReply,
  type WriteScopeRequest,
  type WriteScopeReply,
  buildToolPolicyWriteRequest,
  parseToolPolicyWriteReply,
  buildPackageAuthorizationQuery,
  parsePackageAuthorizationReply,
  buildUnattendedAck,
  buildSourcesSearchRequest,
  buildHubInstallRequest,
  parseSourcesSearchReply,
  parseHubInstallReply,
  type HubInstallRequest,
  parseUnattendedLive,
  buildHubRequestQuery,
  buildHubViewRequest,
  buildReloadReport,
  buildPackageLocationReady,
  buildNativeFileSync,
  parseNativeFileSyncReply,
  isCodePuppySidecarMessage,
  parseHubRequestReply,
  parseHubViewReply,
  buildHubStatusRequest,
  buildHubInstallSubjectRequest,
  parseHubStatusReply,
  parseHubDiagnosticsReply,
  parseHubInstallSubjectReply,
  type HubInstallSubjectRequestMessage,
  type InstallSubjectCall,
  type HubStatusItem,
  parseReloadRequest,
  type HubRequestRecord,
  type HubView,
  type ReloadOutcome,
  type ReloadRequestMessage,
  type ReloadScope,
  parseDocumentRuntimeMessage,
  type DocumentRuntimeMessage,
} from "../host/main/codepuppy-sidecar-messages"
import type { NativeFileSource, NativeFileState } from "../../schema/src/codepuppy-project-config"

/** Electron utilityProcess 的 `process.parentPort` 里本模块用到的那两样。 */
export type HubPort = {
  postMessage(message: unknown): void
  on(event: "message", listener: (event: { data: unknown }) => void): void
}

/** The engine's own adapter answers this at once; a call of a subagent does not wait longer for it. */
const MODEL_SUGGESTION_MS = 5_000
/** #1897:向 main 现取云能力就绪态的等待上限。 */
const CLOUD_ACCESS_REFRESH_MS = 2_000
export type BridgeFailure = { ok: false; reason: "unavailable" | "timeout" | "error"; detail: string }

/**
 * BR-10:审批卡上「要装什么」—— main 核实的名称与真实来源(自制插件为 `created`);#2000 起还带 main 读出的种类、
 * 内容与需要(`InstallSubjectV1`),原样进审批请求的 `metadata.policy.install`。
 * #2000:主题读自 main 为这次调用做的安装计划 —— `connects` 列出计划会放行连这台 Mac 上端口的每个本机连接器(卡上各一行);
 * `listed` = 这个候选或自制插件会按定制中心里同一个条目安装,端口只按该条目自己声明的给。
 */
export type HubInstallSubject = Readonly<InstallSubjectV1>

type VideoAction = VideoBridgeRequest extends infer Request ? Request extends VideoBridgeRequest ? Omit<Request,"type"|"id"> : never : never

export type HubBridge = {
  /** The folders an allowed command installs into, updates or removes from, and that nobody has agreed to yet. */
  packageFolders(input: PackageFoldersQuestion): Promise<readonly string[]>
  authorizePackageManagerExecution(input: PackageManagerAuthorization): Promise<PackageManagerExecutionLease | PackageManagerHelperLease>
  bindPackageManagerShell(input: { executionID: string; pid: number }): Promise<void>
  finishPackageManagerExecution(input: { executionID: string }): Promise<readonly PackageInstallOutcome[]>
  cancelPackageManagerExecution(input: Omit<Extract<PackageManagerControl, { op: "cancel" }>, "op">): Promise<void>
  video(input: VideoAction): Promise<VideoBridgeReply | BridgeFailure>
  /** #1897:原生云工具交给 main 执行;`timeoutMs` 按工具给(生图 / 识图远超默认的 20 秒)。 */
  cloudCall(input: { tool: CloudCallTool; input: unknown; call: CloudCallContext; timeoutMs: number; signal?: AbortSignal; awaitReplyAfterCancel?: boolean }): Promise<CloudCallReply | BridgeFailure>
  /** #1897:main 最近一次推送的云能力就绪态;还没收到过 ⇒ undefined。 */
  cloudAccess(): Omit<CloudAccessMessage, "type" | "id"> | undefined
  /** #1897:向 main 要一次当前就绪态(启动时;此后靠推送)。 */
  refreshCloudAccess(): Promise<void>
  /** #1897:main 推来的、带发起会话的云任务回流;返回受理与否,main 只在受理后停推。 */
  onCloudRun(handler: (run: CloudRunReady["run"]) => Promise<CloudRunAdmissionStatus>): () => void
  readonly network: ReturnType<typeof createNetworkEgress>
  readonly unattended: ReturnType<typeof createUnattendedState>
  onPackageSession(handler: (message: PackageSessionMessage) => Promise<boolean>): () => void
  /** Whether a model of the provider `named`, which the user did not choose, counts in a chat on `chat`. Without an answer it does not. */
  suggestionCounts(input: { chat: string; named: string }): Promise<boolean>
  readWriteScope(request: Pick<WriteScopeRequest, "access" | "targets">): Promise<WriteScopeReply["result"]>
  /** main's successful workspace preview opens; every Location decides whether the project root is its own. */
  onLanguageOpen(handler: (message: PackageLanguageOpenMessage) => void): () => void
  /** Design v3.4 R-l: the latest runtime state of one package language server, for the installed package row. */
  languageStatus(status: Omit<PackageLanguageStatusMessage, "type">): void
  readonly available: boolean
  view(input: { directory: string; sessionID?: string; agent?: string; query?: string }): Promise<{ ok: true; view: HubView } | BridgeFailure>
  search(input: { directory: string; query: string }): Promise<{ ok: true; result: SourceSearchResultV1 } | BridgeFailure>
  install(input: Omit<HubInstallRequest, "type" | "id">): Promise<{ ok: true; accepted: true } | BridgeFailure>
  request(requestId: string): Promise<{ ok: true; record: HubRequestRecord | null } | BridgeFailure>
  packageAuthorization(packageId: string): Promise<PackageAuthorizationResultV1 | BridgeFailure>
  /**
   * #1994 AC-01:向 main 要这个 ID 的核实主题(目录、已发候选或官方市场坐标),不依赖本进程先搜过。
   * 取不到(无 parentPort / 超时 / main 答不认识)⇒ undefined,调用方显示「来源待核实」。
   */
  /** #2000: main's install plan of this call (an ID or the user's own plugin draft, scope and declaration), as the card shows it. */
  resolveInstallSubject(ref: HubInstallSubjectRequestMessage["ref"], call?: InstallSubjectCall): Promise<{ subject: HubInstallSubject; referenceDigest: string } | undefined>
  /** #1994 §4.3.1:main 唯一投影的摘要(四处同源之一)。 */
  status(input: { directory: string; packageId?: string; kind?: string }): Promise<{ ok: true; items: HubStatusItem[] } | BridgeFailure>
  /** #1994 §4.1.3:与 IPC `extensions.diagnostics()` 同一份脱敏诊断报告(版本 / 渠道 / 系统 / 扩展投影 / 遮盖失败记录)。 */
  diagnostics(directory?: string): Promise<{ ok: true; report: ExtensionDiagnosticsReport } | BridgeFailure>
  locationReady(directory: string): void
  /**
   * D6(§4.6,R-m):把本代发现的原生文件来源交给 main,拿回绑定状态。取不到(无 parentPort / 超时 / main 答失败 / 应答畸形)⇒
   * undefined,调用方沿用上一代。成功的应答同时成为 `nativeStates()` 的进程内最新值。
   */
  syncNativeSources(input: { directory: string; sources: NativeFileSource[] }): Promise<readonly NativeFileState[] | undefined>
  /** 最近一次成功 sync 的状态(继承技能的 skill.transform 同步读取;R-n)。 */
  nativeStates(): readonly NativeFileState[]
  report(input: { generation: number; scope: ReloadScope; outcome: ReloadOutcome; directories: string[]; error?: string }): void
  /** main → ext 的重载请求交给谁。只能挂一个(调度器);挂上之前到达的请求按序缓存,挂上时补交。 */
  onReloadRequest(handler: (message: ReloadRequestMessage) => void): void
  onDocumentRuntimeMessage(handler: (message: DocumentRuntimeMessage) => boolean): () => void
  documentRuntimeReceipt(receipt: Extract<DocumentRuntimeMessage, { type: "codepuppy.document.runtime.verify.receipt" }>): void
  documentCall(request: DocumentHostRequest, sidecarGeneration: number, signal?: AbortSignal): Promise<DocumentHostReplyMessage | BridgeFailure>
  onDocumentReady(handler: (check: DeferredDocumentCheck, sidecarGeneration: number) => boolean): () => void
  documentAdmission(check: DeferredDocumentCheck, sidecarGeneration: number, admission: DocumentCheckAdmission): void
  /**
   * SPEC-engine-config-fence BR-03(DESIGN-engine-config-fence §4.5):工具策略文档的写者 —— main 写、写完再回复,走本桥同一个监听、同一个 id 空间
   * 与超时。只在有 parentPort 时有;main 回 error、超时、应答形状不对或发不出去 ⇒ 记一行并抛(存储包成 ToolPolicyWriteError("io"))。
   */
  readonly toolPolicy?: ToolPolicyWriter
}

const DEFAULT_TIMEOUT_MS = 20_000
/** `start` / `prepare` 等 main 把整段视频传完才有应答;按普通问答的时限放弃,会丢掉已经上传、已经计费的那次请求的 requestId。 */
const VIDEO_UPLOAD_TIMEOUT_MS = 10 * 60_000

/** `codepuppy.hub.status.request` → `codepuppy.hub`: a request and its reply share it (`cloud.access.get` → `cloud.access`). */
function protocolOf(message: unknown) {
  const type = (message as { type?: unknown } | undefined)?.type
  return typeof type === "string" && type.startsWith("codepuppy.") ? type.split(".", 2).join(".") : undefined
}

export function createHubBridge(
  port: HubPort | undefined,
  options: { timeoutMs?: number; log?: (line: string) => void } = {},
): HubBridge {
  const timeoutMs = options.timeoutMs ?? DEFAULT_TIMEOUT_MS
  const log = options.log ?? ((line: string) => console.error(line))
  /** `protocol`: the request's `codepuppy.<protocol>` namespace; only a reply in it may settle the request (untyped: none). */
  const pending = new Map<number, { settle: (message: unknown) => void; timer: ReturnType<typeof setTimeout>; protocol?: string }>()
  const early: ReloadRequestMessage[] = []
  const packageSessions = new Set<(message: PackageSessionMessage) => Promise<boolean>>()
  const documentHandlers = new Set<(message: DocumentRuntimeMessage) => boolean>()
  const earlyDocument: DocumentRuntimeMessage[] = []
  const readyHandlers = new Set<(check: DeferredDocumentCheck, sidecarGeneration: number) => boolean>()
  const earlyReady: { check: DeferredDocumentCheck; sidecarGeneration: number }[] = []
  const languageOpens = new Set<(message: PackageLanguageOpenMessage) => void>()
  let cloudAccess: Omit<CloudAccessMessage, "type" | "id"> | undefined
  const cloudRunHandlers = new Set<(run: CloudRunReady["run"]) => Promise<CloudRunAdmissionStatus>>()
  const earlyCloudRuns: CloudRunReady["run"][] = []
  const deliverCloudRun = (run: CloudRunReady["run"]) => {
    void (async () => {
      // 每个 Location 各答一次;任一投进 ⇒ admitted,否则任一认得该目录却没有会话 ⇒ missing,都不认得 ⇒ elsewhere。
      let status: CloudRunAdmissionStatus = "elsewhere"
      for (const handler of cloudRunHandlers) {
        const answer = await handler(run).catch((): CloudRunAdmissionStatus => "elsewhere")
        if (answer === "admitted" || (answer === "missing" && status === "elsewhere")) status = answer
      }
      port?.postMessage({ type: "codepuppy.cloud.run-admission", directory: run.directory, runId: run.runId, status })
    })()
  }
  let reloadHandler: ((message: ReloadRequestMessage) => void) | undefined
  let seq = 0
  let nativeStates: readonly NativeFileState[] = []
  /** §4.6 的 sync 应答不带 type,只按这些 id 结算。 */
  const untyped = new Set<number>()
  const unattended = createUnattendedState()

  port?.on("message", (event) => {
    const message = event?.data
    if (!isCodePuppySidecarMessage(message)) {
      // #233: other lanes' replies on this port carry a type of their own (`credentials`, the package-manager
      // environment) and number their ids from 1 too; only a reply with no type at all is §4.6's.
      if (!message || typeof message !== "object" || "type" in message) return
      const id = (message as { id?: unknown }).id
      const entry = typeof id === "number" && untyped.has(id) ? pending.get(id) : undefined
      if (!entry) return
      untyped.delete(id as number)
      pending.delete(id as number)
      clearTimeout(entry.timer)
      return entry.settle(message)
    }
    const type = (message as { type: string }).type
    // #1760: the sidecar's launcher lane (its ConnectorLaunchHost) shares this parentPort; those messages are not the hub's.
    // #233: nor are main's MCP-runtime requests, which the sidecar's own receiver serves (sidecar.ts serveMcpRuntime).
    if (type.startsWith("codepuppy.connector-launch.") || type.startsWith("codepuppy.pinned-file.") || type.startsWith("codepuppy.mcp-runtime.")) return
    if (type === "codepuppy.plugin.session") {
      const parsed = parsePackageSessionMessage(message)
      if (!parsed) return log("runtime-failed: malformed package session message")
      void (async () => {
        for (const receive of packageSessions) if (await receive(parsed)) return
        throw Error("runtime-failed: package session has no active Location")
      })().then(() => port?.postMessage({ id: parsed.id, ok: true }), error => {
        log("runtime-failed: package session delivery: " + String(error))
        port?.postMessage({ id: parsed.id, ok: false, error: "runtime-failed: package session delivery failed" })
      })
      return
    }
    if (type === "codepuppy.document.check-ready") {
      const ready = message as { check?: unknown; sidecarGeneration?: unknown }
      if (!isDeferredDocumentCheck(ready.check) || !Number.isSafeInteger(ready.sidecarGeneration) || Number(ready.sidecarGeneration) < 0) return log("[@codepuppy/ext] dropped malformed document ready notification")
      if (![...readyHandlers].some((handler) => handler(ready.check as DeferredDocumentCheck, Number(ready.sidecarGeneration)))) earlyReady.push({ check: ready.check, sidecarGeneration: Number(ready.sidecarGeneration) })
      return
    }
    if (type.startsWith("codepuppy.document.runtime.")) {
      const parsed = parseDocumentRuntimeMessage(message)
      if (!parsed) return log("[@codepuppy/ext] dropped malformed document runtime message")
      if (![...documentHandlers].some((handler) => handler(parsed))) earlyDocument.push(parsed)
      return
    }
    if (type === "codepuppy.runtime-snapshot.changed") {
      const parsed = parseRuntimeSnapshotChanged(message)
      if (!parsed) return log("[@codepuppy/ext] dropped a malformed runtime snapshot notice")
      return notifyRuntimeSnapshot(parsed.revision)
    }
    if (type.startsWith("codepuppy.cloud.")) {
      const parsed = parseCloudOutbound(message)
      if (!parsed) return log("[@codepuppy/ext] dropped a malformed cloud message")
      if (parsed.type === "codepuppy.cloud.access") {
        cloudAccess = { state: parsed.state, ...(parsed.host ? { host: parsed.host } : {}) }
        if (parsed.id === undefined) return
      }
      if (parsed.type === "codepuppy.cloud.run-ready") {
        if (cloudRunHandlers.size === 0) earlyCloudRuns.push(parsed.run)
        else deliverCloudRun(parsed.run)
        return
      }
    }
    if (type === "codepuppy.package.lsp.open") {
      const parsed = parsePackageLanguageOpen(message)
      if (!parsed) return log("runtime-failed: malformed package language open message")
      for (const open of languageOpens) open(parsed)
      return
    }
    if (type.startsWith("codepuppy.network.")) {
      const parsed = parseNetworkOutbound(message)
      if (!parsed) return log("network egress: malformed runtime message")
      if (network.receive(parsed)) return
    }
    if (type === "codepuppy.unattended.live") {
      const parsed = parseUnattendedLive(message)
      if (!parsed) return log(`[@codepuppy/ext] dropped a malformed unattended snapshot`)
      if (unattended.install(parsed)) port?.postMessage(buildUnattendedAck(parsed.seq, parsed.nonce))
      return
    }
    if (type === "codepuppy.reload.request") {
      const parsed = parseReloadRequest(message)
      if (!parsed) return log(`[@codepuppy/ext] hub bridge: dropped a malformed reload request`)
      if (reloadHandler) return reloadHandler(parsed)
      early.push(parsed)
      return
    }
    const id = (message as { id?: unknown }).id
    // #233: ids are only unique per lane, so a reply settles a request only in the protocol it was asked in.
    const entry = typeof id === "number" ? pending.get(id) : undefined
    if (!entry || entry.protocol !== protocolOf(message)) return log(`[@codepuppy/ext] hub bridge: ${type.slice(0, 80)} for no pending request ignored`)
    pending.delete(id as number)
    clearTimeout(entry.timer)
    entry.settle(message)
  })

  const ask = <T>(build: (id: number) => unknown, parse: (message: unknown) => T | undefined, budget = timeoutMs, signal?: AbortSignal, onCancel?: (id: number) => void, awaitReplyAfterCancel = false): Promise<T | BridgeFailure> => {
    if (!port) return Promise.resolve({ ok: false, reason: "unavailable", detail: "no parent port in this engine host" })
    if (signal?.aborted) return Promise.resolve({ ok: false, reason: "error", detail: "request cancelled" })
    const id = ++seq
    return new Promise((resolve) => {
      const expire = () => {
        if (!pending.delete(id)) return
        signal?.removeEventListener("abort", aborted)
        untyped.delete(id)
        resolve({ ok: false, reason: "timeout", detail: "the app did not answer in time" })
      }
      const aborted = () => {
        if (awaitReplyAfterCancel) {
          const current = pending.get(id)
          if (!current) return
          clearTimeout(current.timer)
          onCancel?.(id)
          current.timer = setTimeout(expire, Math.min(budget, 5_000))
          current.timer.unref?.()
          return
        }
        if (!pending.delete(id)) return
        clearTimeout(timer)
        onCancel?.(id)
        resolve({ ok: false, reason: "error", detail: "request cancelled" })
      }

      const timer = setTimeout(() => {
        onCancel?.(id)
        expire()
      }, budget)
      const entry: { settle: (message: unknown) => void; timer: ReturnType<typeof setTimeout>; protocol?: string } = {
        timer,
        settle: (message) => {
          signal?.removeEventListener("abort", aborted)
          const parsed = parse(message)
          if (parsed === undefined) {
            log(`[@codepuppy/ext] hub bridge: dropped a malformed reply to request ${id}`)
            return resolve({ ok: false, reason: "error", detail: "the app sent a malformed answer" })
          }
          resolve(parsed)
        },
      }
      pending.set(id, entry)
      signal?.addEventListener("abort", aborted, { once: true })
      try {
        const request = build(id)
        if (!untyped.has(id)) entry.protocol = protocolOf(request)
        port.postMessage(request)
      } catch (error) {
        pending.delete(id)
        untyped.delete(id)
        clearTimeout(timer)
        signal?.removeEventListener("abort", aborted)
        log(`[@codepuppy/ext] hub bridge: request ${id} could not be posted: ${error instanceof Error ? error.message : String(error)}`)
        resolve({ ok: false, reason: "unavailable", detail: "the app could not be reached" })
      }
    })
  }

  const network = createNetworkEgress({
    log,
    send: async (build) => {
      const reply = await ask(build, (message) => {
        const parsed = parseNetworkOutbound(message)
        return parsed?.type === "codepuppy.network.activity.reply" ? parsed : undefined
      })
      return "type" in reply ? reply : undefined
    },
  })

  const writeToolPolicy = async (build: (id: number) => unknown): Promise<{ backup?: string }> => {
    const result = await ask(build, (message) => {
      const reply = parseToolPolicyWriteReply(message)
      if (!reply) return
      return "error" in reply
        ? { ok: false as const, reason: "error" as const, detail: reply.error }
        : { ok: true as const, ...(reply.backup !== undefined ? { backup: reply.backup } : {}) }
    })
    if (!result.ok) {
      log(`[@codepuppy/ext] tool policy write: ${result.reason} — ${result.detail}`)
      throw new Error(`the app could not write the tool policy document: ${result.detail}`)
    }
    return result.backup !== undefined ? { backup: result.backup } : {}
  }

  const packageManagerControl = async (request: PackageManagerControl) => {
    const result = await ask((id) => buildPackageManagerControlRequest(id, request), (message) => parsePackageManagerControlReply(message)?.result)
    if (!result.ok) throw new Error("the app could not prepare the package-manager execution")
    return result
  }

  return {
    packageFolders: async (input) => (await packageManagerControl({ op: "folders", input })).folders ?? [],
    authorizePackageManagerExecution: async (input) => {
      const result = await packageManagerControl({ op: "authorize", input })
      if (!result.lease) throw new Error("the app did not return the package-manager execution plan")
      return result.lease
    },
    bindPackageManagerShell: async (input) => { await packageManagerControl({ op: "bind", ...input }) },
    finishPackageManagerExecution: async (input) => (await packageManagerControl({ op: "finish", ...input })).installs ?? [],
    cancelPackageManagerExecution: async (input) => { await packageManagerControl({ op: "cancel", ...input }) },
    video: (input) =>
      ask(
        (id) => ({ type: "codepuppy.video.understand", id, ...input }),
        parseVideoBridgeReply,
        input.action === "start" || input.action === "prepare" ? Math.max(timeoutMs, VIDEO_UPLOAD_TIMEOUT_MS) : timeoutMs,
      ),
    cloudCall: ({ tool, input, call, timeoutMs, signal, awaitReplyAfterCancel }) =>
      ask(
        (id) => ({ type: "codepuppy.cloud.call", id, call, tool, input }),
        (message) => {
          const parsed = parseCloudOutbound(message)
          return parsed?.type === "codepuppy.cloud.call.reply" ? parsed : undefined
        },
        timeoutMs,
        signal,
        (id) => port?.postMessage({ type: "codepuppy.cloud.call.cancel", id }),
        awaitReplyAfterCancel,
      ),
    cloudAccess: () => cloudAccess,
    refreshCloudAccess: async () => {
      // 现取只是补一次推送:答得慢就用最后一次推送的值,不让调用方(codepuppy_access)久等。
      await ask(
        (id) => ({ type: "codepuppy.cloud.access.get", id }),
        (message) => {
          const parsed = parseCloudOutbound(message)
          return parsed?.type === "codepuppy.cloud.access" ? parsed : undefined
        },
        CLOUD_ACCESS_REFRESH_MS,
      )
    },
    onCloudRun: (handler) => {
      cloudRunHandlers.add(handler)
      for (const run of earlyCloudRuns.splice(0)) deliverCloudRun(run)
      return () => {
        cloudRunHandlers.delete(handler)
      }
    },
    network,
    unattended,
    onPackageSession: handler => {
      packageSessions.add(handler)
      return () => { packageSessions.delete(handler) }
    },
    suggestionCounts: async (input) => {
      const reply = await ask((id) => buildModelSuggestionRequest(id, input), parseModelSuggestionReply, MODEL_SUGGESTION_MS)
      return "counts" in reply && reply.counts
    },
    readWriteScope: async (request) => {
      const result = await ask((id) => buildWriteScopeRequest(id, request), (message) => parseWriteScopeReply(message)?.result)
      return "ok" in result ? { error: "unavailable" } : result
    },
    onLanguageOpen: handler => {
      languageOpens.add(handler)
      return () => { languageOpens.delete(handler) }
    },
    languageStatus(status) {
      try { port?.postMessage(buildPackageLanguageStatus(status)) }
      catch { log("[@codepuppy/ext] hub bridge: language server status could not be posted") }
    },
    available: !!port,
    onDocumentRuntimeMessage(handler) {
      documentHandlers.add(handler)
      for (const message of earlyDocument.splice(0)) if (!handler(message)) earlyDocument.push(message)
      return () => { documentHandlers.delete(handler) }
    },
    documentRuntimeReceipt(message) { try { port?.postMessage(message) } catch { log("[@codepuppy/ext] document receipt could not reach the stopped host") } },
    documentCall: (request, sidecarGeneration, signal) => ask((id) => ({ type: "codepuppy.document.host.request", id, sidecarGeneration, request }), (message) => {
      const reply = parseDocumentHostReply(message)
      return reply?.sidecarGeneration === sidecarGeneration ? reply : undefined
    }, 180_000, signal, (id) => { try { port?.postMessage({ type: "codepuppy.document.host.cancel", id, sidecarGeneration }) } catch { log("[@codepuppy/ext] document cancellation could not reach the stopped host") } }),
    onDocumentReady(handler) {
      readyHandlers.add(handler)
      for (const ready of earlyReady.splice(0)) if (!handler(ready.check, ready.sidecarGeneration)) earlyReady.push(ready)
      return () => { readyHandlers.delete(handler) }
    },
    documentAdmission(check, sidecarGeneration, admission) { try { port?.postMessage({ type: "codepuppy.document.check-admission", sidecarGeneration, location: check.location, admission }) } catch { log("[@codepuppy/ext] document admission could not reach the stopped host") } },
    ...(port
      ? {
          toolPolicy: {
            save: async (partition, records) => void (await writeToolPolicy((id) => buildToolPolicyWriteRequest({ id, op: "save", partition, records }))),
            reset: (partition) => writeToolPolicy((id) => buildToolPolicyWriteRequest({ id, op: "reset", partition })),
          } satisfies ToolPolicyWriter,
        }
      : {}),
    view: (input) =>
      ask(
        (id) => buildHubViewRequest({ id, ...input }),
        (message) => {
          const reply = parseHubViewReply(message)
          if (!reply) return
          return "view" in reply
            ? { ok: true as const, view: reply.view }
            : { ok: false as const, reason: "error" as const, detail: "the app could not compute the view" }
        },
      ),
    search: (input) => ask((id) => buildSourcesSearchRequest({ id, ...input }), (message) => { const reply = parseSourcesSearchReply(message); if (!reply) return; if (!("result" in reply)) return { ok: false as const, reason: "error" as const, detail: reply.error }; return { ok: true as const, result: reply.result } }, options.timeoutMs ?? PLUGIN_SOURCE_SEARCH_REPLY_TIMEOUT_MS),
    install: (input) => ask((id) => buildHubInstallRequest({ id, ...input }), (message) => { const reply = parseHubInstallReply(message); if (!reply) return; return "accepted" in reply ? { ok: true as const, accepted: true as const } : { ok: false as const, reason: "error" as const, detail: reply.error } }),
    request: (requestId) =>
      ask(
        (id) => buildHubRequestQuery(id, requestId),
        (message) => {
          const reply = parseHubRequestReply(message)
          if (!reply) return
          return "record" in reply
            ? { ok: true as const, record: reply.record }
            : { ok: false as const, reason: "error" as const, detail: "the app could not read the request" }
        },
      ),
    packageAuthorization: (packageId) => ask((id) => buildPackageAuthorizationQuery(id, packageId), (message) => parsePackageAuthorizationReply(message)?.result),
    resolveInstallSubject: async (ref, call) => {
      if (!port) return
      const reply = await ask((requestId) => buildHubInstallSubjectRequest(requestId, ref, call), (message) => parseHubInstallSubjectReply(message))
      if ("reason" in reply || !reply.ok) return
      return { subject: reply.subject, referenceDigest: reply.referenceDigest }
    },
    status: (input) =>
      ask(
        (id) => buildHubStatusRequest({ id, ...input }),
        (message) => {
          const reply = parseHubStatusReply(message)
          if (!reply) return
          return "items" in reply ? { ok: true as const, items: reply.items } : { ok: false as const, reason: "error" as const, detail: "the app could not read extension status" }
        },
      ),
    diagnostics: (directory) =>
      ask(
        (id) => ({ type: "codepuppy.hub.diagnostics.request" as const, id, ...(directory ? { directory } : {}) }),
        (message) => {
          const reply = parseHubDiagnosticsReply(message)
          if (!reply) return
          return "report" in reply ? { ok: true as const, report: reply.report } : { ok: false as const, reason: "error" as const, detail: "the app could not read diagnostics" }
        },
      ),
    async syncNativeSources(input) {
      const reply = await ask(
        (id) => {
          untyped.add(id)
          return buildNativeFileSync({ id, ...input })
        },
        (message) => parseNativeFileSyncReply(message),
      )
      if ("reason" in reply) {
        log(`[@codepuppy/ext] native source sync: ${reply.reason} — ${reply.detail}`)
        return undefined
      }
      if (!reply.ok) {
        log(`[@codepuppy/ext] native source sync: ${reply.code} — ${reply.message}`)
        return undefined
      }
      nativeStates = reply.states
      return reply.states
    },
    nativeStates: () => nativeStates,
    locationReady(directory) {
      try { port?.postMessage(buildPackageLocationReady(directory)) }
      catch { log("[@codepuppy/ext] hub bridge: Location readiness could not be posted") }
    },
    report(input) {
      if (!port) return
      try {
        port.postMessage(buildReloadReport(input))
      } catch (error) {
        log(`[@codepuppy/ext] hub bridge: reload report for generation ${input.generation} could not be posted: ${error instanceof Error ? error.message : String(error)}`)
      }
    },
    onReloadRequest(handler) {
      reloadHandler = handler
      for (const message of early.splice(0)) handler(message)
    },
  }
}

/** engine/package-manager-plan.ts for the shells of this engine. Only an engine build carries the shell scanner it needs. */
export type PackageManagerPlanner = {
  plan(input: PreparedShellExecution): readonly PackageManagerCommand[]
  source: typeof packageManagerExecutionSource
}

let authorizationFailureLogged = false
export async function delegatePackageManagerShell(shell: { delegatePreparedShell(handler: (input: PreparedShellExecution) => Promise<PreparedShellDelegate | undefined>): Promise<void> }, bridge: HubBridge, planner: PackageManagerPlanner) {
  const authorize = async (input: PreparedShellExecution): Promise<PackageManagerExecutionLease & Pick<PackageManagerHelperLease, "awaited" | "fence">> => {
    // #2000 C1 review: with this call's install approval, taken once (policy/install-approval.ts).
    const approvedCommands = takeInstallApproval(input)
    const commands = planner.plan(input).filter((command) => mayLeaveFence(command, approvedCommands))
    const plan = commands.map(({ nodeID, kind, program, argv, cwd, assignments, unset }) =>
      ({ nodeID, kind, program, argv, cwd, assignments: assignments.map(({ name, value }) => ({ name, value })), unset }))
    const lease = await bridge.authorizePackageManagerExecution({ ...input, approvedCommands, plan })
    if ("executionSource" in lease) return lease
    const nodes = commands.filter((command) => lease.nodes.some((node) => node.nodeID === command.nodeID))
    const { executionID, helperService, helper, shellPrivateInput: privateInput } = lease
    return { ...lease, executionSource: planner.source({ command: input.command, shell: input.shell, nodes, executionID, helperService, helper, privateInput }) }
  }
  await shell.delegatePreparedShell(async (input) => {
    if (input.fenced !== true) return undefined
    // No lease (main unavailable, bridge failure): the original spawn runs unchanged; logged once so a fenced fallback is diagnosable.
    const lease = await authorize(input).catch((error) => {
      if (!authorizationFailureLogged) {
        authorizationFailureLogged = true
        console.error(`[@codepuppy/ext] package-manager authorization failed; the Shell runs as spawned: ${error instanceof Error ? error.message : String(error)}`)
      }
      return undefined
    })
    if (!lease || (lease.nodes.length === 0 && !lease.awaited)) return
    return {
      ...(lease.nodes.length ? { executionSource: lease.executionSource, privateInput: lease.shellPrivateInput } : {}),
      ...(lease.fence === undefined ? {} : { fence: lease.fence }),
      bindProcess: (input) => bridge.bindPackageManagerShell({ executionID: lease.executionID, ...input }),
      // Notifications to main: a failure must not stop the Shell's own timeout kill, removal or completion.
      cancel: (reason) => bridge.cancelPackageManagerExecution({ executionID: lease.executionID, reason }).catch(() => {}),
      finish: () => bridge.finishPackageManagerExecution({ executionID: lease.executionID }).then((installs) => recordInstallOutcome(input, installs), () => {}),
    }
  })
}

/** 本引擎进程的 parentPort(Electron utilityProcess);CLI / 测试宿主里没有。 */
export function processParentPort(): HubPort | undefined {
  const port = (process as unknown as { parentPort?: HubPort }).parentPort
  return port && typeof port.postMessage === "function" && typeof port.on === "function" ? port : undefined
}
