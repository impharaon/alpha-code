// REQ-234 `#1529`(基线 §2.6)—— main 侧的重载**请求方与记录方**。执行者只有一个:ext 进程内的调度器(C3)。
//
// main 在这里做三件事,不多:
//   · 分配 generation、记下「谁、为什么、对哪个作用域」要重载,经 parentPort 发 `codepuppy.reload.request`;
//   · 收 `codepuppy.reload.report`,记结局(reloaded / failed / waiting);
//   · sidecar ready 时把仍未 reloaded 的 generation **原样重发**(幂等;ext 的队列随进程消失)。
// 状态不持久化:main 重启 ⇒ 记录清空,hub-view 的即时核验说了算(§2.5)。
//
// 「待重载」的原因从这里取(hub-view 只在**即时核验没过**时才问):
//   覆盖该目录的最新在途 generation —— 没有报告 / waiting ⇒ reload-waiting;failed ⇒ reload-failed。
//   覆盖 = global 覆盖一切目录;{ directory } 只覆盖同一目录。
//   某个 generation 报 reloaded ⇒ 它与它之前、被它覆盖的在途 generation 一并退场(一次成功的 dispose
//   会装载当时盘上的一切,之前排的请求的目的已经达到)。

import {
  buildReloadRequest,
  isReloadOrigin,
  parseReloadItems,
  parseReloadScope,
  type HubStateReason,
  type ReloadItem,
  type ReloadOrigin,
  type ReloadOutcome,
  type ReloadReportMessage,
  type ReloadRequestMessage,
  type ReloadScope,
} from "../../../ext/host/main/codepuppy-sidecar-messages"
import { syncExplicitConfig } from "./engine-explicit-config"

export type { ReloadOrigin } from "../../../ext/host/main/codepuppy-sidecar-messages"

/** DESIGN-v033-core-reliability §4.4:强制只属于用户的「立即重载」;其他来源一律等会话空闲。 */
export type ReloadRequestInput =
  | { origin: "user-reload-now"; scope: ReloadScope; items: ReloadItem[]; reason: string; force: true }
  | { origin: Exclude<ReloadOrigin, "user-reload-now">; scope: ReloadScope; items: ReloadItem[]; reason: string; force?: never }

/** IPC `ext-reload-request` 的严格解码:来源必填且认识;force 只能搭配 user-reload-now,且它必须带 force。 */
export function reloadRequestFromIpc(raw: unknown): { ok: true; request: ReloadRequestInput } | { ok: false; reason: string } {
  const invalid = { ok: false as const, reason: "Invalid reload request" }
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return invalid
  const input = raw as Record<string, unknown>
  const scope = parseReloadScope(input.scope)
  const items = parseReloadItems(input.items)
  if (!scope || !items || typeof input.reason !== "string" || !isReloadOrigin(input.origin)) return invalid
  if (input.origin === "user-reload-now")
    return input.force === true ? { ok: true, request: { origin: input.origin, scope, items, reason: input.reason, force: true } } : invalid
  if (input.force !== undefined) return invalid
  return { ok: true, request: { origin: input.origin, scope, items, reason: input.reason } }
}

/** 一个作用域里一个已装包的指纹:组件 ID → 种类、摘要、启停。 */
export type LedgerPackage = { packageId: string; components: { id: string; kind: string; digest: string; enabled: boolean }[] }

/**
 * 账本提交前后的差集(§4.4):只含新增、移除、摘要或启停有变的包 ID 及其变了的组件 ID;没变就是空,不发请求。
 * `rebuild`:差集里有云条目,或已装技能的内容变了(两侧都在、摘要不同)⇒ 需要非强制重建 Location;
 * 其余(技能增删启停、agent / command / MCP)经热层与托管收敛就地生效。
 */
export function ledgerDelta(before: readonly LedgerPackage[], after: readonly LedgerPackage[]): { items: string[]; rebuild: boolean } {
  const items: string[] = []
  let rebuild = false
  const was = new Map(before.map((pkg) => [pkg.packageId, pkg]))
  const now = new Map(after.map((pkg) => [pkg.packageId, pkg]))
  for (const packageId of new Set([...was.keys(), ...now.keys()])) {
    const old = new Map((was.get(packageId)?.components ?? []).map((part) => [part.id, part]))
    const next = new Map((now.get(packageId)?.components ?? []).map((part) => [part.id, part]))
    const changed = [...new Set([...old.keys(), ...next.keys()])].filter((id) => {
      const a = old.get(id), b = next.get(id)
      return !a || !b || a.kind !== b.kind || a.digest !== b.digest || a.enabled !== b.enabled
    })
    if (!changed.length) continue
    for (const id of [packageId, ...changed]) if (!items.includes(id)) items.push(id)
    for (const id of changed) {
      const a = old.get(id), b = next.get(id)
      if (a?.kind === "cloud" || b?.kind === "cloud" || (a && b && b.kind === "skill" && a.digest !== b.digest)) rebuild = true
    }
  }
  return { items, rebuild }
}

