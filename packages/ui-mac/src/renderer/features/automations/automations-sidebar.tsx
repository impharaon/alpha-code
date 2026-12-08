// 自动化模式的上下文左栏(已批样张 #shell-automations):标题 + 新建、搜索、全部 / 本机 / 云端(带个数)、
// 两行任务行(状态点在前;第二行是下次运行 / 运行中 · 已用时 / 已暂停 / 上次失败 · 日期;云端任务行尾一朵云),
// 底部是「登录时启动 Code Puppy」开关。样张没有「全部暂停」:它是标题旁的一个按钮(暂停 / 恢复全部任务)。
// 列表读 main 的自动化清单并跟随 automation-event 刷新;点一条任务由主区打开它(行高亮),点「+」由主区新建。
import { createEffect, createMemo, createSignal, For, onCleanup, onMount, Show } from "solid-js"
import { automationList, notePauseAllResult, refreshAutomations, taskPaused, watchAutomations, type ListedTask } from "../../automations/automation-list"
import {
  automationFilter,
  automationMatchesFilter,
  resolveAutomationView,
  setAutomationFilter,
  showAutomation,
  type AutomationFilter,
} from "../../automations/automation-state"
import { fmtWhen } from "../../automations/automation-when"
import { scheduleRefusalCopy } from "../../automations/schedule-refusal-copy"
import {
  ContextualSidebar,
  EmptyState,
  Icon,
  IconButton,
  SegmentedControl,
  SidebarBody,
  SidebarFilter,
  SidebarFooter,
  SidebarHeader,
  SidebarItem,
  SidebarSearchTrigger,
  StatusIndicator,
  Switch,
  toast,
  type Status,
} from "../../design-system"
import { t } from "../../i18n"

export type ListedAutomation = ListedTask

/** 列表行的状态:正在执行 > 停用 > 上次结果。 */
export function automationRowStatus(task: ListedAutomation, pausedAll: boolean): Status {
  if (task.running) return "running"
  if (taskPaused(task, pausedAll)) return "idle"
  const last = task.lastRun?.status
  if (!last) return "pending"
  if (last === "ok") return "success"
  if (last === "skipped-overlap" || last === "skipped-cap") return "warning"
  if (last === "stopped") return "cancelled"
  return "error"
}

const pad = (n: number) => String(n).padStart(2, "0")

/** 已用时:「02:14」,满一小时「1:02:14」。 */
export function elapsedText(ms: number): string {
  const total = Math.max(0, Math.floor(ms / 1000))
  const hours = Math.floor(total / 3600)
  const minutes = Math.floor((total % 3600) / 60)
  const seconds = total % 60
  return hours > 0 ? `${hours}:${pad(minutes)}:${pad(seconds)}` : `${pad(minutes)}:${pad(seconds)}`
}

/** 上次运行失败、此刻没在跑也没暂停的任务:左栏第二行写「上次失败」,窄轨「自动化」上的红色个数数的就是它们。 */
export function automationLastRunFailed(task: ListedAutomation, pausedAll: boolean): boolean {
  if (task.running || taskPaused(task, pausedAll)) return false
  const status = task.lastRun?.status
  return status === "failed" || status === "timeout"
}

/** 窄轨「自动化」上的个数:上次运行失败的任务数。 */
export function automationAttentionCount(): number {
  return automationList.tasks().filter((task) => automationLastRunFailed(task, automationList.pausedAll())).length
}

/** 任务行的第二行:运行中 · 已用时 > 已暂停 > 上次失败 · 日期 > 下次运行时间。 */
export function automationRowWhen(task: ListedAutomation, pausedAll: boolean, now: number): string {
  if (task.running) return task.runningSince ? `运行中 · ${elapsedText(now - task.runningSince)}` : "运行中"
  if (taskPaused(task, pausedAll)) return "已暂停"
  if (automationLastRunFailed(task, pausedAll)) {
    const at = new Date(task.lastRun!.at)
    return `上次失败 · ${pad(at.getMonth() + 1)}-${pad(at.getDate())}`
  }
  return task.nextFireAt ? fmtWhen(task.nextFireAt, now) : "—"
}

