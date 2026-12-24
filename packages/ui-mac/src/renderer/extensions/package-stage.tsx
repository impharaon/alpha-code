// #1994 §4.3.3(样张 #hub-stage-status):已安装包详情顶部的两行状态 —— 「账户 / 密钥」与「工具连接」。
// 状态与可点的动作都只读 main 的唯一投影(display.actions);这里不按错误文字自己推导。
import { createEffect, createSignal, For, onCleanup, Show } from "solid-js"
import { Button, StatusIndicator, type Status } from "../design-system"
import type { ExtensionDisplayAction, ExtensionStatusProjectionV1 } from "../../../../ext/host/shared/extension-status-projection"
import { EXTENSION_STAGE_COPY } from "./package-copy"
import { extensionSettling } from "./extension-status-word"

export type StageAction = Exclude<ExtensionDisplayAction, "install" | "details" | "get_api_key">
export type StageRow = {
  key: "account" | "key" | "tools"
  label: string
  value: string
  status: Status
  actions: readonly { action: StageAction; label: string }[]
}
/** 包需要哪一种凭据(由包账本的授权条目决定):api_key = 填密钥,oauth = 浏览器授权。 */
export type StageCredential = "api_key" | "oauth" | undefined

const ROW1_ACTIONS: readonly StageAction[] = ["authorize", "reauthorize", "configure", "reset_auth", "copy_diagnostic"]
const ROW2_ACTIONS: readonly StageAction[] = ["reconnect", "retry"]

function actionLabel(action: StageAction, status: ExtensionStatusProjectionV1): string {
  switch (action) {
    case "authorize":
      return EXTENSION_STAGE_COPY.authorize
    case "reauthorize":
      return EXTENSION_STAGE_COPY.switchAccount
    case "configure":
      return EXTENSION_STAGE_COPY.fillKey
    case "reset_auth":
      return EXTENSION_STAGE_COPY.resetAuth
    case "copy_diagnostic":
      return EXTENSION_STAGE_COPY.copyDiagnostic
    case "retry":
      return EXTENSION_STAGE_COPY.retry
    case "reconnect":
      return status.display.state === "enabled" ? EXTENSION_STAGE_COPY.testConnection : EXTENSION_STAGE_COPY.reconnect
  }
}

/** 投影 ⇒ 两行状态。没有账户、也没有要连的工具(纯技能 / 指令包)时返回空数组 —— 不画这一段。
 *  `held`:用户刚点的那个动作(#2000)—— 连接进行中投影暂时不给它,也留在原处,不让按钮消失。 */
export function stageStatusRows(status: ExtensionStatusProjectionV1, credential: StageCredential, held?: StageAction): StageRow[] {
  // A disabled package carries no observed readiness (main skips its checks): no stage rows, so the manage page keeps the
  // account rows read from the real authorization instead of claiming a key is saved.
  if (status.display.state === "disabled") return []
  const { auth, connection } = status.readiness
  const actions = (allowed: readonly StageAction[]) => {
    const offered = status.display.actions.filter((action): action is StageAction => (allowed as readonly string[]).includes(action))
    const kept = held && allowed.includes(held) && !offered.includes(held) ? [...offered, held] : offered
    return kept.map((action) => ({ action, label: actionLabel(action, status) }))
  }
  const rows: StageRow[] = []
  if (auth.kind === "needs_api_key") rows.push({ key: "key", label: EXTENSION_STAGE_COPY.key, value: EXTENSION_STAGE_COPY.keyMissing, status: "warning", actions: actions(ROW1_ACTIONS) })
  else if (auth.kind === "authenticated")
    rows.push({ key: "account", label: EXTENSION_STAGE_COPY.account, value: auth.accountLabel ? `${EXTENSION_STAGE_COPY.authorized} · ${auth.accountLabel}` : EXTENSION_STAGE_COPY.authorized, status: "success", actions: actions(ROW1_ACTIONS) })
  else if (auth.kind === "needs_auth") rows.push({ key: "account", label: EXTENSION_STAGE_COPY.account, value: EXTENSION_STAGE_COPY.unauthorized, status: "warning", actions: actions(ROW1_ACTIONS) })
  else if (auth.kind === "auth_expired") rows.push({ key: "account", label: EXTENSION_STAGE_COPY.account, value: EXTENSION_STAGE_COPY.expired, status: "warning", actions: actions(ROW1_ACTIONS) })
  else if (auth.kind === "client_config_error") rows.push({ key: "account", label: EXTENSION_STAGE_COPY.account, value: EXTENSION_STAGE_COPY.authFailed, status: "error", actions: actions(ROW1_ACTIONS) })
  else if (credential === "api_key") rows.push({ key: "key", label: EXTENSION_STAGE_COPY.key, value: EXTENSION_STAGE_COPY.keySaved, status: "success", actions: actions(ROW1_ACTIONS) })

  const tools = (value: string, tone: Status): StageRow => ({ key: "tools", label: EXTENSION_STAGE_COPY.tools, value, status: tone, actions: actions(ROW2_ACTIONS) })
  if (connection.kind === "connected") rows.push(tools(EXTENSION_STAGE_COPY.connected(connection.toolCount), "success"))
  else if (connection.kind === "connecting") rows.push(tools(EXTENSION_STAGE_COPY.connecting, "idle"))
  else if (connection.kind === "disconnected") rows.push(tools(EXTENSION_STAGE_COPY.notConnected, auth.kind === "authenticated" ? "warning" : "error"))
  else if (connection.kind === "tripped") rows.push(tools(EXTENSION_STAGE_COPY.isolated, "error"))
  else if (auth.kind === "needs_api_key") rows.push(tools(EXTENSION_STAGE_COPY.afterKey, "idle"))
  else if (auth.kind === "needs_auth" || auth.kind === "auth_expired") rows.push(tools(EXTENSION_STAGE_COPY.afterAuth, "idle"))
  return rows
}

