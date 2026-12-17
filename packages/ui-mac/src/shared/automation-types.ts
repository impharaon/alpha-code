// 自动化(定时任务)实体 —— REQ-021 全期共用形状。本机运行一律用自动档助手(owner 2026-12-09),任务里不存档位。
// 落盘:<current-environment-root>/automations/<id>.json(main/codepuppy-automations.ts);运行记录写目标项目
// .codepuppy/runs/auto-<id>-<ts>/(ADR-019 schema)。跨 bundle 共享类型与默认值,载体消费 schema 权威。

import {
  elicitationCopy,
  unattendedDenialCopy,
  type UnattendedDenial,
} from "@opencode/schema/codepuppy-unattended"
import { MODERATION_BLOCKED_REASON } from "./moderation-keywords"

/** 调度形状。tz 字段 A1 只存不算(计算用系统本地时区,ADR-022 §边界)。 */
export type AutomationSchedule =
  | { kind: "cron"; expr: string; tz?: string } // 5 字段 cron(分 时 日 月 周)
  | { kind: "interval"; everyMinutes: number; tz?: string }
  | { kind: "once"; at: string; tz?: string } // ISO 时间戳(A1 UI 不产,实体预留)

/** stopped = 用户在运行中点了「停止本次」(不算失败,不计入连败熔断,不发完成通知)。 */
export type AutomationRunStatus = "ok" | "failed" | "timeout" | "stopped" | "skipped-overlap" | "skipped-cap"

/**
 * 这次运行可打开的结果在哪(DESIGN-v033-plugins-preview-office §4.9,`#1951`):
 * - 本机运行:后台自动化引擎里的那段会话;
 * - 云端定时运行:目标项目里 runId = jobId 的运行产物 run(结果按作业 id 落盘)。
 */
export type AutomationRunTarget =
  | { kind: "local-session"; engine: "interactive"; sessionID: string }
  | { kind: "cloud-job"; jobId: string }

/**
 * 这次运行停在哪一步(SPEC-unattended-run-permissions BR-06,设计 §4.4):调度器从运行会话投影出的结构化原因;
 * 没通过内容安全审核是 `moderation`:`send` = 本机词表在发出之前拦下,`run` = 供应商在运行中途拦下
 * (引擎记 `provider.content-filter`)。summary 与运行表那一行都用 `automationRunBlockCopy` 的同一句话
 * (拒绝与补充信息的文案唯一出处在 schema);界面不读 summary。
 */
export type AutomationRunBlock =
  | { kind: "denied"; reason: UnattendedDenial["reason"]; tool: string }
  | { kind: "elicitation"; connector: string }
  | { kind: "moderation"; stage: "send" | "run" }

export function automationRunBlockCopy(block: AutomationRunBlock): string {
  if (block.kind === "denied") return unattendedDenialCopy(block.reason, block.tool)
  if (block.kind === "elicitation") return elicitationCopy(block.connector)
  if (block.stage === "send") return `这条任务没有发出去:${MODERATION_BLOCKED_REASON}。修改任务内容后可以重新运行。`
  return `运行到一半${MODERATION_BLOCKED_REASON},任务停下了。修改任务内容后可以重新运行。`
}

/** 运行元数据键:这条原输入属于哪次自动化运行(通用完成/错误提醒据它排除自动化回合,DESIGN-desktop-execution-feedback §4.1)。 */
export const AUTOMATION_RUN_METADATA_KEY = "codepuppyAutomationRunId"

/**
 * 本机运行停在观察的哪一步(DESIGN-desktop-execution-feedback §4.1):建会话 / 暂存输入 / 唤起执行 / 等回合 /
 * 等后台作业 / 读结果 / 停止收尾。待确认记录据它说明「卡在哪一步」;已结算记录带它 = 原暂存输入还要读一次并撤回。
 */
export type AutomationObservationStage = "create" | "stage" | "activate" | "wait" | "background" | "result" | "stop"

/** 一次本机运行与引擎的关联:哪个目录、哪段会话、哪条输入,是否已请求唤起,以及为何结束等待。 */
export type LocalRunAssociation = {
  directory: string
  sessionId?: string
  promptId?: string
  activation: "not-requested" | "requested"
  endRequest?: "user-stop" | "deadline" | "engine-exit"
}

/** 一次运行记录的状态:终态沿用 {@link AutomationRunStatus};`unconfirmed` = 回执或读取中断、结局尚未核实。 */
export type AutomationRunRecordStatus = AutomationRunStatus | "unconfirmed"

