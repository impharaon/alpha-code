// REQ-236 alpha-code#1551(方案 docs/design/req236-results-and-attachments.md §2.3)—— 宿主自己跟住一个云任务,
// 直到产物落到本机并现盘核对无误;不再取决于模型有没有回头调用 cloud_await。
// MAIN-ONLY、electron-free:网络、下载、广播都由 cloud-ipc.ts 注入,整个模块可对临时目录单测。
//
// 不变量(方案 §三):
//   · I3「已保存」= 列表请求成功 + 列出的每个描述符都已登记 + 每个条目现盘 sha256 复核通过;
//     列表 / 下载 / 登记 / 复核任一失败都是交付失败,带失败范围与码;
//   · I4 归属只由已受理的第一方 dispatch 写入(track 的 origin);查询类命中不传 origin、不改归属;
//   · I6 只重试瞬态码(network / retryable / http-5xx):先快后慢(deliveryRetryDelayMs),不判终局,直到落盘或遇到
//     确定性失败(云端说没有了 = not-found 等);转入慢速后广播 pending + 这次的瞬态原因(界面说「正在重新获取」)。
//     慢速等待中再次 track / retry 立刻叫醒。重试只重取与重下,永不重新派发任务(0.2.4 owner 2026-11-19:
//     「不要给那么多重试按钮什么的，就是失败自动退避的规则应该合理」);
//   · I9 还没取回的 run 记在待取清单里(带发起时的账户标签),跨退出重开存活;启动与每次登录身份变化时 resume
//     接着取当前账户的那些。落盘或确定性失败即去掉;登录类失败(not-authenticated / unauthorized)留着等登录好了再取;
//   · I7 同一 (directory, runId) 同时只有一个交付在跑(单飞);
//   · I8 每个交付绑定启动时的登录身份代:状态回包、SSE 帧、下载开始、退避醒来都先比对,变了即丢弃;
//     onAuthChanged 在身份代变化时 abort 在途下载、退订 SSE。同一账户的普通续期身份代不变,交付照常。
//   · #1897(AC-02 N5)带会话来源、已全部落盘的 run 记进「待会话受理」清单(同一个状态文件),交给 sidecar 回流到发起会话;
//     只有会话的答复(admitted / missing)才去掉它。退出重开后 replayAwaitingAdmission 再交一次 —— 只重推回流,不重下产物。

import { backoffMs, terminalEventName } from "./codepuppy-cloud-events-core"
import { saveCloudRun, type CloudRunManifest, type SaveRunDeps } from "./codepuppy-workdir"
import { readArtifactManifest, type ArtifactRunOrigin } from "./artifact-manifest"
import { recordRunOrigin, verifyArtifact } from "./artifact-service"
import type { CloudArtifactList, CloudJobEvent, CloudJobPublicStatus, CloudJobStatus, CloudResult } from "../preload/types"
import type { CloudRunReady } from "../../../ext/host/shared/cloud-native-bridge"

export type CloudRunOrigin = Omit<ArtifactRunOrigin, "recordedAt">

export type CloudRunDeliveryFailure = {
  scope: "status" | "list" | "download" | "register" | "verify"
  artifactId?: string
  code: string
}

/** 广播事件 `cloud-run-state` 的载荷(冻结面,供 alpha-code#1552 消费)。没有 URL、没有 token。 */
export type CloudRunState = {
  directory: string
  runId: string
  sessionID: string | null
  /** `unknown` = 宿主还没拿到过这个任务的状态回包。 */
  job: { status: CloudJobPublicStatus | "unknown"; code?: string }
  delivery: { status: "pending" | "downloading" | "saved" | "failed"; failure?: CloudRunDeliveryFailure }
}

/** 广播之外给宿主的附注(不进冻结的 `cloud-run-state` 载荷):平台回报的任务种类(如 research),还没拿到过状态回包时缺席。 */
export type CloudRunNote = { kind?: string }

/** 待取清单的一条:哪个项目里的哪个 run,由哪个账户发起(resume 只接着取当前账户的)。 */
export type PendingCloudRun = { directory: string; runId: string; account: string }
/** 待会话受理清单的一条 = 交给 sidecar 的那份回流载荷(产物已核验落盘)。 */
export type AwaitingCloudRun = CloudRunReady["run"]

