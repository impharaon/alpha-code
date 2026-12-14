import { expect, test } from "bun:test"
import { GATED_WRITE_CHANNELS, HUB_READ_CHANNELS, LOCAL_PACKAGE_READ_CHANNELS } from "./ext-write-channels"

test("package write channels name every supported main-owned operation", () => {
  expect(GATED_WRITE_CHANNELS).toEqual({ hostCodeRecover: "ext-host-code-recover", hostCodeConfirm: "ext-host-code-confirm", installCatalog: "ext-install-catalog", installPackage: "ext-install-package", installFromSource: "ext-install-from-source", setPackageState: "ext-set-package-state", setNativeSourceState: "ext-set-native-source-state", savePackageSecrets: "ext-save-package-secrets", uninstallV2: "ext-uninstall-v2", uninstallPackage: "ext-uninstall-package", setInstallState: "ext-set-install-state", removeMcpLegacy: "ext-remove-mcp", persistMcp: "ext-persist-mcp", importAgentConfirm: "ext-import-agent-confirm", reloadRequest: "ext-reload-request" })
})

test("read channels retain source preparation, installed state and hub queries", () => {
  expect(HUB_READ_CHANNELS).toEqual({ hubView: "ext-hub-view", hubRequest: "ext-hub-request", sourcesSearch: "ext-sources-search" })
  expect(LOCAL_PACKAGE_READ_CHANNELS).toEqual({ preparePluginSource: "ext-prepare-plugin-source", listInstalledPackages: "ext-installed-packages", listNativeSources: "ext-native-sources", checkPackageUpdates: "ext-check-package-updates", preflightPackageSource: "ext-preflight-package-source", entityDetail: "ext-entity-detail" })
})

test("read and write channel names are distinct", () => {
  const names = [...Object.values(GATED_WRITE_CHANNELS), ...Object.values(HUB_READ_CHANNELS), ...Object.values(LOCAL_PACKAGE_READ_CHANNELS)]
  expect(new Set(names).size).toBe(names.length)
})
