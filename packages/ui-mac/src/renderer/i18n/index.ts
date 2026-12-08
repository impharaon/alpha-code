import * as i18n from "@solid-primitives/i18n"
import { createSignal } from "solid-js"

import { dict as desktopEn } from "./en"
import { dict as desktopZh } from "./zh"
import { dict as desktopZht } from "./zht"
import { dict as desktopKo } from "./ko"
import { dict as desktopDe } from "./de"
import { dict as desktopEs } from "./es"
import { dict as desktopFr } from "./fr"
import { dict as desktopDa } from "./da"
import { dict as desktopJa } from "./ja"
import { dict as desktopPl } from "./pl"
import { dict as desktopRu } from "./ru"
import { dict as desktopUk } from "./uk"
import { dict as desktopAr } from "./ar"
import { dict as desktopNo } from "./no"
import { dict as desktopBr } from "./br"
import { dict as desktopBs } from "./bs"
import { DESKTOP_NATIVE_ENGLISH } from "../../shared/desktop-menu-contract"
import { DESKTOP_NATIVE_TRANSLATIONS as native } from "../../shared/desktop-native-translations"


export type Locale =
  | "en"
  | "zh"
  | "zht"
  | "ko"
  | "de"
  | "es"
  | "fr"
  | "da"
  | "ja"
  | "pl"
  | "ru"
  | "uk"
  | "ar"
  | "no"
  | "br"
  | "bs"

type RawDictionary = typeof DESKTOP_NATIVE_ENGLISH & typeof desktopEn
// Values widened to `string`: DESKTOP_NATIVE_ENGLISH's literal-typed entries collide with the dictionaries' own copies.
type Dictionary = Record<keyof i18n.Flatten<RawDictionary>, string>

const LOCALES: readonly Locale[] = [
  "en",
  "zh",
  "zht",
  "ko",
  "de",
  "es",
  "fr",
  "da",
  "ja",
  "pl",
  "ru",
  "uk",
  "bs",
  "ar",
  "no",
  "br",
]

function detectLocale(): Locale {
  // Test/CI locale pin: an explicit CODEPUPPY_UI_LOCALE env wins over navigator sniffing.
  // Production never sets it, so the navigator path below is unchanged; the `typeof process`
  // guard keeps this safe where `process` is absent (e.g. a locked-down renderer). parseLocale
  // rejects illegal values so a stray env can only pin a known locale, never break detection.
  if (typeof process !== "undefined") {
    const override = parseLocale(process.env?.CODEPUPPY_UI_LOCALE)
    if (override) return override
  }

  if (typeof navigator !== "object") return "en"

  const languages = navigator.languages?.length ? navigator.languages : [navigator.language]
  for (const language of languages) {
    if (!language) continue
    if (language.toLowerCase().startsWith("en")) return "en"
    if (language.toLowerCase().startsWith("zh")) {
      if (language.toLowerCase().includes("hant")) return "zht"
      return "zh"
    }
    if (language.toLowerCase().startsWith("ko")) return "ko"
    if (language.toLowerCase().startsWith("de")) return "de"
    if (language.toLowerCase().startsWith("es")) return "es"
    if (language.toLowerCase().startsWith("fr")) return "fr"
    if (language.toLowerCase().startsWith("da")) return "da"
    if (language.toLowerCase().startsWith("ja")) return "ja"
    if (language.toLowerCase().startsWith("pl")) return "pl"
    if (language.toLowerCase().startsWith("ru")) return "ru"
    if (language.toLowerCase().startsWith("uk")) return "uk"
    if (language.toLowerCase().startsWith("ar")) return "ar"
    if (
      language.toLowerCase().startsWith("no") ||
      language.toLowerCase().startsWith("nb") ||
      language.toLowerCase().startsWith("nn")
    )
      return "no"
    if (language.toLowerCase().startsWith("pt")) return "br"
    if (language.toLowerCase().startsWith("bs")) return "bs"
  }

  return "en"
}

function parseLocale(value: unknown): Locale | null {
  if (!value) return null
  if (typeof value !== "string") return null
  if ((LOCALES as readonly string[]).includes(value)) return value as Locale
  return null
}

