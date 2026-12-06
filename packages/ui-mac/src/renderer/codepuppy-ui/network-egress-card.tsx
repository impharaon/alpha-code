import { createEffect, createMemo, createSignal, For, onCleanup, onMount, Show } from "solid-js"
import { Portal } from "solid-js/web"
import type { EgressApproval, EgressDecision, EgressDecisionReceipt, EgressViewer, NetworkEgressApi, SessionRef } from "../../shared/network-egress-wire"
import { exemptGuardTabIndex, MODAL_EXEMPT_ATTR, returnFocusToDialog } from "./dialog-core"
import { createNetworkEgressFeed, networkSessionRef } from "./network-egress"
import { sandboxApplied, sandboxGeneration } from "./sandbox-state"
import { Button } from "./Button"
import { RiskTag } from "./RiskTag"
import { t } from "../i18n"
import "./permission-dialog.css"

/** 已绑上本机会话观看者的停靠区个数。窗口级宿主只在一个都没有时列,同一时刻一张请求只有一处列它。 */
const [boundSessionViewers, setBoundSessionViewers] = createSignal(0)

/**
 * 对话停靠区的出网卡(DESIGN-v033-plugins-preview-office §4.2):只在看得见(对话模式、本会话是路由会话)时以 session 观看者列出,
 * tree = 本会话及其子助手;`display: none` 的停靠区不登记为观看者。其它时候窗口级宿主列。
 */
export function SessionNetworkEgressCards(props: {
  identity: () => { serverKey: string; directory: string; sessionID: string } | undefined
  visible: () => boolean
  descendants: (sessionID: string) => readonly string[]
}) {
  const [session, setSession] = createSignal<SessionRef>()
  createEffect(() => {
    const identity = props.identity()
    sandboxGeneration()
    const applied = sandboxApplied()
    const visible = props.visible()
    setSession(undefined)
    if (!identity || !visible || !applied || !window.api?.networkEgress) return
    let stale = false
    void networkSessionRef(identity).then((value) => { if (!stale) setSession(value) }, () => {})
    onCleanup(() => { stale = true })
  })
  // 子树变了才换一份观看者(按 id 比较,不因同一棵树的重算重列)。
  const viewer = createMemo<EgressViewer | undefined>(
    () => {
      const bound = session()
      if (!bound) return undefined
      return { kind: "session", session: bound, tree: [bound, ...props.descendants(bound.sessionID).map((sessionID) => ({ ...bound, sessionID }))] }
    },
    undefined,
    { equals: (a, b) => JSON.stringify(a) === JSON.stringify(b) },
  )
  // 真的绑上本机会话才算这个停靠区在列:自动化引擎上的会话、SSH 会话、已经不在的会话都绑不上,请求仍由窗口级宿主列。
  const bound = createMemo(() => viewer() !== undefined)
  createEffect(() => {
    if (!bound()) return
    setBoundSessionViewers((count) => count + 1)
    onCleanup(() => setBoundSessionViewers((count) => count - 1))
  })
  return <Show when={viewer()} keyed>{(bound) => <NetworkEgressCards viewer={bound} api={window.api.networkEgress} />}</Show>
}

/**
 * 窗口级出网宿主(§4.2):没有停靠区绑上本机会话观看者时(首页、定制中心、自动化、设置,以及自动化引擎 / SSH / 已不在的会话)
 * 以 window 观看者列出。`active` 只给测试覆盖;缺省即这条规则。
 * body 下的顶层非模态 Portal,带豁免标记:安装确认框开着时批准卡照样看得见、点得动、Tab 得进;首尾守卫把焦点交回对话框。
 */
export function WindowNetworkEgressHost(props: { api: NetworkEgressApi; active?: () => boolean }) {
  const active = () => (props.active ? props.active() : boundSessionViewers() === 0)
  return (
    <Show when={active()}>
      <Portal>
        <WindowNetworkEgressLayer api={props.api} />
      </Portal>
    </Show>
  )
}

function WindowNetworkEgressLayer(props: { api: NetworkEgressApi }) {
  let host: HTMLDivElement | undefined
  const guards: HTMLSpanElement[] = []
  onMount(() => guards.forEach((guard) => (guard.tabIndex = exemptGuardTabIndex(document))))
  // 宿主里最后一张卡落定退场、而焦点正在宿主内:焦点先交回对话框,不掉回 body。
  const empty = () => { if (host?.contains(document.activeElement)) returnFocusToDialog(document, 1) }
  return (
    <div ref={(element) => (host = element)} class="a-network-egress-host" {...{ [MODAL_EXEMPT_ATTR]: "" }}>
      <span ref={(element) => guards.push(element)} data-dialog-focus-guard="start" tabIndex={-1} onFocus={() => returnFocusToDialog(document, -1)} />
      <NetworkEgressCards viewer={{ kind: "window" }} api={props.api} onEmpty={empty} />
      <span ref={(element) => guards.push(element)} data-dialog-focus-guard="end" tabIndex={-1} onFocus={() => returnFocusToDialog(document, 1)} />
    </div>
  )
}

