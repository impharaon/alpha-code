export { setComposerModel } from "../codepuppy-ui/composer-state"
export { pendingPreview, takePreview } from "../features/preview"
// [#969] 「云档拒绝在用户那一行长什么样」闸门的 harness。
//
// 挂的是**生产自动化模式**本体(左栏 + 主区页面,零替身)+ 真 `@solidjs/router`。替身只剩最外围的
// preload 桥 `window.api` —— renderer 侧一切 IPC 都从那里过,而 main 进程不在这个闸门里。
// 于是判据能落在「错误行 / 设置行里那串字符」这个**用户可观察结果**上,而不是某个信号的值
// 或源码文本(后两者修前就能绿)。
//
// 形制沿用同目录之外的既有 harness(upload-consent / shell-commands):由测试文件用生产
// vite 插件编译本文件 —— bun 原生 TSX 变换是 React 形状的,会静默丢掉 Solid 的响应式表达式。
//
// 边界:main→IPC 那一跳**不在本闸门内**(renderer 结构上加载不到 main 模块)。那一跳由
// src/main 里走真实 `ipcMain.handle` 的用例守着;两端合起来才是完整链条。

import { MemoryRouter, Route } from "@solidjs/router"
import { createSignal, onCleanup, Show, type JSX } from "solid-js"
import { render } from "solid-js/web"
import { AutomationsPage, AutomationsSidebar } from "../features/automations"
import { Toaster } from "../design-system"
import { ToastViewport } from "../codepuppy-ui/Toast"
import { automationOpen, registerAutomationRunOpener, registerAutomationSessionReader, registerRunArtifactOpener, setAutomationOpen, showAutomation, setAutomationFilter, type RunArtifactOpener } from "./automation-state"
import { scheduleRefusalCopy } from "./schedule-refusal-copy"
import { automationActionCopy } from "./schedule-refusal-copy"
import { setLocale, t } from "../i18n"
import { fmtWhen } from "./automation-when"
import { refreshAutomations } from "./automation-list"
import { resetAuthRecoveryForTests } from "../auth-recovery"
import type { AuthState } from "../../preload/types"
import { applyAutomationEdit, type AutomationEdit, type AutomationTask } from "../../shared/automation-types"
import type { NetFailureLayer } from "@opencode/schema/codepuppy-net-failure"

export { automationActionCopy, fmtWhen, refreshAutomations, render, scheduleRefusalCopy, setLocale, t }

/** `workspaceDefaultDir` 回给面板的目录 —— 表单的「项目」字段靠它填上,否则保存会早返。 */
export const DEFAULT_DIR = "/Users/tester/proj-a"

type SaveResult = { ok: true } | { ok: false; reason: string; code?: string; netLayer?: NetFailureLayer }
/** [#994] 删除 / 开关的返回形状同 save;全部暂停失败时另带没能改回去的那几条云端定时任务。 */
type MutationResult = SaveResult | { ok: false; reason: string; code?: string; netLayer?: NetFailureLayer; uncompensated?: string[] }
export type ListedTask = AutomationTask & { nextFireAt: number | null; running: boolean; runningSince?: number | null }
/** 云端 schedule 回读里面板真正读的字段(形状照 main 的 CloudScheduleView;next_fire_at 为毫秒)。 */
export type CloudScheduleState = { id: string; enabled: boolean; next_fire_at?: number; disabled_reason: string | null }

