import { expect, test } from "bun:test"
import { spawnSync } from "node:child_process"
import { createRequire } from "node:module"
import { dirname, join, resolve } from "node:path"
import { tmpdir, homedir } from "node:os"
import { mkdtemp, readFile, realpath, rm, writeFile } from "node:fs/promises"
import { renderProcessFenceProfile, resolveEngineRoots } from "./process-fence-profile"

test.skipIf(process.platform !== "darwin")(
  "file workers enforce kernel reads and writes, preserve metadata and errno, and drain the previous revision",
  async () => {
    const scratch = await realpath(await mkdtemp(join(tmpdir(), "codepuppy-files-")))
    const outside = await realpath(await mkdtemp("/private/var/tmp/codepuppy-files-"))
    const require = createRequire(import.meta.url)
    const pkg = dirname(require.resolve("electron/package.json"))
    const electron = join(pkg, "dist", (await readFile(join(pkg, "path.txt"), "utf8")).trim())
    const built = await Bun.build({
      entrypoints: [resolve(import.meta.dir, "execution-file-worker.ts")],
      outdir: scratch,
      target: "node",
      format: "esm",
    })
    expect(built.success).toBe(true)
    const credential = join(scratch, "credential-fixture")
    const protectedFile = join(scratch, "protected-config")
    await writeFile(credential, "synthetic credential fixture")
    await writeFile(protectedFile, "protected")
    const profile = (workspaces: string[]) =>
      renderProcessFenceProfile({
        workspaces,
        codepuppyGlobalRoot: join(scratch, "global"),
        userDataPath: scratch,
        stateHome: scratch,
        roots: resolveEngineRoots({}, homedir()),
        egressProxyPort: 4443,
        homebrewFence: [],
        configFence: [{ kind: "literal", path: protectedFile }],
        credentialStores: [{ kind: "literal", path: credential }],
      })
    try {
      const driver = await Bun.build({
        entrypoints: [resolve(import.meta.dir, "../../test-fixtures/process-fence/file-worker-driver.ts")],
        outdir: scratch,
        target: "node",
        format: "esm",
      })
      expect(driver.success).toBe(true)
      const result = spawnSync(electron, [join(scratch, "file-worker-driver.js")], {
        env: { ...process.env, ELECTRON_RUN_AS_NODE: "1" },
        input: JSON.stringify({
          scratch,
          outside,
          credential,
          protectedFile,
          profile: profile([]),
          revision: profile([outside]),
        }),
        encoding: "utf8",
        timeout: 15_000,
      })
      expect(result.status, result.stderr).toBe(0)
      expect(result.stdout.trim()).toBe("file worker verified")
    } finally {
      await rm(scratch, { recursive: true, force: true })
      await rm(outside, { recursive: true, force: true })
    }
  },
  20_000,
)
