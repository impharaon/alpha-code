import { createEffect, createMemo, createResource, createSignal, For, onCleanup, Show } from "solid-js"
import {
  HOST_CODE_DISCLOSURE,
  type HostCodeError,
  type HostCodePreview,
  type HostCodePreviewRequest,
  type HostCodeRuntimeView,
} from "../../../../ext/host/shared/host-code"
import type { ExtensionStatusProjectionV1, PackageScopeKey } from "../../../../ext/host/shared/extension-status-projection"
import { Button } from "../codepuppy-ui/Button"
import { Dialog } from "../codepuppy-ui/Dialog"
import { extIpc } from "./ext-ipc"
import { setExtHubOpen, setHubSection } from "./ext-hub-state"
import { useExtensionStatus } from "./extension-status-client"
import { extensionStatusWord, type ExtensionStatusWord } from "./extension-status-word"
import { runExtensionProblemAction } from "./extension-problem-action"
import { Button as DsButton, InlineNotice } from "../design-system"
import "../codepuppy-ui/banner.css"
import "./runtime-plugins.css"

type ConsentResult =
  | { kind: "cancelled" }
  | { kind: "confirmed"; packageId: string; name: string }
  | { kind: "failed"; code: HostCodeError }
type ConsentPrompt = {
  preview: HostCodePreview
  action: HostCodePreviewRequest["action"]
  requestId: string
  complete(result: ConsentResult): void
}
const [prompt, setPrompt] = createSignal<ConsentPrompt>()
const [consentBusy, setConsentBusy] = createSignal(false)
const [locate, setLocate] = createSignal<string>()
let captured: { key: string; preview: HostCodePreview; requestId: string } | undefined

/** The renderer sends only the main-issued preview and UUID. Cancellation never calls confirm. */
export async function requestHostCodeConsent(request: HostCodePreviewRequest): Promise<ConsentResult> {
  const key = JSON.stringify(request)
  const preview =
    captured?.key === key
      ? { ok: true as const, value: captured.preview }
      : await extIpc.hostCode
          .preview(request)
          .catch(() => ({ ok: false as const, code: "runtime-unavailable" as const }))
  if (!preview.ok) return { kind: "failed", code: preview.code }
  if (preview.value.disclosure !== "host-code-unsandboxed-v1") return { kind: "failed", code: "runtime-unavailable" }
  captured = captured?.key === key ? captured : { key, preview: preview.value, requestId: crypto.randomUUID() }
  const requestId = captured.requestId
  if (!preview.value.consentRequired) {
    captured = undefined
    const result = await extIpc.hostCode
      .confirm({ previewId: preview.value.previewId, requestId })
      .catch(() => ({ ok: false as const, code: "runtime-unavailable" as const }))
    return result.ok
      ? { kind: "confirmed", packageId: result.value.packageId, name: preview.value.name }
      : { kind: "failed", code: result.code }
  }
  prompt()?.complete({ kind: "cancelled" })
  return new Promise((resolve) =>
    setPrompt({ preview: preview.value, action: request.action, requestId, complete: resolve }),
  )
}

export function HostCodeConsentDialog() {
  const cancel = () => {
    const current = prompt()
    setPrompt(undefined)
    current?.complete({ kind: "cancelled" })
  }
  onCleanup(cancel)
  const confirm = async () => {
    const current = prompt()
    if (!current || consentBusy()) return
    setConsentBusy(true)
    captured = undefined
    try {
      const result = await extIpc.hostCode.confirm({
        previewId: current.preview.previewId,
        requestId: current.requestId,
      })
      setPrompt(undefined)
      current.complete(
        result.ok
          ? { kind: "confirmed", packageId: result.value.packageId, name: current.preview.name }
          : { kind: "failed", code: result.code },
      )
    } catch {
      setPrompt(undefined)
      current.complete({ kind: "failed", code: "runtime-unavailable" })
    } finally {
      setConsentBusy(false)
    }
  }
  return (
    <Dialog
      open={!!prompt()}
      title={`启用「${prompt()?.preview.name ?? ""}」？`}
      size="sm"
      onClose={cancel}
      busy={consentBusy()}
      dismissible={!consentBusy()}
      footer={
        <>
          <Button variant="secondary" autofocus disabled={consentBusy()} onClick={cancel}>
            取消
          </Button>
          <Button variant="primary" disabled={consentBusy()} onClick={() => void confirm()}>
            {prompt()?.action === "enable" ? "允许并启用" : "允许并安装"}
          </Button>
        </>
      }
    >
      <div data-runtime-install-risk="">
        <p class="runtime-plugin-identity">
          <b>{prompt()?.preview.name}</b> · {prompt()?.preview.sourceLabel}
        </p>
        <p class="runtime-plugin-revision">{prompt()?.preview.revisionLabel}</p>
        <p class="runtime-plugin-risk-copy">{HOST_CODE_DISCLOSURE}</p>
      </div>
    </Dialog>
  )
}

