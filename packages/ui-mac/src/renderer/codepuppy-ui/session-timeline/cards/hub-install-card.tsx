// 对话里的安装卡(冻结稿 `2026-12-07-1994-ux-convergence/frames.html#hub-in-chat`):头一行「安装扩展 <名称>」+ 来源标记 + 状态点;
// 下面一行图标、名称与「连接器 · N 个工具」、一个状态词、一个动作。装好之后的状态只读 main 的投影(#2000),
// 词与动作只取 `extension-status-word.ts` 那一张表 —— 与定制中心的列表、左栏、详情、问题提醒同一句话。
import { createEffect, createMemo, createSignal, For, on, onCleanup, Show } from "solid-js"
import type { HubRequestRecord } from "../../../../main/codepuppy-sidecar-messages"
import type { InstalledPackageV1 } from "../../../../preload/types"
import type { ExtensionStatusProjectionV1 } from "../../../../shared/extension-status-projection"
import { t } from "../../../i18n"
import { extIpc, extensionsIpc } from "../../../extensions/ext-ipc"
import { openExtHubAt, openPackageManagement, type HubSection } from "../../../extensions/ext-hub-state"
// 纯函数模块直取(只有类型依赖):经 features/extensions 的入口会把整个定制中心组件树带进时间线卡片。
import { packageSections } from "../../../features/extensions/installed"
import { installedPackagePresentation, installSourceLabelKey, pluginInstallFailureDetail, pluginInstallFailureKey } from "../../../extensions/ext-package-presentation"
import { HUB_SUBJECT_UNVERIFIED } from "../../../extensions/package-copy"
import { extensionStatusWord, type ExtensionProblemAction, type ExtensionStatusWord } from "../../../extensions/extension-status-word"
import { runExtensionProblemAction } from "../../../extensions/extension-problem-action"
import { brandOf } from "../../../extensions/brand-of"
import { BrandIcon, Button, Icon, ProvenanceBadge, StatusIndicator, type Provenance, type Status } from "../../../design-system"
import type { TimelineRow } from "../timeline-model"
import { useTimelineIntents } from "./timeline-intents"
import { redactText } from "./tool-redactor"

type HubInstallRow = Extract<TimelineRow, { kind: "hubInstall" }>
type Facts = {
  record: HubRequestRecord | null
  pack?: InstalledPackageV1
  projection?: ExtensionStatusProjectionV1
  error?: string
}

/** 卡上那一行的全部内容;`state` 挂在卡上(测试与读屏的锚点)。 */
type Card = {
  state: string
  name: string
  /** 头一行右侧的状态点。 */
  tone: Status
  /** 名称后的淡色一截(「连接器 · 12 个工具」),或还没装上时的那句话。 */
  title?: string
  sub?: string
  pill?: { tone: Status; text: string }
  lines: string[]
  source?: string
  /** #2000:装好的包在哪里运行(main 给的同一事实);还没装上时不知道,不写。 */
  runs?: "local" | "cloud"
  declined?: boolean
  unverified?: boolean
  action?: { label: string; run: () => void }
  view?: () => void
}

function safeText(text: string) {
  const result = redactText(text, 4000)
  return result.ok ? result.value : t("codepuppy.timeline.hub.hidden")
}

/** 「连接器 / 技能 / 助手 / 扩展包」:只有一种组件时写那一种。 */
function kindLabel(pack: InstalledPackageV1) {
  const kinds = new Set(pack.components.filter((component) => component.kind !== "bundle").map((component) => component.kind))
  if (kinds.size !== 1) return "扩展包"
  const [kind] = kinds
  return kind === "mcp" ? "连接器" : kind === "skill" ? "技能" : kind === "agent" ? "助手" : "扩展包"
}

const toolCountOf = (item: ExtensionStatusProjectionV1 | undefined) =>
  (item?.components ?? []).reduce((sum, component) => sum + (component.connection.kind === "connected" ? component.connection.toolCount : 0), 0)

/** 这次安装的包在这个会话文件夹里的投影:同一个包装在全局与本项目时,取它装到的那一份。 */
function projectionOf(items: readonly ExtensionStatusProjectionV1[], pack: InstalledPackageV1) {
  const scopeKey = pack.effect?.projectPathHash ?? ""
  return items.find((item) => item.packageId === pack.packageId && item.scopeKey === scopeKey) ?? items.find((item) => item.packageId === pack.packageId)
}

