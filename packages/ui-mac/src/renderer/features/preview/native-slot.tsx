// 原生视图占位(ADR-058 决定 3):在预览正文里量出矩形,向窗口级放置源认领唯一的原生视图位置。
// 显不显示、坐标乘多少缩放、模式与强模态让位,全由 main 的协调器决定;这里只报「谁、在哪儿」。
// 卸载或换目标即释放认领 —— 原生视图跟着隐藏,不会盖住别的页面。
//
// #1994 design §4.7:占位自己的宽高没变、只是被左栏折叠 / 拖宽推着平移时,原生视图也要跟着走。所以除了自己,
// 还观察最近的外壳主区与外壳盒子(左栏变宽 = 主区变窄)和窗口尺寸;同一帧的多次触发合成一次测量,边界真变了才 update。
// 量出零尺寸(隐藏、折叠)先释放认领,尺寸恢复后重新认领。
import { createEffect, onCleanup } from "solid-js"
import type { NativeHost } from "../../../shared/native-view"
import { claimNativeView, type NativeViewClaim } from "../../stores/native-view"

export type NativeBounds = { x: number; y: number; width: number; height: number }

export function boundsOf(element: Element): NativeBounds {
  const rect = element.getBoundingClientRect()
  return { x: rect.left, y: rect.top, width: Math.max(0, rect.width), height: Math.max(0, rect.height) }
}

export type NativeClaimer = (host: NativeHost, targetId: string, bounds: NativeBounds) => NativeViewClaim

const sameBounds = (a: NativeBounds, b: NativeBounds) => a.x === b.x && a.y === b.y && a.width === b.width && a.height === b.height

/**
 * 一个目标的认领随测量走:首次有尺寸即认领;边界变了(含纯平移)才 update;零尺寸释放,恢复后重新认领。
 * 与 DOM 无关,测量与认领都由调用方给。
 */
export function createBoundsTracker(input: { measure: () => NativeBounds; claim: (bounds: NativeBounds) => NativeViewClaim }) {
  let claim: NativeViewClaim | undefined
  let last: NativeBounds | undefined
  return {
    sync() {
      const next = input.measure()
      if (next.width === 0 || next.height === 0) {
        claim?.release()
        claim = undefined
        last = undefined
        return
      }
      if (!claim) {
        claim = input.claim(next)
        last = next
        return
      }
      if (last && sameBounds(last, next)) return
      last = next
      claim.update(next)
    },
    dispose() {
      claim?.release()
      claim = undefined
      last = undefined
    },
  }
}

export function NativeSlot(props: { host: NativeHost; targetId: () => string | undefined; label: string; claim?: NativeClaimer; onElement?: (element: HTMLElement) => void }) {
  let element: HTMLDivElement | undefined
  createEffect(() => {
    const target = props.targetId()
    const slot = element
    if (!target || !slot) return
    const claimer = props.claim ?? claimNativeView
    const tracker = createBoundsTracker({ measure: () => boundsOf(slot), claim: (bounds) => claimer(props.host, target, bounds) })
    tracker.sync()
    let frame: number | undefined
    const schedule = () => {
      if (frame !== undefined) return
      frame = requestAnimationFrame(() => {
        frame = undefined
        tracker.sync()
      })
    }
    const observer = typeof ResizeObserver === "function" ? new ResizeObserver(schedule) : undefined
    const shellBox = slot.closest(".ui-app-shell")?.querySelector(":scope > .box")
    for (const observed of new Set([slot, slot.closest("main"), shellBox])) if (observed) observer?.observe(observed)
    window.addEventListener("resize", schedule)
    onCleanup(() => {
      if (frame !== undefined) cancelAnimationFrame(frame)
      observer?.disconnect()
      window.removeEventListener("resize", schedule)
      tracker.dispose()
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