const [saveResult, setSaveResult] = createSignal<SaveResult>({ ok: true })
const [saveCalls, setSaveCalls] = createSignal<AutomationTask[]>([])
/** 任务详情逐行保存送给 main 的改动(只带那一行的字段)。 */
const [editCalls, setEditCalls] = createSignal<Array<[string, AutomationEdit]>>([])
/** 给了就让每次 edit 等它放行再回话(前一行还在保存时改下一行)。 */
let editGate: Promise<void> | undefined
const [listedTasks, setListedTasks] = createSignal<ListedTask[]>([])
const [cloudSchedules, setCloudSchedules] = createSignal<CloudScheduleState[] | null>(null)
const [cloudSyncCalls, setCloudSyncCalls] = createSignal(0)
const [removeResult, setRemoveResult] = createSignal<MutationResult>({ ok: true })
const [removeCalls, setRemoveCalls] = createSignal<string[]>([])
const [toggleResult, setToggleResult] = createSignal<MutationResult>({ ok: true })
const [toggleCalls, setToggleCalls] = createSignal<Array<[string, boolean]>>([])
const [pauseAllResult, setPauseAllResult] = createSignal<MutationResult>({ ok: true })
const [pauseAllCalls, setPauseAllCalls] = createSignal<boolean[]>([])
const [loginItemCalls, setLoginItemCalls] = createSignal<boolean[]>([])
const [pausedAll, setPausedAll] = createSignal(false)
const [uncompensated, setUncompensated] = createSignal<Record<string, boolean> | undefined>(undefined)
/** [#1592] 云端选项按账户登录状态判;默认已登录平台账户(云端档的既有用例都以此为前提)。 */
const SIGNED_IN: AuthState = { status: "logged-in", mode: "platform", platformStatus: "ready" }
let authState: AuthState = SIGNED_IN
const [authStartCalls, setAuthStartCalls] = createSignal(0)
type RunNowResult = { ok: true } | { ok: false; code: string; reason: string }
const [runNowResult, setRunNowResult] = createSignal<RunNowResult>({ ok: true })
const [runNowCalls, setRunNowCalls] = createSignal<string[]>([])
const [stopCalls, setStopCalls] = createSignal<string[]>([])
// 「重新查看」:按原 runId 只读补核(R1 的 automations-recheck);返回值可排,调用记下来。
type RecheckResult = { ok: true; record: unknown } | { ok: false; code: string; reason: string }
const [recheckResult, setRecheckResult] = createSignal<RecheckResult>({ ok: false, code: "automation-run-unknown", reason: "unused" })
const [recheckCalls, setRecheckCalls] = createSignal<Array<[string, string]>>([])
/** 结果抽屉读一段自动化会话的全量消息:按会话 id 排好;没排的会话读失败。 */
let sessionPages: Record<string, unknown[]> = {}
/** 原会话自己所在的目录(旧记录没有关联时,运行的落点以它为准);没排的会话读失败。 */
let sessionDirectories: Record<string, string> = {}
/** 运行目录入口交给 main 守卫复验的那份文件;返回值可排。 */
export const revealCalls: Array<[string, string]> = []
let revealResult: { ok: true } | { ok: false; code: string } = { ok: true }
type NlLlmResult = { ok: true; name: string; schedule: AutomationTask["schedule"]; prompt: string } | { ok: false; code: string; reason: string }
const [nlLlmResult, setNlLlmResult] = createSignal<NlLlmResult>({ ok: false, code: "automation-parse-unavailable", reason: "unused" })

// [#1951] 云作业结果:状态与云清单按次排(取到最后一个就一直回它);本地清单固定为空(结果只在云端)。
const [cloudStatusResult, setCloudStatusResult] = createSignal<unknown>({ error: "unused" })
const [cloudArtifactQueue, setCloudArtifactQueue] = createSignal<unknown[]>([{ error: "unused" }])
const [cloudArtifactCalls, setCloudArtifactCalls] = createSignal<string[]>([])
const [runListCalls, setRunListCalls] = createSignal<Array<[string, string]>>([])
const EMPTY_RUN_LIST = { ok: true, entries: [], legacyFiles: [] }
const [runListResult, setRunListResult] = createSignal<unknown>(EMPTY_RUN_LIST)

export { authStartCalls, cloudArtifactCalls, cloudSyncCalls, editCalls, loginItemCalls, pauseAllCalls, recheckCalls, removeCalls, runListCalls, runNowCalls, saveCalls, stopCalls, toggleCalls }

/** 排 `automations.recheck(taskId, runId)` 的返回值。 */
export function queueRecheck(result: RecheckResult): void {
  setRecheckResult(() => result)
}

