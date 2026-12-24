// 对话里的安装卡(冻结稿 `2026-12-07-1994-ux-convergence/frames.html#hub-in-chat`):头一行「安装扩展 <名称>」+ 来源标记 + 状态点;
// 下面一行图标、名称与「连接器 · N 个工具」、一个状态词、一个动作。装好之后的状态只读 main 的投影(#2000),
// 词与动作只取 `extension-status-word.ts` 那一张表 —— 与定制中心的列表、左栏、详情、问题提醒同一句话。
import { createEffect, createMemo, createSignal, For, on, onCleanup, Show } from "solid-js"
import type { HubRequestRecord } from "../../../../../../ext/host/main/codepuppy-sidecar-messages"
import type { InstalledPackageV1 } from "../../../../preload/types"
import type { ExtensionStatusProjectionV1 } from "../../../../../../ext/host/shared/extension-status-projection"
import { t } from "../../../i18n"
import { extIpc, extensionsIpc } from "../../../extensions/ext-ipc"
import { openExtHubAt, openPackageManagement, type HubSection, type PackageScopeRef } from "../../../extensions/ext-hub-state"
// 纯函数模块直取(只有类型依赖):经 features/extensions 的入口会把整个定制中心组件树带进时间线卡片。
import { packageScopeOf, packageSections } from "../../../features/extensions/installed"
import { installedPackagePresentation, installSourceLabelKey, pluginInstallFailureDetail, pluginInstallFailureKey } from "../../../extensions/ext-package-presentation"
import { HUB_SUBJECT_UNVERIFIED } from "../../../extensions/package-copy"
import { extensionSettling, extensionStatusWord, type ExtensionProblemAction, type ExtensionStatusWord } from "../../../extensions/extension-status-word"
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
  /** 连接状态没读到(查询失败):不拿上一次的词当现在的。 */
  statusFailed?: true
  /** 装到本项目的那一份认不出是不是这个文件夹的(路径对不上、连接状态又没读到):不判「已移除」。 */
  packUnconfirmed?: true
  /** 至少读完过一次(包账本 + 投影);没读完之前当前连接写「读取中」。 */
  read?: true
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
  /** 执行反馈 AC-10:当次安装的结局(只来自当次回执);有它时 pill 是「当前连接」,两者分开显示。 */
  outcome?: { state: "committed" | "unconfirmed"; tone: Status; text: string }
  /** 当前连接的观测状态(读取中 / 读取失败 / 未观测到 / 已移除 / 投影的状态词),测试与读屏的锚点。 */
  live?: string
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

/**
 * 执行反馈 AC-10:这次安装装到的那一份(同一个包可以同时装在所有项目与本项目):按 (包, 范围) 取包账本里的那一份与它的投影,
 * 从不拿另一个范围的副本顶替。本项目的那一份认路径(main 存的是解析过的真实路径),对不上时认这个文件夹投影里的范围键。
 */
function copyOf(
  packages: readonly InstalledPackageV1[],
  items: readonly ExtensionStatusProjectionV1[] | undefined,
  packageId: string,
  scope: "all-projects" | "this-project",
  directory: string | undefined,
): Pick<Facts, "pack" | "projection" | "packUnconfirmed"> {
  const sameId = (item: { packageId: string }) => item.packageId === packageId
  if (scope === "all-projects") {
    const pack = packages.find((item) => sameId(item) && !item.effect)
    return { pack, projection: pack ? items?.find((item) => sameId(item) && item.scopeKey === "") : undefined }
  }
  const projects = packages.filter((item) => sameId(item) && item.effect)
  const pack =
    projects.find((item) => !!directory && item.effect!.projectPath === directory) ??
    projects.find((item) => items?.some((projection) => sameId(projection) && projection.scopeKey === item.effect!.projectPathHash))
  return {
    pack,
    projection: pack ? items?.find((item) => sameId(item) && item.scopeKey === pack.effect!.projectPathHash) : undefined,
    ...(!pack && !items && projects.length > 0 ? { packUnconfirmed: true as const } : {}),
  }
}

