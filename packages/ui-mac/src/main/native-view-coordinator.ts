// ADR-058 决定 3 / design §4.3:主窗口内原生视图的唯一显隐与坐标写者。
//
// 管两类 WebContentsView:右栏预览(rail-preview-host)与 MCP 应用视图(mcp-app-host-electron)。
// 用户显式外开的独立 HTML 预览窗口(html-preview-host)是自己的系统窗口,不在这里。
//
// 规则只有一条:某个视图可见,当且仅当本窗口当前的放置点名了它(host + targetId)、处于 chat 模式、
// 且没有强模态遮挡。其余一律隐藏并缩成 0×0。新开的视图先隐藏,再由当前放置决定 —— 晚到的旧打开
// 因为 id 不是当前目标而保持隐藏。坐标 = CSS 矩形 × 窗口缩放(main 读 getZoomFactor(),唯一来源)。

import { parseNativePlacement, type NativeCssBounds, type NativeHost, type NativePlacement, type NativePlacementResult } from "../shared/native-view"

/** 协调器需要的窗口能力:缩放倍数,以及(可选)关窗通知用于回收状态。BrowserWindow 天然满足。 */
export type NativeViewWindow = {
  webContents: { getZoomFactor(): number }
  once?(event: "closed", listener: () => void): unknown
}

/** 每类宿主交给协调器的执行面;只由协调器调用。 */
export type NativeViewCarrier = {
  /** 该宿主在这个窗口里现存的视图 id。 */
  ids(win: NativeViewWindow): readonly string[]
  setBounds(viewId: string, bounds: NativeCssBounds): void
  setVisible(viewId: string, visible: boolean): void
}

type GuestSize = { width?: number; height?: number }
type WindowState = { placement: NativePlacement | null; generation: number; guest: Map<string, GuestSize> }

const HIDDEN: NativeCssBounds = { x: 0, y: 0, width: 0, height: 0 }

export function createNativeViewCoordinator() {
  const carriers = new Map<NativeHost, NativeViewCarrier>()
  const windows = new Map<NativeViewWindow, WindowState>()

  function stateOf(win: NativeViewWindow): WindowState {
    let state = windows.get(win)
    if (!state) {
      state = { placement: null, generation: 0, guest: new Map() }
      windows.set(win, state)
      win.once?.("closed", () => windows.delete(win))
    }
    return state
  }

  const shows = (placement: NativePlacement | null, host: NativeHost, viewId: string) =>
    !!placement &&
    placement.host === host &&
    placement.targetId === viewId &&
    placement.mode === "chat" &&
    !placement.modalOccluded

  function nativeBounds(win: NativeViewWindow, css: NativeCssBounds, guest: GuestSize | undefined): NativeCssBounds {
    const zoom = win.webContents.getZoomFactor()
    // 应用只能在占位矩形内收缩,不能撑大(MCP size-changed 已按最大尺寸夹过,这里再钉一道)。
    const width = guest?.width === undefined ? css.width : Math.min(guest.width, css.width)
    const height = guest?.height === undefined ? css.height : Math.min(guest.height, css.height)
    return {
      x: Math.max(0, Math.round(css.x * zoom)),
      y: Math.max(0, Math.round(css.y * zoom)),
      width: Math.max(0, Math.round(width * zoom)),
      height: Math.max(0, Math.round(height * zoom)),
    }
  }

  function apply(win: NativeViewWindow) {
    const state = stateOf(win)
    const placement = state.placement
    for (const [host, carrier] of carriers) {
      for (const viewId of carrier.ids(win)) {
        if (placement && shows(placement, host, viewId)) {
          carrier.setBounds(viewId, nativeBounds(win, placement.cssBounds, host === "mcpView" ? state.guest.get(viewId) : undefined))
          carrier.setVisible(viewId, true)
        } else {
          carrier.setVisible(viewId, false)
          carrier.setBounds(viewId, HIDDEN)
        }
      }
    }
  }

  return {
    register(host: NativeHost, carrier: NativeViewCarrier) {
      carriers.set(host, carrier)
    },
    /** 唯一放置入口(renderer → main)。同步执行,后到者覆盖先到者。 */
    place(win: NativeViewWindow, raw: unknown): NativePlacementResult {
      const state = stateOf(win)
      state.generation += 1
      const placement = parseNativePlacement(raw)
      state.placement = placement ?? null
      apply(win)
      if (!placement) return { ok: false, code: "invalid-placement" }
      if (placement.host !== null && placement.targetId !== null) {
        const carrier = carriers.get(placement.host)
        if (!carrier || !carrier.ids(win).includes(placement.targetId)) return { ok: false, code: "host-unavailable" }
      }
      return { ok: true }
    },
    /** 缩放或布局变化后按当前放置重算(菜单缩放、快捷键缩放、renderer 设缩放都走这里)。 */
    reapply(win: NativeViewWindow) {
      apply(win)
    },
    /** 宿主刚建好一个视图:先隐藏,当前放置点名它才显示。 */
    viewOpened(win: NativeViewWindow) {
      apply(win)
    },
    viewClosed(win: NativeViewWindow, viewId: string) {
      windows.get(win)?.guest.delete(viewId)
    },
    /** MCP 应用自报尺寸:记下,只有它是当前可见目标时才生效。 */
    guestResize(win: NativeViewWindow, viewId: string, size: GuestSize) {
      const state = stateOf(win)
      state.guest.set(viewId, size)
      if (shows(state.placement, "mcpView", viewId)) apply(win)
    },
    /** 该视图是当前目标时的占位矩形(CSS 像素),供 MCP 宿主上下文与最大尺寸使用。 */
    targetBounds(win: NativeViewWindow, host: NativeHost, viewId: string): NativeCssBounds | undefined {
      const placement = windows.get(win)?.placement
      return placement && placement.host === host && placement.targetId === viewId ? placement.cssBounds : undefined
    },
    generationOf(win: NativeViewWindow) {
      return windows.get(win)?.generation ?? 0
    },
  }
}

export type NativeViewCoordinator = ReturnType<typeof createNativeViewCoordinator>

/** 进程内唯一实例:宿主在模块装载时登记执行面,缩放与 IPC 共用它。 */
export const nativeViewCoordinator = createNativeViewCoordinator()

export function registerNativeViewIpc(deps: {
  ipcMain: { handle(channel: string, handler: (event: { sender: unknown }, raw: unknown) => NativePlacementResult): void }
  windowOf: (sender: unknown) => NativeViewWindow | null
  coordinator?: NativeViewCoordinator
}) {
  const coordinator = deps.coordinator ?? nativeViewCoordinator
  deps.ipcMain.handle("native-view-place", (event, raw) => {
    const win = deps.windowOf(event.sender)
    if (!win) return { ok: false, code: "host-unavailable" }
    return coordinator.place(win, raw)
  })
}
