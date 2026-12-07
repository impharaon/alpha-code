import { createEffect, createMemo, createSignal, For, on, onCleanup, Show } from "solid-js"
import type { HubRequestRecord, HubView } from "../../../../main/codepuppy-sidecar-messages"
import type { InstalledPackageV1 } from "../../../../preload/types"
import { t } from "../../../i18n"
import { extIpc } from "../../../extensions/ext-ipc"
import { openPackageManagement } from "../../../extensions/ext-hub-state"
// 纯函数模块直取(只有类型依赖):经 features/extensions 的入口会把整个定制中心组件树带进时间线卡片。
import { packageSections } from "../../../features/extensions/installed"
import { PackageAccountDialog } from "../../../extensions/package-account-dialog"
import { installedPackagePresentation, installSourceLabelKey, pluginInstallFailureDetail, pluginInstallFailureKey } from "../../../extensions/ext-package-presentation"
import { HUB_SUBJECT_UNVERIFIED } from "../../../extensions/package-copy"
import type { TimelineRow } from "../timeline-model"
import { useTimelineIntents } from "./timeline-intents"
import { redactText } from "./tool-redactor"

type HubInstallRow = Extract<TimelineRow, { kind: "hubInstall" }>
type Facts = {
  record: HubRequestRecord | null
  pack?: InstalledPackageV1
  view?: HubView
  authorization?: Awaited<ReturnType<typeof extIpc.packageAuthorization>>
  error?: string
}

type AccountItem = Extract<Facts["authorization"], { ok: true }>["items"][number]

function safeText(text: string) {
  const result = redactText(text, 4000)
  return result.ok ? result.value : t("codepuppy.timeline.hub.hidden")
}

