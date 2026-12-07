// ApprovalDockCard(不阻断,停靠在输入框上方,可继续浏览对话) 与 ConsentDialog(阻断,必须明确同意)。
// 两者不可互换:工具审批用停靠卡,授权能力/敏感上传前的同意用对话框。
import { AlertDialog as KAlertDialog } from "@kobalte/core/alert-dialog"
import { createSignal, For, Show, type JSX } from "solid-js"
import { Icon, type IconName } from "../icons"
import { Button } from "../primitives/button"
import { RiskTag, type RiskLevel } from "../primitives/feedback"

/** 三键审批的唯一词汇(联网与工具 / 文件夹 / 命令同名同义,DESIGN-desktop-sole-authority-and-ux §4.5)。 */
export type ApprovalDecision = "deny" | "allow_once" | "allow_always"

const DEFAULT_LABELS: Record<ApprovalDecision, string> = { deny: "拒绝", allow_once: "允许一次", allow_always: "始终允许" }

/**
 * 停靠审批卡:标题与风险、来源靠右,正文一行目标,右下三键 `拒绝 / 允许一次 / 始终允许`
 * (ghost / primary + 自动聚焦 / secondary);`allowAlways={false}` 时只有前两键(每次都要问的操作)。
 */
export function ApprovalDockCard(props: {
  title: string
  icon?: IconName
  lead?: JSX.Element
  risk?: RiskLevel
  /** 风险标签文字(缺省按档位的中文词)。 */
  riskLabel?: string
  /** 来源标记(本机 / 云端 / 连接器名)。 */
  provenance?: JSX.Element
  status?: JSX.Element
  children: JSX.Element
  /** 给出则显示三键;不给则用 footer(例如表单自带的提交区)。 */
  onDecide?: (decision: ApprovalDecision) => void
  /** 是否提供「始终允许」;每次都要问的操作为 false(只剩两键,不画禁用的第三键)。 */
  allowAlways?: boolean
  /** 进行中:`true` = 整卡等待;给出某一键 = 那一键显示加载、其余不可点。 */
  pending?: boolean | ApprovalDecision
  /** 某一键暂不可用(例如目标还没核实完)。 */
  disabled?: Partial<Record<ApprovalDecision, boolean>>
  labels?: Partial<Record<ApprovalDecision, string>>
  /** 各键的额外属性(调用方的测试锚点等)。 */
  decisionAttrs?: (decision: ApprovalDecision) => Record<string, string>
  footerNote?: JSX.Element
  footer?: JSX.Element
  /** 区域标签的 id(给出则用 aria-labelledby 指向标题)。 */
  titleId?: string
  /** 「允许一次」是安全默认键:卡获得焦点的宿主(批准面板)要它带 autofocus;停靠区里的卡不抢焦点。 */
  autofocus?: boolean
  class?: string
}) {
  const busy = () => props.pending === true || typeof props.pending === "string"
  const button = (decision: ApprovalDecision, variant: "ghost" | "primary" | "secondary") => (
    <Button
      {...(props.decisionAttrs?.(decision) ?? {})}
      variant={variant}
      size="sm"
      autofocus={props.autofocus && decision === "allow_once" ? true : undefined}
      loading={props.pending === decision}
      disabled={(busy() && props.pending !== decision) || props.disabled?.[decision]}
      data-approval-decision={decision}
      onClick={() => props.onDecide?.(decision)}
    >
      {props.labels?.[decision] ?? DEFAULT_LABELS[decision]}
    </Button>
  )
  return (
    <section class={["ui-approval", props.class ?? ""].filter(Boolean).join(" ")} role="region" aria-label={props.titleId ? undefined : props.title} aria-labelledby={props.titleId}>
      <div class="ui-approval-h">
        {props.lead ?? <Show when={props.icon}>{(icon) => <Icon name={icon()} size={16} class="muted" />}</Show>}
        <b id={props.titleId}>{props.title}</b>
        <Show when={props.risk}>{(risk) => <RiskTag level={risk()} label={props.riskLabel} />}</Show>
        <span class="grow" />
        {props.status}
        {props.provenance}
      </div>
      <div class="ui-approval-b">{props.children}</div>
      <Show when={props.onDecide} fallback={props.footer}>
        <div class="ui-approval-f end">
          <Show when={props.footerNote}>
            <span class="left faint">{props.footerNote}</span>
          </Show>
          {button("deny", "ghost")}
          {button("allow_once", "primary")}
          <Show when={props.allowAlways ?? true}>{button("allow_always", "secondary")}</Show>
        </div>
      </Show>
    </section>
  )
}

