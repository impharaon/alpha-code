// 自动化模式的主区:把既有自动化面板挂在外壳工作面里(新建、编辑、立即运行、云档、登录时启动等能力原样保留)。
import { createSignal, Show } from "solid-js"
import { AutomationPanel } from "../../automations/automation-panel"
import "./automations-page.css"

export function AutomationsPage() {
  const [host, setHost] = createSignal<HTMLElement>()
  return (
    <div class="ui-feature-host" data-feature="automations" ref={setHost}>
      <Show when={host()}>{(element) => <AutomationPanel mount={element()} />}</Show>
    </div>
  )
}
