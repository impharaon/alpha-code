// Slice 2c(#1910,ADR-056 决定 2「command / keybinds」):窗口级的命令注册、派发与快捷键。
//
// 取代冻结包 `context/command.tsx` 的运行时面:按注册键登记一组命令(同键后到者覆盖先到者,注销后先到者恢复);
// `trigger(id)` 派发;窗口 keydown(捕获阶段)按快捷键找命令。命令面板也是一条命令(`command.palette`),
// `show()` 就是触发它 —— 谁注册它由外壳决定。键位写法沿用既有配置:`mod+shift+s`,逗号分隔多组;`mod` 在 macOS
// 是 ⌘、其他平台是 Ctrl。输入框内不带修饰键的按键不触发命令;强模态在场时整体不响应(焦点在对话框里)。
import { createContext, createSignal, onCleanup, getOwner, useContext, type Accessor, type ParentProps } from "solid-js"
import { modalPresent } from "../codepuppy-ui/modal-presence"
import { shortcutMainKey } from "../design-system/shortcut"
import { forwardRailPreviewKeys } from "./rail-preview-keys"

export const PALETTE_COMMAND_ID = "command.palette"

export type CommandSource = "palette" | "keybind" | "slash" | "menu"

export type CommandOption = {
  id: string
  title: string
  description?: string
  category?: string
  keybind?: string
  slash?: string
  disabled?: boolean
  hidden?: boolean
  onSelect?: (source?: CommandSource) => void
}

export type Keybind = { key: string; ctrl: boolean; meta: boolean; shift: boolean; alt: boolean }

type KeyEventLike = Pick<KeyboardEvent, "key" | "ctrlKey" | "metaKey" | "shiftKey" | "altKey"> & { code?: string }

function normalizeKey(key: string) {
  if (key === ",") return "comma"
  if (key === ".") return "period"
  if (key === "+") return "plus"
  if (key === " ") return "space"
  return key.toLowerCase()
}

export function parseKeybind(config: string | undefined, mac: boolean): Keybind[] {
  if (!config || config === "none") return []
  return config.split(",").map((combo) => {
    const keybind: Keybind = { key: "", ctrl: false, meta: false, shift: false, alt: false }
    for (const part of combo.trim().toLowerCase().split("+")) {
      if (part === "ctrl" || part === "control") keybind.ctrl = true
      else if (part === "meta" || part === "cmd" || part === "command") keybind.meta = true
      else if (part === "mod") keybind[mac ? "meta" : "ctrl"] = true
      else if (part === "alt" || part === "option") keybind.alt = true
      else if (part === "shift") keybind.shift = true
      else keybind.key = part
    }
    return keybind
  })
}

export function matchKeybind(keybinds: readonly Keybind[], event: KeyEventLike) {
  // 主键按布局无关的键取:macOS 上 ⌥A 的 event.key 是 å,按它比对 alt+a 永远不中(#2000)。
  const key = normalizeKey(shortcutMainKey(event))
  return keybinds.some(
    (kb) => kb.key === key && kb.ctrl === event.ctrlKey && kb.meta === event.metaKey && kb.shift === event.shiftKey && kb.alt === event.altKey,
  )
}

type Registration = { key: string; options: () => CommandOption[] }

/** 同键只取最后注册的那份;结果按注册先后排。 */
export function activeOptions(registrations: readonly Registration[]): CommandOption[] {
  const latest = new Map<string, Registration>()
  for (const entry of registrations) latest.set(entry.key, entry)
  return [...latest.values()].flatMap((entry) => entry.options())
}

/** 这次按键该派发哪条命令;不派发返回 undefined。`editable`:焦点在可编辑元素里。 */
export function commandForKey(options: readonly CommandOption[], event: KeyEventLike, mac: boolean, editable: boolean) {
  if (editable && !(event.ctrlKey || event.metaKey || event.altKey)) return undefined
  return options.find((option) => !option.disabled && matchKeybind(parseKeybind(option.keybind, mac), event))
}

function isEditable(target: EventTarget | null) {
  if (!(target instanceof HTMLElement)) return false
  return target.isContentEditable || target.closest("[contenteditable='true'], input, textarea, select") !== null
}

export type CommandState = {
  /** 登记一组命令;返回注销函数(在组件内调用时随组件释放自动注销)。 */
  register(key: string, options: () => CommandOption[]): () => void
  trigger(id: string, source?: CommandSource): void
  /** 某命令的键位配置(未配置为空串)。 */
  keybind(id: string): string
  options: Accessor<CommandOption[]>
  show(): void
  handleKeyDown(event: KeyboardEvent): void
  /** 焦点在窗口外的原生视图里时转来的按键(右栏预览):同一套匹配与派发,命中返回 true。 */
  handleForwardedKey(event: KeyEventLike): boolean
}

export function createCommandState(mac: boolean, blocked: () => boolean = modalPresent): CommandState {
  const [registrations, setRegistrations] = createSignal<readonly Registration[]>([])
  const options = () => activeOptions(registrations())
  const find = (id: string) => options().find((option) => option.id === id)
  const state: CommandState = {
    register(key, list) {
      const entry = { key, options: list }
      setRegistrations((all) => [...all, entry])
      const dispose = () => setRegistrations((all) => all.filter((item) => item !== entry))
      if (getOwner()) onCleanup(dispose)
      return dispose
    },
    trigger(id, source) {
      const option = find(id)
      if (option && !option.disabled) option.onSelect?.(source)
    },
    keybind: (id) => find(id)?.keybind ?? "",
    options,
    show: () => state.trigger(PALETTE_COMMAND_ID, "palette"),
    handleKeyDown(event) {
      if (blocked()) return
      const option = commandForKey(options(), event, mac, isEditable(event.target))
      if (!option) return
      event.preventDefault()
      event.stopPropagation()
      option.onSelect?.(option.id === PALETTE_COMMAND_ID ? "palette" : "keybind")
    },
    handleForwardedKey(event) {
      if (blocked()) return false
      const option = commandForKey(options(), event, mac, false)
      if (!option) return false
      option.onSelect?.(option.id === PALETTE_COMMAND_ID ? "palette" : "keybind")
      return true
    },
  }
  return state
}

const CommandContext = createContext<CommandState>()

export function CommandProvider(props: ParentProps<{ mac: boolean }>) {
  const state = createCommandState(props.mac)
  const listener = (event: KeyboardEvent) => state.handleKeyDown(event)
  document.addEventListener("keydown", listener, { capture: true })
  onCleanup(() => document.removeEventListener("keydown", listener, { capture: true }))
  // 右栏预览是窗口外的原生视图:它拿着焦点时按键到不了上面的监听,main 转来,走同一个匹配器。
  const rail = typeof window === "undefined" ? undefined : window.api?.railPreview
  if (typeof rail?.onKey === "function") onCleanup(forwardRailPreviewKeys(state, rail))
  return <CommandContext.Provider value={state}>{props.children}</CommandContext.Provider>
}

export function useCommand(): CommandState {
  const command = useContext(CommandContext)
  if (!command) throw new Error("useCommand must be used within CommandProvider")
  return command
}
