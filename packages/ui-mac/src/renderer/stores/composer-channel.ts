// 窗口级输入框通道(DESIGN-v033-shell-layout-a11y §4.12,#1959;ADR-056 决定 4 的窗口级状态)。
//
// 外壳、⌘K 与首次引导要「把焦点交给某个输入框」或「打开它的模型选择」,但输入框挂在对话主区里、随路由换代。
// 请求因此带上目标(某段会话 / 首页):只有目标相同的输入框执行。⌘K 打开会话要先等工作区登记,那段时间里旧会话的
// 输入框还登记着,绑定目标让它吃不掉这个请求。目标还没登记就挂起、等它登记;同一时刻只保留最后一个请求;
// 只在对话模式里排队与交付:离开对话即丢弃挂起的请求,不在对话时才到的请求(异步等待结束得晚)直接丢弃,
// 回到对话时不会意外抢焦点。不设超时。
//
// 会话工作区内既有的两个通道(session-workspace-core.ts 的焦点与模型选择)不变,继续服务时间线的「修改后再试」与「换模型」。
import { createEffect, createRoot } from "solid-js"
import { desktopMode } from "./native-view"

export type ComposerTarget = { kind: "session"; sessionID: string } | { kind: "home" }
export type ComposerHandle = { target: ComposerTarget; focus(): void; openModelPicker(): void }
export type ComposerAction = "focus" | "openModelPicker"

function sameTarget(a: ComposerTarget, b: ComposerTarget): boolean {
  if (a.kind === "home" || b.kind === "home") return a.kind === b.kind
  return a.sessionID === b.sessionID
}

function run(handle: ComposerHandle, action: ComposerAction): void {
  if (action === "focus") handle.focus()
  else handle.openModelPicker()
}

/** 通道的纯逻辑;`deliverable()` 为假时请求一律丢弃 —— 不排队、也不交付。窗口那一份用「在对话模式」。 */
export function createComposerChannel(deliverable: () => boolean) {
  const handles: ComposerHandle[] = []
  let pending: { action: ComposerAction; target: ComposerTarget } | undefined
  return {
    /** 输入框挂载时登记;返回注销函数(只撤自己那一份 —— 按身份重挂时新实例可能先登记、旧实例后清理)。 */
    register(handle: ComposerHandle): () => void {
      handles.push(handle)
      if (pending && sameTarget(pending.target, handle.target)) {
        const request = pending
        pending = undefined
        if (deliverable()) run(handle, request.action)
      }
      return () => {
        const index = handles.indexOf(handle)
        if (index >= 0) handles.splice(index, 1)
      }
    },
    /** 已登记就立即交给目标(同一目标登记了多份时交给最后登记的),否则挂起等它登记;新请求顶替挂起的旧请求。 */
    request(action: ComposerAction, target: ComposerTarget): void {
      if (!deliverable()) {
        pending = undefined
        return
      }
      const handle = handles.findLast((entry) => sameTarget(entry.target, target))
      pending = handle ? undefined : { action, target }
      if (handle) run(handle, action)
    },
    dropPending(): void {
      pending = undefined
    },
  }
}

const channel = createComposerChannel(() => desktopMode() === "chat")
let watching = false

/** 离开对话模式即丢弃挂起的请求。模式只读 `desktopMode()`(写入口在 shell/mode.ts),第一次请求时开始看。 */
function watchMode(): void {
  if (watching) return
  watching = true
  createRoot(() =>
    createEffect(() => {
      if (desktopMode() !== "chat") channel.dropPending()
    }),
  )
}

/** 输入框挂载时登记;返回注销函数(只撤自己那一份)。 */
export function registerComposer(handle: ComposerHandle): () => void {
  return channel.register(handle)
}

/** 请求绑定目标:只有 target 相同的输入框会执行;已登记就立即执行,否则等它登记。同一时刻只保留最后一个请求。 */
export function requestComposer(action: ComposerAction, target: ComposerTarget): void {
  watchMode()
  channel.request(action, target)
}
