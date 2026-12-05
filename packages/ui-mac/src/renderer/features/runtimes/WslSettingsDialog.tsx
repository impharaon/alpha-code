// 设置 · 运行环境 → WSL「打开设置」(spec 设置能力保留映射「WSL」行):Windows 上的 WSL 本体、已装发行版与各自的连接。
// 状态来自 main 的 WSL 管理器(`wslServers` 快照 + 增量);每个动作都交回 main 执行,这里不持有任何引擎口令。
import { For, Show, createSignal, onCleanup } from "solid-js"
import type { WslInstalledDistro, WslServerItem, WslServersPlatform, WslServersState } from "../../../shared/wsl-types"
import { Button, Dialog, EmptyState, SettingGroup, SettingRow, StatusIndicator, toast, type Status } from "../../design-system"
import { watchWslServers } from "../../stores/platform"

const RUNTIME: Record<WslServerItem["runtime"]["kind"], { status: Status; text: string }> = {
  ready: { status: "success", text: "已连接" },
  starting: { status: "running", text: "正在启动" },
  failed: { status: "error", text: "启动失败" },
  stopped: { status: "idle", text: "已停止" },
}

export function WslSettingsDialog(props: { open: boolean; onOpenChange: (open: boolean) => void; api: WslServersPlatform }) {
  const [state, setState] = createSignal<WslServersState>()
  onCleanup(watchWslServers(props.api, setState))
  const [pending, setPending] = createSignal<string>()

  const run = async (key: string, failure: string, action: () => Promise<unknown>) => {
    setPending(key)
    try {
      await action()
    } catch (cause) {
      toast.error(failure, cause instanceof Error ? cause.message : String(cause))
    } finally {
      setPending(undefined)
    }
  }
  const refresh = () =>
    run("refresh", "没能刷新 WSL 状态", async () => {
      await props.api.probeRuntime()
      await props.api.refreshDistros()
    })
  const serverOf = (distro: string) => state()?.servers.find((item) => item.config.distro === distro)
  const busy = () => !!pending() || !!state()?.job

  const distroControl = (distro: WslInstalledDistro) => {
    const server = serverOf(distro.name)
    if (!server) return <Button size="sm" variant="secondary" loading={pending() === distro.name} disabled={busy()} onClick={() => void run(distro.name, `没能连接 ${distro.name}`, () => props.api.addServer(distro.name))}>连接</Button>
    return (
      <>
        <Show when={server.runtime.kind === "stopped" || server.runtime.kind === "failed"}>
          <Button size="sm" variant="secondary" loading={pending() === server.config.id} disabled={busy()} onClick={() => void run(server.config.id, `没能启动 ${distro.name}`, () => props.api.startServer(server.config.id))}>启动</Button>
        </Show>
        <Button size="sm" variant="ghost" icon="terminal" disabled={busy()} onClick={() => void run(`term:${distro.name}`, `没能打开 ${distro.name} 终端`, () => props.api.openTerminal(distro.name))}>终端</Button>
        <Button size="sm" variant="ghost" disabled={busy()} onClick={() => void run(`rm:${server.config.id}`, `没能移除 ${distro.name}`, () => props.api.removeServer(server.config.id))}>移除</Button>
      </>
    )
  }

  return (
    <Dialog
      open={props.open}
      onOpenChange={props.onOpenChange}
      title="WSL"
      width="lg"
      footer={
        <Button variant="secondary" icon="refresh" loading={pending() === "refresh"} disabled={busy() && pending() !== "refresh"} onClick={() => void refresh()}>
          刷新
        </Button>
      }
    >
      <div data-wsl-settings="">
        <Show when={state()} fallback={<EmptyState icon="loader" title="正在读取 WSL 状态" />}>
          {(current) => (
            <>
              <SettingGroup title="WSL">
                <SettingRow
                  title="Windows 的 Linux 子系统"
                  badge={
                    <StatusIndicator
                      variant="pill"
                      status={current().runtime?.available ? "success" : current().runtime ? "warning" : "idle"}
                      label={current().runtime?.available ? "可用" : current().runtime ? "未安装" : "未检查"}
                    />
                  }
                  description={current().runtime?.error ?? (current().runtime?.version ? `版本 ${current().runtime!.version}` : undefined)}
                  control={
                    <Show when={current().runtime && !current().runtime!.available}>
                      <Button size="sm" variant="primary" loading={pending() === "install-wsl"} disabled={busy()} onClick={() => void run("install-wsl", "没能安装 WSL", () => props.api.installWsl())}>
                        安装 WSL
                      </Button>
                    </Show>
                  }
                />
                <Show when={current().pendingRestart}>
                  <SettingRow title="需要重启 Windows" badge={<StatusIndicator variant="pill" status="warning" label="待重启" />} />
                </Show>
              </SettingGroup>
              <SettingGroup title="发行版">
                <Show when={current().installed.length > 0} fallback={<EmptyState icon="monitor" title="还没有安装任何发行版" />}>
                  <For each={current().installed}>
                    {(distro) => (
                      <SettingRow
                        title={distro.name}
                        description={(() => {
                          const runtime = serverOf(distro.name)?.runtime
                          return runtime?.kind === "failed" ? runtime.message : distro.isDefault ? "默认发行版" : undefined
                        })()}
                        badge={
                          <Show when={serverOf(distro.name)}>
                            {(server) => <StatusIndicator variant="pill" status={RUNTIME[server().runtime.kind].status} label={RUNTIME[server().runtime.kind].text} />}
                          </Show>
                        }
                        control={distroControl(distro)}
                      />
                    )}
                  </For>
                </Show>
              </SettingGroup>
            </>
          )}
        </Show>
      </div>
    </Dialog>
  )
}
