// 自动化模式的主区:把既有自动化面板直接渲染在外壳工作面里(新建、编辑、立即运行、云档、登录时启动等能力原样保留)。
// #1908:页面根就是本宿主的直接子节点,不经 Portal、不贴窗口定位。
import { AutomationPanel } from "../../automations/automation-panel"
import "./automations-page.css"

export function AutomationsPage() {
  return (
    <div class="ui-feature-host" data-feature="automations">
      <AutomationPanel />
    </div>
  )
}
