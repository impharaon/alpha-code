// 首帧配色(public/oc-theme-preload.js):JS 包加载之前就按用户在设置里选的配色定 data-color-scheme 与底色,
// 冷启动的启动这一屏不先闪浅色。真跑那段脚本,只换掉 localStorage / matchMedia / document。
import { expect, test } from "bun:test"
import { THEME_STORAGE_KEYS } from "./theme"

const SCRIPT = await Bun.file(new URL("../public/oc-theme-preload.js", import.meta.url)).text()

function preload(stored: Record<string, string>, systemDark = false) {
  const root = { dataset: {} as Record<string, string>, style: {} as Record<string, string> }
  const storage = {
    getItem: (key: string) => stored[key] ?? null,
    setItem: (key: string, value: string) => void (stored[key] = value),
    removeItem: (key: string) => void delete stored[key],
  }
  const document = { documentElement: root, querySelectorAll: () => [], createElement: () => ({}), head: { appendChild: () => {} } }
  new Function("localStorage", "matchMedia", "document", SCRIPT)(storage, () => ({ matches: systemDark }), document)
  return { scheme: root.dataset.colorScheme, background: root.style.backgroundColor }
}

test("设置里选了深色:系统是浅色也按深色起", () => {
  expect(preload({ [THEME_STORAGE_KEYS.colorScheme]: "dark" }, false)).toEqual({ scheme: "dark", background: "#080808" })
})

test("设置里选了浅色:压过旧键与系统深色", () => {
  expect(preload({ [THEME_STORAGE_KEYS.colorScheme]: "light", "opencode-color-scheme": "dark" }, true)).toEqual({ scheme: "light", background: "#fafafa" })
})

test("没选过 / 选的是跟随系统 / 值坏了:跟随系统;只有旧键时读旧键", () => {
  expect(preload({}, true).scheme).toBe("dark")
  expect(preload({ [THEME_STORAGE_KEYS.colorScheme]: "system" }, false).scheme).toBe("light")
  expect(preload({ [THEME_STORAGE_KEYS.colorScheme]: "sepia" }, true).scheme).toBe("dark")
  expect(preload({ "opencode-color-scheme": "dark" }, false).scheme).toBe("dark")
})
