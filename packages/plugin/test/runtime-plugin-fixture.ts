// north-star:codepuppy-owned — explicit grants for local embedded-engine test plugins.
import { realpathSync } from "node:fs"
import { bindRuntimePluginHost, bindRuntimePluginPolicy, createRuntimePluginHost } from "../src/codepuppy-runtime-plugins"
import type { RuntimePluginPackage } from "@opencode/schema/codepuppy-runtime-plugins"

// Test main authority: only explicitly registered local fixtures receive a grant. Unknown targets still fail closed.
const packages: RuntimePluginPackage[] = []
bindRuntimePluginHost(createRuntimePluginHost({
  purpose: "interactive",
  snapshot: { packages, projectTrust: [] },
  begin: async () => ({ ok: true, attemptId: crypto.randomUUID() }),
  settle: async () => {},
}))

export function registerRuntimePluginFixture(target: string, directory?: string) {
  const sourceKey = realpathSync(target)
  if (directory) bindRuntimePluginPolicy(directory, () => true)
  if (packages.some(pkg => pkg.packageId === "fixture:" + sourceKey)) return
  packages.push({
    packageId: "fixture:" + sourceKey,
    scope: "global",
    grants: ["host-code"],
    entries: [{
      entry: { id: sourceKey, kind: "opencode-plugin" },
      enabled: true,
      tripped: false,
      hostCode: { materialization: "link", sourceKey, policyResources: [target, sourceKey] },
    }],
  })
}
