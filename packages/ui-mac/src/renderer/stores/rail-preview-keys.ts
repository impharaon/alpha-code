// 右栏预览(窗口外的原生视图)拿着键盘焦点时按下的应用级快捷键:main 转来,这里交给命令状态的同一个匹配器。
// 命中后把原生焦点交给窗口(搜索框才收得到粘贴);命令收场后,若原工作焦点没有被别处接管,再把焦点还给预览(AC-14「Esc 返回原工作焦点」)。
import type { RailPreviewFocusTarget, RailPreviewKeyEvent } from "../../shared/file-viewer"
import { modalPresent, subscribeModalPresence } from "../design-system/modal-presence"
import type { CommandState } from "./commands"

export type RailPreviewKeyIO = {
  onKey: (cb: (event: RailPreviewKeyEvent) => void) => () => void
  focus: (previewId: string, target: RailPreviewFocusTarget) => Promise<unknown>
}

/** 面板的还焦点要等 Kobalte 推迟的那一拍:模态退场后让出两个宏任务再看焦点落在哪。 */
const settle = (run: () => void) => setTimeout(() => setTimeout(run, 0), 0)

export function forwardRailPreviewKeys(
  command: Pick<CommandState, "handleForwardedKey">,
  io: RailPreviewKeyIO,
  doc: Pick<Document, "activeElement" | "body"> = document,
): () => void {
  let stop: (() => void) | undefined
  const off = io.onKey((event) => {
    stop?.()
    stop = undefined
    const before = doc.activeElement
    if (!command.handleForwardedKey(event)) return
    void io.focus(event.previewId, "host")
    // 命令没改焦点(也没让它落到别的元素上)才还给预览;选中结果接管了焦点(打开会话等)就不还。
    const giveBack = () => {
      const now = doc.activeElement
      if (now === before || now === doc.body || now === null) void io.focus(event.previewId, "preview")
    }
    setTimeout(() => {
      if (!modalPresent()) return giveBack()
      const unsubscribe = subscribeModalPresence((present) => {
        if (present) return
        unsubscribe()
        stop = undefined
        settle(giveBack)
      })
      stop = unsubscribe
    }, 0)
  })
  return () => {
    stop?.()
    off()
  }
}
