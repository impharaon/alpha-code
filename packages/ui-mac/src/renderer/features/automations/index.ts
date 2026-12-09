// features/automations 的唯一公开入口(ADR-056 决定 3)。
export { AutomationsSidebar, automationAttentionCount, automationRowStatus, type ListedAutomation } from "./automations-sidebar"
export { watchAutomations } from "../../automations/automation-list"
export { AutomationsPage } from "./automations-page"
