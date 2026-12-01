import { expect, test } from "bun:test"
import { mkdtempSync, rmSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { convertPluginTree } from "@codepuppy/kernel"
import { captureFixture } from "../../test-fixtures/plugin-helper/fixture"
import { packageStoreFixture } from "../../test-component/package-store-fixture"
import { createHostCodeActions } from "./host-code-actions"
import { prepareHostCode } from "./host-code-prepare"
import { createPluginSources } from "./plugin-sources"
import { installPackage } from "./packages-store/packages"

// Integration: actual pinned obra/superpowers capture (plugin-helper/opencode/provenance.json).
test("same package identity requires consent again when its authorized source changes", async () => {
  const root = mkdtempSync(join(tmpdir(), "host-code-source-consent-"))
  const fixture = packageStoreFixture(root)
  const capture = await captureFixture("superpowers", {}, "opencode")
  const converted = await convertPluginTree(capture, {
    id: "opencode:superpowers",
    ownership: { authored: "obra", curated: false, distributed: "third-party", supportTier: "community" },
  })
  const readFile = async (file: string) => converted.replacements.get(file) ?? capture.readFile(file)
  const prepared = await prepareHostCode({ manifest: converted.package, readFile }, join(root, "prepare"))
  const actions = createHostCodeActions({
    userDataPath: root,
    sources: createPluginSources({ catalog: async () => [] }),
    catalog: async () => { throw Error("This source fixture does not request the catalog") },
  })
  try {
    for (const changed of [false, true]) {
      await installPackage(fixture.store, root, {
        manifest: converted.package,
        scope: "global",
        readFile,
        hostCode: { ...prepared, sourceKey: changed ? "prior-source" : prepared.sourceKey },
        grants: ["host-code"],
      })
      const result = await actions.preview(1, {
        action: "update",
        ref: { kind: "installed", packageId: converted.package.id, scopeKey: "" },
        scope: { kind: "global" },
      })
      expect(result.ok).toBe(true)
      if (!result.ok) throw Error(result.code)
      expect(result.value.consentRequired).toBe(changed)
      actions.dispose(1)
    }
  } finally {
    await fixture.close()
    rmSync(root, { recursive: true, force: true })
  }
})

test("native link management keeps the source binding and package state together across disable retry and uninstall", async () => {
  const { mkdirSync, writeFileSync, symlinkSync } = await import("node:fs")
  const { syncNativeSources, setNativeSourceState } = await import("./packages-store/native-sources")
  const { setPackageState } = await import("./packages-store/packages")
  const { createHostCodeSupervisor } = await import("./host-code-supervisor")
  const root = mkdtempSync(join(tmpdir(), "native-host-code-management-"))
  const fixture = packageStoreFixture(root)
  const target = join(root, "source/superpowers.js"),
    alias = join(root, "plugin-link.js")
  mkdirSync(join(root, "source"))
  const capture = await captureFixture("superpowers", {}, "opencode")
  writeFileSync(target, await capture.readFile(".opencode/plugins/superpowers.js"))
  symlinkSync(target, alias)
  const file = join(root, "opencode.json")
  await syncNativeSources([
    { scopeKey: "", source: { file, kind: "plugin", entry: alias, target: alias, active: true } },
  ])
  const actions = createHostCodeActions({
    userDataPath: root,
    sources: createPluginSources({ catalog: async () => [] }),
    catalog: async () => { throw Error("This source fixture does not request the catalog") },
  })
  const supervisor = createHostCodeSupervisor({
    store: fixture.store,
    userDataPath: root,
    changed() {},
    failed() {},
    log() {},
  })
  try {
    const preview = await actions.preview(2, {
      action: "enable",
      ref: { kind: "native", directory: root, file, entry: alias },
      scope: { kind: "global" },
    })
    if (!preview.ok) throw Error(preview.code)
    const confirmed = await actions.confirm(2, { previewId: preview.value.previewId, requestId: crypto.randomUUID() })
    if (!confirmed.ok) throw Error(confirmed.code)
    const packageId = confirmed.value.packageId
    const state = () =>
      fixture.store.read((db) =>
        db.prepare("SELECT desired_state,removed FROM native_source_bindings WHERE target=?").get(alias),
      )
    await setPackageState(fixture.store, root, packageId, "global", false)
    expect(state()).toMatchObject({ desired_state: "disabled", removed: 0 })
    expect(await supervisor.recover({ packageId, scopeKey: "", action: "retry" })).toMatchObject({ ok: true })
    expect(state()).toMatchObject({ desired_state: "enabled", removed: 0 })
    expect(
      await setNativeSourceState("", { file, kind: "plugin", entry: alias, target: alias }, "disable"),
    ).toMatchObject({ ok: true })
    expect(
      fixture.store.read(
        (db) => db.prepare("SELECT desired_state FROM packages WHERE package_id=?").get(packageId)?.desired_state,
      ),
    ).toBe("disabled")
    await supervisor.recover({ packageId, scopeKey: "", action: "retry" })
    expect(state()).toMatchObject({ desired_state: "enabled", removed: 0 })
    await supervisor.recover({ packageId, scopeKey: "", action: "uninstall" })
    expect(state()).toMatchObject({ desired_state: "disabled", removed: 1 })
  } finally {
    actions.dispose(2)
    await fixture.close()
    rmSync(root, { recursive: true, force: true })
  }
})
