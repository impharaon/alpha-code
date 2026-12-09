// 快捷键的两种写法互转与默认表(#1911 3A,AC-04 / AC-13)。
//
// 存进设置(`CodePuppySettings.keybinds`)、交给命令服务(`stores/commands.tsx` 的 `parseKeybind`)的写法是
// `mod+shift+s`、`mod+comma`;设计系统录制与显示(`ShortcutRecorder` / `KbdCombo`)的写法是 `Mod+Shift+S`、`Mod+,`。
// 两边各有既有权威,这里只做无损互转,不另起第三种写法。默认键位从既有唯一来源 `SHELL_KEYBINDS` 取,不再写一份。
import { SHELL_KEYBINDS } from "../../sidebar/shell-keybinds"

const KEY_NAMES: Record<string, string> = { comma: ",", plus: "+", space: " ", period: "." }
const NAME_OF: Record<string, string> = { ",": "comma", "+": "plus", " ": "space", ".": "period" }
const MODIFIERS: Record<string, string> = { mod: "Mod", ctrl: "Ctrl", control: "Ctrl", alt: "Alt", option: "Alt", shift: "Shift" }

/** `mod+shift+s` → `Mod+Shift+S`;多组(逗号分隔)只取第一组;空或 `none` 返回 undefined。 */
export function keybindToCombo(keybind: string | undefined): string | undefined {
  const first = keybind?.split(",")[0]?.trim()
  if (!first || first === "none") return undefined
  const parts = first.toLowerCase().split("+").filter(Boolean)
  const mods = parts.filter((part) => part in MODIFIERS).map((part) => MODIFIERS[part]!)
  const main = parts.filter((part) => !(part in MODIFIERS)).map((part) => {
    const named = KEY_NAMES[part]
    if (named) return named
    return part.length === 1 ? part.toUpperCase() : part.charAt(0).toUpperCase() + part.slice(1)
  })
  if (main.length === 0) return undefined
  return [...mods, ...main].join("+")
}

/** `Mod+Shift+S` → `mod+shift+s`;`Mod+,` → `mod+comma`(命令服务认的文字形式)。 */
export function comboToKeybind(combo: string): string {
  const tokens = combo.split("+")
  // `Mod++` 这种主键本身是加号:split 后末尾是两个空串。
  const main = combo.endsWith("++") ? "+" : (tokens.at(-1) ?? "")
  const mods = (combo.endsWith("++") ? tokens.slice(0, -2) : tokens.slice(0, -1)).map((mod) => mod.toLowerCase())
  const key = NAME_OF[main] ?? main.toLowerCase()
  return [...mods, key].join("+")
}

export type ShortcutGroup = "对话" | "窗口" | "导航"

export type ShortcutDefinition = { id: string; label: string; group: ShortcutGroup; defaultKeybind: string }

/**
 * 设置页「快捷键」与外壳命令注册共用的表。默认值:壳级四条来自 `SHELL_KEYBINDS`;命令面板 `mod+k`;
 * 四个模式 `mod+1..3` 与 `mod+comma`(设置与「打开设置」同一条命令)。停止回答由会话页登记,右栏开合由外壳登记(#2000)。
 */
export const SHORTCUTS: readonly ShortcutDefinition[] = [
  { id: "session.new", label: "新建对话", group: "对话", defaultKeybind: SHELL_KEYBINDS["session.new"] },
  { id: "command.palette", label: "搜索与命令", group: "对话", defaultKeybind: "mod+k" },
  { id: "session.stop", label: "停止回答", group: "对话", defaultKeybind: "mod+period" },
  { id: "project.open", label: "打开项目", group: "窗口", defaultKeybind: SHELL_KEYBINDS["project.open"] },
  { id: "settings.open", label: "打开设置", group: "窗口", defaultKeybind: SHELL_KEYBINDS["settings.open"] },
  { id: "sidebar.toggle", label: "显示或隐藏左栏", group: "窗口", defaultKeybind: SHELL_KEYBINDS["sidebar.toggle"] },
  { id: "rail.toggle", label: "显示或隐藏右栏", group: "窗口", defaultKeybind: "mod+shift+b" },
  { id: "mode.chat", label: "切到对话", group: "导航", defaultKeybind: "mod+1" },
  { id: "mode.extensions", label: "切到定制中心", group: "导航", defaultKeybind: "mod+2" },
  { id: "mode.automations", label: "切到自动化", group: "导航", defaultKeybind: "mod+3" },
]

/** 某命令当前生效的键位:用户改过用用户的,否则默认;不在表里返回 undefined。 */
export function effectiveKeybind(id: string, overrides: Readonly<Record<string, string>> | undefined): string | undefined {
  const custom = overrides?.[id]
  if (custom && custom.trim()) return custom
  return SHORTCUTS.find((shortcut) => shortcut.id === id)?.defaultKeybind
}
