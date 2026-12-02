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
