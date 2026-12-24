// 工具与网络 / 存储与记忆 / 运行环境 / 账户与用量 / 模型与服务商 / 诊断与恢复。
// 工具策略与出网围栏继续走各自即写的既有服务(design §4.5),这里只把它们放进新的设置页;清理存储、导出日志、
// 重启引擎是显式动作,只在用户点击时执行。3C 的四节经 `registerSettingsSlot` 挂内容。
import { createSignal, For, onCleanup, onMount, Show, type JSX } from "solid-js"
import type { ExtensionStorageResult, ExtensionStorageSnapshot } from "../../../shared/settings-adapters"
import type { NetworkEgressApi } from "../../../../../ext/host/shared/network-egress-wire"
import type { ToolPolicyApi } from "../../../../../ext/host/shared/tool-policy-wire"
import { CodePuppySettingsTools, createToolsView, ToolsHeader, type ToolsView } from "../../codepuppy-ui/settings-tools"
import { SettingsNetworkEgress } from "../../codepuppy-ui/settings-network-egress"
import { takeProblemAction, unresolvedProblems } from "../../codepuppy-ui/problems"
import { Button, EmptyState, InlineNotice, SettingGroup, SettingRow, StatusIndicator } from "../../design-system"
import { settingsSlot, type SettingsSlotId } from "./sections"

export type SystemApis = {
  toolPolicy?: ToolPolicyApi
  networkEgress?: NetworkEgressApi
  extensionStorage?: {
    snapshot: () => Promise<ExtensionStorageSnapshot>
    inspect: () => Promise<ExtensionStorageResult>
    collect: () => Promise<ExtensionStorageResult>
  }
  exportDebugLogs?: () => Promise<string>
  retryEngine?: () => Promise<boolean>
}

export function windowSystemApis(): SystemApis {
  const api = typeof window === "object" ? window.api : undefined
  if (!api) return {}
  return {
    toolPolicy: api.toolPolicy,
    networkEgress: api.networkEgress,
    extensionStorage: api.extensionStorage,
    exportDebugLogs: () => api.exportDebugLogs(),
    retryEngine: () => api.recovery.retryEngine(),
  }
}

/** 工具与网络的吸顶页头操作:范围(全局 | 项目,只在项目里出现)与搜索。 */
export { createToolsView, ToolsHeader }

/**
 * 工具与网络(#1994,样张 #perm-settings):一页看全 —— 工具启用与询问(全局 / 当前项目)、已允许的文件夹与命令、
 * 联网站点(用户全局)与本次运行的放行,都在这里移除。
 */
export function ToolsNetworkSection(props: { apis: SystemApis; directory: string | undefined; view: ToolsView }) {
  return (
    <>
      <Show when={props.apis.toolPolicy} fallback={<EmptyState icon="wrench" title="工具权限暂不可用" />}>
        {(api) => <CodePuppySettingsTools open active scoped directory={props.directory} api={api()} view={props.view} />}
      </Show>
      <SettingsNetworkEgress api={props.apis.networkEgress} />
    </>
  )
}

const STORAGE_FIELDS = [
  { key: "blobsTotal", label: "已缓存" },
  { key: "sweepableCount", label: "可回收" },
  { key: "sweptCount", label: "已回收" },
  { key: "keptByGrace", label: "宽限期内保留" },
  { key: "warningCount", label: "警告" },
] as const

const STORAGE_CODE_TEXT: Record<ExtensionStorageResult["code"], string> = {
  ok: "检查完成",
  busy: "正在被别的操作占用,稍后再试",
  "fail-closed": "为保护数据已停止清理",
  "worker-failed": "检查没有完成",
}

const STORAGE_POLL_MS = 100
const STORAGE_POLL_ATTEMPTS = 100

