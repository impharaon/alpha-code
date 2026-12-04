// 设置 · 运行环境(spec BR-08 / AC-12):文档转换组件(LibreOffice)、本地语音模型、命令行工具与 WSL 的就绪状态,一张卡一个组件,
// 状态与版本直接给出;能装、能更新、能修复的给一个按钮,WSL 跳到既有的 WSL 设置。安装复用 main 的钉版文件权威,进度也出现在顶栏活动胶囊。
import "./runtimes.css"
import { For, Show, createResource, createSignal, onCleanup } from "solid-js"
import { AsyncBoundary, Button, PageScaffold, QuotaMeter, SettingGroup, SettingRow, StatusIndicator, settle, toast, type Status } from "../../design-system"
import { runtimesService, type RuntimeAction, type RuntimeId, type RuntimeStatus } from "../../services/runtimes"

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

export function RuntimesPage(props: { onOpenSettings?: (id: RuntimeId) => void }) {
  const [list, { refetch }] = createResource(() => runtimesService.status())
  onCleanup(runtimesService.onChange(() => void refetch()))
  const [starting, setStarting] = createSignal<RuntimeId>()
  const act = async (runtime: RuntimeStatus, action: RuntimeAction) => {
    if (action === "open-settings") return props.onOpenSettings?.(runtime.id)
    if (runtime.id === "wsl") return
    setStarting(runtime.id)
    const result = await runtimesService.installOrUpdate(runtime.id)
    setStarting(undefined)
    if (result.ok) toast.success(`${NAME[runtime.id].title}已就绪`)
    else if (result.code === "busy") toast.info("已经在下载了")
    else toast.error(`没能安装${NAME[runtime.id].title}`, result.message)
    void refetch()
  }
  return (
    <PageScaffold title="运行环境" variant="centered">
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
                      <span>{runtime.detail ?? NAME[runtime.id].description}</span>
                      <Show when={runtime.version}>{(version) => <span class="cp-num cp-dim">版本 {version()}</span>}</Show>
                      <Show when={runtime.state === "installing" && runtime.progress?.total ? runtime.progress : undefined}>
                        {(progress) => <QuotaMeter label={`${NAME[runtime.id].title}下载进度`} unit="B" used={progress().done} total={progress().total!} warnAt={2} critAt={2} />}
                      </Show>
                    </div>
                  }
                  control={
                    <For each={runtime.actions.filter((action) => action !== "open-settings" || props.onOpenSettings)}>
                      {(action) => (
                        <Button variant={action === "open-settings" ? "ghost" : "secondary"} size="sm" loading={starting() === runtime.id} onClick={() => void act(runtime, action)}>
                          {ACTION[action]}
                        </Button>
                      )}
                    </For>
                  }
                />
              )}
            </For>
          </SettingGroup>
        )}
      </AsyncBoundary>
    </PageScaffold>
  )
}
