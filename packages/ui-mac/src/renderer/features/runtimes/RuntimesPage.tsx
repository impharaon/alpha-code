// 设置 · 运行环境(spec BR-08 / AC-12):文档转换组件(LibreOffice)、本地语音模型、命令行工具与 WSL 的就绪状态,一张卡一个组件,
// 状态与版本直接给出;能装、能更新、能修复的给一个按钮,WSL 跳到既有的 WSL 设置。安装复用 main 的钉版文件权威,进度也出现在顶栏活动胶囊。
// 状态只说一次:下载中徽标是「正在下载」,说明行给一条进度条与「已下 / 总量」;点过的按钮留在原处转圈,下载结束后换成真实结果。
import "./runtimes.css"
import { For, Show, createResource, createSignal, onCleanup } from "solid-js"
import {
  AsyncBoundary,
  BrandIcon,
  Button,
  Icon,
  IconButton,
  KeyValueList,
  QuotaMeter,
  SettingGroup,
  SettingRow,
  StatusIndicator,
  settle,
  toast,
  type BrandName,
  type IconName,
  type Status,
} from "../../design-system"
import { formatBuildIdentity, runtimesService, type BuildIdentity, type RuntimeAction, type RuntimeId, type RuntimeStatus } from "../../services/runtimes"
import type { WslServersPlatform } from "../../../shared/wsl-types"
import { formatBytes } from "../activity"
import { WslSettingsDialog } from "./WslSettingsDialog"

const NAME: Record<RuntimeId, { title: string; description: string; brand?: BrandName; icon?: IconName }> = {
  libreoffice: { title: "文档转换组件", description: "生成与转换 Word、Excel、PPT、PDF", brand: "libreoffice" },
  sensevoice: { title: "本地语音识别模型", description: "在本机把音视频里的说话转成文字", icon: "mic" },
  cli: { title: "命令行工具", description: "在终端里使用 Code Puppy", icon: "square-terminal" },
  wsl: { title: "WSL", description: "在 Windows 的 Linux 子系统里运行项目", icon: "server" },
}

/** 行首标:有品牌标用品牌标,否则弱色小图标(样张 #settings-memory-storage「本地组件」)。 */
function RuntimeMark(props: { id: RuntimeId }) {
  return (
    <span class={NAME[props.id].brand ? "ui-logo sm" : "ui-logo sm quiet"} data-runtime-mark={props.id}>
      {NAME[props.id].brand ? <BrandIcon name={NAME[props.id].brand!} size={16} /> : <Icon name={NAME[props.id].icon!} size={14} />}
    </span>
  )
}

/** 说明行末尾的「版本 · 大小」。 */
const versionAndSize = (runtime: RuntimeStatus) => [runtime.version ? `版本 ${runtime.version}` : "", runtime.bytes ? formatBytes(runtime.bytes) : ""].filter(Boolean).join(" · ")
const STATE: Record<RuntimeStatus["state"], { status: Status; text: string }> = {
  ready: { status: "success", text: "就绪" },
  missing: { status: "idle", text: "未安装" },
  installing: { status: "running", text: "正在下载" },
  error: { status: "error", text: "安装失败" },
  unsupported: { status: "idle", text: "不适用" },
}
const ACTION: Record<RuntimeAction, string> = { install: "安装", update: "更新", repair: "重试", "open-settings": "打开设置" }

const cancellable = (id: RuntimeId): id is "libreoffice" | "sensevoice" => id === "libreoffice" || id === "sensevoice"

