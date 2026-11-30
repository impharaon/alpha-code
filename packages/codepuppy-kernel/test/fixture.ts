import sample from "./plugin-package-description.v1.json"
import { KERNEL_REVISION } from "../src/plugin-package"
import type { PluginPackageV2 } from "../src/plugin-package"

// Copied unchanged from the v1 host contract at f720fe24ce; only our V2 metadata is added.
export function manifest(): PluginPackageV2 {
  return { ...structuredClone(sample), schema: "codepuppy.plugin-package.v2", id: "claude-code:superpowers",
    ownership: { authored: "obra", curated: true, distributed: "codepuppy", supportTier: "curated" },
    requires: { kernelRevision: KERNEL_REVISION }, risk: { hostCode: false } } as PluginPackageV2
}