/** 调度器发布的过程状态(不落盘):正在运行 / 正在停止;结算后由运行记录本身表达。 */
export type LocalAutomationRunProgress = { status: "running" | "stopping"; stage: AutomationObservationStage }

export interface AutomationRunRecord {
  at: string // ISO,触发时刻
  status: AutomationRunRecordStatus
  /** 调度器取槽时分配的运行 ID(同时是项目内 run 目录名);旧记录缺席,不补写。 */
  runId?: string
  /** 待确认时停在哪一步;已结算记录带它表示原暂存输入的读取撤回还没确认完成。 */
  stage?: AutomationObservationStage
  /** 本机运行与引擎的关联;在第一个可能生效的请求之前写入。 */
  association?: LocalRunAssociation
  /** 运行中最近一次观察到的故障:停在哪一步、何时(脱敏事实);结算之后仍保留,原运行记录可回看(AC-13)。 */
  observed?: { stage: AutomationObservationStage; at: string }
  durationMs?: number
  /** 可打开的结果;缺席 = 这次没有可打开的结果。旧记录(只有会话字段)不迁移、不推断,一律不可打开。 */
  target?: AutomationRunTarget
  /** 目标项目内的 run 目录(绝对路径),ok/failed/timeout 时存在。 */
  runDir?: string
  /** 最终回复首行(运行历史用),或失败原因(日志串,只进运行记录)。 */
  summary?: string
  /** [#1592] 已知失败原因的结构码:列表行据它出人话;没有码的失败列表行只写「上次失败」。 */
  reasonCode?: AutomationRunReasonCode
  /** 被拒或连接器要补充信息而停下的那一步;运行表据它写原因(`#2000`)。 */
  blocked?: AutomationRunBlock
}

/**
 * 交给界面(清单、运行事件、补核回执)的运行记录(DESIGN-desktop-execution-feedback §4.1 暂存会话的边界):待确认、或原暂存
 * 输入还没撤清(带 stage)的那一次,内部会话 ID、原输入 ID 与可进入的会话目标只留在主进程 —— 此时打开原会话再发一句,
 * 会唤起那条还排着的原输入。已结算且已撤清的照常交出。
 */
export function rendererRunRecord(record: AutomationRunRecord): AutomationRunRecord {
  if (record.status !== "unconfirmed" && !record.stage) return record
  const { association: _association, target: _target, ...visible } = record
  return visible
}

/** 任务交给界面前,历史与最近一次都按 {@link rendererRunRecord} 投影。 */
export function rendererTask<T extends { lastRun?: AutomationRunRecord; history?: AutomationRunRecord[] }>(task: T): T {
  return {
    ...task,
    ...(task.lastRun ? { lastRun: rendererRunRecord(task.lastRun) } : {}),
    ...(task.history ? { history: task.history.map(rendererRunRecord) } : {}),
  }
}

export interface AutomationTask {
  id: string
  name: string
  /** 用户原始一句话(可追溯;编辑后与 schedule/prompt 可能分叉,仅存档)。 */
  nlText: string
  schedule: AutomationSchedule
  target: {
    projectDir: string
    /** "providerID/modelID" 形式;缺省用引擎默认模型。 */
    model?: string
  }
  prompt: string
  execution: "local" | "cloud" // cloud = A3(REQ-025):B 侧 schedule,app 不在线也执行
  /** A3:B 侧 schedule id(execution:cloud 时存在;删除/启停随任务同步到 B)。 */
  cloudScheduleId?: string
  budget: { maxDurationMin: number }
  overlapPolicy: "skip"
  catchUpPolicy: "skip"
  notify: { system: boolean }
  enabled: boolean
  /** A2:连败熔断自动停用的原因(重新启用时清除;UI 呈现)。 */
  disabledReason?: "consecutive_failures"
  createdAt: string
  lastRun?: AutomationRunRecord
  /** 运行历史(新在前,capped,默认留 30 条)。 */
  history?: AutomationRunRecord[]
}

/**
 * 任务详情里一行的改动(逐行自动保存)。只带这一行改了什么;main 在自动化改动队列里把它叠到写盘这一刻的那条任务上,
 * 不拿 renderer 手里的旧副本整条写回(否则前一行还在等平台时改的后一行会把前一行改回去)。
 */
export type AutomationEdit = {
  name?: string
  prompt?: string
  schedule?: AutomationSchedule
  execution?: "local" | "cloud"
  projectDir?: string
  notify?: boolean
  maxDurationMin?: number
}