function parseRecord(value: unknown) {
  if (!value || typeof value !== "object") return null
  if (Array.isArray(value)) return null
  return value as Record<string, unknown>
}

function parseStored(value: unknown) {
  if (typeof value !== "string") return value
  try {
    return JSON.parse(value) as unknown
  } catch {
    return value
  }
}

function pickLocale(value: unknown): Locale | null {
  const direct = parseLocale(value)
  if (direct) return direct

  const record = parseRecord(value)
  if (!record) return null

  return parseLocale(record.locale)
}

const base = i18n.flatten({ ...DESKTOP_NATIVE_ENGLISH, ...desktopEn })

function build(locale: Locale): Dictionary {
  if (locale === "en") return base
  if (locale === "zh") return { ...base, ...native.zh, ...i18n.flatten(desktopZh) }
  if (locale === "zht") return { ...base, ...native.zht, ...i18n.flatten(desktopZht) }
  if (locale === "de") return { ...base, ...native.de, ...i18n.flatten(desktopDe) }
  if (locale === "es") return { ...base, ...native.es, ...i18n.flatten(desktopEs) }
  if (locale === "fr") return { ...base, ...native.fr, ...i18n.flatten(desktopFr) }
  if (locale === "da") return { ...base, ...native.da, ...i18n.flatten(desktopDa) }
  if (locale === "ja") return { ...base, ...native.ja, ...i18n.flatten(desktopJa) }
  if (locale === "pl") return { ...base, ...native.pl, ...i18n.flatten(desktopPl) }
  if (locale === "ru") return { ...base, ...native.ru, ...i18n.flatten(desktopRu) }
  if (locale === "uk") return { ...base, ...native.uk, ...i18n.flatten(desktopUk) }
  if (locale === "ar") return { ...base, ...native.ar, ...i18n.flatten(desktopAr) }
  if (locale === "no") return { ...base, ...native.no, ...i18n.flatten(desktopNo) }
  if (locale === "br") return { ...base, ...native.br, ...i18n.flatten(desktopBr) }
  if (locale === "bs") return { ...base, ...native.bs, ...i18n.flatten(desktopBs) }
  return { ...base, ...native.ko, ...i18n.flatten(desktopKo) }
}

/** `<html lang>` 用的 BCP 47 标签(#1953):简体写 zh-Hans(与 index.html 首帧的初值同值),繁体 zh-Hant,巴西葡语 pt-BR,其余原样。 */
export function htmlLangOf(locale: Locale): string {
  if (locale === "zh") return "zh-Hans"
  if (locale === "zht") return "zh-Hant"
  if (locale === "br") return "pt-BR"
  return locale
}

/** 文档语言随界面语言。没有 DOM 的单测照常加载本模块;`dir` 不改。 */
function applyDocumentLang(locale: Locale) {
  if (typeof document !== "undefined") document.documentElement.lang = htmlLangOf(locale)
}

const state = {
  locale: detectLocale(),
  init: undefined as Promise<Locale> | undefined,
}
applyDocumentLang(state.locale)

const [dictionary, setDictionary] = createSignal(build(state.locale))
const translate = i18n.translator(dictionary, i18n.resolveTemplate)

export function t(key: keyof Dictionary, params?: Record<string, string | number>) {
  return translate(key, params) ?? key
}

/** 当前界面语言(按语言格式化数字、日期时用)。 */
export function currentLocale(): Locale {
  return state.locale
}

export function setLocale(locale: Locale) {
  state.locale = locale
  setDictionary(build(locale))
  applyDocumentLang(locale)
  return locale
}

/** 用户在设置里选的界面语言:立刻换,并记下来(下次启动 initI18n 读同一个键)。记不下来时抛错,界面已经换了。 */
export async function chooseLocale(locale: Locale): Promise<void> {
  setLocale(locale)
  await window.api.storeSet("opencode.global.dat", "language", locale)
}

export function initI18n(): Promise<Locale> {
  const cached = state.init
  if (cached) return cached

  const promise = (async () => {
    const raw = await window.api.storeGet("opencode.global.dat", "language").catch(() => null)
    const value = parseStored(raw)
    const next = pickLocale(value) ?? state.locale

    return setLocale(next)
  })().catch(() => state.locale)

  state.init = promise
  return promise
}