/** 排结果抽屉能读到的会话消息(v1 形状:info + parts)。 */
export function queueSessionDirectories(directories: Record<string, string>): void {
  sessionDirectories = directories
}

export function queueReveal(result: { ok: true } | { ok: false; code: string }): void {
  revealResult = result
}

export function queueSessionPages(pages: Record<string, unknown[]>): void {
  sessionPages = pages
}

/** 清单里此刻的那条任务(main 落盘的那一份在桩里的替身)。 */
export function listedTask(id: string): ListedTask | undefined {
  return listedTasks().find((task) => task.id === id)
}

/** 让之后的 `automations.edit` 等这个 promise 放行再回话;undefined = 立刻回。 */
export function holdEdits(gate: Promise<void> | undefined): void {
  editGate = gate
}

/** [#1951] 排 `cloud.status(jobId)` 的返回值。 */
export function queueCloudStatus(result: unknown): void {
  setCloudStatusResult(() => result)
}

/** [#1951] 排 `runArtifacts.list(directory, runId)` 的返回值(本机清单;缺省 = 空)。 */
export function queueRunList(result: unknown): void {
  setRunListResult(() => result)
}

/** [#1951] 排 `cloud.artifacts(jobId)` 的依次返回值。 */
export function queueCloudArtifacts(...results: unknown[]): void {
  setCloudArtifactQueue(results)
}

/** [#1592] `auth.getState` 回给面板的账户状态(在挂载面板之前设)。 */
export function setAuth(state: AuthState): void {
  authState = state
}

/** [#1592] 排 `automations.runNow` 的返回值。 */
export function queueRunNowResult(result: RunNowResult): void {
  setRunNowResult(() => result)
}

/** [#1592] 排 `automations.nlLlm` 的返回值。 */
export function queueNlLlmResult(result: NlLlmResult): void {
  setNlLlmResult(() => result)
}

/** [#994] 排 `automations.remove` 的返回值。 */
export function queueRemoveResult(result: MutationResult): void {
  setRemoveResult(() => result)
}

/** [#994] 排 `automations.toggle` 的返回值。 */
export function queueToggleResult(result: MutationResult): void {
  setToggleResult(() => result)
}

/** U01:排 `automations.pauseAll` 的返回值。 */
export function queuePauseAllResult(result: MutationResult): void {
  setPauseAllResult(() => result)
}

/** 排下一次(以及之后每一次)`automations.save` 的返回值 —— 模拟 main 交回来的那个对象。 */
export function queueSaveResult(result: SaveResult): void {
  setSaveResult(() => result)
}

/** [#778] 列表里的任务(`automations.list` 的返回)。 */
export function queueListedTasks(tasks: ListedTask[]): void {
  setListedTasks(() => tasks)
}

/** 本机记着的「全部暂停」(`automations.list` 的 state.pausedAll)。 */
export function queuePausedAll(value: boolean): void {
  setPausedAll(value)
}

/** 本机状态里记着的「没改回去」的云端定时任务(`automations.list` 的 state.uncompensated;重启后仍在)。 */
export function queueUncompensated(marks: Record<string, boolean> | undefined): void {
  setUncompensated(marks)
}

/** [#778] 云端回读(`automations.cloudSync` 的 schedules);null = 离线。 */
export function queueCloudSchedules(schedules: CloudScheduleState[] | null): void {
  setCloudSchedules(() => schedules)
}

/** 面板把自己的 Portal 挂到 `#root`;没有它,面板 DOM 不会进 document。 */
export function installRootHost(): void {
  if (document.getElementById("root")) return
  const root = document.createElement("div")
  root.id = "root"
  document.body.append(root)
}

