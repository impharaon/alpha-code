// Slice 2c(#1910,ADR-056 决定 2「UpstreamDialogHost」):自有的命令式对话框宿主。
//
// 取代冻结包的 dialog host:`show(...)` 压栈、`close()` 弹栈,只渲染栈顶,用设计系统的 `Dialog`(焦点圈定、Esc、
// 关闭后焦点回到触发处由 Kobalte 负责)。栈非空期间向 `modal-presence` 声明强模态 —— 原生视图放置
// (`stores/native-view.ts`)据此把右栏预览/MCP 视图让位,关掉最后一个对话框时恢复。
import { createContext, createSignal, onCleanup, Show, useContext, type JSX, type ParentProps } from "solid-js"
import { enterModal } from "../codepuppy-ui/modal-presence"
import { Dialog } from "../design-system"

export type DialogEntry = {
  id: number
  title: string
  render: () => JSX.Element
  footer?: () => JSX.Element
  width?: "md" | "lg"
  onClose?: () => void
}

export type DialogOptions = Omit<DialogEntry, "id" | "render">

export type DialogHost = {
  show(render: () => JSX.Element, options: DialogOptions): number
  /** 关栈顶(缺省)或指定 id 的对话框;每个对话框的 onClose 只触发一次。 */
  close(id?: number): void
  stack(): readonly DialogEntry[]
}

/** 纯栈操作:去掉 id 那一项(缺省栈顶),返回新栈与被去掉的项。 */
export function removeDialog(stack: readonly DialogEntry[], id?: number) {
  const index = id === undefined ? stack.length - 1 : stack.findIndex((entry) => entry.id === id)
  if (index < 0) return { stack, removed: undefined }
  return { stack: [...stack.slice(0, index), ...stack.slice(index + 1)], removed: stack[index] }
}

const DialogContext = createContext<DialogHost>()

export function DialogProvider(props: ParentProps) {
  const [stack, setStack] = createSignal<readonly DialogEntry[]>([])
  let next = 1
  let leaveModal: (() => void) | undefined

  const sync = (list: readonly DialogEntry[]) => {
    setStack(list)
    if (list.length > 0 && !leaveModal) leaveModal = enterModal()
    if (list.length === 0 && leaveModal) {
      leaveModal()
      leaveModal = undefined
    }
  }

  const host: DialogHost = {
    show(render, options) {
      const id = next++
      sync([...stack(), { ...options, id, render }])
      return id
    },
    close(id) {
      const result = removeDialog(stack(), id)
      if (!result.removed) return
      sync(result.stack)
      result.removed.onClose?.()
    },
    stack,
  }
  onCleanup(() => leaveModal?.())

  const top = () => stack().at(-1)
  return (
    <DialogContext.Provider value={host}>
      {props.children}
      <Show when={top()} keyed>
        {(entry) => (
          <Dialog
            open
            onOpenChange={(open) => {
              if (!open) host.close(entry.id)
            }}
            title={entry.title}
            width={entry.width}
            footer={entry.footer?.()}
          >
            {entry.render()}
          </Dialog>
        )}
      </Show>
    </DialogContext.Provider>
  )
}

export function useDialog(): DialogHost {
  const host = useContext(DialogContext)
  if (!host) throw new Error("useDialog must be used within DialogProvider")
  return host
}