export type CloudRunTrackerDeps = {
  /** 登录身份代(登入/登出推进的 epoch + 稳定账户标签);变了 = 换了身份,旧交付作废。 */
  identity: () => string
  /** 稳定账户标签(未登录 = 空串)。 */
  account: () => string
  /** 待取清单的持久化(生产 = 设置文件里的一个键);read 可能读到任何东西。 */
  pending: { read: () => unknown; write: (runs: PendingCloudRun[]) => void }
  /** #1897:待会话受理清单的持久化(同一个状态文件的另一个键);read 可能读到任何东西。 */
  awaiting: { read: () => unknown; write: (runs: AwaitingCloudRun[]) => void }
  /** #1897:一个带会话来源的 run 等着回流(新落盘的,或启动时从清单里重交的);生产 = 推给两台 sidecar。 */
  ready: (run: AwaitingCloudRun) => void
  status: (runId: string) => Promise<CloudResult<CloudJobStatus>>
  artifacts: (runId: string) => Promise<CloudResult<CloudArtifactList>>
  subscribe: (runId: string, sink: (ev: CloudJobEvent) => void) => () => void
  /** 下载 / 登记 / 名字归属(生产 = 与 cloud-save-run 同一套装配);signal 在身份代变化时 abort 在途下载。 */
  saveDeps: (
    directory: string,
    runId: string,
    signal: AbortSignal,
  ) => Pick<SaveRunDeps, "download" | "register" | "artifactNameOwner">
  /** saveCloudRun 落定之后(镜像 Outputs、通知产物面板重读)。 */
  afterSave: (directory: string, runId: string, saved: CloudRunManifest) => void
  broadcast: (state: CloudRunState, note: CloudRunNote) => void
  /** 第 attempt 次瞬态失败之后的退避。 */
  wait: (attempt: number) => Promise<void>
  log: (message: string) => void
}

/** 快速阶段的尝试次数:间隔按 backoffMs 指数增长(1、2、4、8 秒,±50% 抖动)。 */
export const DELIVERY_QUICK_ATTEMPTS = 5
/** 快速阶段用完之后的低频重取间隔。 */
export const DELIVERY_SLOW_GAP_MS = 2 * 60_000

/** 第 attempt 次瞬态失败之后等多久:先快(网络抖一下就回来),后慢(长时间不通时低频再试,直到落盘或云端说没有了)。 */
export function deliveryRetryDelayMs(attempt: number, rand: number = Math.random()): number {
  return attempt < DELIVERY_QUICK_ATTEMPTS ? backoffMs(attempt, rand) : DELIVERY_SLOW_GAP_MS
}
const TRANSIENT_CODES = new Set(["network", "retryable"])
const isTransient = (code: string) => TRANSIENT_CODES.has(code) || /^http-5\d\d$/.test(code)
// 登录好了还能取到:失败照常广播,但不从待取清单里去掉。
const SIGNED_OUT_CODES = new Set(["not-authenticated", "unauthorized"])
const TERMINAL_STATUSES = new Set<string>(["completed", "failed", "cancelled"])
// 平台分类码文法(platform-error-code.ts 同一形):只有这一形的失败码进 job.code。
const CLASSIFICATION_CODE = /^[a-z][a-z0-9_]{2,63}$/

type Task = {
  key: string
  directory: string
  runId: string
  identity: string
  ctrl: AbortController
  /** 只在等 SSE 或退避时存在:结束等待、回去重查一次状态。 */
  wake?: () => void
}