export function NetworkEgressCards(props: { viewer: EgressViewer; api: NetworkEgressApi; onEmpty?: () => void }) {
  const feed = createNetworkEgressFeed(props.api, props.viewer)
  const [rememberFailed, setRememberFailed] = createSignal(false)
  onCleanup(feed.dispose)
  const waiting = () => feed.state.cards.filter((request) => request.state !== "resolved")
  // 卡的清理先于它的节点离开文档,所以这时焦点仍在卡里,宿主来得及把它交回对话框。
  const exited = () => { if (waiting().length === 0) props.onEmpty?.() }
  return <div data-network-egress-cards>
    <Show when={feed.state.failed}><p role="alert">{t("codepuppy.network.readFailed")} <Button size="sm" onClick={() => void feed.load()}>{t("codepuppy.network.retry")}</Button></p></Show>
    <Show when={rememberFailed()}><p role="alert">{t("codepuppy.network.rememberFailed")}</p></Show>
    <For each={waiting()}>{(request) => <NetworkEgressCard request={request} api={props.api} ready={feed.state.ready} onReceipt={(receipt) => setRememberFailed(receipt.persistenceError === "io")} onExit={exited} />}</For>
  </div>
}

export function NetworkEgressCard(props: { request: EgressApproval; api: NetworkEgressApi; ready: boolean; onReceipt(receipt: EgressDecisionReceipt): void; onExit?: () => void }) {
  const [busy, setBusy] = createSignal<EgressDecision>()
  const [failed, setFailed] = createSignal(false)
  let disposed = false
  onCleanup(() => { disposed = true; props.onExit?.() })
  const decide = async (decision: EgressDecision) => {
    if (busy() || !props.ready) return
    setBusy(decision)
    setFailed(false)
    try {
      const result = await props.api.decide({ requestID: props.request.requestID, decision })
      if (result.ok) props.onReceipt(result.value)
      if (disposed) return
      if (!result.ok) { setFailed(true); return }
    } catch { if (!disposed) setFailed(true) }
    finally { if (!disposed) setBusy(undefined) }
  }
  return <section class="a-permission-panel a-network-egress-card" data-network-egress-request={props.request.requestID} aria-label={t("codepuppy.network.title")} aria-busy={busy() ? "true" : undefined}>
    <header class="a-permission-panel-header"><strong class="a-permission-panel-title">{t("codepuppy.network.title")}</strong><RiskTag level="unknown" /></header>
    <div class="a-permission-panel-body">
      <div class="a-permission-resources"><code>{props.request.destination.host}:{props.request.destination.port}</code></div>
      {/* No recipients: no conversation was running tools, so main showed it to the viewed conversation (design §4.9). */}
      <p>{t(props.request.recipients.length ? "codepuppy.network.unknown" : "codepuppy.network.viewed")}</p>
      <p>{t(props.request.site.kind === "domain" ? "codepuppy.network.scope" : "codepuppy.network.hostScope", { site: props.request.site.value })}</p>
      <Show when={props.request.state === "connection-expired"}><p role="status">{t(props.request.recipients.length ? "codepuppy.network.expired" : "codepuppy.network.viewedExpired")}</p></Show>
      <Show when={failed()}><p role="alert">{t("codepuppy.network.decideFailed")}</p></Show>
    </div>
    <Show when={props.request.state !== "resolved"}>
      <footer class="a-permission-panel-footer a-permission-actions">
        <Button variant="danger" disabled={!!busy() || !props.ready} onClick={() => void decide("deny")} data-network-egress-decision="deny">{t("codepuppy.network.deny")}</Button>
        <Button disabled={!!busy() || !props.ready} onClick={() => void decide("allow-persist")} data-network-egress-decision="allow-persist">{t("codepuppy.network.remember")}</Button>
        <Button variant="primary" loading={busy() === "allow-session"} disabled={!!busy() || !props.ready} onClick={() => void decide("allow-session")} data-network-egress-decision="allow-session">{t("codepuppy.network.allow")}</Button>
      </footer>
    </Show>
  </section>
}
