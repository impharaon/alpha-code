// reload-scheduler — REQ-234 `#1531`(基线 §2.6,不变量 I5):引擎重载的**唯一执行者**。
//
// 一个引擎进程一份(`#1665` I2:OpenCode 2 给每个 Location 各求值一次 ext 模块,所以它挂在 plugin.ts 的进程级单例上,
// 不靠模块缓存)。三类来源都进同一个队列:
//   ① codepuppy_reload(进程内,无 generation,不向 main 报告);
//   ② main 经 parentPort 发来的 `codepuppy.reload.request`(定制中心按钮、安装体、信任门 / 外部导入,带 generation);
//   ③ 用户在定制中心点「现在重载」= ② 带 `force`。
//
// OpenCode 2 的事实(`#1665` 开工实测,2.x CLI + 最小插件 + 本地模型桩,临时 HOME/XDG):
//   · `POST /api/location/reload` 重建**全部**已加载的 Location(不是某一个目录),并取消所有待答的审批与表单
//     (被取消的工具调用记成 `aborted: Interaction cancelled because the location shut down`);
//   · `GET /api/session/active` 是**进程级**的:列出本进程所有前台运行的会话(`{ <sessionID>: { type: "running" } }`,
//     不在里面 = 不活跃);卡在审批上的会话**在**里面。
// 所以 v1 的「按实例查、按实例 dispose」收成一条:相关实例 = 已登记的全部目录;忙闲问一次进程级的 active;重载打一次
// `location/reload`,覆盖队列里的全部请求。
//
// 决定规则(I5,语义不变):
//   · { directory } 而该目录此刻没有加载着的实例 ⇒ 下一次加载自然读到盘上的新东西 ⇒ 直接算 reloaded,不去重载。
//   · 问 active(引擎本进程的权威,不靠事件流的快照 / 重放)。**查不到(超时 / 错误 / 形状不对 / 还没有进程内引擎)
//     ⇒ 本轮零重载**,`force` 也不例外 —— 查不到不等于空闲。
//   · 有会话在跑且不是 force ⇒ 零重载,等下一次会话事件再判(重载会取消任何一个会话里开着的审批卡,所以等的是全进程)。
//   · 全部明确空闲(或 force)⇒ **再查一次**(把「查到重载」的窗口压到一次进程内往返;这一次也不许查不到)
//     ⇒ 恰好一次 `location/reload` ⇒ 向 main 逐个 generation 报 reloaded。
//   · 重载应答丢失或报错 ⇒ 先核实所有已登记 Location 是否已重建(新 token ready 或已注销):
//     已重建 ⇒ 报 reloaded(绝不发第二次 POST);重建中 ⇒ 等 ready 后报 reloaded;仍未明 ⇒ 报一次 failed 并移出队列,
//     绝不自动重发第二次 POST(I-46:效果未明的操作不自动重试,交由 extensions 的 `Loads` 留作未载入或由下一次明确请求决定);
//     若之后迟到完成全部重建则补报 reloaded。绝不降级成「可用」。
//   · 一直忙(> 5 分钟):只记一行日志,继续等 —— 不打断(约束 4);用户要立刻生效走 force。
//
// 凭据恢复(DESIGN-v033-core-reliability §4.6):origin credential-recovery 的请求在没有已就绪(ready)的 Location 时不报完成 ——
// 冷启动首个 Location 的配置装载早于它的登记,已经用空表装完了;记作待办,第一个 ready 到来再按上面的规则重载一次。
// 活动查询未知时不靠事件叫醒(可能永远不来):有界自己重试,连续 MAX_FAILURES 次仍未知 ⇒ 报 failed 并给具名原因。
//
// 实例登记:每个 Location 的 ext `setup` 登记 { directory, token };**只因该 setup 返回的 Cleanup 注销**,且只注销
// 自己那一份(重建时新 setup 与旧 Cleanup 的先后不定)。登记接口缺口:引擎没有「暂停会话准入」,两次查空闲与重载之间
// 仍可能有新回合被准入(基线 §2.6 登记在案,本模块不假装覆盖)。
//
// 报给 main 的 `error` 文本会原样出现在定制中心(只进 title),所以只写给人看的短句,不放异常原文与内部细节;
// 细节进本进程日志。