export function createCloudRunTracker(deps: CloudRunTrackerDeps) {
  const inflight = new Map<string, Task>()
  const states = new Map<string, CloudRunState>()
  const kinds = new Map<string, string>()
  // 上一次成功的产物列表里的描述符 id —— 「完整集合」只认平台列过的,不认本地 manifest 里碰巧有的。
  const listed = new Map<string, string[]>()
  const keyOf = (directory: string, runId: string) => `${directory}\0${runId}`
  const alive = (task: Task) => !task.ctrl.signal.aborted && deps.identity() === task.identity

  function pendingRuns(): PendingCloudRun[] {
    const raw = deps.pending.read()
    if (!Array.isArray(raw)) return []
    return raw.filter(
      (run): run is PendingCloudRun =>
        !!run &&
        typeof run === "object" &&
        typeof run.directory === "string" &&
        typeof run.runId === "string" &&
        typeof run.account === "string",
    )
  }

  function remember(directory: string, runId: string) {
    const runs = pendingRuns()
    if (runs.some((run) => run.directory === directory && run.runId === runId)) return
    deps.pending.write([...runs, { directory, runId, account: deps.account() }])
  }

  function forget(directory: string, runId: string) {
    deps.pending.write(pendingRuns().filter((run) => run.directory !== directory || run.runId !== runId))
  }

  function awaitingRuns(): AwaitingCloudRun[] {
    const raw = deps.awaiting.read()
    if (!Array.isArray(raw)) return []
    return raw.filter(
      (run): run is AwaitingCloudRun =>
        !!run &&
        typeof run === "object" &&
        typeof run.directory === "string" &&
        typeof run.sessionID === "string" &&
        typeof run.runId === "string" &&
        typeof run.dir === "string" &&
        Array.isArray(run.files) &&
        run.files.every((file: unknown) => typeof file === "string"),
    )
  }

  /** 新落盘、带会话来源、没有失败的 run:先记进待会话受理清单,再交出去(先落盘后推,推完就退出也不丢)。 */
  function awaitAdmission(directory: string, runId: string, saved: CloudRunManifest) {
    if (!saved.ok || saved.failures.length > 0) return
    const manifest = readArtifactManifest(directory, runId)
    const sessionID = manifest.ok ? manifest.manifest?.origin?.sessionID : undefined
    if (!sessionID) return
    const run: AwaitingCloudRun = { directory, sessionID, runId, dir: saved.dir, files: saved.files }
    deps.awaiting.write([...awaitingRuns().filter((entry) => entry.directory !== directory || entry.runId !== runId), run])
    deps.ready(run)
  }

  function publish(directory: string, runId: string, patch: { job?: CloudRunState["job"]; delivery: CloudRunState["delivery"]; kind?: string }) {
    const key = keyOf(directory, runId)
    const read = readArtifactManifest(directory, runId)
    const kind = patch.kind ?? kinds.get(key)
    if (kind) kinds.set(key, kind)
    const state: CloudRunState = {
      directory,
      runId,
      sessionID: read.ok ? (read.manifest?.origin?.sessionID ?? null) : null,
      job: patch.job ?? states.get(key)?.job ?? { status: "unknown" },
      delivery: patch.delivery,
    }
    states.set(key, state)
    deps.broadcast(state, kind ? { kind } : {})
  }

  function start(directory: string, runId: string) {
    const key = keyOf(directory, runId)
    const running = inflight.get(key)
    if (running) {
      // 在途交付若正在等 SSE:结束等待、立刻重查一次状态。SSE 被代理缓冲或建不起来时(订阅端对 401/404 以外的
      // 失败无限退避重连),模型的再一次查询或用户的「重新下载」就是出口,不能被单飞吞成空操作。
      running.wake?.()
      return
    }
    const task: Task = { key, directory, runId, identity: deps.identity(), ctrl: new AbortController() }
    inflight.set(key, task)
    remember(directory, runId)
    publish(directory, runId, { delivery: { status: "pending" } })
    void deliver(task)
      .catch((error) => deps.log(`cloud-run-tracker: delivery for ${runId} threw: ${String(error)}`))
      .finally(() => {
        if (inflight.get(key) === task) inflight.delete(key)
      })
  }

  async function deliver(task: Task) {
    for (let attempt = 1; ; attempt++) {
      const failure = await attemptOnce(task)
      if (!alive(task)) return
      if (!failure) {
        forget(task.directory, task.runId)
        publish(task.directory, task.runId, { delivery: { status: "saved" } })
        return
      }
      if (!isTransient(failure.code)) {
        deps.log(
          `cloud-run-tracker: delivery of ${task.runId} failed after ${attempt} attempt(s): ${failure.scope} ${failure.code}`,
        )
        if (!SIGNED_OUT_CODES.has(failure.code)) forget(task.directory, task.runId)
        publish(task.directory, task.runId, { delivery: { status: "failed", failure } })
        return
      }
      if (attempt >= DELIVERY_QUICK_ATTEMPTS) {
        deps.log(`cloud-run-tracker: delivery of ${task.runId} still failing after ${attempt} attempt(s): ${failure.scope} ${failure.code}`)
        publish(task.directory, task.runId, { delivery: { status: "pending", failure } })
      }
      await new Promise<void>((resolve) => {
        task.wake = resolve
        void deps.wait(attempt).then(resolve)
      })
      task.wake = undefined
      if (!alive(task)) return
    }
  }

  /** 一次尝试:本地核验 → 状态(未终态则等 SSE)→ 列表 → 落盘 → 完整集合现盘复核。返回 undefined = 已保存(或已作废)。 */
  async function attemptOnce(task: Task): Promise<CloudRunDeliveryFailure | undefined> {
    const known = listed.get(task.key)
    if (known && known.length > 0 && !(await verifyLocal(task.directory, task.runId, known))) return undefined
    if (!alive(task)) return undefined

    // 传输错误信封 = 裸 {error};真 CloudJobStatus 恒带 job_id(它自己的 `error` 字段在失败任务上也有值)。
    let status = await deps.status(task.runId)
    if (!alive(task)) return undefined
    if (!("job_id" in status)) return { scope: "status", code: status.error }
    while (!TERMINAL_STATUSES.has(status.status)) {
      publish(task.directory, task.runId, { job: jobOf(status), kind: status.kind, delivery: { status: "pending" } })
      const ended = await untilTerminal(task)
      if (!alive(task)) return undefined
      if (ended.code) return { scope: "status", code: ended.code }
      status = await deps.status(task.runId)
      if (!alive(task)) return undefined
      if (!("job_id" in status)) return { scope: "status", code: status.error }
      // SSE 已给出终态帧:照此前语义继续(状态回包慢半拍也不回头等);只有被 track/retry 叫醒、状态仍未终态才接着等。
      if (!ended.woken) break
    }
    const settled = status
    publish(task.directory, task.runId, { job: jobOf(settled), kind: settled.kind, delivery: { status: "downloading" } })

    const list = await deps.artifacts(task.runId)
    if (!alive(task)) return undefined
    if ("error" in list) return { scope: "list", code: list.error }
    const ids = list.artifacts.map((artifact) => artifact.id)
    listed.set(task.key, ids)
    // 已经全部在盘上且复核通过(重载后卡片再次 track 的常态):不重下。
    if (ids.length > 0 && !(await verifyLocal(task.directory, task.runId, ids))) return undefined
    if (!alive(task)) return undefined

    const own = deps.saveDeps(task.directory, task.runId, task.ctrl.signal)
    const saved = await saveCloudRun(task.directory, task.runId, {
      ...own,
      status: async () => settled,
      artifacts: async () => list,
      download: (artifact, targetPath, jobId) =>
        alive(task)
          ? own.download(artifact, targetPath, jobId)
          : Promise.resolve({ ok: false as const, error: "cancelled", cancelled: true as const }),
    })
    if (!alive(task)) return undefined
    deps.afterSave(task.directory, task.runId, saved)
    awaitAdmission(task.directory, task.runId, saved)
    if (!saved.ok) return { scope: "register", code: "disk" }
    const first = saved.failures[0]
    if (first) return { scope: first.scope, ...(first.artifactId ? { artifactId: first.artifactId } : {}), code: first.code }
    return verifyLocal(task.directory, task.runId, ids)
  }

  /** 等 SSE 终态。`{}` = 到了终态;`code` = 订阅被平台拒绝的码(或本地作废);`woken` = 被 track/retry 叫醒。 */
  function untilTerminal(task: Task): Promise<{ code?: string; woken?: true }> {
    return new Promise((resolve) => {
      let finished = false
      // 退订后已读出的帧仍可能交来一次(codepuppy-cloud-events 只置 stopped);只认第一次,免得清掉下一轮等待的 wake。
      const finish = (result: { code?: string; woken?: true }) => {
        if (finished) return
        finished = true
        unsubscribe()
        task.wake = undefined
        task.ctrl.signal.removeEventListener("abort", onAbort)
        resolve(result)
      }
      const done = (code?: string) => finish(code ? { code } : {})
      const onAbort = () => done("cancelled")
      task.ctrl.signal.addEventListener("abort", onAbort, { once: true })
      const unsubscribe = deps.subscribe(task.runId, (ev) => {
        if (!alive(task)) return
        if (ev.event === "error") return done(sseErrorCode(ev.data))
        if (terminalEventName(ev)) return done()
        if (ev.event === "job.started" || ev.event === "job.running")
          publish(task.directory, task.runId, { job: { status: "running" }, delivery: { status: "pending" } })
      })
      task.wake = () => finish({ woken: true })
    })
  }

  return {
    pendingSessions() {
      return [...new Set([...inflight.keys()].flatMap(key => states.get(key)?.sessionID ? [states.get(key)!.sessionID!] : []).concat(awaitingRuns().map(run => run.sessionID)))]
    },
    /** 开始(或加入在途的)交付。origin 只由已受理的第一方 dispatch 传入;先写者胜。 */
    track(input: { directory: string; runId: string; origin?: CloudRunOrigin }) {
      if (input.origin) {
        const recorded = recordRunOrigin(input.directory, input.runId, input.origin)
        if (!recorded.ok) deps.log(`cloud-run-tracker: origin of ${input.runId} not recorded: ${recorded.reason}`)
      }
      start(input.directory, input.runId)
    },
    /** 启动时与登录身份变化后:接着取待取清单里当前账户的 run(在途的不动)。 */
    resume() {
      const account = deps.account()
      if (!account) return
      for (const run of pendingRuns())
        if (run.account === account && !inflight.has(keyOf(run.directory, run.runId))) start(run.directory, run.runId)
    },
    /** tracker 之外落盘的同一个 run(cloud-save-run IPC):同一条「先记进清单再交出」。tracker 自己的交付已在内部调过。 */
    awaitAdmission,
    /** 启动时调一次:上次退出前已落盘、还没被会话受理的 run 再交一次(只重推回流,不重下)。 */
    replayAwaitingAdmission() {
      for (const run of awaitingRuns()) deps.ready(run)
    },
    /** 会话答复了这次回流(admitted = 已投进;missing = 会话已不在):从待会话受理清单里去掉。elsewhere 不调。 */
    admissionSettled(directory: string, runId: string) {
      const runs = awaitingRuns()
      const kept = runs.filter((run) => run.directory !== directory || run.runId !== runId)
      if (kept.length !== runs.length) deps.awaiting.write(kept)
    },
    /** 时间线「重新下载」:与自动交付共用同一单飞;在途时只叫醒正在等的那一步。 */
    retry(directory: string, runId: string) {
      start(directory, runId)
    },
    /** 面板单件下载成功后:对上次列出的完整集合重跑现盘复核并广播。没列成功过 = 无从判定,不广播。 */
    async reverify(directory: string, runId: string) {
      const key = keyOf(directory, runId)
      const ids = listed.get(key)
      if (!ids || inflight.has(key)) return
      const identity = deps.identity()
      const failure = await verifyLocal(directory, runId, ids)
      if (inflight.has(key) || deps.identity() !== identity) return
      publish(directory, runId, { delivery: failure ? { status: "failed", failure } : { status: "saved" } })
    },
    isDelivering(directory: string, runId: string) {
      return inflight.has(keyOf(directory, runId))
    },
    get(directory: string, runId: string): CloudRunState | null {
      return states.get(keyOf(directory, runId)) ?? null
    },
    /** main/index.ts 的 onChanged(续期与换号都会触发)。身份代没变 = 续期,什么都不做。 */
    onAuthChanged() {
      const identity = deps.identity()
      for (const task of [...inflight.values()]) {
        if (task.identity === identity) continue
        task.ctrl.abort()
        inflight.delete(task.key)
        states.delete(task.key)
        listed.delete(task.key)
      }
    },
  }
}