/** 安装刚结束时该接着打开哪个对话框(与 main 的 `InstallResult.nextAction` 同一组事实:先缺密钥,后缺授权)。 */
export function stageNextAction(status: ExtensionStatusProjectionV1 | undefined): "none" | "prompt_api_key" | "prompt_oauth" {
  if (!status) return "none"
  if (status.components.some((component) => component.auth.kind === "needs_api_key")) return "prompt_api_key"
  if (status.components.some((component) => component.auth.kind === "needs_auth" || component.auth.kind === "auth_expired")) return "prompt_oauth"
  return "none"
}

export function PackageStageStatus(props: {
  status: ExtensionStatusProjectionV1
  credential: StageCredential
  busy?: StageAction
  /** 「复制诊断码」交回 true = 已复制,按钮上回一句「诊断码已复制」。 */
  onAction: (action: StageAction) => unknown
  /** #2000(样张 #hub-stage-status):已启用时「测试连接」在页头,工具连接那一行不再重复一颗。 */
  hideTest?: boolean
}) {
  // #2000:点过的动作在连接进行中一直留在原处、转圈;本包的操作结束且不再「正在连接」后才放下,行上换成结果。
  const [held, setHeld] = createSignal<StageAction>()
  const settling = () => extensionSettling(props.status)
  createEffect(() => {
    if (held() && props.busy === undefined && !settling()) setHeld(undefined)
  })
  const [copied, setCopied] = createSignal(false)
  let copiedTimer: ReturnType<typeof setTimeout> | undefined
  onCleanup(() => clearTimeout(copiedTimer))
  const run = (action: StageAction) => {
    // 先交给调用方(它同步标上 busy),再钉住 —— 否则钉住的那一刻 busy 还空着,立刻就被放下。
    const result = props.onAction(action)
    if (action === "reconnect" || action === "retry") setHeld(action)
    if (action === "copy_diagnostic")
      void Promise.resolve(result).then((ok) => {
        if (ok !== true) return
        setCopied(true)
        clearTimeout(copiedTimer)
        copiedTimer = setTimeout(() => setCopied(false), 2000)
      })
  }
  const pending = (action: StageAction) => props.busy === action || (held() === action && settling())
  const locked = () => props.busy !== undefined || (held() !== undefined && settling())
  const rows = () =>
    stageStatusRows(props.status, props.credential, held()).map((row) =>
      props.hideTest && props.status.display.state === "enabled" && row.key === "tools" ? { ...row, actions: row.actions.filter((item) => item.action !== "reconnect") } : row,
    )
  return (
    <Show when={rows().length > 0}>
      <section class="codepuppy-ext-kv-sec" data-stage-status={props.status.packageId} data-stage-state={props.status.display.state}>
        <For each={rows()}>
          {(row) => (
            <div class="codepuppy-ext-kv-row" data-stage-row={row.key}>
              <span class="k">{row.label}</span>
              <span class="v">
                <StatusIndicator status={row.status} label={row.value} />
              </span>
              <Show when={row.actions.length > 0}>
                <span class="act">
                  <For each={row.actions}>
                    {(item) => (
                      <Button
                        size="sm"
                        variant={item.action === "authorize" || item.action === "configure" ? "primary" : "secondary"}
                        loading={pending(item.action)}
                        disabled={locked() && !pending(item.action)}
                        data-stage-action={item.action}
                        data-busy={pending(item.action) ? "" : undefined}
                        onClick={() => run(item.action)}
                      >
                        {item.action === "copy_diagnostic" && copied() ? EXTENSION_STAGE_COPY.copied : item.label}
                      </Button>
                    )}
                  </For>
                </span>
              </Show>
            </div>
          )}
        </For>
      </section>
    </Show>
  )
}
