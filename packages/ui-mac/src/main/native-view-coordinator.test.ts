// design §4.3 / ADR-058 决定 3:原生视图协调器。判据落在宿主执行面上(谁被设成可见、画在哪),
// 不看协调器内部状态。
import { describe, expect, test } from "bun:test"
import { readFileSync } from "node:fs"
import { join } from "node:path"
import { createNativeViewCoordinator, registerNativeViewIpc, type NativeViewCarrier, type NativeViewWindow } from "./native-view-coordinator"
import type { NativePlacement } from "../shared/native-view"

type Box = { x: number; y: number; width: number; height: number }

function fakeWindow(zoom = 1) {
  const closed: Array<() => void> = []
  const win = {
    zoom,
    webContents: { getZoomFactor: () => win.zoom },
    once: (_event: "closed", listener: () => void) => void closed.push(listener),
    close: () => closed.forEach((listener) => listener()),
  }
  return win
}

function fakeCarrier() {
  const views = new Map<string, { win: NativeViewWindow; visible: boolean | null; bounds: Box | null }>()
  const carrier: NativeViewCarrier = {
    ids: (win) => [...views].filter(([, view]) => view.win === win).map(([id]) => id),
    setBounds: (id, bounds) => {
      const view = views.get(id)
      if (view) view.bounds = bounds
    },
    setVisible: (id, visible) => {
      const view = views.get(id)
      if (view) view.visible = visible
    },
  }
  return {
    carrier,
    add: (win: NativeViewWindow, id: string) => views.set(id, { win, visible: null, bounds: null }),
    remove: (id: string) => views.delete(id),
    view: (id: string) => views.get(id)!,
  }
}

const RECT = { x: 100.4, y: 50, width: 300, height: 200 }
const placement = (change: Partial<NativePlacement> = {}): NativePlacement => ({
  mode: "chat",
  host: "railPreview",
  targetId: "rp_1",
  modalOccluded: false,
  cssBounds: RECT,
  ...change,
})

function setup(zoom = 1) {
  const coordinator = createNativeViewCoordinator()
  const rail = fakeCarrier()
  const mcp = fakeCarrier()
  coordinator.register("railPreview", rail.carrier)
  coordinator.register("mcpView", mcp.carrier)
  const win = fakeWindow(zoom)
  const open = (host: "rail" | "mcp", id: string) => {
    ;(host === "rail" ? rail : mcp).add(win, id)
    coordinator.viewOpened(win)
  }
  return { coordinator, rail, mcp, win, open }
}

const HIDDEN = { visible: false, bounds: { x: 0, y: 0, width: 0, height: 0 } }

