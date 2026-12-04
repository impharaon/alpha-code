// ApprovalDockCard(不阻断,停靠在输入框上方,可继续浏览对话) 与 ConsentDialog(阻断,必须明确同意)。
// 两者不可互换:工具审批用停靠卡,授权能力/敏感上传前的同意用对话框。
import { AlertDialog as KAlertDialog } from "@kobalte/core/alert-dialog"
import { createSignal, For, Show, type JSX } from "solid-js"
import { Icon, type IconName } from "../icons"
import { Button } from "../primitives/button"
import { RiskTag, type RiskLevel } from "../primitives/feedback"

export type ApprovalDecision = "once" | "session" | "reject"

export function ApprovalDockCard(props: {
  title: string
  icon?: IconName
  lead?: JSX.Element
  risk?: RiskLevel
  /** 来源标记(本机 / 云端 / 连接器名)。 */
  provenance?: JSX.Element
  status?: JSX.Element
  children: JSX.Element
  /** 给出则显示「拒绝 / 本次会话都允许 / 允许」;不给则用 footer(例如表单自带的提交区)。 */
  onDecide?: (decision: ApprovalDecision) => void
  /** 是否提供「本次会话都允许」。 */
  allowSession?: boolean
  pending?: boolean
  footerNote?: JSX.Element
  footer?: JSX.Element
}) {
  return (
    <section class="ui-approval" role="region" aria-label={props.title}>
      <div class="ui-approval-h">
        {props.lead ?? <Show when={props.icon}>{(icon) => <Icon name={icon()} size={14} class="muted" />}</Show>}
        <b>{props.title}</b>
        <Show when={props.risk}>{(risk) => <RiskTag level={risk()} />}</Show>
        <span class="grow" />
        {props.status}
        {props.provenance}
      </div>
      <div class="ui-approval-b">{props.children}</div>
      <Show when={props.onDecide} fallback={props.footer}>
        {(decide) => (
          <div class="ui-approval-f">
            <span class="left faint">{props.footerNote}</span>
            <Button variant="ghost" size="sm" disabled={props.pending} onClick={() => decide()("reject")}>
              拒绝
            </Button>
            <Show when={props.allowSession ?? true}>
              <Button variant="secondary" size="sm" disabled={props.pending} onClick={() => decide()("session")}>
                本次会话都允许
              </Button>
            </Show>
            <Button variant="primary" size="sm" loading={props.pending} onClick={() => decide()("once")}>
              允许
            </Button>
          </div>
        )}
      </Show>
    </section>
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