export function AutomationsSidebar(props: { onSearch: () => void; searchShortcut?: string }) {
  // U06:与主区共用同一个清单读者(云端任务带平台上的真实启停与下次运行)。
  const tasks = automationList.tasks
  const pausedAll = automationList.pausedAll
  const failed = () => automationList.status() === "error"
  onMount(() => onCleanup(watchAutomations()))

  // 有任务在跑时每秒走一次表(只为「运行中 · 已用时」)。
  const [now, setNow] = createSignal(Date.now())
  createEffect(() => {
    if (!tasks().some((task) => task.running)) return
    setNow(Date.now())
    const timer = setInterval(() => setNow(Date.now()), 1000)
    onCleanup(() => clearInterval(timer))
  })

  const visible = createMemo(() => tasks().filter((task) => automationMatchesFilter(task, automationFilter())))
  const count = (value: AutomationFilter) => tasks().filter((task) => automationMatchesFilter(task, value)).length
  const filters = () => [
    { value: "all" as const, label: "全部", count: count("all") },
    { value: "local" as const, label: "本机", count: count("local") },
    { value: "cloud" as const, label: "云端", count: count("cloud") },
  ]

  // 主区此刻打开的那条任务:左栏高亮它。
  const current = () => {
    const view = resolveAutomationView(tasks(), automationList.status() === "loading")
    return view?.kind === "task" ? view.id : undefined
  }

  // 「登录时启动」与「全部暂停」:点了原地转圈,结果回来才定;没做成说原因,状态停在原位。
  const [loginPending, setLoginPending] = createSignal(false)
  const [pausePending, setPausePending] = createSignal(false)
  const setLoginItem = async (enabled: boolean) => {
    setLoginPending(true)
    try {
      await window.api.automations.loginItem(enabled)
    } catch {
      toast.error(enabled ? "没能设为登录时启动" : "没能取消登录时启动", "请再试一次。")
    } finally {
      setLoginPending(false)
      void refreshAutomations()
    }
  }
  const setPaused = async (pause: boolean) => {
    const failedTitle = t(pause ? "codepuppy.auto.pauseAllFailed" : "codepuppy.auto.resumeAllFailed")
    setPausePending(true)
    try {
      const result = await window.api.automations.pauseAll(pause)
      // 没改回去的那几条在平台上停在这次要的状态:回读成功之前照它显示,不按本机的暂停态写「已暂停」。
      notePauseAllResult(pause, result)
      // U01:云端任务没停住 / 没开起来 ⇒ 状态没变(开关随清单停在原位),并说明原因。
      if (!result.ok) toast.error(failedTitle, result.code ? scheduleRefusalCopy(result.code, result.netLayer) : undefined)
    } catch {
      toast.error(failedTitle, "请再试一次。")
    } finally {
      setPausePending(false)
      void refreshAutomations()
    }
  }

  return (
    <ContextualSidebar label="自动化">
      <SidebarHeader
        title="自动化"
        actions={
          <>
            <Show when={tasks().length > 0}>
              <IconButton
                icon={pausePending() ? "loader" : pausedAll() ? "play" : "pause"}
                class={pausePending() ? "cp-auto-spin" : undefined}
                label={pausedAll() ? t("codepuppy.auto.resumeAll") : t("codepuppy.auto.pauseAll")}
                aria-busy={pausePending() ? "true" : undefined}
                disabled={pausePending()}
                data-automation-pause-all={pausedAll() ? "paused" : "running"}
                onClick={() => void setPaused(!pausedAll())}
              />
            </Show>
            <IconButton icon="plus" label="新建自动化" onClick={() => showAutomation({ kind: "new" })} />
          </>
        }
      />
      <SidebarSearchTrigger onOpen={props.onSearch} shortcut={props.searchShortcut} />
      <SidebarFilter>
        <SegmentedControl size="sm" label="运行位置" value={automationFilter()} onChange={setAutomationFilter} items={filters()} />
      </SidebarFilter>
      <SidebarBody>
        <Show when={!failed()} fallback={<EmptyState icon="circle-alert" title="读不到任务列表" />}>
          <Show when={visible().length > 0} fallback={<EmptyState icon="clock" title="没有任务" />}>
            <For each={visible()}>
              {(task) => (
                <SidebarItem
                  label={task.name}
                  lead={<StatusIndicator status={automationRowStatus(task, pausedAll())} variant="only" />}
                  description={<span class="num">{automationRowWhen(task, pausedAll(), now())}</span>}
                  meta={task.execution === "cloud" ? <Icon name="cloud" size={14} class="faint" label="云端" /> : undefined}
                  active={current() === task.id}
                  onSelect={() => showAutomation({ kind: "task", id: task.id })}
                />
              )}
            </For>
          </Show>
        </Show>
      </SidebarBody>
      <SidebarFooter>
        <div class="cs-item cs-switch-row">
          <span class="lbl muted">{t("codepuppy.auto.loginItem")}</span>
          <Switch ariaLabel={t("codepuppy.auto.loginItem")} checked={automationList.loginItem()} pending={loginPending()} disabled={loginPending()} onChange={(next) => void setLoginItem(next)} />
        </div>
      </SidebarFooter>
    </ContextualSidebar>
  )
}