/** Main-backed install receipt with account actions bound to that same installed package. */
export function HubInstallCard(props: { row: HubInstallRow }) {
  const intents = useTimelineIntents()
  const [facts, setFacts] = createSignal<Facts>({ record: null })
  const [refreshFacts, setRefreshFacts] = createSignal<() => Promise<void>>(async () => {})
  const [account, setAccount] = createSignal<{ packageId: string; label: string; needId: string } | null>(null)
  const [authBusy, setAuthBusy] = createSignal(false)
  const [authError, setAuthError] = createSignal("")
  createEffect(
    on(
      () => props.row.install,
      (call) => {
        setFacts({ record: null })
        setAccount(null)
        setAuthError("")
        setRefreshFacts(() => async () => {})
        if (call.operation === "search" || (!call.requestId && !call.packageId)) return
        let alive = true
        let revision = 0
        let timer: ReturnType<typeof setTimeout> | undefined
        const refresh = async () => {
          clearTimeout(timer)
          const current = ++revision
          const next = await (async (): Promise<Facts> => {
            const record = call.requestId ? await extIpc.hubRequest(call.requestId) : null
            const packageId = record?.packageId ?? call.packageId
            if (!packageId) return { record }
            const [packages, view, authorization] = await Promise.all([
              extIpc.installedPackages(),
              extIpc.hubView(intents.cloudDirectory),
              extIpc.packageAuthorization(packageId),
            ])
            return {
              record,
              pack: packages.ok ? packages.packages.find((pack) => pack.packageId === packageId) : undefined,
              view,
              authorization,
              ...(!packages.ok ? { error: packages.reason } : {}),
            }
          })().catch(
            (error: unknown): Facts => ({
              record: null,
              error: error instanceof Error ? error.message : String(error),
            }),
          )
          if (!alive || current !== revision) return
          setFacts(next)
          // Runtime MCP changes can complete without a Location reload report. Keep reading while pending.
          if (
            (next.record?.stage === "submitted" || call.phase === "running") &&
            next.record?.stage !== "failed"
          )
            timer = setTimeout(() => void refresh(), 1000)
        }
        setRefreshFacts(() => refresh)
        const off = extIpc.onHubViewChanged(() => void refresh())
        void refresh()
        onCleanup(() => {
          alive = false
          clearTimeout(timer)
          off()
        })
      },
    ),
  )

  const presentation = createMemo(() => {
    const call = props.row.install
    const current = facts()
    const pack = current.pack
    const name = safeText(pack?.displayName ?? current.record?.displayName ?? pack?.rootComponentName ?? call.name)
    const record = current.record
    // #1994:来源没核验过的调用不借包账本的来源说话 —— 卡上只写「来源待核实」。
    const source = pack && !call.unverified ? installedPackagePresentation(pack) : undefined
    const base = { name, source, detail: undefined as string | undefined, manage: undefined as string | undefined,
      packageId: pack?.packageId, login: undefined as Extract<AccountItem, { kind: "mcp-oauth" }> | undefined,
      token: undefined as Extract<AccountItem, { kind: "secret" }> | undefined }
    if (call.operation === "search")
      return { ...base, state: "search", title: t("codepuppy.timeline.hub.searching", { name }) }
    // #1994:来源没核验过 —— 只说调用本身走到哪了,不读包账本、不说「已添加」。
    if (call.unverified)
      return call.phase === "running"
        ? { ...base, source: undefined, state: "installing", title: t("codepuppy.timeline.hub.installing", { name }) }
        : call.phase === "error"
          ? { ...base, source: undefined, state: "failed", title: t("codepuppy.timeline.hub.installFailed") }
          : { ...base, source: undefined, state: "result", title: t("codepuppy.timeline.hub.unverified") }
    // 等你允许 / 已拒绝:卡上写名称与真实来源(执行闸记在调用上的那一个);来源不认识就不写。
    const recorded = call.unverified ? undefined : installSourceLabelKey(call.source)
    const approvalBase = { ...base, source: recorded ? { sourceKey: recorded, notRunning: [] } : undefined }
    if (call.approval === "waiting") return { ...approvalBase, state: "awaiting", title: t("codepuppy.timeline.hub.awaitingApproval", { name }) }
    if (call.approval === "declined") return { ...approvalBase, state: "declined", title: t("codepuppy.timeline.hub.declined", { name }) }
    if (!call.requestId && !call.packageId)
      return { ...base, state: "result", title: call.result ?? t("codepuppy.timeline.hub.installing", { name }) }
    if (record?.stage === "failed")
      return {
        ...base,
        state: "failed",
        title: t("codepuppy.timeline.hub.installFailed"),
        detail: record.outcome && !record.outcome.ok ? [t(pluginInstallFailureKey(record.outcome.code)), pluginInstallFailureDetail(record.outcome)].filter(Boolean).join(" ") : call.result,
      }
    if (record?.stage === "submitted" || (!pack && call.phase === "running"))
      return {
        ...base,
        state: "installing",
        title: t("codepuppy.timeline.hub.installing", { name }),
        detail: current.error,
      }
    if (!pack) return { ...base, state: "result", title: call.result ?? t("codepuppy.timeline.hub.unverified") }
    const added = t("codepuppy.timeline.hub.added", { name })
    if (source?.notRunning.length)
      return {
        ...base,
        state: "failed",
        title: added,
        detail: t("codepuppy.timeline.hub.failed"),
        manage: pack?.packageId,
      }
    const auth = current.authorization?.ok ? current.authorization.items : []
    const login = auth.find((item) => item.kind === "mcp-oauth" && !item.authenticated && item.status === "needs_auth")
    if (login)
      return {
        ...base,
        state: "login",
        login,
        title: added,
        detail: t("codepuppy.timeline.hub.login", { name: safeText(login.serviceName) }),
      }
    const token = auth.find(item => (item.kind === "secret" && !item.saved || item.kind === "option" && item.required && !item.configured))
    if (token) return { ...base, state: "token", token, title: added, detail: t(token.kind === "option" ? "codepuppy.ext.packagePendingConfig" : "codepuppy.timeline.hub.token") }
    const row = current.view?.rows.find((row) => row.id === pack?.packageId)
    if (pack?.desiredState === "enabled" && row?.state === "available")
      return {
        ...base,
        state: "available",
        title: t("codepuppy.timeline.hub.available", { name }),
        manage: pack.packageId,
      }
    if (pack && (pack.desiredState !== "enabled" || (row && row.state !== "reload-pending")))
      return {
        ...base,
        state: "failed",
        title: added,
        detail: `${t("codepuppy.timeline.hub.failed")} ${safeText(row?.stateReason?.detail ?? t("codepuppy.timeline.hub.disabled"))}`,
        manage: pack.packageId,
      }
    return {
      ...base,
      state: "pending",
      title: added,
      detail: safeText(current.error ?? row?.stateReason?.detail ?? t("codepuppy.timeline.hub.unverified")),
    }
  })
  const login = async () => {
    const item = presentation().login
    const packageId = presentation().packageId
    const authenticate = intents.authenticateMcp
    if (!item || !packageId || !authenticate || authBusy()) return
    setAuthBusy(true)
    setAuthError("")
    try {
      const result = await authenticate(item.serviceName)
      if (facts().pack?.packageId !== packageId) return
      if (!result.ok) setAuthError(t("codepuppy.ext.mcpAuthFailed"))
      await refreshFacts()()
    } catch {
      if (facts().pack?.packageId === packageId) setAuthError(t("codepuppy.ext.mcpAuthFailed"))
    } finally {
      setAuthBusy(false)
    }
  }
  return (
    <div class="a-tl-row" data-codepuppy-timeline-row="hubInstall">
      <div class="a-tc-safe a-tl-hcard" role="status" aria-live="polite" data-install-state={presentation().state}>
        <Show when={presentation().state === "declined" || presentation().name}>
          <span class="a-tl-hcard-mark" aria-hidden="true">
            <Show when={presentation().state === "declined"} fallback={presentation().name.slice(0, 1).toUpperCase()}>
              <svg viewBox="0 0 24 24">
                <circle cx="12" cy="12" r="8.5" />
                <path d="m6 6 12 12" />
              </svg>
            </Show>
          </span>
        </Show>
        <div class="a-tl-hcard-txt">
          <b>{presentation().title}</b>
          <Show when={presentation().state === "pending"}>
            <span>{t("codepuppy.timeline.hub.applying")}</span>
          </Show>
          <Show when={presentation().detail}>{(detail) => <span>{detail()}</span>}</Show>
          <Show when={props.row.install.unverified}>
            <span data-hub-subject="unverified">{HUB_SUBJECT_UNVERIFIED}</span>
          </Show>
          <Show when={presentation().source}>
            {(source) => (
              <>
                <span>
                  {t("codepuppy.ext.packageSource")}：{t(source().sourceKey)}
                </span>
                <For each={source().notRunning}>
                  {(item) => (
                    <span>
                      {safeText(item.sourceName)}：{t(item.reasonKey)}
                    </span>
                  )}
                </For>
              </>
            )}
          </Show>
          <Show when={presentation().login && intents.authenticateMcp}>
            <div class="a-tc-actions"><button type="button" class="a-tc-open" data-package-login-action="" disabled={authBusy()} onClick={() => void login()}>
              {t("codepuppy.timeline.hub.loginAction", { name: safeText(presentation().login!.serviceName) })}
            </button></div>
          </Show>
          <Show when={presentation().token}>
            {item => <div class="a-tc-actions"><button type="button" class="a-tc-open" data-package-token-action="" onClick={() => {
              const packageId = presentation().packageId
              if (packageId) setAccount({ packageId, label: safeText(item().serviceName), needId: item().prerequisiteId })
            }}>{t("codepuppy.timeline.hub.tokenAction", { name: safeText(item().serviceName) })}</button></div>}
          </Show>
          <Show when={authError()}>{message => <span role="alert">{message()}</span>}</Show>
          <Show when={presentation().manage}>
            {(packageId) => (
              <div class="a-tc-actions">
                <button type="button" class="a-tc-open" onClick={() => { const pack = facts().pack; openPackageManagement(packageId(), pack ? packageSections(pack)[0] : undefined) }}>
                  {t("codepuppy.timeline.hub.manage")}
                </button>
              </div>
            )}
          </Show>
        </div>
      </div>
      <Show when={account()}>
        {selected => <PackageAccountDialog packageId={selected().packageId} source={facts().pack?.source} label={selected().label} needId={selected().needId} save={intent => extIpc.savePackageSecrets(intent)} onClose={() => setAccount(null)} onSaved={() => refreshFacts()()} />}
      </Show>
    </div>
  )
}
