// 自动化面板的会话级开合状态(REQ-021 A1.1)。镜像 ext-hub-state.ts:模块级单例信号,
// 不落盘 —— 启动恒关闭。侧栏按钮与 renderer/index.tsx 共用。

import { createSignal } from "solid-js"
import type { PreviewRequest } from "../features/preview"
import type { SessionMessageWithParts } from "../codepuppy-ui/session-rail/artifacts/local-artifacts"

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

/**
 * 自动化主区此刻显示什么:新建表单、某条任务的详情,或当前筛选下一条都没有(`empty`)。
 * 左栏写(点任务 / 点「+」 / 切筛选),主区读。
 */
export type AutomationView = { kind: "new" } | { kind: "task"; id: string } | { kind: "empty" }

const [view, setView] = createSignal<AutomationView | undefined>()

/** 用户选定的视图;undefined = 还没选过(主区按清单定:有任务开第一条,没有就是新建表单)。 */
export function automationView(): AutomationView | undefined {
  return view()
}

export function showAutomation(value: AutomationView | undefined): void {
  setView(value)
}

/**
 * 主区实际显示的视图(AC-09 / BR-09:主区、操作对象与左栏可见选择一致,与左栏用同一个 `automationMatchesFilter`):
 * - 点了「+」⇒ 新建表单;
 * - 选定的那条任务在当前筛选下可见 ⇒ 它;不在(删了、或被筛掉)⇒ 当前筛选下的第一条;
 * - 当前筛选下一条都没有 ⇒ `empty`(不回退到筛选外的任务);一条任务都没有且看的是全部 ⇒ 新建表单(原有入口)。
 * 清单还在读时返回 undefined(不先闪一下新建表单)。左栏据此高亮当前任务。
 */
export function resolveAutomationView(
  tasks: ReadonlyArray<{ id: string; execution?: "local" | "cloud" }>,
  loading: boolean,
): AutomationView | undefined {
  const chosen = view()
  if (chosen?.kind === "new") return chosen
  const visible = tasks.filter((task) => automationMatchesFilter(task, filter()))
  if (chosen?.kind === "task" && visible.some((task) => task.id === chosen.id)) return chosen
  if (loading) return undefined
  const first = visible[0]
  if (first) return { kind: "task", id: first.id }
  return tasks.length === 0 && filter() === "all" ? { kind: "new" } : { kind: "empty" }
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

/**
 * 读一段本机自动化会话的全量消息(结果抽屉读这次运行的同次回复与文件,DESIGN-desktop-execution-feedback §4.2):后台自动化连接的
 * 只读客户端由外壳给(鉴权由外壳的连接带上,面板不持有),只读、不唤醒、不加入服务器清单。登记点同 RunArtifactOpener。
 */
export type AutomationSessionReader = {
  /** 一段会话的全量消息(升序)。 */
  messages(connection: { serverKey: string; url: string }, sessionID: string): Promise<readonly SessionMessageWithParts[]>
  /** 这段会话自己所在的目录(旧记录没有关联时,运行的落点以它为准,不用任务现在的项目)。 */
  directory(connection: { serverKey: string; url: string }, sessionID: string): Promise<string>
}

const [sessionReader, setSessionReader] = createSignal<AutomationSessionReader | undefined>()

/** 登记读取方式;返回撤销函数(只撤销自己登记的那一个)。 */
export function registerAutomationSessionReader(reader: AutomationSessionReader): () => void {
  setSessionReader(() => reader)
  return () => {
    if (sessionReader() === reader) setSessionReader(undefined)
  }
}

export function automationSessionReader(): AutomationSessionReader | undefined {
  return sessionReader()
}
