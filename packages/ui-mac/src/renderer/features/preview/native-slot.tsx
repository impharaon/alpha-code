// 原生视图占位(ADR-058 决定 3):在预览正文里量出矩形,向窗口级放置源认领唯一的原生视图位置。
// 显不显示、坐标乘多少缩放、模式与强模态让位,全由 main 的协调器决定;这里只报「谁、在哪儿」。
// 卸载或换目标即释放认领 —— 原生视图跟着隐藏,不会盖住别的页面。
import { createEffect, onCleanup } from "solid-js"
import type { NativeHost } from "../../../shared/native-view"
import { claimNativeView, type NativeViewClaim } from "../../stores/native-view"

export type NativeBounds = { x: number; y: number; width: number; height: number }

export function boundsOf(element: Element): NativeBounds {
  const rect = element.getBoundingClientRect()
  return { x: rect.left, y: rect.top, width: Math.max(0, rect.width), height: Math.max(0, rect.height) }
}

export type NativeClaimer = (host: NativeHost, targetId: string, bounds: NativeBounds) => NativeViewClaim

export function NativeSlot(props: { host: NativeHost; targetId: () => string | undefined; label: string; claim?: NativeClaimer; onElement?: (element: HTMLElement) => void }) {
  let element: HTMLDivElement | undefined
  createEffect(() => {
    const target = props.targetId()
    if (!target || !element) return
    const claim = (props.claim ?? claimNativeView)(props.host, target, boundsOf(element))
    const sync = () => element && claim.update(boundsOf(element))
    const observer = typeof ResizeObserver === "function" ? new ResizeObserver(sync) : undefined
    observer?.observe(element)
    window.addEventListener("resize", sync)
    onCleanup(() => {
      observer?.disconnect()
      window.removeEventListener("resize", sync)
      claim.release()
    })
  })
  return (
    <div
      class="pv-native-slot"
      role="region"
      aria-label={props.label}
      ref={(el) => {
        element = el
        props.onElement?.(el)
      }}
    />
  )
}