export function hostCodeErrorText(code: HostCodeError | "disabled" | undefined): string {
  if (!code) return "正在启用"
  const copy: Record<HostCodeError | "disabled", string> = {
    "unknown-preview": "安装预览已改变，请重新选择插件。",
    "source-changed": "插件来源已改变，请重新选择来源。",
    "project-changed": "项目位置已改变，请重新打开项目。",
    "revision-changed": "插件版本已改变，请重新查看安装信息。",
    "consent-required": "尚未允许此插件在本机运行代码。",
    "managed-install-required": "请在定制中心安装固定版本，再启用此插件。",
    "policy-denied": "管理规则不允许启用此插件。",
    "project-untrusted": "请先允许此项目使用扩展，再启用此插件。",
    "integrity-mismatch": "插件文件已改变，请重新安装。",
    "abi-incompatible": "此插件不支持当前应用，无法启用。",
    "path-escape": "插件包含指向来源目录以外的文件，无法安装。",
    "reserved-id": "插件使用了应用保留的标识，已停用。",
    quarantined: "插件已因异常停用，只有点「重新启用」才会重试。",
    "runtime-unavailable": "运行环境暂时不可用，插件尚未运行。",
    "transaction-failed": "未能保存插件设置，请重试。",
    disabled: "此插件已停用。",
  }
  return copy[code] ?? "插件未能启用，请查看定制中心。"
}

export function useRuntimePlugins(directory: () => string | undefined, enabled: () => boolean = () => true) {
  const [view, { refetch }] = createResource(
    () => (enabled() ? (directory() ?? "") : false),
    () => Promise.resolve().then(() => extIpc.hostCode.view(directory())),
  )
  onCleanup(
    extIpc.onHubViewChanged(() => {
      if (enabled()) void refetch()
    }),
  )
  return {
    rows: () => {
      if (view.error) return []
      const result = view()
      return result?.ok ? result.value : []
    },
    error: () => !!view.error || view()?.ok === false,
    refresh: refetch,
  }
}

export function openRuntimePluginManagement(item: PackageScopeKey) {
  setLocate(JSON.stringify([item.packageId, item.scopeKey]))
  setHubSection("connectors")
  setExtHubOpen(true)
}

/** #1994 §2.2-E:运行代码插件行的状态只读 main 的唯一投影。运行视图只说「有哪些插件」与准入被拒的原因;
 *  换代中的 pending 不是这个包的操作 —— 没有本包操作在跑就不出现「正在…」。没有投影 = 不写状态,不猜。 */
export type RuntimeRowState = "normal" | "disabled" | "isolated" | "blocked" | "applying" | "unknown"
export function runtimePluginState(status: ExtensionStatusProjectionV1 | undefined): RuntimeRowState {
  if (!status) return "unknown"
  if (status.operation.kind !== "idle") return "applying"
  switch (status.display.state) {
    case "startup_isolated":
      return "isolated"
    case "disabled":
      return "disabled"
    case "enabled":
      return "normal"
    case "unknown":
    case "connecting":
      return "unknown"
    default:
      return "blocked"
  }
}

/** 「重新启用 / 停用 / 卸载」的唯一实现:需要授权时走同一个风险确认框。返回给用户看的错误(没有 = 成功或取消)。 */
export async function recoverHostCode(item: Pick<HostCodeRuntimeView, "packageId" | "scopeKey" | "projectPath">, action: "retry" | "disable" | "uninstall"): Promise<string | undefined> {
  try {
    const result = await extIpc.hostCode.recover({ packageId: item.packageId, scopeKey: item.scopeKey, action })
    if (result.ok) return undefined
    if (result.code !== "consent-required" || action !== "retry") return hostCodeErrorText(result.code)
    const allowed = await requestHostCodeConsent({
      action: "enable",
      ref: { kind: "installed", packageId: item.packageId, scopeKey: item.scopeKey },
      scope: item.projectPath ? { kind: "project", directory: item.projectPath } : { kind: "global" },
    })
    if (allowed.kind === "cancelled") return undefined
    if (allowed.kind === "failed") return hostCodeErrorText(allowed.code)
    const retried = await extIpc.hostCode.recover({ packageId: item.packageId, scopeKey: item.scopeKey, action: "retry" })
    return retried.ok ? undefined : hostCodeErrorText(retried.code)
  } catch {
    return hostCodeErrorText("runtime-unavailable")
  }
}

