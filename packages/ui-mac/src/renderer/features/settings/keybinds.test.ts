import { describe, expect, test } from "bun:test"
import { SHELL_KEYBINDS } from "../../sidebar/shell-keybinds"
import { commandForKey } from "../../stores/commands"
import { comboToKeybind, effectiveKeybind, keybindToCombo, SHORTCUTS } from "./keybinds"

describe("keybind formats", () => {
  test("settings form ↔ recorder form round-trips, including named keys", () => {
    for (const [text, combo] of [
      ["mod+shift+s", "Mod+Shift+S"],
      ["mod+comma", "Mod+,"],
      ["mod+k", "Mod+K"],
      ["alt+shift+enter", "Alt+Shift+Enter"],
      ["mod+plus", "Mod++"],
    ] as const) {
      expect(keybindToCombo(text)).toBe(combo)
      expect(comboToKeybind(combo)).toBe(text)
    }
  })

  test("only the first of several bindings is shown; empty and none show nothing", () => {
    expect(keybindToCombo("mod+n,ctrl+n")).toBe("Mod+N")
    expect(keybindToCombo("none")).toBeUndefined()
    expect(keybindToCombo("")).toBeUndefined()
    expect(keybindToCombo("mod+shift")).toBeUndefined()
  })

  test("defaults come from the shell keybind table, and a user override wins", () => {
    expect(effectiveKeybind("settings.open", undefined)).toBe(SHELL_KEYBINDS["settings.open"])
    expect(effectiveKeybind("settings.open", { "settings.open": "mod+shift+p" })).toBe("mod+shift+p")
    expect(effectiveKeybind("settings.open", { "settings.open": " " })).toBe(SHELL_KEYBINDS["settings.open"])
    expect(effectiveKeybind("unknown", undefined)).toBeUndefined()
    expect(new Set(SHORTCUTS.map((shortcut) => shortcut.defaultKeybind)).size).toBe(SHORTCUTS.length)
  })
})

// #2000 样张 #shell-settings:「停止回答」与「显示或隐藏右栏」有自己的行;默认键按下去真能触发(以前 ⌘. 的
// 按键名是 "." 而登记写 "period",对不上)。
test("停止回答与右栏开合有快捷键行,默认键按下去命中各自的命令", () => {
  const rows = SHORTCUTS.filter((shortcut) => shortcut.id === "session.stop" || shortcut.id === "rail.toggle")
  expect(rows.map((row) => [row.label, row.group, keybindToCombo(row.defaultKeybind)])).toEqual([
    ["停止回答", "对话", "Mod+."],
    ["显示或隐藏右栏", "窗口", "Mod+Shift+B"],
  ])
  expect(comboToKeybind("Mod+.")).toBe("mod+period")
  const options = rows.map((row) => ({ id: row.id, title: row.label, keybind: row.defaultKeybind }))
  const press = (key: string, shiftKey = false) => commandForKey(options, { key, metaKey: true, ctrlKey: false, altKey: false, shiftKey }, true, true)?.id
  expect(press(".")).toBe("session.stop")
  expect(press("B", true)).toBe("rail.toggle")
})