export function RuntimesPage(props: { onOpenSettings?: (id: RuntimeId) => void }) {
  const [list, { refetch }] = createResource(() => runtimesService.status())
  onCleanup(runtimesService.onChange(() => void refetch()))
  /** 用户点的那个按钮:下载期间它留在原处转圈(状态里的可用动作此时为空),拿到真实结果后才撤下。 */
  const [pending, setPending] = createSignal<{ id: RuntimeId; action: RuntimeAction }>()
  const act = async (runtime: RuntimeStatus, action: RuntimeAction) => {
    if (action === "open-settings") return props.onOpenSettings?.(runtime.id)
    if (runtime.id === "wsl") return
    setPending({ id: runtime.id, action })
    const result = await runtimesService.installOrUpdate(runtime.id)
    await refetch()
    setPending(undefined)
    if (result.ok) toast.success(`${NAME[runtime.id].title}已就绪`)
    else if (result.code === "cancelled") toast.info(`已取消下载${NAME[runtime.id].title}`)
    else if (result.code === "busy") toast.info("已经在下载了")
    else toast.error(`没能安装${NAME[runtime.id].title}`, result.message)
  }
  const actionsOf = (runtime: RuntimeStatus): RuntimeAction[] => {
    const clicked = pending()
    if (clicked?.id === runtime.id) return [clicked.action]
    return runtime.actions.filter((action) => action !== "open-settings" || props.onOpenSettings)
  }
  return (
    <AsyncBoundary state={list.loading && !list() ? { phase: "loading" } : settle(list())}>
      {(runtimes: RuntimeStatus[]) => (
        <SettingGroup>
          <For each={runtimes}>
            {(runtime) => (
              <SettingRow
                lead={<RuntimeMark id={runtime.id} />}
                title={NAME[runtime.id].title}
                badge={<StatusIndicator status={STATE[runtime.state].status} label={STATE[runtime.state].text} variant="pill" />}
                description={
                  <div class="cp-runtime__desc" data-runtime={runtime.id} data-state={runtime.state}>
                    <Show
                      when={runtime.state === "installing" && runtime.progress?.total ? runtime.progress : undefined}
                      fallback={
                        <>
                          <span>{runtime.detail ?? NAME[runtime.id].description}</span>
                          <Show when={versionAndSize(runtime)}>{(line) => <span class="cp-num cp-dim">{line()}</span>}</Show>
                        </>
                      }
                    >
                      {(progress) => (
                        <>
                          <span class="cp-num" data-runtime-progress>
                            {formatBytes(progress().done)} / {formatBytes(progress().total!)}
                          </span>
                          <QuotaMeter variant="track" label={`${NAME[runtime.id].title}下载进度`} used={progress().done} total={progress().total!} warnAt={2} critAt={2} />
                        </>
                      )}
                    </Show>
                  </div>
                }
                control={
                  <>
                    <For each={actionsOf(runtime)}>
                      {(action) => (
                        <Button
                          variant={action === "open-settings" ? "ghost" : "secondary"}
                          size="sm"
                          loading={pending()?.id === runtime.id}
                          onClick={() => void act(runtime, action)}
                        >
                          {ACTION[action]}
                        </Button>
                      )}
                    </For>
                    <Show when={runtime.state === "installing" && cancellable(runtime.id) ? runtime.id : undefined}>
                      {(id) => <IconButton icon="x" size="sm" label={`取消下载${NAME[id()].title}`} onClick={() => void runtimesService.cancel(id())} />}
                    </Show>
                  </>
                }
              />
            )}
          </For>
        </SettingGroup>
      )}
    </AsyncBoundary>
  )
}

const CHANNEL: Record<string, string> = { prod: "正式版", dev: "开发版" }

/** 「版本」卡:版本与渠道、构建日期与系统、内核(随包引擎)版本;「复制」给出完整的一行(报问题时贴它)。
 *  「检查更新」走外壳的同一个检查入口(头像菜单、系统菜单也是它),结果在窗口的更新条里给出(#2000 31c)。 */
export function VersionCard(props: { onCheckUpdates?: () => void }) {
  const [identity] = createResource(async () => {
    try {
      return await runtimesService.buildIdentity()
    } catch {
      return undefined
    }
  })
  const [copied, setCopied] = createSignal(false)
  const copy = (value: BuildIdentity) =>
    void navigator.clipboard.writeText(formatBuildIdentity(value)).then(
      () => {
        setCopied(true)
        setTimeout(() => setCopied(false), 1500)
      },
      () => toast.error("没能复制"),
    )
  return (
    <Show when={identity()}>
      {(value) => (
        <SettingGroup title="版本">
          <div class="cp-runtime__version" data-version-card>
            <KeyValueList
              items={[
                { label: "Code Puppy", value: [value().version, CHANNEL[value().channel] ?? value().channel].filter(Boolean).join(" · ") },
                { label: "构建", value: [value().date, [value().os, value().arch].filter(Boolean).join(" ")].filter(Boolean).join(" · ") || "未知" },
                { label: "内核", value: value().engine || "未知" },
              ]}
            />
            <Show when={props.onCheckUpdates}>
              {(check) => (
                <Button variant="ghost" size="sm" icon="refresh" onClick={() => check()()}>
                  检查更新
                </Button>
              )}
            </Show>
            <Button variant="ghost" size="sm" icon={copied() ? "check" : "copy"} onClick={() => copy(value())}>
              {copied() ? "已复制" : "复制"}
            </Button>
          </div>
        </SettingGroup>
      )}
    </Show>
  )
}

/** 运行环境一节:组件列表、版本卡 + WSL 的设置对话框(只在 Windows、有 WSL 管理器时有「打开设置」)。 */
export function RuntimesSettings(props: { wsl?: WslServersPlatform; onCheckUpdates?: () => void }) {
  const [open, setOpen] = createSignal(false)
  return (
    <>
      <RuntimesPage onOpenSettings={props.wsl ? (id) => id === "wsl" && setOpen(true) : undefined} />
      <VersionCard onCheckUpdates={props.onCheckUpdates} />
      <Show when={open() && props.wsl}>{(api) => <WslSettingsDialog open onOpenChange={setOpen} api={api()} />}</Show>
    </>
  )
}