export function installPreloadStub(): void {
  const unsubscribe = () => () => {}
  const api = {
    auth: {
      subscribe: unsubscribe,
      onError: unsubscribe,
      getState: async () => authState,
      start: async () => {
        setAuthStartCalls((n) => n + 1)
      },
    },
    automations: {
      connection: async () => ({ serverKey: "http://127.0.0.1:65534", url: "http://127.0.0.1:65534" }),
      list: async () => ({ tasks: listedTasks(), state: { pausedAll: pausedAll(), ...(uncompensated() ? { uncompensated: uncompensated() } : {}) }, loginItem: false }),
      onEvent: unsubscribe,
      cloudSync: async () => {
        setCloudSyncCalls((n) => n + 1)
        // 跟 main 一样:回读成功 ⇒ 本机记着的「没改回去」清掉。
        if (cloudSchedules()) setUncompensated(undefined)
        return { schedules: cloudSchedules(), pulled: { pulled: 0 } }
      },
      loginItem: async (enabled: boolean) => {
        setLoginItemCalls((calls) => [...calls, enabled])
        return { openAtLogin: enabled }
      },
      pauseAll: async (paused: boolean) => {
        setPauseAllCalls((seen) => [...seen, paused])
        // 跟 main 一样:做成了才记下暂停态(并清掉没改回去的记账);没做成 ⇒ 没改回去的那几条记进本机状态。
        const result = pauseAllResult()
        if (result.ok) {
          setPausedAll(paused)
          setUncompensated(undefined)
        } else if ("uncompensated" in result && result.uncompensated?.length) {
          const ids = result.uncompensated
          setUncompensated((marks) => ({ ...marks, ...Object.fromEntries(ids.map((id) => [id, !paused])) }))
        }
        return result
      },
      save: async (task: AutomationTask) => {
        setSaveCalls((seen) => [...seen, task])
        // 跟 main 一样:存成了,清单里就是这一份(运行态沿用清单里原有的)。
        if (saveResult().ok) {
          setListedTasks((tasks) => {
            const at = tasks.findIndex((item) => item.id === task.id)
            const listed: ListedTask = { ...(tasks[at] ?? { nextFireAt: null, running: false }), ...task }
            return at < 0 ? [...tasks, listed] : tasks.map((item, index) => (index === at ? listed : item))
          })
        }
        return saveResult()
      },
      // 跟 main 一样:轮到这一件时把这一行的改动叠到清单里此刻的那条上(同一个 applyAutomationEdit)。
      edit: async (id: string, edit: AutomationEdit) => {
        setEditCalls((seen) => [...seen, [id, edit]])
        await editGate
        if (!saveResult().ok) return saveResult()
        setListedTasks((tasks) => tasks.map((item) => (item.id === id ? { ...item, ...applyAutomationEdit(item, edit) } : item)))
        return saveResult()
      },
      remove: async (id: string) => {
        setRemoveCalls((seen) => [...seen, id])
        return removeResult()
      },
      toggle: async (id: string, enabled: boolean) => {
        setToggleCalls((seen) => [...seen, [id, enabled]])
        return toggleResult()
      },
      runNow: async (id: string) => {
        setRunNowCalls((seen) => [...seen, id])
        return runNowResult()
      },
      stop: async (id: string, runId: string) => {
        setStopCalls((seen) => [...seen, `${id}/${runId}`])
        return { ok: true }
      },
      recheck: async (id: string, runId: string) => {
        setRecheckCalls((seen) => [...seen, [id, runId]])
        return recheckResult()
      },
      nlLlm: async () => nlLlmResult(),
    },
    cloud: {
      status: async () => cloudStatusResult(),
      artifacts: async (jobId: string) => {
        setCloudArtifactCalls((seen) => [...seen, jobId])
        const queue = cloudArtifactQueue()
        if (queue.length > 1) setCloudArtifactQueue(queue.slice(1))
        return queue[0]
      },
    },
    runArtifacts: {
      list: async (directory: string, runId: string) => {
        setRunListCalls((seen) => [...seen, [directory, runId]])
        return runListResult()
      },
    },
    openPath: async () => "",
    workspaceFile: {
      reveal: async (directory: string, relPath: string) => {
        revealCalls.push([directory, relPath])
        return revealResult
      },
    },
    workspaceDefaultDir: async () => DEFAULT_DIR,
    openDirectoryPicker: async () => DEFAULT_DIR,
  }
  // defineProperty 而不是裸赋值:整包跑时先跑的测试可能已把它定义成只读属性。
  Object.defineProperty(window, "api", { configurable: true, writable: true, value: api })
}

