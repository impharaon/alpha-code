// 自动化模式的上下文左栏:全部 / 运行中 / 已暂停 / 模板 四个筛选 + 实时任务列表(#1911 3A,AC-02,已批样张 #shell-automations)。
// 列表读 main 的自动化清单并跟随 automation-event 刷新;点一条任务由主区面板打开它(面板仍是唯一的编辑与运行入口)。
import { createMemo, createSignal, For, onCleanup, onMount, Show } from "solid-js"
import type { AutomationTask } from "../../../shared/automation-types"
import {
  automationFilter,
  automationMatchesFilter,
  requestAutomation,
  setAutomationFilter,
  type AutomationFilter,
} from "../../automations/automation-state"
import {
  ContextualSidebar,
  EmptyState,
  SidebarBody,
  SidebarHeader,
  SidebarItem,
  SidebarSearchTrigger,
  SidebarSection,
  StatusIndicator,
  type Status,
} from "../../design-system"

export type ListedAutomation = AutomationTask & { nextFireAt: number | null; running: boolean }

export type AutomationsListApi = {
  list: () => Promise<{ tasks: ListedAutomation[]; state: { pausedAll?: boolean } }>
  onEvent: (cb: () => void) => () => void
}

const FILTERS: ReadonlyArray<{ value: AutomationFilter; label: string; icon: "list-tree" | "play" | "pause-circle" | "layers" }> = [
  { value: "all", label: "全部", icon: "list-tree" },
  { value: "running", label: "运行中", icon: "play" },
  { value: "paused", label: "已暂停", icon: "pause-circle" },
  { value: "templates", label: "模板", icon: "layers" },
]

/** 列表行的状态:正在执行 > 停用 > 上次结果。 */
export function automationRowStatus(task: ListedAutomation, pausedAll: boolean): Status {
  if (task.running) return "running"
  if (!task.enabled || pausedAll) return "idle"
  const last = task.lastRun?.status
  if (!last) return "pending"
  if (last === "ok") return "success"
  if (last === "skipped-overlap" || last === "skipped-cap") return "warning"
  return "error"
}

export function AutomationsSidebar(props: { api?: AutomationsListApi; onSearch: () => void; searchShortcut?: string }) {
  const api = () => props.api ?? (window.api.automations as unknown as AutomationsListApi)
  const [tasks, setTasks] = createSignal<readonly ListedAutomation[]>([])
  const [pausedAll, setPausedAll] = createSignal(false)
  const [failed, setFailed] = createSignal(false)
  const refresh = async () => {
    try {
      const listed = await api().list()
      setTasks(listed.tasks)
      setPausedAll(Boolean(listed.state.pausedAll))
      setFailed(false)
    } catch {
      setFailed(true)
    }
  }
  onMount(() => {
    void refresh()
    onCleanup(api().onEvent(() => void refresh()))
  })
  const visible = createMemo(() => tasks().filter((task) => automationMatchesFilter(task, automationFilter(), pausedAll())))
  const count = (value: AutomationFilter) => (value === "templates" ? undefined : tasks().filter((task) => automationMatchesFilter(task, value, pausedAll())).length)
  return (
    <ContextualSidebar label="自动化">
      <SidebarHeader title="自动化" />
      <SidebarSearchTrigger onOpen={props.onSearch} shortcut={props.searchShortcut} />
      <SidebarBody>
        <SidebarSection title="筛选">
          <For each={FILTERS}>
            {(filter) => (
              <SidebarItem
                label={filter.label}
                icon={filter.icon}
                active={automationFilter() === filter.value}
                meta={count(filter.value) === undefined ? undefined : <span class="num">{count(filter.value)}</span>}
                onSelect={() => setAutomationFilter(filter.value)}
              />
            )}
          </For>
        </SidebarSection>
        <Show
          when={automationFilter() !== "templates"}
          fallback={
            <SidebarSection title="模板">
              <SidebarItem label="每日总结" icon="calendar" description="每天晚上整理当天的工作" onSelect={() => requestAutomation({ kind: "template" })} />
            </SidebarSection>
          }
        >
          <SidebarSection title="任务">
            <Show when={!failed()} fallback={<EmptyState icon="circle-alert" title="读不到任务列表" />}>
              <Show when={visible().length > 0} fallback={<EmptyState icon="clock" title="没有任务" />}>
                <For each={visible()}>
                  {(task) => (
                    <SidebarItem
                      label={task.name}
                      meta={<StatusIndicator status={automationRowStatus(task, pausedAll())} variant="only" />}
                      onSelect={() => requestAutomation({ kind: "edit", id: task.id })}
                    />
                  )}
                </For>
              </Show>
            </Show>
          </SidebarSection>
        </Show>
      </SidebarBody>
    </ContextualSidebar>
  )
}