/** 投影还在动(本包的操作在跑、或引擎观测到正在连)就接着读;落定后停。 */
const settling = extensionSettling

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
        if (call.operation === "search" || (!call.requestId && !call.packageId)) return void setFacts({ record: null, read: true })
        let alive = true
        let revision = 0
        let timer: ReturnType<typeof setTimeout> | undefined
        const refresh = async () => {
          clearTimeout(timer)
          const current = ++revision
          const next = await (async (): Promise<Facts> => {
            const record = call.requestId ? await extIpc.hubRequest(call.requestId) : null
            const packageId = record?.packageId ?? call.packageId
            if (!packageId) return { record, read: true }
            const directory = intents.cloudDirectory
            const status = extensionsIpc()?.status(directory ? { directory } : undefined)
            // 连接状态查询失败不折成「没有投影」:那会把读不到说成「未观测到」,或留着上一次的词。
            const [packages, projections] = await Promise.all([
              extIpc.installedPackages(),
              status ? status.then((items) => (Array.isArray(items) ? items : undefined), () => undefined) : Promise.resolve([] as ExtensionStatusProjectionV1[]),
            ])
            const copy = packages.ok ? copyOf(packages.packages, projections, packageId, call.scope ?? "all-projects", directory) : {}
            return {
              record,
              ...copy,
              ...(!packages.ok ? { error: packages.reason } : {}),
              ...(!projections ? { statusFailed: true as const } : {}),
              read: true as const,
            }
          })().catch(
            (error: unknown): Facts => ({
              record: null,
              error: error instanceof Error ? error.message : String(error),
              read: true,
            }),
          )
          if (!alive || current !== revision) return
          setFacts(next)
          // 运行期的连接器变化可能不带重载通知:还没落定就接着读;main 上同一请求还在途(哪怕这次调用已被停下)就读到它落定。
          const pending = next.record?.stage === "submitted" || (call.phase === "running" && next.record?.stage !== "failed" && !next.pack)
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
        : call.phase === "running"
          ? { ...base, state: "installing", tone: "running", pill: { tone: "running", text: "正在连接工具" }, unverified: true }
          : { ...base, state: "result", tone: "idle", title: t("codepuppy.timeline.hub.unverified"), unverified: true }
    // 等你允许 / 已拒绝:卡上写名称与真实来源(执行闸记在调用上的那一个);来源不认识就不写。
    const recorded = installSourceLabelKey(call.source)
    const recordedSource = recorded ? t(recorded) : undefined
    if (call.approval === "waiting") return { ...base, state: "awaiting", tone: "warning", title: t("codepuppy.timeline.hub.awaitingApproval", { name }), source: recordedSource }
    if (call.approval === "declined") return { ...base, state: "declined", tone: "cancelled", title: t("codepuppy.timeline.hub.declined", { name }), source: recordedSource, declined: true }
    // 执行反馈 AC-10:同一请求在 main 那里的终态压过这次调用自己的结局 —— 用户在 main 受理之后停下生成,工具调用记成出错,
    // 安装却照样提交了;这时写「未能安装」就是错的。main 上这个请求还在途时同样不说失败。没有这份回执才按调用自己的结局写。
    const committed = record?.stage === "committed" || call.stage === "committed"
    const settled = committed || record?.stage === "failed"
    if (!settled && record?.stage !== "submitted" && (call.phase === "error" || call.result?.startsWith("not installed:"))) return {
      ...base, state: "failed", tone: "error",
      pill: { tone: "error", text: t("codepuppy.timeline.hub.installFailed") },
      lines: [installFailureReason(call.result)],
    }
    if (!committed && (record?.stage === "failed" || call.stage === "failed")) {
      const outcome = record?.outcome && !record.outcome.ok ? record.outcome : undefined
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
    // 执行反馈 AC-10:当次安装的结局只认当次回执 —— 工具结算写回的阶段,或同一请求还在的实时记录;
    // 当前没有包、包已删、请求记录过期或状态读不到都不改它。进行中只认同一请求确实在途的证据。
    if (!committed && (record?.stage === "submitted" || call.phase === "running"))
      return { ...base, state: "installing", tone: "running", pill: { tone: "running", text: "正在连接工具" } }
    const outcome: Card["outcome"] = committed
      ? { state: "committed", tone: "success", text: "已提交安装" }
      : { state: "unconfirmed", tone: "idle", text: "未确认" }
    // 当前连接:定制中心同一份包账本与连接投影,读取中 / 读取失败 / 缺席各自如实写。词与动作只取这一次真观测到的投影:
    // 查询失败写「读取失败」;main 一时连不上引擎时给的投影(observation=unavailable,可能是上一次的观测)写「未观测到」,
    // 不拿上次的「已启用」当现在的。
    const packageId = record?.packageId ?? call.packageId
    const observed = !current.statusFailed && current.projection?.observation === "current" ? current.projection : undefined
    const word: ExtensionStatusWord | undefined = observed ? extensionStatusWord(observed) : undefined
    const unchecked = { state: "unchecked", tone: "idle", text: "未观测到" } as const
    const failed = { state: "error", tone: "error", text: "读取失败" } as const
    const live: { state: string; tone: Status; text: string } = !current.read
      ? { state: "loading", tone: "running", text: "读取中" }
      : current.error
        ? failed
        : !packageId
          ? unchecked
          : !pack
            ? current.packUnconfirmed ? failed : { state: "removed", tone: "cancelled", text: "已移除" }
            : current.statusFailed
              ? failed
              : word
                ? { state: word.state, tone: word.tone, text: word.text }
                : current.projection
                  ? { ...unchecked, state: "unavailable" }
                  : unchecked
    const tone: Status = committed ? live.tone : "idle"
    if (!pack) return { ...base, state: outcome.state, tone, outcome, live: live.state, pill: { tone: live.tone, text: live.text } }
    const presentation = installedPackagePresentation(pack)
    const tools = toolCountOf(observed)
    const section = packageSections(pack)[0]
    // 同一个包装在全局与本项目时,打开的是这张卡读的那一份。
    const scope = packageScopeOf(pack)
    // 点过的「重连 / 重试」留在原处直到落定(连接中途 main 可能一时只给得出 unavailable 的投影)。
    const projection = held() ? current.projection : observed
    const problem = word?.problem
    return {
      ...base,
      state: word?.state ?? "installed",
      tone,
      sub: tools > 0 ? `${kindLabel(pack)} · ${tools} 个工具` : kindLabel(pack),
      outcome,
      live: live.state,
      pill: { tone: live.tone, text: live.text },
      lines: presentation.notRunning.map((item) => `${safeText(item.sourceName)}：${t(item.reasonKey)}`),
      source: t(presentation.sourceKey),
      ...(pack.runs ? { runs: pack.runs } : {}),
      action: projection && (held() ?? problem?.action) ? { label: (held() ?? problem!.action).label, run: () => runAction(projection, (held() ?? problem!.action).kind, section, scope) } : undefined,
      view: () => openPackageManagement(pack.packageId, section, scope),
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
  const runAction = (projection: ExtensionStatusProjectionV1, kind: ExtensionProblemAction, section: HubSection | undefined, scope: PackageScopeRef) => {
    const authenticate = intents.authenticateMcp
    const connector = projection.components.find((component) => component.kind === "mcp" && component.name && (component.auth.kind === "needs_auth" || component.auth.kind === "auth_expired"))?.name
    if (kind === "authorize" && authenticate && connector) return void signIn(authenticate, connector)
    if (kind === "reconnect" || kind === "retry") return void reconnectHere(projection, { label: extensionStatusWord(projection)?.problem?.action.label ?? held()?.label ?? "", kind })
    // 填写密钥、授权配置出错等:打开定制中心里那一个对话框。
    void runExtensionProblemAction(projection, kind, { section, scope })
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
          <Show
            when={card().outcome}
            fallback={
              <Show when={card().pill}>
                {(pill) => (
                  <span data-install-word="">
                    <StatusIndicator status={pill().tone} label={pill().text} variant="pill" />
                  </span>
                )}
              </Show>
            }
          >
            {(outcome) => (
              <span class="a-tl-install-facts">
                <span class="a-tl-install-fact" data-install-outcome={outcome().state}>
                  <span class="k">当次安装</span>
                  <StatusIndicator status={outcome().tone} label={outcome().text} variant="pill" />
                </span>
                <Show when={card().pill}>
                  {(pill) => (
                    <span class="a-tl-install-fact" data-install-live={card().live}>
                      <span class="k">当前连接</span>
                      <span data-install-word="">
                        <StatusIndicator status={pill().tone} label={pill().text} variant="pill" />
                      </span>
                    </span>
                  )}
                </Show>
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
