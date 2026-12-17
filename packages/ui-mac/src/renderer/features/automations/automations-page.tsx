// 自动化模式的主区(#shell-automations):左栏选中的任务的详情,或新建表单。没选过时打开第一条任务,一条都没有时就是新建表单。
// #1908:页面根就是本宿主的直接子节点,不经 Portal、不贴窗口定位。
import { createMemo, Match, onCleanup, Show, Switch } from "solid-js"
import { automationList, watchAutomations } from "../../automations/automation-list"
import { automationFilter, resolveAutomationView, setAutomationFilter, setAutomationOpen, showAutomation } from "../../automations/automation-state"
import { Button, EmptyState } from "../../design-system"
import { AutomationDetail } from "./automation-detail"
import { AutomationNewForm } from "./automation-new"
import "./automations-page.css"

export function AutomationsPage(props: { projectDir?: string }) {
  onCleanup(watchAutomations())
  const view = createMemo(() => resolveAutomationView(automationList.tasks(), automationList.status() === "loading"))
  const taskId = () => {
    const current = view()
    return current?.kind === "task" ? current.id : undefined
  }

  /** 新建表单的「取消」:回到之前看的任务;一条任务都没有时离开自动化。 */
  const cancelNew = () => {
    showAutomation(undefined)
    if (automationList.tasks().length === 0) setAutomationOpen(false)
  }

  let pageRoot: HTMLElement | undefined
  const onKey = (event: KeyboardEvent) => {
    if (event.key !== "Escape" || event.defaultPrevented) return
    // 页面在外壳主区里,与 ⌘K、结果抽屉这类叠层并存:页外还开着对话框时,这一下 Esc 归那一层。
    if ([...document.querySelectorAll('[role="dialog"], [role="alertdialog"]')].some((overlay) => !pageRoot?.contains(overlay))) return
    if (view()?.kind === "new" && automationList.tasks().length > 0) return cancelNew()
    setAutomationOpen(false)
  }
  document.addEventListener("keydown", onKey)
  onCleanup(() => document.removeEventListener("keydown", onKey))

  return (
    <div class="ui-feature-host" data-feature="automations">
      <div class="cp-auto-page" role="region" data-top-level-page="automation" aria-label="自动化" ref={(element) => (pageRoot = element)}>
        <Switch>
          <Match when={view()?.kind === "new"}>
            <AutomationNewForm projectDir={props.projectDir} onCreated={(id) => showAutomation({ kind: "task", id })} onCancel={cancelNew} />
          </Match>
          <Match when={view()?.kind === "empty"}>
            <div class="page cp-auto-empty" data-automation-empty={automationFilter()}>
              <EmptyState
                icon={automationFilter() === "cloud" ? "cloud" : "clock"}
                title={automationFilter() === "cloud" ? "当前筛选下没有云端任务" : "当前筛选下没有本机任务"}
                description="切换为全部任务或新建一条自动化"
                actions={
                  <>
                    <Button size="sm" variant="secondary" onClick={() => setAutomationFilter("all")}>
                      查看全部
                    </Button>
                    <Button size="sm" variant="primary" icon="plus" onClick={() => showAutomation({ kind: "new" })}>
                      新建自动化
                    </Button>
                  </>
                }
              />
            </div>
          </Match>
          <Match when={taskId()} keyed>
            {(id) => (
              <Show when={automationList.tasks().find((task) => task.id === id)}>
                {(task) => <AutomationDetail task={task()} onDeleted={() => showAutomation(undefined)} />}
              </Show>
            )}
          </Match>
        </Switch>
      </div>
    </div>
  )
}