/** 完整集合逐件现盘 sha256 复核(verifyArtifact);第一件不通过的即交付失败。 */
async function verifyLocal(directory: string, runId: string, ids: string[]): Promise<CloudRunDeliveryFailure | undefined> {
  for (const artifactId of ids) {
    const checked = await verifyArtifact(directory, runId, artifactId)
    if (!checked.ok)
      return {
        scope: "verify",
        artifactId,
        code: checked.reason === "artifact not found" || checked.reason === "no manifest for run" ? "not-registered" : "unreadable",
      }
    if (checked.entry.local.state === "mismatch") return { scope: "verify", artifactId, code: "sha256-mismatch" }
    if (checked.entry.local.state === "missing") return { scope: "verify", artifactId, code: "missing" }
  }
  return undefined
}

function jobOf(status: CloudJobStatus): CloudRunState["job"] {
  const result = status.result
  const failureCode = result && typeof result === "object" ? (result as { failure_code?: unknown }).failure_code : undefined
  const code = typeof failureCode === "string" && CLASSIFICATION_CODE.test(failureCode) ? failureCode : status.reason
  return { status: status.status, ...(code ? { code } : {}) }
}

// codepuppy-cloud-events 的 error 帧:{ status: 401 | 404 } 或 { reason }。
function sseErrorCode(data: unknown): string {
  const record = data && typeof data === "object" ? (data as { status?: unknown; reason?: unknown }) : {}
  if (record.status === 401) return "unauthorized"
  if (record.status === 404) return "not-found"
  return typeof record.reason === "string" ? record.reason : "network"
}
