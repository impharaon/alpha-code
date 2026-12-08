// 自动化面板的会话级开合状态(REQ-021 A1.1)。镜像 ext-hub-state.ts:模块级单例信号,
// 不落盘 —— 启动恒关闭。侧栏按钮与 renderer/index.tsx 共用。

import { createSignal } from "solid-js"
import type { PreviewRequest } from "../features/preview"

const [open, setOpen] = createSignal(false)

export function automationOpen(): boolean {
  return open()
}

export function setAutomationOpen(value: boolean): void {
  setOpen(value)
}

export function toggleAutomation(): void {
  setOpen((prev) => !prev)
}

// #1911 3A:自动化模式的上下文左栏与主区共用的筛选与「打开哪一项」。左栏写,面板读;都只活在本窗口会话里。
// #shell-automations:左栏按运行位置分 全部 / 本机 / 云端。
export type AutomationFilter = "all" | "local" | "cloud"

const [filter, setFilterSignal] = createSignal<AutomationFilter>("all")

export function automationFilter(): AutomationFilter {
  return filter()
}

export function setAutomationFilter(value: AutomationFilter): void {
  setFilterSignal(value)
}

/** 一条任务在某筛选下是否可见:按它在哪里运行。 */
export function automationMatchesFilter(task: { execution?: "local" | "cloud" }, value: AutomationFilter): boolean {
  if (value === "all") return true
  return value === "cloud" ? task.execution === "cloud" : task.execution !== "cloud"
}

/** 自动化主区此刻显示什么:新建表单,或某条任务的详情。左栏写(点任务 / 点「+」),主区读。 */
export type AutomationView = { kind: "new" } | { kind: "task"; id: string }

const [view, setView] = createSignal<AutomationView | undefined>()

/** 用户选定的视图;undefined = 还没选过(主区按清单定:有任务开第一条,没有就是新建表单)。 */
export function automationView(): AutomationView | undefined {
  return view()
}

export function showAutomation(value: AutomationView | undefined): void {
  setView(value)
}

/**
 * 主区实际显示的视图:选定的那条任务已经不在(删了)或还没选过 ⇒ 当前筛选下的第一条任务;一条任务都没有 ⇒ 新建表单。
 * 清单还在读时返回 undefined(不先闪一下新建表单)。左栏据此高亮当前任务。
 */
export function resolveAutomationView(
  tasks: ReadonlyArray<{ id: string; execution?: "local" | "cloud" }>,
  loading: boolean,
): AutomationView | undefined {
  const chosen = view()
  if (chosen?.kind === "new") return chosen
  if (chosen?.kind === "task" && tasks.some((task) => task.id === chosen.id)) return chosen
  if (loading) return undefined
  const first = tasks.find((task) => automationMatchesFilter(task, filter())) ?? tasks[0]
  return first ? { kind: "task", id: first.id } : { kind: "new" }
}

/**
 * 打开一次自动化运行留下的会话。后台自动化引擎是独立的服务器连接:打开前先把它登记进当前外壳的服务器清单,
 * 再导航到规范会话地址。哪个外壳挂着面板,哪个外壳登记自己的实现(新外壳在路由出口,旧外壳在旧侧栏)。
 */
export type AutomationRunOpener = (connection: { serverKey: string; url: string }, sessionID: string) => void

const [runOpener, setRunOpener] = createSignal<AutomationRunOpener | undefined>()

/** 登记打开方式;返回撤销函数(只撤销自己登记的那一个)。 */
export function registerAutomationRunOpener(opener: AutomationRunOpener): () => void {
  setRunOpener(() => opener)
  return () => {
    if (runOpener() === opener) setRunOpener(undefined)
  }
}

export function automationRunOpener(): AutomationRunOpener | undefined {
  return runOpener()
}

/**
 * 打开云作业结果里的一个交付项(DESIGN-v033-plugins-preview-office §4.9,`#1951`):进对应项目右栏的唯一预览位。
 * 登记点是始终挂着的 `Window`(renderer/index.tsx),不是首页右栏 —— 从一段会话进入自动化时首页右栏根本没挂。
 */
export type RunArtifactOpener = (input: { directory: string; target: Extract<PreviewRequest["target"], { kind: "RunArtifact" }> }) => void

const [artifactOpener, setArtifactOpener] = createSignal<RunArtifactOpener | undefined>()

/** 登记打开方式;返回撤销函数(只撤销自己登记的那一个)。 */
export function registerRunArtifactOpener(opener: RunArtifactOpener): () => void {
  setArtifactOpener(() => opener)
  return () => {
    if (artifactOpener() === opener) setArtifactOpener(undefined)
  }
}

export function runArtifactOpener(): RunArtifactOpener | undefined {
  return artifactOpener()
}