/** 一个已装包图的组件 ID;`projectPath` 缺席 = 全局安装(与账本 `effect.projectPath` 同一个 realpath)。 */
export type ScopedPackageGraph = { packageId: string; projectPath?: string; componentIds: readonly string[] }

/**
 * §4.4「已装包的技能内容变更」(#1919 R1):链接安装的包原样重装(清单没变,账本无差集)是盘上技能内容进引擎的唯一入口。
 * 按包实际所在的作用域非强制重建 Location;条目只取该作用域里这个包图的包 ID 与组件 ID,读不到包图时只剩包 ID。
 */
export function skillContentReload(packageId: string, scope: "global" | { project: string }, graphs: readonly ScopedPackageGraph[]): ReloadRequestInput {
  const projectPath = scope === "global" ? undefined : scope.project
  const graph = graphs.find(graph => graph.packageId === packageId && graph.projectPath === projectPath)
  const itemScope = projectPath === undefined ? "global" as const : "project" as const
  return {
    origin: "skill-content",
    scope: projectPath === undefined ? "global" : { directory: projectPath },
    items: [packageId, ...(graph?.componentIds ?? [])].map(id => ({ id, scope: itemScope })),
    reason: `relinked package content ${packageId}`,
  }
}

type GenerationRecord = {
  generation: number
  origin: ReloadOrigin
  scope: ReloadScope
  items: ReloadItem[]
  reason: string
  force: boolean
  /** 只有宿主代码(origin host-code)为 true:重载完成后经重启队列重启引擎。 */
  restartEngine: boolean
  applying?: boolean
  requestedAt: number
  reportedAt?: number
  outcome?: ReloadOutcome
  error?: string
}

/** 交给 main 的连接器收敛输入;条目 → 包 / 组件目标的映射在 main 侧按账本做(package-mcp-activation.ts)。 */
export type PackageMcpConvergence = { phase: "engine-ready"; directory?: string } | { phase: "reload"; items: readonly ReloadItem[] }

export type ReloadCoordinator = {
  /** 记一笔并(sidecar 在时)立即发出。返回分配的 generation。 */
  request(input: ReloadRequestInput): { generation: number }
  /** ext 的报告。未知 generation ⇒ 记一行、忽略。 */
  receiveReport(report: ReloadReportMessage): void
  locationReady(directory: string): void
  /** sidecar ready:接上发送口,重发全部在途 generation。返回**这一次**连接的断开函数(sidecar 退出时调):
   *  在途的保留(下一次 attach 重发),它们已收到的 waiting/failed 作废;晚到的旧连接断开不影响新连接。 */
  attach(post: (message: ReloadRequestMessage) => void): (reason: string) => void
  /** 覆盖 `directory` 的在途重载给出的原因;没有在途 ⇒ undefined。 */
  pendingFor(directory: string, itemID?: string): HubStateReason | undefined
}

function covers(scope: ReloadScope, directory: string): boolean {
  return scope === "global" || scope.directory === directory
}

function coversScope(outer: ReloadScope, inner: ReloadScope): boolean {
  return outer === "global" || (inner !== "global" && inner.directory === outer.directory)
}

function describeScope(scope: ReloadScope): string {
  return scope === "global" ? "global" : `directory ${scope.directory}`
}

