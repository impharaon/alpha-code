// Slice 2c(#1910,ADR-056 决定 2「useTheme」):桌面主题的自有契约。
//
// 类型逐字承接冻结包 `@opencode-ai/ui/theme/types` 中主题文件的形状(`DesktopTheme` 的 palette / seeds 两种写法),
// `ColorScheme` 承接 `@opencode-ai/ui/theme/context`。旧包的 `resolveThemeVariant` 会展开数百个旧界面变量,而
// ADR-057 之后界面令牌唯一来源是 `design-system/tokens.css`;跨进程仍要用的只剩窗口底色(main 在页面绘制前给
// `BrowserWindow` 设背景,`windows.ts`)。这里只解出 `background-base`,色彩算法逐字承接旧包 `theme/color.ts` 与
// `theme/resolve.ts`,同一输入得到同一十六进制值;返回类型只含这一个键,别处想取别的旧变量会在类型上报错。零 import。

export type HexColor = `#${string}`
export type CssVarRef = `var(--${string})`
export type ColorValue = HexColor | CssVarRef
export type V2ColorValue = HexColor | CssVarRef | string

export interface OklchColor {
  l: number
  c: number
  h: number
}

export interface ThemeSeedColors {
  neutral: HexColor
  primary: HexColor
  success: HexColor
  warning: HexColor
  error: HexColor
  info: HexColor
  interactive: HexColor
  diffAdd: HexColor
  diffDelete: HexColor
}

export interface ThemePaletteColors {
  neutral: HexColor
  ink: HexColor
  primary: HexColor
  success: HexColor
  warning: HexColor
  error: HexColor
  info: HexColor
  accent?: HexColor
  interactive?: HexColor
  diffAdd?: HexColor
  diffDelete?: HexColor
}

type ThemeVariantBase = {
  overrides?: Record<string, ColorValue>
  v2Overrides?: Record<string, V2ColorValue>
}

export type ThemeVariant =
  | ({ seeds: ThemeSeedColors; palette?: never } & ThemeVariantBase)
  | ({ palette: ThemePaletteColors; seeds?: never } & ThemeVariantBase)

export interface DesktopTheme {
  $schema?: string
  name: string
  id: string
  light: ThemeVariant
  dark: ThemeVariant
}

/** 用户选的配色方案;`system` 跟随系统明暗。 */
export type ColorScheme = "light" | "dark" | "system"
/** 实际生效的明暗。 */
export type ColorMode = "light" | "dark"

export function resolveColorMode(scheme: ColorScheme, systemDark: boolean): ColorMode {
  if (scheme === "system") return systemDark ? "dark" : "light"
  return scheme
}

/** 主题某一明暗下的窗口底色(旧包 `resolveThemeVariant(variant, isDark)["background-base"]` 的同值)。 */
export function resolveThemeVariant(variant: ThemeVariant, isDark: boolean): { "background-base": ColorValue } {
  const input = variant as { palette?: unknown; seeds?: unknown }
  if (input.palette && input.seeds) throw new Error("Theme variant cannot define both `palette` and `seeds`")
  const colors = variant.palette
    ? { neutral: variant.palette.neutral, ink: variant.palette.ink as HexColor | undefined }
    : variant.seeds
      ? { neutral: variant.seeds.neutral, ink: undefined }
      : undefined
  if (!colors) throw new Error("Theme variant requires `palette` or `seeds`")
  const override = variant.overrides?.["background-base"]
  return { "background-base": override ?? generateNeutralScale(colors.neutral, isDark, colors.ink)[0]! }
}

function clamp(v: number, min: number, max: number) {
  return Math.max(min, Math.min(max, v))
}

function hue(v: number) {
  return ((v % 360) + 360) % 360
}

function hexToRgb(hex: HexColor): { r: number; g: number; b: number } {
  const h = hex.replace("#", "")
  const full =
    h.length === 3 || h.length === 4
      ? h
          .split("")
          .map((c) => c + c)
          .join("")
      : h
  const rgb = full.length === 8 ? full.slice(0, 6) : full
  const num = parseInt(rgb, 16)
  return { r: ((num >> 16) & 255) / 255, g: ((num >> 8) & 255) / 255, b: (num & 255) / 255 }
}

function rgbToHex(r: number, g: number, b: number): HexColor {
  const toHex = (v: number) => Math.round(clamp(v, 0, 1) * 255).toString(16).padStart(2, "0")
  return `#${toHex(r)}${toHex(g)}${toHex(b)}`
}

function linearToSrgb(c: number): number {
  if (c <= 0.0031308) return c * 12.92
  return 1.055 * Math.pow(c, 1 / 2.4) - 0.055
}

function srgbToLinear(c: number): number {
  if (c <= 0.04045) return c / 12.92
  return Math.pow((c + 0.055) / 1.055, 2.4)
}