/**
 * [#1001] 存储层拒绝一个任务时的**本地结构码**(main 铸,经 IPC 原样带到 renderer,由那里唯一有
 * i18n 的一层选文案;英文 reason 只进日志)。刻意用 kebab + `automation-` 前缀:平台分类码是 snake,
 * 桌面传输伪码不带这个前缀,三个域结构上不相交。renderer 的文案表以本类型为键,漏一个码 typecheck 即红。
 */
export type AutomationStoreErrorCode =
  | "automation-invalid" // 面板结构上发不出的形状(id / execution / 非对象)
  | "automation-name-invalid"
  | "automation-prompt-invalid"
  | "automation-project-dir-invalid" // 非绝对路径 / 不存在 / 不是目录
  | "automation-schedule-invalid"
  | "automation-duration-invalid"
  | "automation-storage-failed" // 落盘抛错(磁盘满 / 无权限)

/** [#1592] 一次运行失败的已知原因(同上的 kebab + `automation-` 前缀域)。 */
export type AutomationRunReasonCode = "automation-run-not-ready" // 调度器未就绪,这次没跑

/** [#1592] 「立即运行」被拒的本地结构码;`reason` 只进日志,界面按码出文案。 */
export type AutomationRunNowErrorCode =
  | "automation-run-not-found" // 任务已删除

/** 「停止本次」被拒的本地结构码:这条任务此刻没有在本机运行(已跑完,或从未开始)。 */
export type AutomationStopErrorCode = "automation-stop-not-running"

/** 「重新查看」按原运行补核的结果:`unknown` = 没有这条任务或这次运行。 */
export type AutomationRecheckResult = { ok: true; record: AutomationRunRecord } | { ok: false; code: "automation-run-unknown"; reason: string }

/** [#1592] 「用 AI 解析」失败的本地结构码;原始报错只进日志。 */
export type AutomationParseErrorCode =
  | "automation-parse-no-schedule" // 模型没给出可用的周期
  | "automation-parse-unavailable" // 引擎 / 临时会话 / 模型调用不可用
  | "automation-parse-blocked" // 本机内容安全审核命中

/** 调度器 → renderer 的推送事件(preload "automation-event" 通道)。 */
export type AutomationEvent =
  | { type: "run-started"; taskId: string; runId: string; at: string }
  | { type: "run-progress"; taskId: string; runId: string; progress: LocalAutomationRunProgress }
  /** 同一 runId 的记录落盘(结算、转待确认、补核后更新)。 */
  | { type: "run-finished"; taskId: string; record: AutomationRunRecord }
  | { type: "tasks-changed" }

/** 当前环境的全局调度状态(<current-environment-root>/automations/_state.json)。 */
export interface AutomationGlobalState {
  pausedAll: boolean
  /** 全局 dailyRunCap 记账:日期(YYYY-MM-DD,本地)+ 当日已运行次数。 */
  runCount: { date: string; count: number }
  /**
   * 全部暂停 / 恢复做了一半、又没能改回原状态的云端定时任务:平台日程 id → 它此刻在平台上是否开着。
   * 记在本机(重启后仍在),平台清单回读成功或下一次全部暂停 / 恢复完全做成后清掉;在那之前界面按这里的开 / 停显示。
   */
  uncompensated?: Record<string, boolean>
}

export const AUTOMATION_DEFAULTS = {
  maxDurationMin: 15,
  historyKeep: 30,
} as const

/**
 * 把任务详情一行的改动叠到这条任务上(main 在改动队列里用;组件测试的桩用同一个函数)。edit 里没有的字段一律不动,
 * 形状不对的值交给存储层校验(loud)。
 */
export function applyAutomationEdit(task: AutomationTask, edit: AutomationEdit): AutomationTask {
  const change: AutomationEdit = edit && typeof edit === "object" ? edit : {}
  return {
    ...task,
    ...(change.name !== undefined ? { name: change.name } : {}),
    ...(change.prompt !== undefined ? { prompt: change.prompt } : {}),
    ...(change.schedule !== undefined ? { schedule: change.schedule } : {}),
    ...(change.execution !== undefined ? { execution: change.execution } : {}),
    target: {
      ...task.target,
      ...(change.projectDir !== undefined ? { projectDir: change.projectDir } : {}),
    },
    ...(change.notify !== undefined ? { notify: { ...task.notify, system: change.notify } } : {}),
    ...(change.maxDurationMin !== undefined ? { budget: { ...task.budget, maxDurationMin: change.maxDurationMin } } : {}),
  }
}