export function RuntimePluginRow(props: {
  item: HostCodeRuntimeView
  /** main 的状态投影(同包同作用域);缺席 = 状态未知,不显示状态词。 */
  status?: ExtensionStatusProjectionV1
  changed(): unknown
  manage?: () => void
}) {
  const [busy, setBusy] = createSignal(false),
    [error, setError] = createSignal(""),
    [details, setDetails] = createSignal(false),
    [menu, setMenu] = createSignal(false)
  let row!: HTMLDivElement
  const state = () => runtimePluginState(props.status)
  const steady = () => state() === "normal" || state() === "unknown" || state() === "applying"
  createEffect(() => {
    if (locate() !== JSON.stringify([props.item.packageId, props.item.scopeKey])) return
    setDetails(true)
    setLocate(undefined)
    queueMicrotask(() => {
      row.scrollIntoView?.({ block: "center" })
      row.focus()
    })
  })
  const act = async (action: "retry" | "disable" | "uninstall") => {
    if (busy()) return
    setBusy(true)
    setError("")
    setMenu(false)
    try {
      const failure = await recoverHostCode(props.item, action)
      if (failure) setError(failure)
      await props.changed()
    } catch {
      setError(hostCodeErrorText("runtime-unavailable"))
    } finally {
      setBusy(false)
    }
  }
  const actions = () => (
    <>
      <Button variant={state() === "isolated" ? "danger" : "ghost"} size="sm" disabled={busy()} onClick={() => void act("uninstall")}>
        卸载
      </Button>
      <Button variant="ghost" size="sm" disabled={busy()} onClick={() => void act(steady() ? "disable" : "retry")}>
        {steady() ? "停用" : state() === "isolated" ? "重试" : "重新启用"}
      </Button>
    </>
  )
  return (
    <div
      ref={row}
      tabIndex={-1}
      class="runtime-plugin-row"
      data-runtime-plugin={props.item.packageId}
      data-runtime-state={state()}
    >
      <div class="runtime-plugin-main">
        <span class="runtime-plugin-icon" aria-hidden="true">
          {props.item.name.charAt(0).toUpperCase()}
        </span>
        <div class="runtime-plugin-text">
          <button class="runtime-plugin-name" onClick={() => setDetails(!details())}>
            {props.item.name}
          </button>
          <span class="runtime-plugin-tag">运行代码 · 无沙盒</span>
          {/* #2000:状态词与定制中心其它各处同一张词表。 */}
          <Show when={props.status ? extensionStatusWord(props.status)?.text : undefined}>
            {(label) => (
              <span class="runtime-plugin-status" data-state={state()}>
                {label()}
              </span>
            )}
          </Show>
          {/* 原因只作细节:状态词已由投影定为「未能启用」时才说为什么。 */}
          <Show when={state() === "blocked" && props.item.reason}>
            {(reason) => <p class="runtime-plugin-reason">{hostCodeErrorText(reason())}</p>}
          </Show>
        </div>
        <Show when={steady()}>
          <button
            class="runtime-plugin-more"
            aria-label={`管理 ${props.item.name}`}
            aria-expanded={menu()}
            onClick={() => setMenu(!menu())}
          >
            ···
          </button>
        </Show>
      </div>
      <Show when={!steady() || menu()}>
        <div class="runtime-plugin-actions">{actions()}</div>
      </Show>
      <Show when={details()}>
        <div class="runtime-plugin-details">
          <span class="runtime-plugin-tag">运行代码 · 无沙盒</span>
          <p>{props.item.sourceLabel}</p>
          <p>{props.item.revisionLabel}</p>
          <Show when={props.item.projectPath}>
            <p>仅当前项目 · {props.item.projectPath}</p>
          </Show>
          <Show when={props.manage}>
            <button class="runtime-plugin-link" onClick={props.manage}>
              查看插件内容
            </button>
          </Show>
        </div>
      </Show>
      <Show when={error()}>
        <p class="runtime-plugin-error" role="alert">
          {error()}
        </p>
      </Show>
    </div>
  )
}

