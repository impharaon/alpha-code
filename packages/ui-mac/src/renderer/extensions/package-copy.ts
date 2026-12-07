import type { PackagePresentation } from "@codepuppy/kernel"
import { currentLocale, type Locale } from "../i18n"

type PackageText = { displayName: string; description: string; locales?: PackagePresentation["locales"] }
export type PackageCopy = { displayName: string; description: string }

/**
 * `#1889`: a package's own copy for the interface language — its presentation `locales` entry for zh / en — else its
 * top-level name and description. The renderer never substitutes copy of its own for a package.
 */
export function packageCopy(text: PackageText, locale?: Locale): PackageCopy
export function packageCopy(text: PackageText | undefined, locale?: Locale): PackageCopy | undefined
export function packageCopy(text: PackageText | undefined, locale: Locale = currentLocale()): PackageCopy | undefined {
  if (!text) return undefined
  const own = locale === "zh" || locale === "en" ? text.locales?.[locale] : undefined
  return { displayName: own?.displayName ?? text.displayName, description: own?.description ?? text.description }
}

/**
 * #1994 §4.3.1:扩展状态投影的状态词(直接写产品中文,不进 i18n 表 —— 计划 §改动 package-copy 行)。
 * 只有这一个包自己的操作在跑时才出现「正在…」;别的包的重载、探测不让它转圈。
 */
export const EXTENSION_STATE_COPY = {
  installing: "正在安装",
  applying: "正在生效",
  needs_config: "待配置",
  needs_auth: "待授权",
  authorized_disconnected: "已授权 · 工具未连接",
  connecting: "正在连接工具",
  startup_isolated: "启动异常(已隔离)",
  error: "授权失败",
} as const

