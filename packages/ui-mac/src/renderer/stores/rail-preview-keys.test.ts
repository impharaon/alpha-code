// alpha-code#2000 11h / 执行反馈 AC-14:右栏预览拿着键盘焦点时按下的 ⌘K 等快捷键,经 main 转来后命中命令表,
// 并把原生焦点交给窗口(搜索框)、命令收场后还给预览。
import { afterEach, describe, expect, test } from "bun:test"
import type { RailPreviewFocusTarget, RailPreviewKeyEvent } from "../../shared/file-viewer"
import { enterModal } from "../design-system/modal-presence"
import { effectiveKeybind, SHORTCUTS } from "../features/settings/keybinds"
import { createCommandState, PALETTE_COMMAND_ID } from "./commands"
import { forwardRailPreviewKeys } from "./rail-preview-keys"

const key = (key: string, code: string, extra: Partial<RailPreviewKeyEvent> = {}): RailPreviewKeyEvent => ({
  previewId: "rp_1",
  key,
  code,
  ctrlKey: false,
  metaKey: true,
  shiftKey: false,
  altKey: false,
  ...extra,
})

/** 与外壳登记同一张默认键位表:每个应用级快捷键一条命令,记下被谁触发。 */
function shell(blocked = () => false) {
  const state = createCommandState(true, blocked)
  const fired: Array<[string, string | undefined]> = []
  state.register("shell", () =>
    SHORTCUTS.map((shortcut) => ({
      id: shortcut.id,
      title: shortcut.label,
      keybind: effectiveKeybind(shortcut.id, undefined),
      onSelect: (source) => void fired.push([shortcut.id, source]),
    })),
  )
  return { state, fired }
}

describe("forwarded key reaches the same keybind matcher", () => {
  test("⌘K opens the command palette exactly like the window keydown does", () => {
    const { state, fired } = shell()
    expect(state.handleForwardedKey(key("k", "KeyK"))).toBe(true)
    expect(fired).toEqual([[PALETTE_COMMAND_ID, "palette"]])
  })

  test("every default app shortcut (⌘1/2/3, ⌘B, ⌘⇧B, ⌘, ⌘O ⌘⇧S ⌘.) is matched, not swallowed", () => {
    const { state, fired } = shell()
    const presses: Array<[string, RailPreviewKeyEvent]> = [
      ["mode.chat", key("1", "Digit1")],
      ["mode.extensions", key("2", "Digit2")],
      ["mode.automations", key("3", "Digit3")],
      ["sidebar.toggle", key("b", "KeyB")],
      ["rail.toggle", key("B", "KeyB", { shiftKey: true })],
      ["settings.open", key(",", "Comma")],
      ["project.open", key("o", "KeyO")],
      ["session.new", key("S", "KeyS", { shiftKey: true })],
      ["session.stop", key(".", "Period")],
    ]
    for (const [, press] of presses) expect(state.handleForwardedKey(press)).toBe(true)
    expect(fired.map(([id]) => id)).toEqual(presses.map(([id]) => id))
  })

  test("page editing keys and unbound combos are not claimed; a strong modal blocks it like the window listener", () => {
    const { state, fired } = shell()
    expect(state.handleForwardedKey(key("v", "KeyV"))).toBe(false)
    expect(state.handleForwardedKey(key("k", "KeyK", { metaKey: false }))).toBe(false)
    expect(state.handleForwardedKey(key("k", "KeyK", { shiftKey: true }))).toBe(false)
    expect(fired).toEqual([])
    const blocked = shell(() => true)
    expect(blocked.state.handleForwardedKey(key("k", "KeyK"))).toBe(false)
    expect(blocked.fired).toEqual([])
  })
})

describe("focus handoff around a forwarded shortcut", () => {
  let release: (() => void) | undefined
  afterEach(() => release?.())
  const wait = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms))
  /** 等到成立为止,最多一秒。机器忙时固定的几十毫秒会比还焦点的两拍先到(2026-12-29 的 PR 门这样红过)。 */
  const until = async (done: () => boolean) => {
    for (let turn = 0; turn < 100 && !done(); turn++) await wait(10)
  }

  function setup() {
    const { state } = shell()
    const calls: Array<[string, RailPreviewFocusTarget]> = []
    let emit: (event: RailPreviewKeyEvent) => void = () => {}
    const body = {}
    const doc = { activeElement: body as unknown, body } as unknown as Pick<Document, "activeElement" | "body">
    const off = forwardRailPreviewKeys(
      state,
      {
        onKey: (cb) => {
          emit = cb
          return () => {}
        },
        focus: async (id, target) => void calls.push([id, target]),
      },
      doc,
    )
    return { calls, press: (event: RailPreviewKeyEvent) => emit(event), doc, body, off }
  }

  test("a matched shortcut hands native focus to the window (search input can take the paste); an unmatched one does not touch focus", async () => {
    const { calls, press } = setup()
    press(key("v", "KeyV"))
    await wait(10)
    expect(calls).toEqual([])
    press(key("k", "KeyK"))
    expect(calls).toEqual([["rp_1", "host"]])
  })

  test("Esc path: while the palette (a strong modal) is up nothing is returned; once it closes and focus is back at the opener, the preview gets focus", async () => {
    const { calls, press } = setup()
    const exit = enterModal()
    release = exit
    press(key("k", "KeyK"))
    await wait(30)
    expect(calls).toEqual([["rp_1", "host"]])
    exit()
    await until(() => calls.length > 1)
    expect(calls).toEqual([["rp_1", "host"], ["rp_1", "preview"]])
  })

  test("Enter path: a result that takes focus elsewhere keeps it — the preview is not refocused", async () => {
    const { calls, press, doc } = setup()
    const exit = enterModal()
    release = exit
    press(key("k", "KeyK"))
    await wait(30)
    doc.activeElement = {} as Element // 选中的结果接管了焦点(如打开会话后落到输入框)
    exit()
    await wait(30)
    expect(calls).toEqual([["rp_1", "host"]])
  })

  test("a command that opens no modal (⌘B) leaves the user's focus in the preview", async () => {
    const { calls, press } = setup()
    press(key("b", "KeyB"))
    await wait(30)
    expect(calls).toEqual([["rp_1", "host"], ["rp_1", "preview"]])
  })
})
