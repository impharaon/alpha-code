// Toast(solid-sonner)、Badge、RiskTag。
import { toast as sonner, Toaster as SonnerToaster } from "solid-sonner"
import { Show, type JSX } from "solid-js"
import { Icon } from "../icons"

/** 应用里只挂一个(由外壳挂载)。样式走 .ui-toast,图标走设计系统图标。 */
export function Toaster() {
  return (
    <SonnerToaster
      position="bottom-right"
      visibleToasts={4}
      toastOptions={{ unstyled: true, classes: { toast: "ui-root ui-toast", title: "t", description: "d" } }}
      icons={{
        success: <Icon name="circle-check" class="ok" />,
        error: <Icon name="circle-x" class="err" />,
        warning: <Icon name="circle-alert" />,
        info: <Icon name="info" />,
        loading: <Icon name="loader" class="spin" />,
      }}
    />
  )
}

/** 结果通知:标题一句话,description 可选;需要撤销等动作时给 action。 */
export const toast = {
  success: (title: string, description?: string) => sonner.success(title, { description }),
  /** 带 action 的报错要等用户处理:留着不自走(如「重新登录」),由用户点它或关掉。 */
  error: (title: string, description?: string, action?: { label: string; onClick: () => void }) =>
    sonner.error(title, action ? { description, duration: Number.POSITIVE_INFINITY, action: { label: action.label, onClick: () => action.onClick() } } : { description }),
  info: (title: string, description?: string) => sonner.info(title, { description }),
  action: (title: string, action: { label: string; onClick: () => void }, description?: string) =>
    sonner(title, { description, action: { label: action.label, onClick: () => action.onClick() } }),
  dismiss: (id?: string | number) => sonner.dismiss(id),
}

export type BadgeTone = "neutral" | "success" | "warning" | "error" | "info" | "ink" | "outline"

export function Badge(props: { tone?: BadgeTone; count?: boolean; square?: boolean; children: JSX.Element }) {
  return (
    <span
      class={["ui-badge", props.tone && props.tone !== "neutral" ? props.tone : "", props.count ? "count num" : "", props.square ? "sq" : ""]
        .filter(Boolean)
        .join(" ")}
    >
      {props.children}
    </span>
  )
}

export type RiskLevel = "low" | "mid" | "high" | "unknown"
const RISK_LABEL: Record<RiskLevel, string> = { low: "低风险", mid: "中风险", high: "高风险", unknown: "风险未知" }

/** 风险标签:三格强度条 + 文字,颜色从不单独承担信号。 */
export function RiskTag(props: { level: RiskLevel; label?: string }) {
  return (
    <span class={`ui-risk ${props.level}`}>
      <span class="bars" aria-hidden="true">
        <i />
        <i />
        <i />
      </span>
      <Show when={props.label} fallback={RISK_LABEL[props.level]}>
        {props.label}
      </Show>
    </span>
  )
}