describe("native view coordinator (design §4.3)", () => {
  test("a freshly opened view starts hidden until a placement names it", () => {
    const { rail, open } = setup()
    open("rail", "rp_1")
    expect(rail.view("rp_1")).toMatchObject(HIDDEN)
  })

  test("the named target in chat mode is shown at CSS bounds × the window zoom, rounded", () => {
    const { coordinator, rail, win, open } = setup(1.5)
    open("rail", "rp_1")
    expect(coordinator.place(win, placement())).toEqual({ ok: true })
    expect(rail.view("rp_1")).toMatchObject({ visible: true, bounds: { x: 151, y: 75, width: 450, height: 300 } })
  })

  test("switching to extensions / automations / settings hides the view; back to chat shows it again", () => {
    const { coordinator, rail, win, open } = setup()
    open("rail", "rp_1")
    for (const mode of ["extensions", "automations", "settings"] as const) {
      coordinator.place(win, placement({ mode }))
      expect({ mode, ...rail.view("rp_1") }).toMatchObject({ mode, ...HIDDEN })
      coordinator.place(win, placement())
      expect({ mode, visible: rail.view("rp_1").visible }).toEqual({ mode, visible: true })
    }
  })

  test("a strong modal, a null host or a null target hides every in-window view", () => {
    const { coordinator, rail, win, open } = setup()
    open("rail", "rp_1")
    for (const change of [{ modalOccluded: true }, { host: null }, { targetId: null }] as const) {
      coordinator.place(win, placement())
      coordinator.place(win, placement(change))
      expect({ change, ...rail.view("rp_1") }).toMatchObject({ change, ...HIDDEN })
    }
  })

  test("only the named host shows: the same id on the other host stays hidden", () => {
    const { coordinator, rail, mcp, win, open } = setup()
    open("rail", "shared")
    open("mcp", "shared")
    coordinator.place(win, placement({ host: "mcpView", targetId: "shared" }))
    expect(mcp.view("shared").visible).toBe(true)
    expect(rail.view("shared")).toMatchObject(HIDDEN)
  })

  test("invalid input is refused and shows nothing", () => {
    const { coordinator, rail, win, open } = setup()
    open("rail", "rp_1")
    coordinator.place(win, placement())
    const bad = [
      { ...placement(), cssBounds: { x: 0, y: 0, width: -1, height: 1 } },
      { ...placement(), cssBounds: { x: Number.NaN, y: 0, width: 1, height: 1 } },
      { ...placement(), mode: "home" },
      { ...placement(), host: "htmlPreview" },
      { ...placement(), modalOccluded: undefined },
      null,
    ]
    for (const raw of bad) {
      coordinator.place(win, placement())
      expect(coordinator.place(win, raw)).toEqual({ ok: false, code: "invalid-placement" })
      expect(rail.view("rp_1")).toMatchObject(HIDDEN)
    }
  })

  test("a missing or closed target answers host-unavailable and creates nothing", () => {
    const { coordinator, rail, win, open } = setup()
    open("rail", "rp_1")
    expect(coordinator.place(win, placement({ targetId: "rp_gone" }))).toEqual({ ok: false, code: "host-unavailable" })
    expect(rail.view("rp_1")).toMatchObject(HIDDEN)
    rail.remove("rp_1")
    expect(coordinator.place(win, placement())).toEqual({ ok: false, code: "host-unavailable" })
  })

  test("a late open of an older view never surfaces over the current target", () => {
    const { coordinator, rail, win, open } = setup()
    open("rail", "rp_new")
    coordinator.place(win, placement({ targetId: "rp_new" }))
    const before = coordinator.generationOf(win)
    open("rail", "rp_old")
    expect(rail.view("rp_old")).toMatchObject(HIDDEN)
    expect(rail.view("rp_new").visible).toBe(true)
    coordinator.place(win, placement({ targetId: "rp_new" }))
    expect(coordinator.generationOf(win)).toBe(before + 1)
  })

  test("reapply after a zoom change rescales the visible view", () => {
    const { coordinator, rail, win, open } = setup(1)
    open("rail", "rp_1")
    coordinator.place(win, placement())
    expect(rail.view("rp_1").bounds).toEqual({ x: 100, y: 50, width: 300, height: 200 })
    win.zoom = 2
    coordinator.reapply(win)
    expect(rail.view("rp_1").bounds).toEqual({ x: 201, y: 100, width: 600, height: 400 })
  })

  test("an MCP guest resize applies only while that view is the visible target, and only shrinks", () => {
    const { coordinator, mcp, win, open } = setup()
    open("mcp", "v1")
    open("mcp", "v2")
    coordinator.place(win, placement({ host: "mcpView", targetId: "v1" }))
    coordinator.guestResize(win, "v2", { width: 10, height: 10 })
    expect(mcp.view("v2")).toMatchObject(HIDDEN)
    coordinator.guestResize(win, "v1", { width: 120, height: 900 })
    expect(mcp.view("v1").bounds).toEqual({ x: 100, y: 50, width: 120, height: 200 })
    coordinator.place(win, placement({ host: "mcpView", targetId: "v1", modalOccluded: true }))
    coordinator.guestResize(win, "v1", { width: 50 })
    expect(mcp.view("v1")).toMatchObject(HIDDEN)
    expect(coordinator.targetBounds(win, "mcpView", "v1")).toEqual(RECT)
    expect(coordinator.targetBounds(win, "mcpView", "v2")).toBeUndefined()
  })

  test("windows are independent and a closed window's state is dropped", () => {
    const { coordinator, rail, win, open } = setup()
    const other = fakeWindow()
    open("rail", "rp_1")
    rail.add(other, "rp_2")
    coordinator.viewOpened(other)
    coordinator.place(win, placement())
    expect(rail.view("rp_2")).toMatchObject(HIDDEN)
    win.close()
    expect(coordinator.generationOf(win)).toBe(0)
  })

  test("the IPC handler resolves the sender's window; an unknown sender is host-unavailable", () => {
    const coordinator = createNativeViewCoordinator()
    let handler: ((event: { sender: unknown }, raw: unknown) => unknown) | undefined
    const win = fakeWindow()
    registerNativeViewIpc({
      coordinator,
      ipcMain: {
        handle: (channel, h) => {
          expect(channel).toBe("native-view-place")
          handler = h
        },
      },
      windowOf: (sender) => (sender === "mine" ? win : null),
    })
    expect(handler!({ sender: "stranger" }, placement())).toEqual({ ok: false, code: "host-unavailable" })
    expect(handler!({ sender: "mine" }, placement({ host: null, targetId: null }))).toEqual({ ok: true })
  })

  test("the standalone HTML preview window is not a coordinated host (never hidden by mode switches)", () => {
    const standalone = readFileSync(join(import.meta.dir, "html-preview-host.ts"), "utf8")
    expect(standalone).not.toContain("native-view-coordinator")
  })
})