/** 投影还在动(本包的操作在跑、或正在连)就接着读;落定后停。 */
const settling = (item: ExtensionStatusProjectionV1 | undefined) => !!item && (item.operation.kind !== "idle" || item.display.state === "connecting")

/** 来源不在可装列表里时最有用的一步:去定制中心再找一次。 */
const FIND_AGAIN = new Set(["unknown-id", "source-changed", "not-searched"])

/** 头一行的来源标:写它在哪里运行(本地 / 云端)和来源;还不知道在哪里运行就只写来源,不猜。 */
function provenanceOf(runs: Card["runs"], source: string): Provenance {
  return runs ? { kind: runs, label: `${runs === "cloud" ? "云端" : "本地"} · ${source}` } : { kind: "unknown", label: source }
}

export function HubInstallCard(props: { row: HubInstallRow }) {
  const intents = useTimelineIntents()
  const [facts, setFacts] = createSignal<Facts>({ record: null })
  const [refreshFacts, setRefreshFacts] = createSignal<() => Promise<void>>(async () => {})
  // 「去授权」在对话里一次点击就走当前文件夹的那一份登录(浏览器打开授权页);在跑时按钮原地转圈,没完成就说一句。
  const [signingIn, setSigningIn] = createSignal(false)
  const [signInFailed, setSignInFailed] = createSignal(false)
  // 点过的「重连 / 重试」(Codex 审查 #2000-4):请求在途或投影还在连就一直留在原处转圈 —— 投影进入「正在连接」后
  // 状态词里已没有这个动作,按钮也不能跟着消失;落定后换成真实结果,没连上就在卡上说一句。
  const [held, setHeld] = createSignal<{ label: string; kind: ExtensionProblemAction }>()
  const [heldInFlight, setHeldInFlight] = createSignal(false)
  const [reconnectFailed, setReconnectFailed] = createSignal(false)
  createEffect(
    on(
      () => props.row.install,
      (call) => {
        setFacts({ record: null })
        setSignInFailed(false)
        setHeld(undefined)
        setReconnectFailed(false)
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
            const directory = intents.cloudDirectory
            const [packages, projections] = await Promise.all([
              extIpc.installedPackages(),
              extensionsIpc()?.status(directory ? { directory } : undefined).catch(() => []) ?? Promise.resolve([]),
            ])
            const pack = packages.ok ? packages.packages.find((item) => item.packageId === packageId) : undefined
            return {
              record,
              pack,
              projection: pack && Array.isArray(projections) ? projectionOf(projections, pack) : undefined,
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
          // 运行期的连接器变化可能不带重载通知:还没落定就接着读。
          const pending = (next.record?.stage === "submitted" || call.phase === "running") && next.record?.stage !== "failed" && !next.pack
          if (pending || settling(next.projection)) timer = setTimeout(() => void refresh(), 1000)
        }
        setRefreshFacts(() => refresh)
        const offHub = extIpc.onHubViewChanged(() => void refresh())
        const offStatus = extensionsIpc()?.onStatusChanged(() => void refresh())
        void refresh()
        onCleanup(() => {
          alive = false
          clearTimeout(timer)
          offHub()
          offStatus?.()
        })
      },
    ),
  )

  const card = createMemo((): Card => {
    const call = props.row.install
    const current = facts()
    const pack = current.pack
    const record = current.record
    const name = safeText(current.projection?.displayName ?? pack?.displayName ?? record?.displayName ?? pack?.rootComponentName ?? call.name)
    const base = { name, lines: [] as string[] }
    if (call.operation === "search") return { ...base, state: "search", tone: "running", title: t("codepuppy.timeline.hub.searching", { name }) }
    // #1994:来源没核验过 —— 只说调用本身走到哪了,不读包账本、不说「已添加」。
    if (call.unverified)
      return call.phase === "error" || call.result?.startsWith("not installed:")
        ? { ...base, state: "failed", tone: "error", pill: { tone: "error", text: t("codepuppy.timeline.hub.installFailed") }, lines: [installFailureReason(call.result)], unverified: true }
        : call.phase === "running" || call.result?.startsWith("installed; connecting")
          ? { ...base, state: "installing", tone: "running", pill: { tone: "running", text: "正在连接工具" }, unverified: true }
          : { ...base, state: "result", tone: "idle", title: t("codepuppy.timeline.hub.unverified"), unverified: true }
    // 等你允许 / 已拒绝:卡上写名称与真实来源(执行闸记在调用上的那一个);来源不认识就不写。
    const recorded = installSourceLabelKey(call.source)
    const recordedSource = recorded ? t(recorded) : undefined
    if (call.approval === "waiting") return { ...base, state: "awaiting", tone: "warning", title: t("codepuppy.timeline.hub.awaitingApproval", { name }), source: recordedSource }
    if (call.approval === "declined") return { ...base, state: "declined", tone: "cancelled", title: t("codepuppy.timeline.hub.declined", { name }), source: recordedSource, declined: true }
    if (call.phase === "error" || call.result?.startsWith("not installed:")) return {
      ...base, state: "failed", tone: "error",
      pill: { tone: "error", text: t("codepuppy.timeline.hub.installFailed") },
      lines: [installFailureReason(call.result)],
    }
    if (record?.stage === "failed") {
      const outcome = record.outcome && !record.outcome.ok ? record.outcome : undefined
      return {
        ...base,
        state: "failed",
        tone: "error",
        pill: { tone: "error", text: t("codepuppy.timeline.hub.installFailed") },
        // 目录里已没有这一项:说原因,动作就是再找一次(不写「请重新搜索」这种说明)。
        lines: outcome?.code === "unknown-id" ? ["目录里已没有这一项"] : outcome ? [t(pluginInstallFailureKey(outcome.code)), pluginInstallFailureDetail(outcome)].filter((line): line is string => !!line) : [installFailureReason(call.result)],
        action: outcome && FIND_AGAIN.has(outcome.code) ? { label: "在定制中心查找", run: () => openExtHubAt("connectors") } : undefined,
      }
    }
    if (record?.stage === "submitted" || (!pack && (call.phase === "running" || /^installed\b/i.test(call.result ?? ""))))
      return { ...base, state: "installing", tone: "running", pill: { tone: "running", text: "正在连接工具" } }
    if (!pack) return { ...base, state: "failed", tone: "error", pill: { tone: "error", text: t("codepuppy.timeline.hub.installFailed") }, lines: [call.result === "Package was removed" ? "已移除" : installFailureReason(call.result)] }
    const presentation = installedPackagePresentation(pack)
    const word: ExtensionStatusWord | undefined = current.projection ? extensionStatusWord(current.projection) : undefined
    const tools = toolCountOf(current.projection)
    const section = packageSections(pack)[0]
    const projection = current.projection
    const problem = word?.problem
    return {
      ...base,
      state: word?.state ?? "installed",
      tone: word?.tone ?? "idle",
      sub: tools > 0 ? `${kindLabel(pack)} · ${tools} 个工具` : kindLabel(pack),
      pill: word ? { tone: word.tone, text: word.text } : undefined,
      lines: presentation.notRunning.map((item) => `${safeText(item.sourceName)}：${t(item.reasonKey)}`),
      source: t(presentation.sourceKey),
      ...(pack.runs ? { runs: pack.runs } : {}),
      action: projection && (held() ?? problem?.action) ? { label: (held() ?? problem!.action).label, run: () => runAction(projection, (held() ?? problem!.action).kind, section) } : undefined,
      view: () => openPackageManagement(pack.packageId, section),
    }
  })

  createEffect(() => {
    if (held() && !heldInFlight() && !settling(facts().projection)) setHeld(undefined)
  })
  const reconnectHere = async (projection: ExtensionStatusProjectionV1, action: { label: string; kind: ExtensionProblemAction }) => {
    if (held()) return
    // 先标在途再钉住 —— 否则钉住的那一刻在途还是假,上面的 effect 立刻把它放下。
    setHeldInFlight(true)
    setHeld(action)
    setReconnectFailed(false)
    const key = { packageId: projection.packageId, scopeKey: projection.scopeKey }
    const tripped = action.kind === "retry" && projection.components.some((component) => component.loaded === "tripped")
    try {
      const ok = await (tripped ? extIpc.hostCode.recover({ ...key, action: "retry" }) : (extensionsIpc()?.reconnect(key) ?? Promise.resolve({ ok: false })))
        .then((result) => result.ok)
        .catch(() => false)
      if (!ok) setReconnectFailed(true)
      await refreshFacts()()
    } finally {
      setHeldInFlight(false)
    }
  }
  const signIn = async (authenticate: (name: string) => Promise<{ ok: boolean }>, connector: string) => {
    if (signingIn()) return
    setSigningIn(true)
    setSignInFailed(false)
    try {
      const result = await authenticate(connector)
      if (!result.ok) setSignInFailed(true)
      await refreshFacts()()
    } catch {
      setSignInFailed(true)
    } finally {
      setSigningIn(false)
    }
  }
  const runAction = (projection: ExtensionStatusProjectionV1, kind: ExtensionProblemAction, section: HubSection | undefined) => {
    const authenticate = intents.authenticateMcp
    const connector = projection.components.find((component) => component.kind === "mcp" && component.name && (component.auth.kind === "needs_auth" || component.auth.kind === "auth_expired"))?.name
    if (kind === "authorize" && authenticate && connector) return void signIn(authenticate, connector)
    if (kind === "reconnect" || kind === "retry") return void reconnectHere(projection, { label: extensionStatusWord(projection)?.problem?.action.label ?? held()?.label ?? "", kind })
    // 填写密钥、授权配置出错等:打开定制中心里那一个对话框。
    void runExtensionProblemAction(projection, kind, { section })
  }
  const brand = () => brandOf(card().name)
  return (
    <div class="a-tl-row" data-codepuppy-timeline-row="hubInstall">
      <div class="ui-tool a-tl-install" role="status" aria-live="polite" data-install-state={card().state}>
        <div class="ui-tool-h">
          <Icon name={card().state === "search" ? "search" : "package"} size={14} class="faint" />
          <span class="nm">{card().state === "search" ? "查找扩展" : "安装扩展"}</span>
          <span class="arg">{card().name}</span>
          <span class="acts">
            <Show when={card().source}>{(source) => <ProvenanceBadge provenance={provenanceOf(card().runs, source())} />}</Show>
            <StatusIndicator status={card().tone} variant="only" />
          </span>
        </div>
        <div class="ui-tool-b plain">
          <span class="ui-logo sm a-tl-install-mark" aria-hidden="true">
            <Show when={!card().declined} fallback={<Icon name="ban" size={16} />}>
              <Show when={brand()} fallback={card().name.slice(0, 1).toUpperCase()}>
                {(name) => <BrandIcon name={name()} size={16} />}
              </Show>
            </Show>
          </span>
          <span class="a-tl-install-tx">
            <span>
              <b>{card().title ?? card().name}</b>
              <Show when={card().sub}>{(sub) => <span class="faint"> {sub()}</span>}</Show>
            </span>
            <For each={card().lines}>{(line) => <small data-install-line="">{line}</small>}</For>
            <Show when={card().unverified}>
              <small data-hub-subject="unverified">{HUB_SUBJECT_UNVERIFIED}</small>
            </Show>
            <Show when={signInFailed()}>
              <small role="alert">{t("codepuppy.ext.mcpAuthFailed")}</small>
            </Show>
            <Show when={reconnectFailed() && !held()}>
              <small role="alert">{t("codepuppy.ext.reconnectFailed")}</small>
            </Show>
          </span>
          <Show when={card().pill}>
            {(pill) => (
              <span data-install-word="">
                <StatusIndicator status={pill().tone} label={pill().text} variant="pill" />
              </span>
            )}
          </Show>
          <Show when={card().action || card().view}>
            <span class="acts">
              <Show when={card().action}>
                {(action) => (
                  <Button size="xs" variant="secondary" data-install-action="" loading={signingIn() || !!held()} onClick={() => action().run()}>
                    {action().label}
                  </Button>
                )}
              </Show>
              <Show when={card().view}>
                {(view) => (
                  <Button size="xs" variant="ghost" trailingIcon="arrow-up-right" data-install-view="" onClick={() => view()()}>
                    在定制中心查看
                  </Button>
                )}
              </Show>
            </span>
          </Show>
        </div>
      </div>
    </div>
  )
}

function installFailureReason(result: string | undefined) {
  const code = result?.replace(/^not installed:\s*/, "").split(/[;\s]/)[0]
  if (code === "invalid-connector") return "工具配置不完整，暂时无法连接"
  if (code === "unknown-id") return "目录里已没有这一项"
  if (code === "source-unreachable" || code === "source-changed" || code === "nothing-runnable" || code === "invalid-draft" || code === "not-searched" || code === "transaction-failed" || code === "consent-required") return t(pluginInstallFailureKey(code))
  return "未能安装，请重试"
}
