// 自动化面板的会话级开合状态(REQ-021 A1.1)。镜像 ext-hub-state.ts:模块级单例信号,
// 不落盘 —— 启动恒关闭。侧栏按钮与 renderer/index.tsx 共用。

import { createSignal } from "solid-js"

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
export type AutomationFilter = "all" | "running" | "paused" | "templates"

const [filter, setFilterSignal] = createSignal<AutomationFilter>("all")

export function automationFilter(): AutomationFilter {
  return filter()
}

export function setAutomationFilter(value: AutomationFilter): void {
  setFilterSignal(value)
}

/** 一条任务在某筛选下是否可见:运行中 = 已启用且未全部暂停;已暂停 = 停用或全部暂停;模板页不列任务。 */
export function automationMatchesFilter(task: { enabled: boolean }, value: AutomationFilter, pausedAll: boolean): boolean {
  if (value === "all") return true
  if (value === "templates") return false
  const active = task.enabled && !pausedAll
  return value === "running" ? active : !active
}

export type AutomationRequest = { kind: "edit"; id: string } | { kind: "template" }

const [request, setRequest] = createSignal<AutomationRequest | undefined>()

/** 左栏请求面板打开某条任务或模板;面板取走后清空。 */
export function requestAutomation(value: AutomationRequest): void {
  setRequest(value)
}

export function automationRequest(): AutomationRequest | undefined {
  return request()
}

export function clearAutomationRequest(): void {
  setRequest(undefined)
}
