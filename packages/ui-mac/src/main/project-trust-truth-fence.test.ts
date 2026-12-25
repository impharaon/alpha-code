import { afterAll, beforeAll, describe, expect, test } from "bun:test"
import { spawnSync } from "node:child_process"
import { existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs"
import { homedir } from "node:os"
import { join } from "node:path"
import { publishTestBootstrap, unpublishTestBootstrap } from "../../test-component/codepuppy-bootstrap-fixture"
import { SANDBOX_EXEC } from "./process-fence-compile"
import { configFenceLocations, renderProcessFenceProfile, resolveEngineRoots } from "../../../ext/host/main/process-fence-profile"
import { projectTrustIdentity, readProjectTrustEntry } from "../../../ext/host/main/project-trust-truth"
import { recordProjectTrustDecision } from "./project-trust-truth-write"
import { initializePackagesStore, closePackagesStore } from "./packages-store/service"
import { layoutPaths } from "../../../ext/host/main/user-data-layout"

const sandbox = process.platform === "darwin" && existsSync(SANDBOX_EXEC) ? describe : describe.skip
// Integration: actual production profile and libsandbox; the shared state CF now protects trust's ledger and snapshot.
sandbox("project consent ledger and snapshot are protected from the engine", () => {
  let scratch: string, userData: string, workspace: string, profile: string
  beforeAll(() => {
    scratch = realpathSync(mkdtempSync(join(homedir(), ".codepuppy-trust-fence-")))
    userData = join(scratch, "userData")
    workspace = join(scratch, "workspace")
    mkdirSync(workspace)
    const paths = layoutPaths(userData)
    publishTestBootstrap({ globalRoot: paths.engine, userData, runtimeSnapshot: paths.runtimeSnapshot })
    initializePackagesStore(userData, join(scratch, "engine-data"), () => {})
    const config = { userDataPath: userData, appStateRoot: paths.state, codepuppyGlobalRoot: paths.engine, engineConfigDirectory: paths.engineGlobal, standaloneConfigDirectory: join(scratch, "standalone"), configHome: join(scratch, "config"), home: homedir(), dataHome: join(scratch, "engine-data") }
    profile = join(scratch, "fence.sb")
    writeFileSync(profile, renderProcessFenceProfile({ workspaces: [workspace], codepuppyGlobalRoot: paths.engine, userDataPath: userData, stateHome: userData, roots: resolveEngineRoots({}, homedir()), egressProxyPort: 4443, configFence: configFenceLocations(config), homebrewFence: [], credentialStores: [] }))
  })
  afterAll(async () => { await closePackagesStore(); unpublishTestBootstrap(); rmSync(scratch, { recursive: true, force: true }) })
  const attempt = (script: string) => {
    const result = spawnSync(SANDBOX_EXEC, ["-f", profile, "/bin/sh", "-c", script], { encoding: "utf8", timeout: 120_000 })
    if (result.error) throw result.error
    return result
  }

  test("the engine cannot overwrite, unlink or replace either trust source; ordinary userData remains writable", async () => {
    const identity = projectTrustIdentity(workspace)!
    expect(await recordProjectTrustDecision(identity, true, "2026-11-13T00:00:00.000Z", () => {})).toEqual({ ok: true })
    const paths = layoutPaths(userData)
    for (const file of [paths.packagesDb, paths.runtimeSnapshot]) {
      const before = readFileSync(file)
      for (const script of [`printf x > "${file}"`, `rm "${file}"`, `printf x > "${userData}/forged" && mv "${userData}/forged" "${file}"`]) {
        const result = attempt(script)
        expect(result.status).not.toBe(0)
        expect(result.stderr).toContain("Operation not permitted")
        expect(readFileSync(file)).toEqual(before)
      }
    }
    expect(attempt(`printf x > "${userData}/ordinary"`).status).toBe(0)
    expect(readFileSync(join(userData, "ordinary"), "utf8")).toBe("x")
    expect(readProjectTrustEntry(identity)?.granted).toBe(true)
  })
})