export function createReloadCoordinator(deps: {
  log: (line: string) => void
  /** 任何会改变「待重载」原因的事件之后调用(hub-view 据此推 `ext-hub-view-changed`)。 */
  onChange: () => void
  /** 宿主代码变更:ext 报 reloaded(各 Location 已空闲)之后重启引擎。 */
  restartEngine?: () => Promise<boolean>
  /** #1994 §4.3.2:engine-ready = 本代引擎绑定全部适用连接器;reload 只带该代的条目(没有条目的重载不调用)。 */
  applyPackageMcp?: (convergence: PackageMcpConvergence) => Promise<void>
  now?: () => number
}): ReloadCoordinator {
  const now = deps.now ?? Date.now
  const inFlight = new Map<number, GenerationRecord>()
  let seq = 0
  let restarting: Promise<void> | undefined
  let post: ((message: ReloadRequestMessage) => void) | undefined
  let detachedBecause: string | undefined = "engine not running"

  const send = (record: GenerationRecord) => {
    if (!post || record.applying) return
    // 这次重载要读到 main 刚提交的东西:先把显式文件按盘上的输入写好(engine-explicit-config.ts)。写不成照旧发,监听会再追。
    try {
      syncExplicitConfig()
    } catch (error) {
      deps.log(`reload: generation ${record.generation}: the engine config file could not be brought up to date first: ${String(error)}`)
    }
    try {
      post(
        buildReloadRequest({
          generation: record.generation,
          origin: record.origin,
          scope: record.scope,
          items: record.items,
          reason: record.reason,
          force: record.force,
        }),
      )
    } catch (error) {
      deps.log(`reload: generation ${record.generation} could not be posted to the engine: ${String(error)}`)
    }
  }

  const coordinator: ReloadCoordinator = {
    request(input) {
      const record: GenerationRecord = {
        generation: ++seq,
        origin: input.origin,
        scope: input.scope,
        items: input.items,
        reason: input.reason,
        force: input.force === true,
        // 覆盖一个还在等的宿主代码代(例如用户「立即重载」越过等待)⇒ 这一代也带着它的重启。
        restartEngine: input.origin === "host-code" || [...inFlight.values()].some(
          (other) => other.restartEngine && !other.applying && coversScope(input.scope, other.scope),
        ),
        requestedAt: now(),
      }
      inFlight.set(record.generation, record)
      deps.log(
        `reload: generation ${record.generation} requested by ${record.origin} (${describeScope(record.scope)}${record.force ? ", force" : ""}) — ${record.reason}`,
      )
      send(record)
      deps.onChange()
      return { generation: record.generation }
    },

    receiveReport(report) {
      const record = inFlight.get(report.generation)
      if (!record) {
        deps.log(`reload: report for unknown generation ${report.generation} (${report.outcome}) ignored`)
        return
      }
      if (record.applying) return
      if (restarting) {
        void restarting.then(() => { if (inFlight.has(report.generation)) coordinator.receiveReport(report) })
        return
      }
      if (report.outcome === "reloaded" && record.restartEngine) {
        // ext has checked every instance idle (or honored force) and disposed it. Host code only takes
        // effect in a fresh engine; keep these requests pending until it is ready.
        const covered = [...inFlight.values()]
        for (const other of covered) {
          other.applying = true
          other.outcome = "waiting"
          delete other.error
        }
        restarting = (async () => {
          const ok = await deps.restartEngine?.().catch(() => false)
          for (const other of covered) {
            delete other.applying
            if (ok) inFlight.delete(other.generation)
            else {
              other.restartEngine = true
              other.outcome = "failed"
              other.error = "engine restart for host code failed"
            }
          }
          deps.onChange()
        })().finally(() => { restarting = undefined })
        deps.onChange()
        return
      }
      record.reportedAt = now()
      record.outcome = report.outcome
      record.error = report.error
      deps.log(
        `reload: generation ${record.generation} reported ${report.outcome}` +
          (report.error ? ` — ${report.error}` : "") +
          ` after ${record.reportedAt - record.requestedAt}ms`,
      )
      if (report.outcome === "reloaded") {
        if (record.items.length) void deps.applyPackageMcp?.({ phase: "reload", items: record.items }).catch(() => deps.log("reload: package connectors could not be reapplied"))
        for (const other of [...inFlight.values()])
          if (other.generation <= record.generation && coversScope(record.scope, other.scope)) inFlight.delete(other.generation)
      }
      deps.onChange()
    },

    locationReady(directory: string) {
      // #2000 F3:一个目录就绪只把连接器绑到这个目录;已在跑的别的目录不重复收敛(装 / 删包仍经 reload 与 engine-ready 到全部目录)。
      void deps.applyPackageMcp?.({ phase: "engine-ready", directory }).catch(() => deps.log(`reload: package connectors could not be bound for Location ${directory}`))
    },

    attach(next) {
      post = next
      detachedBecause = undefined
      // Runtime bindings belong to this engine generation, even when main has no pending install/reload.
      void deps.applyPackageMcp?.({ phase: "engine-ready" }).catch(() => deps.log("reload: package connectors could not be bound after engine ready"))
      for (const record of [...inFlight.values()].sort((a, b) => a.generation - b.generation)) send(record)
      if (inFlight.size > 0) deps.log(`reload: engine ready — re-sent ${inFlight.size} pending generation(s)`)
      deps.onChange()
      return (reason) => {
        if (post !== next) return
        post = undefined
        detachedBecause = reason
        for (const record of inFlight.values()) {
          delete record.outcome
          delete record.error
          delete record.reportedAt
        }
        deps.onChange()
      }
    },

    pendingFor(directory, itemID) {
      let latest: GenerationRecord | undefined
      for (const record of inFlight.values())
        if (covers(record.scope, directory) && (!itemID || record.items.some((item) => item.id === itemID)) && (!latest || record.generation > latest.generation)) latest = record
      if (!latest) return
      if (latest.outcome === "failed") return { code: "reload-failed", ...(latest.error ? { detail: latest.error } : {}) }
      if (latest.outcome === "waiting") return { code: "reload-waiting", ...(latest.error ? { detail: latest.error } : {}) }
      return { code: "reload-waiting", detail: detachedBecause ?? "queued" }
    },
  }
  return coordinator
}
