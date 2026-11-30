import sample from "../../ui-mac/src/shared/host-extension-package-contract/testvectors/plugin-package-description.v1.json"
import { KERNEL_REVISION } from "../src/plugin-package"
import type { PluginPackageV2 } from "../src/plugin-package"

// Real captured Superpowers/LSP samples already pinned by the host contract; only our V2 metadata is added.
export function manifest(): PluginPackageV2 {
  return { ...structuredClone(sample), schema: "codepuppy.plugin-package.v2", id: "claude-code:superpowers",
    ownership: { authored: "obra", curated: true, distributed: "codepuppy", supportTier: "curated" },
    requires: { kernelRevision: KERNEL_REVISION }, risk: { hostCode: false } } as PluginPackageV2
}