/**
 * #2000(冻结稿 `2026-12-07-1994-ux-convergence/frames.html#hub-stage-status` 的「对话 · 问题提醒」一列):
 * 这个会话所在文件夹里要处理的连接器,一条一句话 + 一个动作,词与动作只取 `extension-status-word.ts` 那一张表;
 * 处理好了(投影不再是问题)这一条自己消失。启动异常(已隔离)由下面的隔离横幅说,这里不重复。
 * 「需要登录」「登录失败」不在这里(owner 2026-12-09;I-30 同一条规则):没用到它的会话不该被它打扰;定制中心与顶栏「问题」
 * 照旧列它,助手真用到它时,那一步的结果上带「登录」(`tool-cards.tsx` 的 `ConnectorSignIn`,按引擎报的要登录状态)。
 */
const SIGN_IN_STATES: ReadonlySet<ExtensionStatusWord["state"]> = new Set(["needs_auth", "auth_failed"])

export function ExtensionProblemNotices(props: { directory?: string }) {
  const status = useExtensionStatus(() => props.directory)
  const [running, setRunning] = createSignal<string>()
  const problems = createMemo(() =>
    status.projections().flatMap((item) => {
      if (item.display.state === "startup_isolated") return []
      const word = extensionStatusWord(item)
      return word?.problem && !SIGN_IN_STATES.has(word.state) ? [{ item, word, problem: word.problem, key: `${item.packageId}\0${item.scopeKey}` }] : []
    }),
  )
  return (
    <Show when={problems().length > 0}>
      <div class="extension-problem-notices" data-extension-problems="">
        <For each={problems()}>
          {(entry) => (
            <div data-extension-problem={entry.word.state}>
              <InlineNotice
                tone={entry.word.tone === "error" ? "error" : "warning"}
                actions={
                  <DsButton
                    size="xs"
                    variant="secondary"
                    data-problem-action={entry.problem.action.kind}
                    loading={running() === entry.key}
                    onClick={() => {
                      if (running()) return
                      setRunning(entry.key)
                      void runExtensionProblemAction(entry.item, entry.problem.action.kind)
                        .then(() => status.refresh())
                        .finally(() => setRunning(undefined))
                    }}
                  >
                    {entry.problem.action.label}
                  </DsButton>
                }
              >
                {entry.problem.title(entry.item.displayName ?? entry.item.packageId)}
              </InlineNotice>
            </div>
          )}
        </For>
      </div>
    </Show>
  )
}

/** 会话里的隔离横幅:只读状态投影里的「启动异常(已隔离)」,不再单独推导运行视图。 */
export function RuntimeQuarantineBanner(props: { directory?: string }) {
  const status = useExtensionStatus(() => props.directory)
  const [dismissed, setDismissed] = createSignal("")
  const isolated = () => status.projections().filter((item) => item.display.state === "startup_isolated")
  const episode = () => JSON.stringify(isolated().map((item) => [item.packageId, item.scopeKey]))
  // 一批隔离结束(全部恢复)后,下一次再隔离是新的一批,关掉过的也要重新提醒。
  createEffect(() => {
    if (isolated().length === 0) setDismissed("")
  })
  const tripReason = (item: ExtensionStatusProjectionV1) => (item.readiness.connection.kind === "tripped" ? item.readiness.connection.error : undefined)
  const nameOf = (item: ExtensionStatusProjectionV1) => item.displayName ?? item.packageId
  const exact = () => isolated().length === 1 && ["load-failed", "reserved-id"].includes(tripReason(isolated()[0]!) ?? "")
  return (
    <Show when={isolated().length > 0 && dismissed() !== episode()}>
      <div class="a-banner warning runtime-quarantine-banner" role="status" data-quarantine-banner="">
        <span class="a-banner-dot" aria-hidden="true" />
        <div class="a-banner-body">
          <span class="a-banner-title">
            {exact()
              ? `插件「${nameOf(isolated()[0]!)}」启动异常，已停用，你可以继续对话。`
              : `启动失败后已暂时停用：${isolated().map(nameOf).join("、")}`}
          </span>
        </div>
        <button class="a-banner-action" onClick={() => openRuntimePluginManagement(isolated()[0]!)}>
          查看
        </button>
        <button class="runtime-plugin-more" aria-label="关闭插件恢复通知" onClick={() => setDismissed(episode())}>
          ×
        </button>
      </div>
    </Show>
  )
}
