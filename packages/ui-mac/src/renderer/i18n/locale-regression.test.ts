import { describe, expect, test } from "bun:test"
import { join } from "node:path"
import { dict as ar } from "./ar"
import { dict as br } from "./br"
import { dict as bs } from "./bs"
import { dict as da } from "./da"
import { dict as de } from "./de"
import { dict as en } from "./en"
import { dict as es } from "./es"
import { dict as fr } from "./fr"
import { htmlLangOf, setLocale, t, type Locale } from "."
import { dict as ja } from "./ja"
import { dict as ko } from "./ko"
import { dict as no } from "./no"
import { dict as pl } from "./pl"
import { dict as ru } from "./ru"
import { dict as uk } from "./uk"
import { dict as zh } from "./zh"
import { dict as zht } from "./zht"
import { rendererCatalogFixture } from "../../../test-fixtures/catalog-v2/fixture"
const rawCatalog = await rendererCatalogFixture()
import type { Catalog } from "../extensions/catalog-types"
import { catalogDescription } from "../extensions/ext-presentation"
import { GlobalRegistrator } from "@happy-dom/global-registrator"
import solidPlugin from "vite-plugin-solid"
import { mkdtempSync, rmSync } from "node:fs"
import { tmpdir } from "node:os"
import { pathToFileURL } from "node:url"
import { build } from "vite"
import type { createComponent } from "solid-js"
import type { render } from "solid-js/web"
import type { RecoverySurface } from "../codepuppy-ui/RecoverySurface"
import { RECOVERY_ACTION_RESULT_CODES, type RecoveryAction, type RecoveryActionResult } from "../../shared/recovery"

// Fresh C20 scan on 2026-07-21: these shipped surfaces contained user-visible
// literals and are now registered here so a later edit cannot silently undo i18n.
const EXTERNALIZED_SURFACES = [
  "codepuppy-ui/CodePuppyHome.tsx",
  "codepuppy-ui/CodePuppyOnboarding.tsx",
  "codepuppy-ui/PermissionDialog.tsx",
  "codepuppy-ui/RecoverySurface.tsx",
  "codepuppy-ui/Toast.tsx",
  "codepuppy-ui/codepuppy-boundary.tsx",
  "codepuppy-ui/codepuppy-composer-model.tsx",
  "codepuppy-ui/codepuppy-composer.tsx",
  "codepuppy-ui/codepuppy-new-session.tsx",
  "codepuppy-ui/artifact-html-preview/ArtifactHtmlPreview.tsx",
  "codepuppy-ui/composer-autocomplete.tsx",
  "codepuppy-ui/home-draft-discard-notice.ts",
  "codepuppy-ui/model-picker-add.tsx",
  "codepuppy-ui/model-picker-core.ts",
  "codepuppy-ui/session-rail/files/files-view.tsx",
  "codepuppy-ui/session-rail/review/review-panel-view.tsx",
  "codepuppy-ui/session-rail/terminal/terminal-rail-panel.tsx",
  "codepuppy-ui/session-timeline/session-timeline-view.tsx",
  "codepuppy-ui/session-workspace/codepuppy-session-workspace.tsx",
  "codepuppy-ui/session-workspace/session-composer-dock.tsx",
  "codepuppy-ui/settings-tools.tsx",
  "codepuppy-ui/surface-boundary.tsx",
  "codepuppy-ui/workspace-chip.tsx",
  "dev/surface-map-inspector.tsx",
  "index.tsx",
  "shell/chat-sidebar.tsx",
  "shell/rail-menu.tsx",
] as const

const localeDictionaries = { ar, br, bs, da, de, en, es, fr, ja, ko, no, pl, ru, uk, zh, zht }

const visibleOpencodeAllowlist = {
  // #1994 (design §4.1.x): the visible value is now a neutral source name ("npm 插件包"); only the key name still says
  // OpenCode — it is the `opencode-npm` source identity referenced from extensions/, not text a user reads.
  "codepuppy.ext.packageSourceOpenCode": "external-ecosystem",
  // This is the real upstream-compatible configuration path written by the shipped app.
  "codepuppy.ext.confirmNote": "config-path",
} as const

