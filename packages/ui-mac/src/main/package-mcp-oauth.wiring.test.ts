import { expect, test } from "bun:test"
import { mkdtempSync, rmSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { catalogFixture, catalogWithPackages, producerArchive } from "../../test-fixtures/catalog-v2/fixture"
import { packageStoreFixture } from "../../test-component/package-store-fixture"
import { installDesktopPackageV1, readPackageAuthorizationV1, type PackageAdmissionDeps } from "./package-admission"
import { installedPackages } from "./packages-store/queries"
import { PACKAGE_MCP_OAUTH_REASON_CODES_V1, PACKAGE_MCP_OAUTH_RETRYABLE_REASONS_V1 } from "../shared/package-mcp-oauth"

test("OAuth status vocabulary keeps retryable and terminal states distinct", () => {
  expect(PACKAGE_MCP_OAUTH_REASON_CODES_V1.filter(code => !PACKAGE_MCP_OAUTH_RETRYABLE_REASONS_V1.includes(code) && code !== "mcp-oauth-ready")).toEqual(["mcp-oauth-profile-invalid"])
})

test("V2 content with an optional login installs on without authorizing, and its account status comes from the engine", async () => {
  const directory = mkdtempSync(join(tmpdir(), "oauth-v2-"))
  const userData = join(directory, "user-data")
  const ledger = packageStoreFixture(userData)
  try {
    const manifest = catalogFixture().usable.find(item => item.manifest.id === "package:supabase")!.manifest
    let additions = 0
    const reads: string[] = []
    const deps: PackageAdmissionDeps = { root: () => ledger.paths.engine, userDataPath: userData,
      loadVerifiedCatalog: async () => ({ source: "remote", catalog: catalogWithPackages(manifest), snapshotDigest: "a".repeat(64) }),
      fetchAsset: producerArchive, advisoryGate: () => ({ allowed: true }),
      mcpOauthEngine: { add: async () => { additions++; return { ok: false, reason: "install must not authorize" } }, read: async name => { reads.push(name); return { ok: true, authenticated: true, status: "connected" } } },
    }
    expect(await installDesktopPackageV1(manifest.id, deps)).not.toHaveProperty("installedDisabled")
    expect(additions).toBe(0)
    expect(installedPackages()[0]!.enabled).toBe(true)
    expect(await readPackageAuthorizationV1(manifest.id, deps)).toMatchObject({ ok: true, items: [{ kind: "mcp-oauth", authenticated: true, serviceName: "supabase" }] })
    expect(reads).toEqual(["supabase"])
    expect(await readPackageAuthorizationV1(manifest.id, { ...deps, mcpOauthEngine: undefined })).toMatchObject({ ok: true, items: [{ kind: "mcp-oauth", authenticated: false, status: "unavailable" }] })
  } finally { await ledger.close(); rmSync(directory, { recursive: true, force: true }) }
})