/** 扩展存储的检查与回收(显式动作,原 GC 能力原样保留)。 */
export function ExtensionStorageGroup(props: { api: NonNullable<SystemApis["extensionStorage"]> }) {
  const [snapshot, setSnapshot] = createSignal<ExtensionStorageSnapshot>({ state: "not-run", result: null })
  const [failed, setFailed] = createSignal(false)
  let alive = true
  onCleanup(() => (alive = false))
  const busy = () => snapshot().state === "checking" || snapshot().state === "collecting"
  const result = () => {
    const current = snapshot()
    return current.state === "ready" ? current.result : null
  }
  const poll = async (attempts: number) => {
    try {
      const next = await props.api.snapshot()
      if (!alive) return
      setSnapshot(next)
      if ((next.state === "checking" || next.state === "collecting") && attempts > 0) setTimeout(() => void poll(attempts - 1), STORAGE_POLL_MS)
    } catch {
      if (alive) setFailed(true)
    }
  }
  onMount(() => void poll(STORAGE_POLL_ATTEMPTS))
  const run = async (kind: "inspect" | "collect") => {
    if (busy()) return
    setFailed(false)
    setSnapshot({ state: kind === "inspect" ? "checking" : "collecting", result: null })
    try {
      const next = await (kind === "inspect" ? props.api.inspect() : props.api.collect())
      if (alive) setSnapshot({ state: "ready", result: next })
    } catch {
      if (alive) {
        setSnapshot({ state: "not-run", result: null })
        setFailed(true)
      }
    }
  }
  const status = () => {
    const current = snapshot()
    if (current.state === "checking") return { status: "running" as const, label: "正在检查" }
    if (current.state === "collecting") return { status: "running" as const, label: "正在回收" }
    const done = result()
    if (!done) return { status: "idle" as const, label: "还没有检查" }
    return { status: done.code === "ok" ? ("success" as const) : ("error" as const), label: STORAGE_CODE_TEXT[done.code] }
  }
  return (
    <SettingGroup
      title="扩展存储"
      actions={
        <>
          <Button size="sm" variant="secondary" loading={snapshot().state === "checking"} disabled={busy()} onClick={() => void run("inspect")}>
            {result() ? "重新检查" : "检查"}
          </Button>
          <Button
            size="sm"
            variant="primary"
            loading={snapshot().state === "collecting"}
            disabled={busy() || !(result()?.code === "ok" && (result()?.sweepableCount ?? 0) > 0)}
            onClick={() => void run("collect")}
          >
            回收
          </Button>
        </>
      }
    >
      <SettingRow title="状态" control={<StatusIndicator status={status().status} label={status().label} />} />
      <For each={STORAGE_FIELDS}>{(field) => <SettingRow title={field.label} value={<span class="num">{result() ? String(result()![field.key]) : "—"}</span>} />}</For>
      <Show when={failed()}>
        <InlineNotice tone="error">存储检查没有完成,可以再试一次</InlineNotice>
      </Show>
    </SettingGroup>
  )
}

/** 按挂进来的那份内容键控:账户 / 模型 / 运行环境三节共用设置页同一个分支,换节时必须换正文(#1923)。 */
function Slot(props: { id: SettingsSlotId; directory: string | undefined; fallback?: JSX.Element }) {
  return (
    <Show when={settingsSlot(props.id)} keyed fallback={props.fallback ?? <EmptyState icon="info" title="这一节的内容还在加载" />}>
      {(render) => render({ directory: props.directory })}
    </Show>
  )
}

export function SlotSection(props: { id: Exclude<SettingsSlotId, "memory">; directory: string | undefined }) {
  return <Slot id={props.id} directory={props.directory} />
}

/** 存储与记忆:挂了 3C 的页面(长期记忆 + 可回收缓存)就只显示它;没挂时至少保留扩展存储清理。 */
export function MemorySection(props: { apis: SystemApis; directory: string | undefined }) {
  return <Slot id="memory" directory={props.directory} fallback={<Show when={props.apis.extensionStorage}>{(api) => <ExtensionStorageGroup api={api()} />}</Show>} />
}

const fileName = (path: string) => path.split(/[\\/]/).at(-1) ?? path

export function DiagnosticsSection(props: { apis: SystemApis }) {
  const [exported, setExported] = createSignal<{ ok: true; path: string } | { ok: false }>()
  const [exporting, setExporting] = createSignal(false)
  const [restart, setRestart] = createSignal<"idle" | "running" | "done" | "failed">("idle")
  const exportLogs = async () => {
    if (!props.apis.exportDebugLogs) return
    setExporting(true)
    try {
      setExported({ ok: true, path: await props.apis.exportDebugLogs() })
    } catch {
      setExported({ ok: false })
    } finally {
      setExporting(false)
    }
  }
  const restartEngine = async () => {
    if (!props.apis.retryEngine) return
    setRestart("running")
    try {
      setRestart((await props.apis.retryEngine()) ? "done" : "failed")
    } catch {
      setRestart("failed")
    }
  }
  return (
    <>
      <SettingGroup title="诊断">
        <SettingRow
          title="导出诊断日志"
          description={
            <Show when={exported()}>{(result) => (result().ok ? `已存到「下载」文件夹:${fileName((result() as { path: string }).path)}` : "导出没有完成,可以再试一次")}</Show>
          }
          control={
            <Button size="sm" variant="secondary" icon="download" loading={exporting()} disabled={!props.apis.exportDebugLogs} onClick={() => void exportLogs()}>
              导出
            </Button>
          }
        />
        <SettingRow
          title="重启本地引擎"
          description={restart() === "done" ? "已重启" : restart() === "failed" ? "重启没有成功,可以再试一次" : undefined}
          control={
            <Button size="sm" variant="secondary" icon="refresh" loading={restart() === "running"} disabled={!props.apis.retryEngine} onClick={() => void restartEngine()}>
              重启
            </Button>
          }
        />
      </SettingGroup>
      <SettingGroup title="未恢复问题">
        <Show when={unresolvedProblems().length > 0} fallback={<SettingRow title="当前没有未恢复的问题" control={<StatusIndicator status="success" label="正常" />} />}>
          <For each={unresolvedProblems()}>
            {(problem) => (
              <SettingRow
                title={problem.title}
                description={problem.detail}
                control={
                  <Show when={problem.action}>
                    {(action) => (
                      <Button size="sm" variant="secondary" onClick={() => takeProblemAction(problem.key)}>
                        {action().label}
                      </Button>
                    )}
                  </Show>
                }
              />
            )}
          </For>
        </Show>
      </SettingGroup>
    </>
  )
}
