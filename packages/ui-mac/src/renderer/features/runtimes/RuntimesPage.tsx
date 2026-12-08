// 设置 · 运行环境(spec BR-08 / AC-12):文档转换组件(LibreOffice)、本地语音模型、命令行工具与 WSL 的就绪状态,一张卡一个组件,
// 状态与版本直接给出;能装、能更新、能修复的给一个按钮,WSL 跳到既有的 WSL 设置。安装复用 main 的钉版文件权威,进度也出现在顶栏活动胶囊。
// 状态只说一次:下载中徽标是「正在下载」,说明行给一条进度条与「已下 / 总量」;点过的按钮留在原处转圈,下载结束后换成真实结果。
import "./runtimes.css"
import { For, Show, createResource, createSignal, onCleanup } from "solid-js"
import { AsyncBoundary, Button, IconButton, QuotaMeter, SettingGroup, SettingRow, StatusIndicator, settle, toast, type Status } from "../../design-system"
import { runtimesService, type RuntimeAction, type RuntimeId, type RuntimeStatus } from "../../services/runtimes"
import type { WslServersPlatform } from "../../../shared/wsl-types"
import { formatBytes } from "../activity"
import { WslSettingsDialog } from "./WslSettingsDialog"

const NAME: Record<RuntimeId, { title: string; description: string }> = {
  libreoffice: { title: "文档转换组件", description: "生成与转换 Word、Excel、PPT、PDF" },
  sensevoice: { title: "本地语音识别模型", description: "在本机把音视频里的说话转成文字" },
  cli: { title: "命令行工具", description: "在终端里使用 Code Puppy" },
  wsl: { title: "WSL", description: "在 Windows 的 Linux 子系统里运行项目" },
}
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
                title={NAME[runtime.id].title}
                badge={<StatusIndicator status={STATE[runtime.state].status} label={STATE[runtime.state].text} variant="pill" />}
                description={
                  <div class="cp-runtime__desc" data-runtime={runtime.id} data-state={runtime.state}>
                    <Show
                      when={runtime.state === "installing" && runtime.progress?.total ? runtime.progress : undefined}
                      fallback={
                        <>
                          <span>{runtime.detail ?? NAME[runtime.id].description}</span>
                          <Show when={runtime.version}>{(version) => <span class="cp-num cp-dim">版本 {version()}</span>}</Show>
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

/** 运行环境一节:组件列表 + WSL 的设置对话框(只在 Windows、有 WSL 管理器时有「打开设置」)。 */
export function RuntimesSettings(props: { wsl?: WslServersPlatform }) {
  const [open, setOpen] = createSignal(false)
  return (
    <>
      <RuntimesPage onOpenSettings={props.wsl ? (id) => id === "wsl" && setOpen(true) : undefined} />
      <Show when={open() && props.wsl}>{(api) => <WslSettingsDialog open onOpenChange={setOpen} api={api()} />}</Show>
    </>
  )
}