import type { ReloadOrigin, ReloadOutcome, ReloadScope } from "../host/main/codepuppy-sidecar-messages"
import type { EngineFetch } from "../host/main/in-process-engine"

/** 进程内调用的结果:非 2xx 记 `error.status`;2xx 时 `data` 是响应体(204 为 null)。 */
export type EngineResponse = { data?: unknown; error?: { status: number } }
export type EngineRequest = (method: "GET" | "POST", path: string) => Promise<EngineResponse>

/**
 * `#1665` I1:经 sidecar 发布的进程内 fetch 进引擎(围栏下连不上自己的回环端口,`#1531`)。目录只用请求头
 * `x-opencode-directory` 指定(2.x 不读 `?directory=`);**不带口令** —— L5 发布的 fetch 自己补 Basic,
 * ext 不再读 `OPENCODE_SERVER_PASSWORD`。fetch reject 原样抛给调用方,由它按失败处理。
 */
export function inProcessEngineRequest(engineFetch: EngineFetch, directory: string): EngineRequest {
  return async (method, path) => {
    const response = await engineFetch(
      new Request(new URL(path, "http://codepuppy-engine.invalid"), {
        method,
        headers: { "x-opencode-directory": encodeURIComponent(directory) },
      }),
    )
    if (!response.ok) return { error: { status: response.status } }
    if (response.status === 204) return { data: null }
    return { data: await response.json() }
  }
}

export type ReloadRequestInput = {
  /** main 的代际;进程内请求没有。 */
  generation?: number
  /** main 的请求来源;进程内请求没有。 */
  origin?: ReloadOrigin
  scope: ReloadScope
  reason: string
  force?: boolean
}

export type ReloadReport = { generation: number; scope: ReloadScope; outcome: ReloadOutcome; directories: string[]; error?: string }

export type ReloadScheduler = {
  /** token = 登记方自己的身份;同目录重建后,旧 Cleanup 迟到的注销不得注销新的那一份。 */
  register(directory: string, token: object): void
  unregister(directory: string, token: object): void
  /** 该 Location 的 setup 走完了(与 hubBridge.locationReady 同处调用)。 */
  ready(directory: string, token: object): void
  request(input: ReloadRequestInput): void
  /** 一轮执行结束了(`session.execution.succeeded` / `failed` / `interrupted`)或别的值得重判的时刻。 */
  poke(): void
  /** 当前一轮判定(含它触发的后续轮)全部结束。 */
  settled(): Promise<void>
}

type Queued = { generation?: number; origin?: ReloadOrigin; scope: ReloadScope; reason: string; force: boolean; since: number }
type UnconfirmedReload = { members: Queued[]; before: Map<string, object>; directories: string[]; reportedFailed: boolean }

const STATUS_TIMEOUT_MS = 3_000
/** After an unknown read-only status check, when the scheduler checks again by itself (a busy engine waits for session events). */
const RETRY_DELAY_MS = 1_000
const MAX_FAILURES = 3
const LONG_WAIT_MS = 5 * 60 * 1000
const UNAVAILABLE = "engine status unavailable — restart the app if this persists"
const UNAVAILABLE_GAVE_UP = `engine status unavailable ${MAX_FAILURES} times — use reload now or restart the app`
const RELOAD_FAILED = "reload failed — use reload now or restart the app"
const RELOAD_UNCONFIRMED = "reload outcome unconfirmed — use reload now or restart the app"

