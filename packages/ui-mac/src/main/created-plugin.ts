import { convertPluginTree } from "@codepuppy/kernel"
import type { Capture } from "@codepuppy/kernel"
import type { CreatedPluginDraftV1 } from "../../../ext/host/shared/plugin-install"
import { sha256Hex } from "./ext-manifest-v2"
import { pluginRuntimeIdentity, pluginSourceIdentity } from "./plugin-sources"

/** Assemble our draft in memory; capture/path/provider validation belongs to the shared converter. */
export async function convertCreatedPlugin(draft: CreatedPluginDraftV1) {
  try {
    const files = [{ path: ".claude-plugin/plugin.json", text: JSON.stringify({ name: draft.name, description: draft.description, version: "1.0.0" }) }, ...draft.files]
      .map((file) => ({ path: file.path, data: Buffer.from(file.text) }))
    const bytes = new Map(files.map((file) => [file.path, file.data]))
    const capture: Capture = {
      source: { kind: "created", locator: draft.name },
      materialization: "copy",
      nodes: files.map((file) => ({ kind: "file", path: file.path, mode: 0o644, bytes: file.data.length, digest: `sha256:${sha256Hex(file.data)}` })),
      readFile: async (path) => {
        const value = bytes.get(path)
        if (!value) throw Error("Draft file is absent")
        return value
      },
    }
    const converted = await convertPluginTree(capture, pluginSourceIdentity(capture.source))
    // The package name is an ASCII slug of the draft's name; the name the user gave stays the one shown (ruling, minor item).
    const displayName = draft.name.trim().slice(0, 256)
    const named = displayName && displayName !== converted.package.name ? { ...converted, package: { ...converted.package, presentation: { ...converted.package.presentation, displayName } } } : converted
    return { ok: true as const, capture, ...named, runtimeIdentity: pluginRuntimeIdentity(named.package) }
  } catch {
    return { ok: false as const, code: "invalid-draft" as const, detail: "Created plugin draft is invalid" }
  }
}
