// ADR-058 决定 3 / design §4.3:窗口级的原生视图放置源。
//
// 右栏预览与 MCP 视图各自只「认领」唯一的原生视图位置(要显示谁 + 占位矩形);当前模式与强模态
// 由这里统一并入,每次变化整份放置交给 main 的协调器 —— 显不显示、坐标乘多少缩放都在 main 决定。
// 切到扩展/自动化/设置,或强模态在场,原生视图就让位;回到对话时原样恢复,会话本身不卸载。

import { createEffect, createRoot, createSignal } from "solid-js"
import type { DesktopMode, NativeCssBounds, NativeHost, NativePlacement } from "../../shared/native-view"
import { placeNativeView } from "../services/native-view"
import { settingsOpen } from "../codepuppy-ui/settings-state"
import { extHubOpen } from "../extensions/ext-hub-state"
import { automationOpen } from "../automations/automation-state"
import { modalPresent, subscribeModalPresence } from "../codepuppy-ui/modal-presence"

type Claim = { host: NativeHost; targetId: string; cssBounds: NativeCssBounds }
export type NativeViewClaim = { update(cssBounds: NativeCssBounds): void; release(): void }

const NO_BOUNDS: NativeCssBounds = { x: 0, y: 0, width: 0, height: 0 }

/** 当前桌面模式:任一全页面打开就不是 chat。 */
export function desktopMode(): DesktopMode {
  if (settingsOpen()) return "settings"
  if (extHubOpen()) return "extensions"
  if (automationOpen()) return "automations"
  return "chat"
}

/** 纯函数:把模式、遮挡与当前认领合成一份放置(便于单测,无副作用)。 */
export function composePlacement(mode: DesktopMode, modalOccluded: boolean, claim: Claim | null): NativePlacement {
  return {
    mode,
    host: claim?.host ?? null,
    targetId: claim?.targetId ?? null,
    modalOccluded,
    cssBounds: claim?.cssBounds ?? NO_BOUNDS,
  }
}

const [claim, setClaim] = createSignal<Claim | null>(null)
const [modal, setModal] = createSignal(modalPresent())

let started = false
function start() {
  if (started) return
  started = true
  createRoot(() => {
    subscribeModalPresence(setModal)
    createEffect(() => {
      void placeNativeView(composePlacement(desktopMode(), modal(), claim()))
    })
  })
}

/**
 * 认领唯一的原生视图位置。后认领者覆盖先认领者;release 只撤销自己仍持有的那一份。
 * 窗口里同一时刻至多一个原生视图可见(右栏预览或 MCP 视图)。
 */
export function claimNativeView(host: NativeHost, targetId: string, cssBounds: NativeCssBounds): NativeViewClaim {
  start()
  const mine: Claim = { host, targetId, cssBounds }
  let current = mine
  setClaim(current)
  return {
    update(next) {
      if (claim() !== current) return
      current = { host, targetId, cssBounds: next }
      setClaim(current)
    },
    release() {
      if (claim() === current) setClaim(null)
    },
  }
}