export function createReloadScheduler(deps: {
  /** 进程内引擎;sidecar 在 `start()` 的 Transform 里同步发布,ext 只在 setup 之后取(I1 第 3 条)。 */
  engine: () => EngineFetch | undefined
  report: (report: ReloadReport) => void
  log: (line: string) => void
  error: (line: string) => void
  statusTimeoutMs?: number
  retryDelayMs?: number
  now?: () => number
}): ReloadScheduler {
  const statusTimeoutMs = deps.statusTimeoutMs ?? STATUS_TIMEOUT_MS
  const retryDelayMs = deps.retryDelayMs ?? RETRY_DELAY_MS
  const now = deps.now ?? Date.now
  const instances = new Map<string, object>()
  const readyInstances = new Map<string, object>()
  let queue: Queued[] = []
  let unconfirmed: UnconfirmedReload | undefined
  const reloadedGenerations = new Set<number>()
  let unknowns = 0
  let heldLogged = false
  let running: Promise<void> | undefined
  let again = false
  const lastWaiting = new Map<number, string>()
  let longWaitLogged: Queued | undefined
  let retry: ReturnType<typeof setTimeout> | undefined
  /** An unknown read-only status check is re-checked without waiting for an event that may never come. */
  function retryLater() {
    if (retry) return
    retry = setTimeout(() => {
      retry = undefined
      if (queue.length > 0) tick()
    }, retryDelayMs)
    ;(retry as { unref?: () => void }).unref?.()
  }

  /** Directories from `before` that do not yet have a new ready Location instance. */
  function unbuiltDirectories(before: Map<string, object>): string[] {
    const unbuilt: string[] = []
    for (const [directory, previous] of before) {
      const current = instances.get(directory)
      if (current === undefined || current === previous || readyInstances.get(directory) !== current) {
        unbuilt.push(directory)
      }
    }
    return unbuilt
  }

  /**
   * Whether a reload whose connection broke off has already taken effect on every directory.
   * A directory that is no longer registered and has no new ready instance was NOT rebuilt.
   */
  function reloadEffect(before: Map<string, object>): "applied" | "applying" | "unclear" {
    let sawRebuilding = false
    for (const [directory, previous] of before) {
      const current = instances.get(directory)
      if (current === undefined || current === previous) return "unclear"
      if (readyInstances.get(directory) !== current) sawRebuilding = true
    }
    return sawRebuilding ? "applying" : "applied"
  }

  function rememberReloaded(members: Queued[]) {
    for (const member of members) {
      if (member.generation !== undefined) reloadedGenerations.add(member.generation)
    }
  }

  function settleUnconfirmed(fromUnregister = false): boolean {
    if (!unconfirmed) return false
    const effect = reloadEffect(unconfirmed.before)
    if (effect === "applied") {
      const done = unconfirmed
      unconfirmed = undefined
      rememberReloaded(done.members)
      reportAll(done.members, "reloaded", done.directories)
      settle(done.members)
      return true
    }
    if (fromUnregister && !unconfirmed.reportedFailed && effect !== "applying") {
      const failedDirs = unbuiltDirectories(unconfirmed.before)
      unconfirmed.reportedFailed = true
      reportAll(
        unconfirmed.members,
        "failed",
        failedDirs.length > 0 ? failedDirs : unconfirmed.directories,
        RELOAD_UNCONFIRMED,
      )
      return true
    }
    return false
  }

  /** 进程级 active 会话数;查不到 ⇒ "unknown"。 */
  async function busy(call: EngineRequest): Promise<number | "unknown"> {
    let timer: ReturnType<typeof setTimeout> | undefined
    try {
      const response = await Promise.race([
        call("GET", "/api/session/active"),
        new Promise<never>((_, reject) => {
          timer = setTimeout(() => reject(new Error(`timed out after ${statusTimeoutMs}ms`)), statusTimeoutMs)
        }),
      ])
      if (response.error) throw new Error(`HTTP ${response.error.status}`)
      const active = (response.data as { data?: unknown } | null | undefined)?.data
      if (!active || typeof active !== "object" || Array.isArray(active)) throw new Error("active sessions unreadable")
      return Object.keys(active).length
    } catch (error) {
      deps.error(`[@codepuppy/ext] reload: engine session activity unknown — ${error instanceof Error ? error.message : String(error)}`)
      return "unknown"
    } finally {
      clearTimeout(timer)
    }
  }

  function reportAll(members: Queued[], outcome: ReloadOutcome, directories: string[], error?: string) {
    for (const member of members) {
      if (member.generation === undefined) continue
      if (outcome === "waiting") {
        // 同一条原因不重复报(每个会话事件都会重判一次)。
        if (lastWaiting.get(member.generation) === error) continue
        lastWaiting.set(member.generation, error ?? "")
      } else lastWaiting.delete(member.generation)
      deps.report({ generation: member.generation, scope: member.scope, outcome, directories, ...(error ? { error } : {}) })
    }
  }

  function settle(members: Queued[]) {
    const done = new Set(members)
    queue = queue.filter((item) => !done.has(item))
    if (longWaitLogged && done.has(longWaitLogged)) longWaitLogged = undefined
  }

  async function runOnce(): Promise<void> {
    // 凭据恢复:还没有就绪的 Location ⇒ 留在队列里、不报,第一个 ready 再判。
    const held = readyInstances.size === 0 ? queue.filter((item) => item.origin === "credential-recovery") : []
    if (held.length > 0 && !heldLogged) {
      heldLogged = true
      deps.log(`[@codepuppy/ext] reload: credential recovery waits for the first ready Location`)
    }
    if (held.length === 0) heldLogged = false
    const candidates = queue.filter((item) => !held.includes(item))
    // 目录没加载 ⇒ 下一次加载读到新状态,直接结束(不为一个不存在的实例去重建全部 Location)。
    const unloaded = candidates.filter((item) => item.scope !== "global" && !instances.has(item.scope.directory))
    for (const item of unloaded)
      deps.log(`[@codepuppy/ext] reload: nothing loaded for ${item.scope === "global" ? "any directory" : item.scope.directory} — the next load reads the new state (${item.reason})`)
    rememberReloaded(unloaded)
    reportAll(unloaded, "reloaded", [])
    settle(unloaded)
    const members = queue.filter((item) => !held.includes(item))
    if (members.length === 0) return
    const directories = [...instances.keys()]
    const reasons = [...new Set(members.map((member) => member.reason))].join("; ")
    if (directories.length === 0) {
      deps.log(`[@codepuppy/ext] reload: nothing loaded for any directory — the next load reads the new state (${reasons})`)
      rememberReloaded(members)
      reportAll(members, "reloaded", [])
      settle(members)
      return
    }
    const force = members.some((member) => member.force)
    const engine = deps.engine()
    if (!engine) {
      deps.error(`[@codepuppy/ext] reload: zero reload — no in-process engine in this host${force ? " (force does not override this)" : ""}`)
      reportAll(members, "waiting", directories, UNAVAILABLE)
      return
    }
    const call = inProcessEngineRequest(engine, directories[0]!)
    for (const pass of [1, 2]) {
      const seen = await busy(call)
      if (seen === "unknown") {
        deps.error(`[@codepuppy/ext] reload: zero reload — engine session activity unknown${force ? " (force does not override this)" : ""}`)
        unknowns += 1
        if (unknowns >= MAX_FAILURES) {
          unknowns = 0
          deps.error(`[@codepuppy/ext] reload: engine session activity unknown ${MAX_FAILURES}x — giving up (${reasons})`)
          reportAll(members, "failed", directories, UNAVAILABLE_GAVE_UP)
          settle(members)
          return
        }
        reportAll(members, "waiting", directories, UNAVAILABLE)
        retryLater()
        return
      }
      unknowns = 0
      if (!force && seen > 0) {
        const first = members[0]!
        if (now() - first.since > LONG_WAIT_MS && longWaitLogged !== first) {
          longWaitLogged = first
          deps.log(`[@codepuppy/ext] reload: still waiting after 5 minutes — ${seen} session(s) busy (${reasons})`)
        }
        if (pass === 2) deps.log(`[@codepuppy/ext] reload: a session became busy between the two status checks — waiting again`)
        reportAll(members, "waiting", directories, `${seen} session(s) busy`)
        return
      }
    }
    const before = new Map(directories.map((dir) => [dir, instances.get(dir)!]))
    if (unconfirmed && !unconfirmed.reportedFailed) {
      const failedDirs = unbuiltDirectories(unconfirmed.before)
      reportAll(
        unconfirmed.members,
        "failed",
        failedDirs.length > 0 ? failedDirs : unconfirmed.directories,
        RELOAD_UNCONFIRMED,
      )
    }
    unconfirmed = undefined
    let result: EngineResponse
    try {
      result = await call("POST", "/api/location/reload")
    } catch (error) {
      const effect = reloadEffect(before)
      if (effect === "applied") {
        deps.log(`[@codepuppy/ext] reload: response lost after all ${directories.length} director${directories.length === 1 ? "y" : "ies"} rebuilt — reporting reloaded (${reasons})`)
        rememberReloaded(members)
        reportAll(members, "reloaded", directories)
        settle(members)
        return
      }
      settle(members)
      if (effect === "applying") {
        unconfirmed = { members, before, directories, reportedFailed: false }
        deps.log(`[@codepuppy/ext] reload: response lost while Locations are rebuilding — waiting for ready without re-posting (${reasons})`)
        return
      }
      const failedDirs = unbuiltDirectories(before)
      unconfirmed = { members, before, directories, reportedFailed: true }
      deps.error(`[@codepuppy/ext] reload: location reload outcome unconfirmed — ${error instanceof Error ? error.message : String(error)}`)
      reportAll(members, "failed", failedDirs.length > 0 ? failedDirs : directories, RELOAD_UNCONFIRMED)
      return
    }
    if (result.error) {
      const failedDirs = unbuiltDirectories(before)
      deps.error(`[@codepuppy/ext] reload: engine returned HTTP ${result.error.status} (${reasons})`)
      reportAll(members, "failed", failedDirs.length > 0 ? failedDirs : directories, RELOAD_FAILED)
      settle(members)
      return
    }
    rememberReloaded(members)
    deps.log(`[@codepuppy/ext] reload executed for ${directories.length} loaded director${directories.length === 1 ? "y" : "ies"}${force ? " (forced)" : ""} — ${reasons}`)
    reportAll(members, "reloaded", directories)
    settle(members)
  }

  function tick() {
    if (running) {
      again = true
      return
    }
    running = (async () => {
      try {
        do {
          again = false
          if (queue.length > 0) await runOnce()
        } while (again)
      } catch (error) {
        deps.error(`[@codepuppy/ext] reload scheduler failed: ${error instanceof Error ? error.message : String(error)}`)
      } finally {
        running = undefined
      }
    })()
  }

  return {
    register(directory, token) {
      // 不在这里重判:登记发生在该 Location 自己的 setup 里,此刻它还没加载完(同目录重建的新一份也还没就绪)。
      instances.set(directory, token)
      if (readyInstances.get(directory) !== token) readyInstances.delete(directory)
    },
    unregister(directory, token) {
      if (instances.get(directory) === token) instances.delete(directory)
      if (readyInstances.get(directory) === token) readyInstances.delete(directory)
      settleUnconfirmed(true)
    },
    ready(directory, token) {
      if (instances.get(directory) !== token) return
      readyInstances.set(directory, token)
      settleUnconfirmed()
      if (queue.length > 0) tick()
    },
    request(input) {
      // main 在 sidecar ready 时会重发全部在途代际:同一 generation 只排一次(幂等),已发送且未明/已生效的绝不重发。
      if (input.generation !== undefined) {
        if (reloadedGenerations.has(input.generation)) {
          deps.report({
            generation: input.generation,
            scope: input.scope === "global" ? "global" : { directory: input.scope.directory },
            outcome: "reloaded",
            directories: [...instances.keys()],
          })
          return
        }
        if (unconfirmed?.members.some((item) => item.generation === input.generation)) {
          settleUnconfirmed()
          return
        }
        if (queue.some((item) => item.generation === input.generation)) return tick()
      }
      queue.push({
        ...(input.generation !== undefined ? { generation: input.generation } : {}),
        ...(input.origin !== undefined ? { origin: input.origin } : {}),
        scope: input.scope === "global" ? "global" : { directory: input.scope.directory },
        reason: input.reason,
        force: input.force === true,
        since: now(),
      })
      tick()
    },
    poke() {
      if (queue.length > 0) tick()
    },
    async settled() {
      while (running) await running
    },
  }
}