export function resetHarness(): void {
  setAutomationOpen(false)
  showAutomation(undefined)
  setAutomationFilter("all")
  setSaveCalls([])
  setEditCalls([])
  editGate = undefined
  setSaveResult(() => ({ ok: true }))
  setListedTasks([])
  setCloudSchedules(null)
  setCloudSyncCalls(0)
  setRemoveResult(() => ({ ok: true }))
  setRemoveCalls([])
  setToggleResult(() => ({ ok: true }))
  setToggleCalls([])
  setPauseAllResult(() => ({ ok: true }))
  setPauseAllCalls([])
  setLoginItemCalls([])
  setPausedAll(false)
  setUncompensated(undefined)
  authState = SIGNED_IN
  resetAuthRecoveryForTests()
  setAuthStartCalls(0)
  setRunNowResult(() => ({ ok: true }))
  setRunNowCalls([])
  setStopCalls([])
  setRecheckCalls([])
  setRecheckResult(() => ({ ok: false, code: "automation-run-unknown", reason: "unused" }))
  sessionPages = {}
  sessionDirectories = {}
  revealCalls.length = 0
  revealResult = { ok: true }
  setNlLlmResult(() => ({ ok: false, code: "automation-parse-unavailable", reason: "unused" }))
  setCloudStatusResult(() => ({ error: "unused" }))
  setCloudArtifactQueue([{ error: "unused" }])
  setCloudArtifactCalls([])
  setRunListCalls([])
  setRunListResult(() => EMPTY_RUN_LIST)
  setLocale("zh")
}

/** 自动化模式的开合是模块级信号(生产里由窄轨切模式);直接置位。 */
export function openPanel(): void {
  setAutomationOpen(true)
}

/** 宿主外壳登记的「打开运行会话」收到了什么(生产里由外壳登记;这里只记下来)。 */
export const openedRuns: Array<{ serverKey: string; url: string; sessionID: string }> = []

/** [#1951] 窗口登记的「打开运行产物」收到了什么(生产里由始终挂着的 Window 登记)。 */
export const openedArtifacts: Array<Parameters<RunArtifactOpener>[0]> = []

export function AutomationRefusalHarness(props: { projectDir?: string } = {}): JSX.Element {
  openedRuns.length = 0
  openedArtifacts.length = 0
  onCleanup(registerAutomationRunOpener((connection, sessionID) => openedRuns.push({ ...connection, sessionID })))
  onCleanup(registerRunArtifactOpener((input) => openedArtifacts.push(input)))
  onCleanup(
    registerAutomationSessionReader({
      messages: async (_connection, sessionID) => {
        const page = sessionPages[sessionID]
        if (!page) throw new Error(`session not readable: ${sessionID}`)
        return page as never
      },
      directory: async (_connection, sessionID) => {
        const directory = sessionDirectories[sessionID]
        if (!directory) throw new Error(`session not found: ${sessionID}`)
        return directory
      },
    }),
  )
  const Shell = (p: { children?: JSX.Element }) => (
    <>
      {/* #shell-automations:左栏(运行位置筛选、任务行、底部两个开关)与主区同挂,跟生产外壳一样。 */}
      <AutomationsSidebar onSearch={() => {}} />
      <Toaster />
      {/* 生产外壳只在自动化模式下挂主区页面(Esc 退出模式 ⇒ 页面卸下)。 */}
      <Show when={automationOpen()}>
        <AutomationsPage projectDir={props.projectDir} />
      </Show>
      {/* [#994] 真 toast 视口:删除/开关失败的提示落在这里,判据读它的 DOM */}
      <ToastViewport />
      {p.children}
    </>
  )
  return (
    <MemoryRouter root={Shell}>
      <Route path="*" component={() => <main data-codepuppy-test-content />} />
    </MemoryRouter>
  )
}
