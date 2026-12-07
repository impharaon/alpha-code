// `#1889`: the renderer shows a package's own copy for the interface language (presentation `locales`), else its top-level text.
import { expect, test } from "bun:test"
import { catalogFixture, nativePackageFixture } from "../../../test-fixtures/catalog-v2/fixture"
import { catalogEntryViews } from "./catalog-entry-views"
import { catalogDescription } from "./ext-presentation"
import { packageCopy } from "./package-copy"

const text = {
  displayName: "顶层名",
  description: "顶层说明",
  locales: { zh: { displayName: "中文名", description: "中文说明" }, en: { displayName: "English name", description: "English description" } },
}

test("zh and en pick the package's own copy; any other language or a missing copy keeps the top-level text", () => {
  expect(packageCopy(text, "zh")).toEqual({ displayName: "中文名", description: "中文说明" })
  expect(packageCopy(text, "en")).toEqual({ displayName: "English name", description: "English description" })
  for (const locale of ["zht", "ja", "de"] as const) expect(packageCopy(text, locale)).toEqual({ displayName: "顶层名", description: "顶层说明" })
  expect(packageCopy({ ...text, locales: { zh: text.locales.zh } }, "en")).toEqual({ displayName: "顶层名", description: "顶层说明" })
  expect(packageCopy({ displayName: "顶层名", description: "顶层说明" }, "en")).toEqual({ displayName: "顶层名", description: "顶层说明" })
  expect(packageCopy(undefined, "en")).toBeUndefined()
})

// A package's own copy is carried from its manifest into the catalog entry; no renderer special case exists.
test("a catalog entry describes itself in the interface language from its own manifest", () => {
  const base = catalogFixture().usable[0]!.manifest
  const locales = { zh: { displayName: "中文名", description: "中文说明" }, en: { displayName: "English name", description: "English description" } }
  const manifest = { ...base, presentation: { ...base.presentation, locales } }
  const [entry] = catalogEntryViews([manifest])
  expect(entry!.locales).toEqual(locales)
  expect(packageCopy(entry!, "en").description).toBe("English description")
  expect(packageCopy(entry!, "zh").description).toBe("中文说明")
  // catalogDescription reads the same choice for the current interface language.
  expect(["English description", "中文说明", manifest.description]).toContain(catalogDescription(entry!))
})

// §4.9 item 2: a native command item shows as its executable, never as the {workspace} slot the project policy reads.
test("a native connector's catalog entry names its executable in the command", async () => {
  const [entry] = catalogEntryViews([(await nativePackageFixture()).manifest])
  expect(entry!.installSpec).toMatchObject({ kind: "mcp", mcpType: "local", command: ["${executable:dbtool}", "--transport", "stdio"] })
})
