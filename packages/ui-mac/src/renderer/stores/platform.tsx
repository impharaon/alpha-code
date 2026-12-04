// Slice 2c(#1910,ADR-056 决定 2「PlatformProvider / useWslServers」):窗口级宿主能力的 Solid 上下文。
//
// 取代冻结包 `@opencode-ai/app` 的 `PlatformProvider`/`usePlatform`/`useWslServers`。宿主能力本体见
// `services/platform.ts`;这里只负责把它交给组件树,以及把 WSL 连接状态做成可订阅的信号
// (先读一次快照,再收 `state` 事件;非 Windows 没有 `wslServers`,信号恒为 undefined)。
import { createContext, createSignal, onCleanup, useContext, type Accessor, type ParentProps } from "solid-js"
import type { WslServersPlatform, WslServersState } from "../../shared/wsl-types"
import type { Platform } from "../services/platform"

const PlatformContext = createContext<Platform>()

export function PlatformProvider(props: ParentProps<{ value: Platform }>) {
  return <PlatformContext.Provider value={props.value}>{props.children}</PlatformContext.Provider>
}

export function usePlatform(): Platform {
  const platform = useContext(PlatformContext)
  if (!platform) throw new Error("usePlatform must be used within PlatformProvider")
  return platform
}

/**
 * 订阅 WSL 连接状态。事件按到达顺序覆盖;首个快照若晚于某次事件到达则丢弃(事件更新)。
 * 返回释放函数,便于在组件外(测试、窗口级单例)使用。
 */
export function watchWslServers(api: WslServersPlatform | undefined, onState: (state: WslServersState) => void): () => void {
  if (!api) return () => {}
  let evented = false
  let disposed = false
  const stop = api.subscribe((event) => {
    if (disposed || event.type !== "state") return
    evented = true
    onState(event.state)
  })
  void api.getState().then(
    (state) => {
      if (!disposed && !evented) onState(state)
    },
    () => {},
  )
  return () => {
    disposed = true
    stop()
  }
}

export function useWslServers(): Accessor<WslServersState | undefined> {
  const platform = usePlatform()
  const [state, setState] = createSignal<WslServersState>()
  onCleanup(watchWslServers(platform.wslServers, setState))
  return state
}
