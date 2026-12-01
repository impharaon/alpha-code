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
  const converted = await convertPluginTree(capture, { id: "opencode:superpowers", ownership: { authored: "obra", curated: false, distributed: "third-party", supportTier: "community" } })
  const readFile = async (file: string) => converted.replacements.get(file) ?? capture.readFile(file)
  const prepared = await prepareHostCode({ manifest: converted.package, readFile }, join(root, "prepare"))
  const actions = createHostCodeActions({ userDataPath: root, sources: createPluginSources({ catalog: async () => [] }), catalog: async () => [] })
  try {
    for (const changed of [false, true]) {
      await installPackage(fixture.store, root, { manifest: converted.package, scope: "global", readFile, hostCode: { ...prepared, sourceKey: changed ? "prior-source" : prepared.sourceKey }, grants: ["host-code"] })
      const result = await actions.preview(1, { action: "update", ref: { kind: "installed", packageId: converted.package.id, scopeKey: "" }, scope: { kind: "global" } })
      expect(result.ok).toBe(true)
      if (!result.ok) throw Error(result.code)
      expect(result.value.consentRequired).toBe(changed)
      actions.dispose(1)
    }
  } finally { await fixture.close(); rmSync(root, { recursive: true, force: true }) }
})
