import { createSignal, onCleanup, onMount, Show } from "solid-js"
import { InlineNotice } from "../../design-system"
import type { RegisterViewerActions } from "./preview-store"

/** Rasterize the displayed image in its owning renderer, so blob URLs never cross IPC. */
export function PreviewImage(props: {
  src: string
  alt: string
  class?: string
  inlineId?: string
  onError?: () => void
  openExternal?: () => void
  saveCopy?: () => void
  registerActions?: RegisterViewerActions
}) {
  let image!: HTMLImageElement
  const [failed, setFailed] = createSignal(false)
  const act = async (action: "copy" | "save") => {
    setFailed(false)
    try {
      await image.decode()
      const canvas = document.createElement("canvas")
      canvas.width = image.naturalWidth
      canvas.height = image.naturalHeight
      const context = canvas.getContext("2d")
      if (!context) throw new Error("image canvas unavailable")
      context.drawImage(image, 0, 0)
      const png = await new Promise<Blob | null>((resolve) => canvas.toBlob(resolve, "image/png"))
      if (!png) throw new Error("image encoding failed")
      if (!await window.api.imageAction(action, new Uint8Array(await png.arrayBuffer()), props.alt)) setFailed(true)
    } catch {
      setFailed(true)
    }
  }
  onMount(() => {
    const stop = props.registerActions?.({ copyImage: () => void act("copy"), saveCopy: props.saveCopy ?? (() => void act("save")) })
    onCleanup(() => stop?.())
  })
  return <>
    <img ref={image} class={props.class} src={props.src} alt={props.alt} data-preview-inline={props.inlineId} onError={props.onError} onDblClick={() => props.openExternal?.()} />
    <Show when={failed()}><InlineNotice tone="error">图片操作未完成，请重试</InlineNotice></Show>
  </>
}