/** 卡上那一行目标:可选的人话动词 + 完整显示的目标(长地址换行,不截断)+ 可选徽标。 */
export function ApprovalTarget(props: { what?: JSX.Element; children?: JSX.Element; badge?: JSX.Element }) {
  return (
    <div class="ui-target">
      <Show when={props.what}>
        <span class="what">{props.what}</span>
      </Show>
      <Show when={props.children}>
        <span class="ui-cmd">{props.children}</span>
      </Show>
      {props.badge}
    </div>
  )
}

/** 来源标记:本机 / 云端 / 连接器名。 */
export function ApprovalProvenance(props: { icon?: IconName; children: JSX.Element }) {
  return (
    <span class="ui-prov">
      <Show when={props.icon}>{(icon) => <Icon name={icon()} size={12} />}</Show>
      {props.children}
    </span>
  )
}

export type ConsentItem = { icon?: IconName; label: string; risk?: RiskLevel }

/**
 * 阻断式同意:列出将被允许的每一项及其风险。点外面不关闭;Esc 等同「不允许」。
 * onAllow 可返回 Promise:进行中按钮加载,失败时保持打开并显示原因。
 */
export function ConsentDialog(props: {
  open: boolean
  title: string
  lead?: JSX.Element
  description?: JSX.Element
  items: ReadonlyArray<ConsentItem>
  allowLabel?: string
  denyLabel?: string
  onAllow: () => void | Promise<void>
  onDeny: () => void
}) {
  const [pending, setPending] = createSignal(false)
  const [error, setError] = createSignal<string>()
  const allow = async () => {
    setPending(true)
    setError(undefined)
    try {
      await props.onAllow()
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause))
    } finally {
      setPending(false)
    }
  }
  return (
    <KAlertDialog open={props.open} onOpenChange={(open) => !open && !pending() && props.onDeny()}>
      <KAlertDialog.Portal>
        <div class="ui-root ui-scrim is-fixed">
          <KAlertDialog.Content class="ui-dialog static is-consent">
            <div class="ui-dialog-h">
              {props.lead}
              <KAlertDialog.Title as="h3">{props.title}</KAlertDialog.Title>
            </div>
            <div class="ui-dialog-b">
              <Show when={props.description}>
                <KAlertDialog.Description>{props.description}</KAlertDialog.Description>
              </Show>
              <ul class="ui-consent-list">
                <For each={props.items}>
                  {(item) => (
                    <li>
                      <Show when={item.icon}>{(icon) => <Icon name={icon()} size={14} class="muted" />}</Show>
                      <span class="grow">{item.label}</span>
                      <Show when={item.risk}>{(risk) => <RiskTag level={risk()} />}</Show>
                    </li>
                  )}
                </For>
              </ul>
              <Show when={error()}>
                <p class="ui-error" role="alert">
                  <Icon name="circle-alert" size={12} />
                  {error()}
                </p>
              </Show>
            </div>
            <div class="ui-dialog-f">
              <Button variant="secondary" size="sm" disabled={pending()} onClick={() => props.onDeny()}>
                {props.denyLabel ?? "不允许"}
              </Button>
              <Button variant="primary" size="sm" loading={pending()} onClick={() => void allow()}>
                {props.allowLabel ?? "允许"}
              </Button>
            </div>
          </KAlertDialog.Content>
        </div>
      </KAlertDialog.Portal>
    </KAlertDialog>
  )
}
