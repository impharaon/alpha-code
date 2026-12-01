import { createEffect, createResource, createSignal, onCleanup, Show } from "solid-js"
import {
  HOST_CODE_DISCLOSURE,
  type HostCodeError,
  type HostCodePreview,
  type HostCodePreviewRequest,
  type HostCodeRuntimeView,
} from "../../shared/host-code"
import { Button } from "../codepuppy-ui/Button"
import { Dialog } from "../codepuppy-ui/Dialog"
import { setExtHubOpen, setHubSection } from "./ext-hub-state"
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
      : await window.api.ext.hostCode
          .preview(request)
          .catch(() => ({ ok: false as const, code: "runtime-unavailable" as const }))
  if (!preview.ok) return { kind: "failed", code: preview.code }
  if (preview.value.disclosure !== "host-code-unsandboxed-v1") return { kind: "failed", code: "runtime-unavailable" }
  captured = captured?.key === key ? captured : { key, preview: preview.value, requestId: crypto.randomUUID() }
  const requestId = captured.requestId
  if (!preview.value.consentRequired) {
    captured = undefined
    const result = await window.api.ext.hostCode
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
      const result = await window.api.ext.hostCode.confirm({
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
    () => Promise.resolve().then(() => window.api.ext.hostCode.view(directory())),
  )
  onCleanup(
    window.api.ext.onHubViewChanged(() => {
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

export function openRuntimePluginManagement(item: HostCodeRuntimeView) {
  setLocate(JSON.stringify([item.packageId, item.scopeKey]))
  setHubSection("connectors")
  setExtHubOpen(true)
}

export function RuntimePluginRow(props: { item: HostCodeRuntimeView; changed(): unknown; manage?: () => void }) {
  const [busy, setBusy] = createSignal(false),
    [error, setError] = createSignal(""),
    [details, setDetails] = createSignal(false),
    [menu, setMenu] = createSignal(false)
  let row!: HTMLDivElement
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
      const result = await window.api.ext.hostCode.recover({
        packageId: props.item.packageId,
        scopeKey: props.item.scopeKey,
        action,
      })
      if (!result.ok && result.code === "consent-required" && action === "retry") {
        const allowed = await requestHostCodeConsent({
          action: "enable",
          ref: { kind: "installed", packageId: props.item.packageId, scopeKey: props.item.scopeKey },
          scope: props.item.projectPath ? { kind: "project", directory: props.item.projectPath } : { kind: "global" },
        })
        if (allowed.kind === "cancelled") return
        if (allowed.kind === "failed") {
          setError(hostCodeErrorText(allowed.code))
          return
        }
        const retried = await window.api.ext.hostCode.recover({
          packageId: props.item.packageId,
          scopeKey: props.item.scopeKey,
          action: "retry",
        })
        if (!retried.ok) setError(hostCodeErrorText(retried.code))
      } else if (!result.ok) setError(hostCodeErrorText(result.code))
      await props.changed()
    } catch {
      setError(hostCodeErrorText("runtime-unavailable"))
    } finally {
      setBusy(false)
    }
  }
  const actions = () => (
    <>
      <Button
        variant={props.item.state === "quarantined" ? "danger" : "ghost"}
        size="sm"
        disabled={busy()}
        onClick={() => void act("uninstall")}
      >
        卸载
      </Button>
      <Button
        variant="ghost"
        size="sm"
        disabled={busy()}
        onClick={() => void act(props.item.state === "normal" ? "disable" : "retry")}
      >
        {props.item.state === "normal" ? "停用" : "重新启用"}
      </Button>
    </>
  )
  return (
    <div
      ref={row}
      tabIndex={-1}
      class="runtime-plugin-row"
      data-runtime-plugin={props.item.packageId}
      data-runtime-state={props.item.state}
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
          <span class="runtime-plugin-status" data-state={props.item.state}>
            {props.item.state === "normal"
              ? "正常"
              : props.item.state === "disabled"
                ? "已停用"
                : props.item.state === "quarantined"
                  ? "已因异常停用"
                  : props.item.reason
                    ? "未能启用"
                    : "正在启用"}
          </span>
          <Show when={props.item.reason && props.item.state !== "normal"}>
            <p class="runtime-plugin-reason">{hostCodeErrorText(props.item.reason)}</p>
          </Show>
        </div>
        <Show when={props.item.state === "normal"}>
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
      <Show when={props.item.state !== "normal" || menu()}>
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

export function RuntimeQuarantineBanner(props: { directory?: string }) {
  const runtime = useRuntimePlugins(() => props.directory)
  const [dismissed, setDismissed] = createSignal("")
  const quarantined = () => runtime.rows().filter((item) => item.state === "quarantined")
  const episode = () => JSON.stringify(quarantined().map((item) => [item.packageId, item.scopeKey, item.quarantinedAt]))
  const exact = () =>
    quarantined().length === 1 && ["load-failed", "reserved-id"].includes(quarantined()[0]!.tripReason ?? "")
  return (
    <Show when={quarantined().length > 0 && dismissed() !== episode()}>
      <div class="a-banner warning runtime-quarantine-banner" role="status" data-quarantine-banner="">
        <span class="a-banner-dot" aria-hidden="true" />
        <div class="a-banner-body">
          <span class="a-banner-title">
            {exact()
              ? `插件「${quarantined()[0]!.name}」启动异常，已停用，你可以继续对话。`
              : `启动失败后已暂时停用：${quarantined()
                  .map((item) => item.name)
                  .join("、")}`}
          </span>
        </div>
        <button class="a-banner-action" onClick={() => openRuntimePluginManagement(quarantined()[0]!)}>
          查看
        </button>
        <button class="runtime-plugin-more" aria-label="关闭插件恢复通知" onClick={() => setDismissed(episode())}>
          ×
        </button>
      </div>
    </Show>
  )
}
