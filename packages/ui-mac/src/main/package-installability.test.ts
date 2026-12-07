import { expect, test } from "bun:test"
import { decodePluginCatalogV2, KERNEL_REVISION } from "@codepuppy/kernel"
import producer from "../../test-fixtures/catalog-v2/producer.json"
import bundleProducer from "../../test-fixtures/catalog-v2/bundle.json"
import { catalogFixture, nativePackageFixture } from "../../test-fixtures/catalog-v2/fixture"
import { evaluateCatalogPackagesForHost, evaluatePackageForHost, resolveVerifiedPackageV1 } from "./package-installability"

test("V2 supported packages retain presentation, ownership and official recipes", async () => {
  const catalog = catalogFixture()
  const view = await evaluatePackageForHost(catalog.usable[0]!.manifest)
  expect(view.presentation.displayName).toBe(catalog.usable[0]!.manifest.presentation!.displayName!)
  expect(view.ownership).toEqual(catalog.usable[0]!.manifest.ownership)
  for (const field of ["category", "license", "tools", "runtimeDep"] as const) expect(view.presentation[field]).toEqual(catalog.usable[0]!.manifest.presentation?.[field])
  expect(catalog.usable.flatMap(item => item.manifest.entries).some(entry => entry.kind === "mcp" && entry.officialRecipe)).toBe(true)
})

// #1889: the view carries the package's own zh / en copy for the renderer to pick; main never resolves a language.
test("V2 views keep the package's presentation locales", async () => {
  const manifest = catalogFixture().usable[0]!.manifest
  const locales = { zh: { displayName: "中文名", description: "中文说明" }, en: { displayName: "English name", description: "English description" } }
  const view = await evaluatePackageForHost({ ...manifest, requires: { ...manifest.requires, kernelRevision: KERNEL_REVISION }, presentation: { ...manifest.presentation, locales } })
  expect(view.presentation.locales).toEqual(locales)
  expect(view.presentation.displayName).toBe(manifest.presentation!.displayName!)
})

// The Customization Center files a package under the page of each component kind, so every row carries its manifest entry's kind.
test("each component row carries its manifest entry's kind", async () => {
  const bundle = decodePluginCatalogV2(structuredClone(bundleProducer))
  if (!bundle.ok) throw Error("fixture must decode")
  const manifests = [...catalogFixture().usable, ...bundle.usable].map(item => item.manifest)
  const kindsOf = async (id: string) => (await evaluatePackageForHost(manifests.find(manifest => manifest.id === id)!)).components.map(component => component.kind)
  for (const manifest of manifests)
    expect((await evaluatePackageForHost(manifest)).components.map(component => [component.componentId, component.kind])).toEqual(manifest.entries.map(entry => [entry.id, entry.kind]))
  expect(await kindsOf("mcp:git")).toEqual(["mcp"])
  expect(await kindsOf("skill:conventional-commits")).toEqual(["skill"])
  expect(await kindsOf("agent:bug-triage")).toEqual(["agent"])
  expect(await kindsOf("package:supabase")).toEqual(["skill", "skill", "mcp"])
  expect(await kindsOf("package:generic-bundle")).toEqual(["skill", "agent", "command", "mcp"])
})

test("future kernel packages become update-required views while supported siblings remain installable", async () => {
  const catalog = decodePluginCatalogV2({ ...producer, packages: [...producer.packages, { id: "opencode:future", minKernelRevision: KERNEL_REVISION + 1, manifest: { future: true } }] })
  if (!catalog.ok) throw Error("fixture must decode")
  const result = await evaluateCatalogPackagesForHost(catalog)
  expect(result.views.find(view => view.catalogId === "opencode:future")).toMatchObject({ verdict: "update-required", action: { kind: "update-codepuppy", enabled: true, reasonCode: "package-host-update-required" } })
  expect(result.views.find(view => view.catalogId === "opencode:future")!.presentation.displayName).toBe("需要更新 Code Puppy")
  expect(result.views.find(view => view.catalogId === producer.packages[0]!.id)).toMatchObject({ verdict: "compatible", action: { kind: "install", enabled: true } })
})

test("activation identity binds the canonical V2 manifest and each entry", () => {
  const catalog = catalogFixture()
  const manifest = catalog.usable[0]!.manifest
  const found = resolveVerifiedPackageV1(catalog, manifest.id, manifest.version!)
  expect(found.status).toBe("found")
  if (found.status !== "found") throw Error("fixture")
  expect(found.identity.components.map(entry => entry.id)).toEqual(manifest.entries.map(entry => entry.id))
  expect(resolveVerifiedPackageV1(catalog, manifest.id, "old")).toEqual({ status: "missing", anyVersionPresent: true })
})

// D-18: a platform package is installable only where it has a build; elsewhere it is blocked (the browse list hides it).
test("a platform package is blocked on a host without its build; other packages ignore the host", async () => {
  const { manifest, catalog } = await nativePackageFixture()
  expect(await evaluatePackageForHost(manifest, { platform: "darwin-arm64" })).toMatchObject({ verdict: "compatible", action: { kind: "install", enabled: true, reasonCode: "package-compatible" } })
  for (const platform of ["win32-arm64", undefined] as const) {
    const view = await evaluatePackageForHost(manifest, { platform })
    expect(view).toMatchObject({ verdict: "blocked", action: { kind: "none", enabled: false, reasonCode: "package-platform-unsupported" } })
    expect(view.components.map(component => component.componentId)).toEqual(["dbtool"])
  }
  expect((await evaluateCatalogPackagesForHost(catalog, { platform: "win32-arm64" })).views).toMatchObject([{ catalogId: manifest.id, verdict: "blocked" }])
  const plain = catalogFixture().usable[0]!.manifest
  expect(await evaluatePackageForHost(plain, { platform: undefined })).toMatchObject({ verdict: "compatible" })
})
