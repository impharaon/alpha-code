// `#1889`: the renderer shows a package's own copy for the interface language (presentation `locales`), else its top-level text.
import { expect, test } from "bun:test"
import { readBundledPackages } from "../../main/bundled-packages"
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

// The upstream-sync skill's copy now lives in its bundled manifest; no renderer special case remains.
test("the bundled upstream-sync skill describes itself in the interface language from its own manifest", async () => {
  const manifest = (await readBundledPackages()).find(item => item.manifest.id === "skill:codepuppy-upstream-sync")!.manifest
  const [entry] = catalogEntryViews([manifest])
  expect(entry!.locales).toEqual(manifest.presentation!.locales)
  expect(packageCopy(entry!, "en").description).toBe(manifest.presentation!.locales!.en!.description)
  expect(packageCopy(entry!, "zh").description).toBe(manifest.presentation!.locales!.zh!.description)
  // catalogDescription reads the same choice for the current interface language.
  expect([manifest.presentation!.locales!.en!.description, manifest.presentation!.locales!.zh!.description, manifest.description]).toContain(catalogDescription(entry!))
})
