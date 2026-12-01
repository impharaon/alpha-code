import { archiveFixture, mixedBundleFixture } from "./package-mixed-bundle.fixture"

export const PLUGIN_KIT_PACKAGE_ID = "package:plugin-kit"
export const PLUGIN_KIT_VERSION = "1.0.0"
export const LEAF_PLUGIN_ID = "plugin:opencode-notify"
export const PLUGIN_NAME = "opencode-notify"
export const CANDIDATE_PLUGIN_JS = new URL("./fixtures/retired-plugin.js", import.meta.url).pathname

export async function pluginKitFixture() {
  const bundle = await mixedBundleFixture()
  const files = new Map(bundle.files)
  const sourcePath = "plugin/opencode-notify.js"
  files.set(sourcePath, await Bun.file(new URL("./fixtures/retired-plugin.js", import.meta.url)).bytes())
  bundle.manifest.id = PLUGIN_KIT_PACKAGE_ID
  bundle.manifest.risk = { hostCode: true }
  bundle.manifest.entries.push({ id: LEAF_PLUGIN_ID, sourceName: PLUGIN_NAME, sourcePath, kind: "opencode-plugin", target: { kind: "file", entry: sourcePath } })
  return archiveFixture(bundle.manifest, files)
}