function rgbToOklch(r: number, g: number, b: number): OklchColor {
  const lr = srgbToLinear(r)
  const lg = srgbToLinear(g)
  const lb = srgbToLinear(b)
  const l = Math.cbrt(0.4122214708 * lr + 0.5363325363 * lg + 0.0514459929 * lb)
  const m = Math.cbrt(0.2119034982 * lr + 0.6806995451 * lg + 0.1073969566 * lb)
  const s = Math.cbrt(0.0883024619 * lr + 0.2817188376 * lg + 0.6299787005 * lb)
  const L = 0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s
  const a = 1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s
  const bOk = 0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s
  const C = Math.sqrt(a * a + bOk * bOk)
  let H = Math.atan2(bOk, a) * (180 / Math.PI)
  if (H < 0) H += 360
  return { l: L, c: C, h: H }
}

function oklchToRgb(oklch: OklchColor): { r: number; g: number; b: number } {
  const { l: L, c: C, h: H } = oklch
  const a = C * Math.cos((H * Math.PI) / 180)
  const b = C * Math.sin((H * Math.PI) / 180)
  const l = L + 0.3963377774 * a + 0.2158037573 * b
  const m = L - 0.1055613458 * a - 0.0638541728 * b
  const s = L - 0.0894841775 * a - 1.291485548 * b
  const l3 = l * l * l
  const m3 = m * m * m
  const s3 = s * s * s
  return {
    r: linearToSrgb(4.0767416621 * l3 - 3.3077115913 * m3 + 0.2309699292 * s3),
    g: linearToSrgb(-1.2684380046 * l3 + 2.6097574011 * m3 - 0.3413193965 * s3),
    b: linearToSrgb(-0.0041960863 * l3 - 0.7034186147 * m3 + 1.707614701 * s3),
  }
}

function hexToOklch(hex: HexColor): OklchColor {
  const { r, g, b } = hexToRgb(hex)
  return rgbToOklch(r, g, b)
}

function inGamut(rgb: { r: number; g: number; b: number }) {
  return rgb.r >= 0 && rgb.r <= 1 && rgb.g >= 0 && rgb.g <= 1 && rgb.b >= 0 && rgb.b <= 1
}

function fitOklch(oklch: OklchColor): OklchColor {
  const base = { l: clamp(oklch.l, 0, 1), c: Math.max(0, oklch.c), h: hue(oklch.h) }
  if (inGamut(oklchToRgb(base))) return base
  let c = base.c
  for (let i = 0; i < 24; i++) {
    c *= 0.9
    const next = { ...base, c }
    if (inGamut(oklchToRgb(next))) return next
  }
  return { ...base, c: 0 }
}

function oklchToHex(oklch: OklchColor): HexColor {
  const { r, g, b } = oklchToRgb(fitOklch(oklch))
  return rgbToHex(r, g, b)
}

function mixColors(color1: HexColor, color2: HexColor, amount: number): HexColor {
  const c1 = hexToOklch(color1)
  const c2 = hexToOklch(color2)
  const delta = ((((c2.h - c1.h) % 360) + 540) % 360) - 180
  return oklchToHex({ l: c1.l + (c2.l - c1.l) * amount, c: c1.c + (c2.c - c1.c) * amount, h: c1.h + delta * amount })
}

function generateNeutralScale(seed: HexColor, isDark: boolean, ink?: HexColor): HexColor[] {
  const base = hexToOklch(seed)
  if (ink) {
    const lift = (tone: number) => oklchToHex({ l: base.l + (1 - base.l) * tone, c: base.c * Math.max(0, 1 - tone), h: base.h })
    const sink = (tone: number) =>
      oklchToHex({ l: base.l * (1 - tone), c: base.c * Math.max(0, 1 - tone * (isDark ? 0.12 : 0.3)), h: base.h })
    const bg = isDark
      ? sink(clamp(0.19 + Math.max(0, base.l - 0.12) * 0.33 + base.c * 1.95, 0.17, 0.27))
      : base.l < 0.82
        ? lift(0.86)
        : lift(clamp(0.1 + base.c * 3.2 + Math.max(0, 0.95 - base.l) * 0.35, 0.1, 0.28))
    const steps = isDark
      ? [0, 0.018, 0.039, 0.064, 0.097, 0.143, 0.212, 0.31, 0.46, 0.649, 0.845, 0.984]
      : [0, 0.022, 0.042, 0.068, 0.102, 0.146, 0.208, 0.296, 0.432, 0.61, 0.81, 0.965]
    return steps.map((step) => mixColors(bg, ink, step))
  }
  const neutralChroma = Math.min(base.c, isDark ? 0.068 : 0.04)
  const lightSteps = isDark
    ? [0.138, 0.156, 0.178, 0.202, 0.232, 0.272, 0.326, 0.404, clamp(base.l * 0.83, 0.43, 0.55), 0.596, 0.719, 0.956]
    : [0.991, 0.979, 0.964, 0.946, 0.931, 0.913, 0.891, 0.83, base.l, 0.617, 0.542, 0.205]
  return lightSteps.map((l) => oklchToHex({ l, c: neutralChroma, h: base.h }))
}
