// 快捷键组合的纯逻辑:写法统一为 `Mod+Shift+K`(Mod = macOS ⌘ / 其它平台 Ctrl),显示时按平台换成键帽符号。

export type KeyEventLike = { key: string; metaKey: boolean; ctrlKey: boolean; altKey: boolean; shiftKey: boolean }

const MODIFIER_KEYS = new Set(["Meta", "Control", "Alt", "Shift", "OS"])
const ORDER = ["Mod", "Ctrl", "Alt", "Shift"] as const

const MAC_SYMBOL: Record<string, string> = { Mod: "⌘", Ctrl: "⌃", Alt: "⌥", Shift: "⇧" }
const OTHER_SYMBOL: Record<string, string> = { Mod: "Ctrl", Ctrl: "Ctrl", Alt: "Alt", Shift: "Shift" }
const KEY_SYMBOL: Record<string, string> = {
  Enter: "↵",
  Escape: "Esc",
  Backspace: "⌫",
  Delete: "⌦",
  Tab: "⇥",
  ArrowUp: "↑",
  ArrowDown: "↓",
  ArrowLeft: "←",
  ArrowRight: "→",
  " ": "Space",
}

export function isMacPlatform(platform: string): boolean {
  return /mac/i.test(platform)
}

/** 输入法组合、死键等不是一个能按出来的键:不能当快捷键的主键(#2000 UX-16:录到它们要说一声,而不是存一个按不出来的组合)。 */
const UNUSABLE_KEYS = new Set(["Dead", "Process", "Unidentified", "Compose", "CapsLock", "Fn", "FnLock", "NumLock", "ScrollLock"])
export function isUsableShortcutKey(key: string): boolean {
  return !UNUSABLE_KEYS.has(key)
}

/** 正在按住的修饰键(录制时先显示出来,让人知道在听)。 */
export function heldModifiers(event: KeyEventLike, mac: boolean): string {
  const parts: string[] = []
  if (mac ? event.metaKey : event.ctrlKey) parts.push("Mod")
  if (mac && event.ctrlKey) parts.push("Ctrl")
  if (event.altKey) parts.push("Alt")
  if (event.shiftKey) parts.push("Shift")
  return parts.join("+")
}

/** 按键事件 → 组合写法;只按了修饰键返回 null(还在等主键)。 */
export function comboFromEvent(event: KeyEventLike, mac: boolean): string | null {
  if (MODIFIER_KEYS.has(event.key)) return null
  const parts: string[] = []
  if (mac ? event.metaKey : event.ctrlKey) parts.push("Mod")
  if (mac && event.ctrlKey) parts.push("Ctrl")
  if (event.altKey) parts.push("Alt")
  if (event.shiftKey) parts.push("Shift")
  const key = event.key.length === 1 ? event.key.toUpperCase() : event.key
  return [...parts, key].join("+")
}

/** 组合写法 → 键帽序列(修饰键按固定顺序)。 */
export function shortcutKeys(combo: string, mac: boolean): string[] {
  const tokens = combo.split("+").filter(Boolean)
  const mods = ORDER.filter((m) => tokens.includes(m))
  const main = tokens.filter((t) => !(ORDER as readonly string[]).includes(t))
  const symbols = mac ? MAC_SYMBOL : OTHER_SYMBOL
  return [...mods.map((m) => symbols[m]!), ...main.map((k) => KEY_SYMBOL[k] ?? k)]
}

/** 与已有绑定冲突时返回冲突项的名称(由调用方传入的绑定表决定,设计系统不持有快捷键权威)。 */
export function findConflict(combo: string, bindings: ReadonlyArray<{ combo: string; label: string }>): string | undefined {
  return bindings.find((binding) => binding.combo === combo)?.label
}
