// Slice 2c(#1910,ADR-056 决定 2「useTheme」、ADR-057 决定 1):窗口级主题状态。
//
// 界面令牌只来自 `design-system/tokens.css`(按 `<html data-color-scheme>` 切明暗);这里不再像冻结包那样把主题
// 展开成数百个旧变量写进 `<style>`,只做三件事:记住用户选的主题 id 与配色方案(`localStorage`,窗口同步可读,
// 首帧不闪)、在 `system` 时跟随系统明暗、把结果写到 `<html data-theme / data-color-scheme>`。
// 窗口底色仍由 main 按 `shared/theme-contract.ts` 解出。
import { createContext, createSignal, onCleanup, useContext, type Accessor, type ParentProps } from "solid-js"
import { resolveColorMode, type ColorMode, type ColorScheme, type DesktopTheme } from "../../shared/theme-contract"

export const THEME_STORAGE_KEYS = { themeId: "codepuppy.theme.id", colorScheme: "codepuppy.theme.color-scheme" } as const

type KeyValue = Pick<Storage, "getItem" | "setItem">

export type ThemeState = {
  themeId: Accessor<string>
  colorScheme: Accessor<ColorScheme>
  mode: Accessor<ColorMode>
  themes: Accessor<readonly DesktopTheme[]>
  setThemeId(id: string): void
  setColorScheme(scheme: ColorScheme): void
  registerTheme(theme: DesktopTheme): void
}

/** 读存下的配色方案;未知值回落 `system`。 */
export function readColorScheme(storage: KeyValue | undefined): ColorScheme {
  const value = storage?.getItem(THEME_STORAGE_KEYS.colorScheme)
  return value === "light" || value === "dark" || value === "system" ? value : "system"
}

/** 把主题落到根元素(令牌按 `data-color-scheme` 生效)。 */
export function applyThemeToRoot(root: HTMLElement, themeId: string, mode: ColorMode) {
  root.dataset.theme = themeId
  root.dataset.colorScheme = mode
  root.style.colorScheme = mode
}

const ThemeContext = createContext<ThemeState>()

export function ThemeProvider(props: ParentProps<{ defaultThemeId: string; themes?: readonly DesktopTheme[]; storage?: KeyValue }>) {
  const storage = props.storage ?? (typeof localStorage === "object" ? localStorage : undefined)
  const media = typeof matchMedia === "function" ? matchMedia("(prefers-color-scheme: dark)") : undefined
  const [systemDark, setSystemDark] = createSignal(media?.matches ?? false)
  const [themeId, setThemeIdSignal] = createSignal(storage?.getItem(THEME_STORAGE_KEYS.themeId) || props.defaultThemeId)
  const [colorScheme, setColorSchemeSignal] = createSignal(readColorScheme(storage))
  const [themes, setThemes] = createSignal<readonly DesktopTheme[]>(props.themes ?? [])
  const mode = () => resolveColorMode(colorScheme(), systemDark())
  const apply = () => applyThemeToRoot(document.documentElement, themeId(), mode())

  const onMedia = (event: MediaQueryListEvent) => {
    setSystemDark(event.matches)
    apply()
  }
  media?.addEventListener("change", onMedia)
  onCleanup(() => media?.removeEventListener("change", onMedia))
  apply()

  const state: ThemeState = {
    themeId,
    colorScheme,
    mode,
    themes,
    setThemeId(id) {
      setThemeIdSignal(id)
      storage?.setItem(THEME_STORAGE_KEYS.themeId, id)
      apply()
    },
    setColorScheme(scheme) {
      setColorSchemeSignal(scheme)
      storage?.setItem(THEME_STORAGE_KEYS.colorScheme, scheme)
      apply()
    },
    registerTheme(theme) {
      setThemes((list) => [...list.filter((item) => item.id !== theme.id), theme])
    },
  }
  return <ThemeContext.Provider value={state}>{props.children}</ThemeContext.Provider>
}

export function useTheme(): ThemeState {
  const theme = useContext(ThemeContext)
  if (!theme) throw new Error("useTheme must be used within ThemeProvider")
  return theme
}
