import { describe, expect, test } from "bun:test"
import { SHELL_KEYBINDS } from "../../sidebar/shell-keybinds"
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