describe("locale regression gate", () => {
  test("English and Simplified Chinese expose exactly the same keys", () => {
    expect(Object.keys(en).sort()).toEqual(Object.keys(zh).sort())
  })

  test("locale switching and missing keys fall back predictably", () => {
    setLocale("zh")
    expect(t("codepuppy.home.greetingMorning")).toBe(zh["codepuppy.home.greetingMorning"])

    setLocale("en")
    expect(t("codepuppy.home.greetingMorning")).toBe(en["codepuppy.home.greetingMorning"])

    setLocale("ja")
    expect(t("codepuppy.home.greetingMorning")).toBe(en["codepuppy.home.greetingMorning"])
    expect(t("codepuppy.c20.intentionally-missing" as never)).toBe("codepuppy.c20.intentionally-missing")

    setLocale("en")
  })

  // [#1937] 占位文法只有 {{name}}(index.ts 的 resolveTemplate);单花括号 {name} 会原样显示给用户。
  test("dictionary values use only {{name}} placeholders", () => {
    const single = /(?<!\{)\{[A-Za-z_][A-Za-z0-9_]*\}(?!\})/
    expect(single.test("found: {reason}.")).toBe(true)
    expect(single.test("found: {{reason}}.")).toBe(false)
    const dictionaries = { ar, br, bs, da, de, en, es, fr, ja, ko, no, pl, ru, uk, zh, zht }
    const hits = Object.entries(dictionaries).flatMap(([locale, dict]) =>
      Object.entries(dict as Record<string, unknown>)
        .filter(([, value]) => typeof value === "string" && single.test(value))
        .map(([key, value]) => `${locale} ${key}: ${value}`),
    )
    expect(hits).toEqual([])
    for (const locale of ["en", "zh"] as const) {
      setLocale(locale)
      expect(t("codepuppy.wb.office.rejectedDetail", { reason: "encrypted" })).toContain("encrypted")
    }
    setLocale("en")
  })

  // [#918] 云端拒收带的是分类码(`denied_paths_unenforceable_for_execution_form`)。
  // 少了这两条文案,`t()` 会把 key 原样吐回去 —— 用户在错误行上看到的就是一个开发者标识符,
  // 而不是「你要的那条限制,这个作业形态强制不了」。所以两个 locale 各自必须真的解析出人话。
  test("cloud dispatch refusals resolve to honest copy instead of a raw classification code", () => {
    const keys = ["codepuppy.ext.cloudErrDeniedPaths", "codepuppy.ext.cloudErrToolsUndeclared"] as const
    for (const locale of ["en", "zh"] as const) {
      setLocale(locale)
      for (const key of keys) {
        const copy = t(key)
        expect(copy).not.toBe(key)
        expect(copy.length).toBeGreaterThan(40)
        expect(copy).not.toContain("denied_paths_unenforceable_for_execution_form")
        expect(copy).not.toContain("tools-not-declared")
      }
    }
    setLocale("en")
  })

  test("project MCP consent, reload, shadowing, and unverifiable states stay distinct", () => {
    const keys = [
      "codepuppy.ext.projectMcpAwaitingConsent",
      "codepuppy.ext.projectMcpConsentDenied",
      "codepuppy.ext.projectMcpDisabled",
      "codepuppy.ext.addedPendingReload",
      "codepuppy.ext.projectMcpShadowed",
      "codepuppy.ext.projectMcpUnverifiable",
    ] as const
    for (const locale of ["en", "zh"] as const) {
      setLocale(locale)
      const copy = keys.map((key) => t(key))
      expect(copy.every((value, index) => value !== keys[index])).toBe(true)
      expect(new Set(copy).size).toBe(keys.length)
    }
    expect(en["codepuppy.ext.projectMcpShadowed"]).toBe("Shadowed by global")
    expect(en["codepuppy.ext.projectMcpUnverifiable"]).toBe("Activation unverifiable")
    setLocale("en")
  })

  test("model row labels omit the trailing separator when status is empty", () => {
    (["en", "zh"] as const).forEach((locale) => {
      setLocale(locale)
      const status = String()
      const label = status
        ? t("codepuppy.model.rowLabel", { model: "GPT-4", provider: "OpenAI", status })
        : t("codepuppy.model.rowLabelNoStatus", { model: "GPT-4", provider: "OpenAI" })

      expect(label).not.toMatch(/[,，]\s*$/)
    })
    setLocale("en")
  })

  test("freshly registered shipped surfaces keep translation lookups", async () => {
    const renderer = join(import.meta.dir, "..")
    const externalized = await Promise.all(
      EXTERNALIZED_SURFACES.map(async (file) => ({ file, source: await Bun.file(join(renderer, file)).text() })),
    )

    expect(externalized.filter((item) => !item.source.includes("t("))).toEqual([])
  })

  test("locale values contain no self-branding outside real compatibility names", () => {
    const occurrences = Object.entries(localeDictionaries).flatMap(([locale, dictionary]) =>
      Object.entries(dictionary)
        .filter(([, value]) => /opencode/i.test(value))
        .map(([key]) => ({ locale, key })),
    )

    expect(occurrences.filter((item) => !(item.key in visibleOpencodeAllowlist))).toEqual([])
  })

  // INT-web-ux-greenfield I-22 / I-24:钱只用人民币,会员额度写「额度」;用户看得到的字里没有 credit、美元或美元价。键名不算。
  test("locale values name money in yuan only: no credit, USD, US$ or 美元 in any locale", () => {
    const foreignUnit = /\bcredits?\b|\bUSD\b|US\$|\$\s*(\d|\{\{)|美元|美金/i
    const occurrences = Object.entries(localeDictionaries).flatMap(([locale, dictionary]) =>
      Object.entries(dictionary)
        .filter(([, value]) => foreignUnit.test(value))
        .map(([key, value]) => ({ locale, key, value })),
    )

    expect(occurrences).toEqual([])
  })

  // I-22:会员额度的窗口与官网同一说法「7 天」,不写「本周」。
  test("locale values name the membership allowance window as 7 days, never this week", () => {
    const weekly = /本周(会员)?额度|本週(會員)?額度|this week'?s? (membership )?allowance/i
    const occurrences = Object.entries(localeDictionaries).flatMap(([locale, dictionary]) =>
      Object.entries(dictionary)
        .filter(([, value]) => weekly.test(value))
        .map(([key, value]) => ({ locale, key, value })),
    )

    expect(occurrences).toEqual([])
  })

  test("catalog descriptions remove upstream branding at the presentation boundary", () => {
    const occurrences = (rawCatalog as unknown as Catalog).entries
      .map((entry) => ({ id: entry.id, description: catalogDescription(entry) }))
      .filter((entry) => /opencode/i.test(entry.description))

    expect(occurrences).toEqual([])
  })

  test("#1994 the npm source label is exempt by key name only; its visible value carries no upstream brand in any locale", () => {
    for (const [locale, dictionary] of Object.entries(localeDictionaries)) {
      const value = (dictionary as Record<string, string | undefined>)["codepuppy.ext.packageSourceOpenCode"]
      if (value !== undefined) expect([locale, /opencode/i.test(value)]).toEqual([locale, false])
    }
  })

  test("renderer source contains no uppercase self-reference outside the real bundle name", async () => {
    const renderer = join(import.meta.dir, "..")
    const files = Array.from(new Bun.Glob("**/*.{ts,tsx,css,json}").scanSync(renderer)).filter(
      (file) => file !== "i18n/locale-regression.test.ts",
    )
    const occurrences = (
      await Promise.all(
        files.map(async (file) => {
          const dictionary = Object.entries(localeDictionaries).find(([locale]) => file === `i18n/${locale}.ts`)?.[1]
          // Exempt only registered dictionary rows and their literal key references; scan all other text.
          const source = Object.keys(visibleOpencodeAllowlist).reduce((text, key) => {
            const value = dictionary && Object.entries(dictionary).find(([name]) => name === key)?.[1]
            const row = value === undefined ? text : text.replace(`${JSON.stringify(key)}: ${JSON.stringify(value)}`, "")
            return row.replaceAll(JSON.stringify(key), "")
          }, await Bun.file(join(renderer, file)).text())
          return { file, tokens: Array.from(source.matchAll(/OpenCode[A-Za-z]*(?:\.app)?/g)).map((match) => match[0]) }
        }),
      )
    ).flatMap((item) => item.tokens.map((token) => ({ file: item.file, token })))

    expect(occurrences).toEqual([])
  })
})

// The gate above proves the dictionaries agree on keys and that t() resolves a zh value in
// isolation. Neither proves a *rendered* component actually reaches the dictionary — the exact
// blind spot #475 slipped through (self-consistent dict, but the shipped surface could have kept
// a hardcoded literal). This smoke test builds the smallest real render runtime and asserts a zh
// value lands in real DOM. The vite bundle inlines its own i18n instance, pinned to zh by the
// CODEPUPPY_UI_LOCALE preload, so the assertion is independent of the setLocale() calls above.
// #1953(DESIGN-v033-shell-layout-a11y §4.15):<html lang> 随界面语言,用 BCP 47 标签。本文件顶部在**没有 DOM** 时导入 i18n ——
// 模块初始化写 lang 之前不判 `document` 的话,整份文件在导入时就挂掉。
describe("文档语言随界面(#1953)", () => {
  test("htmlLangOf:简体 zh-Hans、繁体 zh-Hant、巴西葡语 pt-BR,其余原样", () => {
    const locales: Locale[] = ["en", "zh", "zht", "ko", "de", "es", "fr", "da", "ja", "pl", "ru", "uk", "ar", "no", "br", "bs"]
    expect(Object.fromEntries(locales.map((locale) => [locale, htmlLangOf(locale)]))).toEqual({
      en: "en",
      zh: "zh-Hans",
      zht: "zh-Hant",
      ko: "ko",
      de: "de",
      es: "es",
      fr: "fr",
      da: "da",
      ja: "ja",
      pl: "pl",
      ru: "ru",
      uk: "uk",
      ar: "ar",
      no: "no",
      br: "pt-BR",
      bs: "bs",
    })
  })

  test("setLocale 与模块初始化都把 <html lang> 写成当前界面语言", async () => {
    GlobalRegistrator.register()
    try {
      setLocale("br")
      expect(document.documentElement.lang).toBe("pt-BR")
      setLocale("zh")
      expect(document.documentElement.lang).toBe("zh-Hans")

      // 模块初始化(定下语言之后、initI18n 读到用户设置之前)就写:另起一份模块实例,在有 DOM 时求值。
      document.documentElement.lang = "en"
      const specifier = "./index.ts?html-lang-init"
      const fresh = (await import(specifier)) as typeof import(".")
      // 测试进程的界面语言由 scripts/test-preload.ts 钉成 zh。
      expect(fresh.currentLocale()).toBe("zh")
      expect(document.documentElement.lang).toBe("zh-Hans")
    } finally {
      setLocale("en")
      await GlobalRegistrator.unregister()
    }
  })
})

describe("locale render smoke — dictionary self-consistency is not proof the render used it", () => {
  test(
    "a real alpha component renders a zh dictionary value into the DOM under the zh locale",
    async () => {
      const runtimeDirectory = mkdtempSync(join(tmpdir(), "codepuppy-locale-render-"))
      try {
        await build({
          configFile: false,
          logLevel: "silent",
          plugins: [solidPlugin()],
          build: {
            emptyOutDir: true,
            outDir: runtimeDirectory,
            lib: {
              entry: join(import.meta.dir, "..", "codepuppy-ui", "recovery-test-runtime.ts"),
              formats: ["es"],
              fileName: () => "recovery-test-runtime.js",
            },
            rollupOptions: { output: { inlineDynamicImports: true } },
          },
        })

        GlobalRegistrator.register()
        try {
          const runtime = (await import(pathToFileURL(join(runtimeDirectory, "recovery-test-runtime.js")).href)) as {
            createComponent: typeof createComponent
            render: typeof render
            RecoverySurface: typeof RecoverySurface
          }
          const host = document.createElement("div")
          document.body.append(host)
          const dispose = runtime.render(
            () =>
              runtime.createComponent(runtime.RecoverySurface, {
                unavailable: true,
                submit: async (_incident: string, action: RecoveryAction): Promise<RecoveryActionResult> => ({
                  ok: true,
                  code: RECOVERY_ACTION_RESULT_CODES.applied,
                  action,
                  applied: true,
                }),
              }),
            host,
          )
          await Promise.resolve()
          await Promise.resolve()

          // Real component → real DOM: the zh value must be present because the component's t()
          // call resolved it, not because the dictionaries merely agree on keys.
          expect(host.textContent).toContain(zh["codepuppy.recovery.unavailable"])
          expect(host.querySelector("#codepuppy-recovery-title")?.textContent).toBe(zh["codepuppy.recovery.unavailable"])
          dispose()
          document.body.replaceChildren()
        } finally {
          await GlobalRegistrator.unregister()
        }
      } finally {
        rmSync(runtimeDirectory, { recursive: true, force: true })
      }
    },
    120_000,
  )
})
