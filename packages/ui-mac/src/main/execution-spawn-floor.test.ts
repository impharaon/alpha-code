import { expect, test } from "bun:test"
import { spawnSync } from "node:child_process"
import { createRequire } from "node:module"
import { dirname, join, resolve } from "node:path"
import { tmpdir, homedir } from "node:os"
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs"
import { packageManagerScannerCode } from "../../scripts/package-manager-build"
import { renderProcessFenceProfile, resolveEngineRoots } from "./process-fence-profile"

test.skipIf(process.platform !== "darwin")(
  "Electron spawn floor fences every primitive and PTY once while consuming interactive grants",
  async () => {
    const scratch = mkdtempSync(join(tmpdir(), "codepuppy-floor-"))
    const outside = realpathSync(mkdtempSync("/private/var/tmp/codepuppy-floor-"))
    const inside = join(scratch, "inside")
    mkdirSync(inside)
    const require = createRequire(import.meta.url)
    const pkg = dirname(require.resolve("electron/package.json"))
    const electron = join(pkg, "dist", readFileSync(join(pkg, "path.txt"), "utf8").trim())
    const pty = require.resolve("@lydell/node-pty")
    const driver = resolve(import.meta.dir, "../../test-fixtures/process-fence/spawn-floor-driver.ts")
    const built = await Bun.build({
      entrypoints: [driver],
      outdir: scratch,
      naming: "[name].js",
      target: "node",
      format: "esm",
    })
    expect(built.success).toBe(true)
    const profile = renderProcessFenceProfile({
      workspaces: [inside],
      codepuppyGlobalRoot: join(scratch, "global"),
      userDataPath: scratch,
      stateHome: scratch,
      roots: resolveEngineRoots({}, homedir()),
      egressProxyPort: 4443,
      homebrewFence: [],
      configFence: [],
      credentialStores: [],
    })
    try {
      for (const arm of ["bare", "fenced"] as const) {
        const run = spawnSync(electron, [join(scratch, "spawn-floor-driver.js")], {
          cwd: inside,
          env: { ...process.env, ELECTRON_RUN_AS_NODE: "1", OPENCODE_NODE_PTY_PATH: pty },
          input: JSON.stringify({
            profile,
            inside,
            outside,
            pty,
            arm,
            fork: resolve(import.meta.dir, "../../test-fixtures/process-fence/spawn-floor-fork.cjs"),
          }),
          encoding: "utf8",
          timeout: 20_000,
        })
        expect(run.status, run.stdout + run.stderr).toBe(0)
        const output = JSON.parse(run.stdout.trim())
        expect(output.ptySameModule).toBe(true)
        expect(output.records[outside + "/fork"]).toEqual({
          result: arm === "bare" ? "landed" : "EPERM",
          electronNode: true,
        })
        expect(output.records[outside + "/pty"].wrappers).toBe(arm === "bare" ? 0 : 1)
        const names = ["spawn", "spawnSync", "shell", "execFile", "execFileSync", "exec", "execSync", "fork", "pty"]
        for (const name of names) {
          expect(existsSync(join(inside, name)), name).toBe(true)
          expect(existsSync(join(outside, name)), name).toBe(arm === "bare")
        }
        if (arm === "fenced") {
          expect(output.records.interactive).toBe("unset")
          expect(output.records.replay).toContain("Operation not permitted")
          expect(existsSync(join(outside, "interactive"))).toBe(true)
          expect(existsSync(join(outside, "replay"))).toBe(false)
        }
        for (const file of readdirSync(outside)) rmSync(join(outside, file))
      }
    } finally {
      rmSync(scratch, { recursive: true, force: true })
      rmSync(outside, { recursive: true, force: true })
    }
  },
)

// Production host + main authorization + real Node children, isolated from the test runner's process globals.
test.skipIf(process.platform !== "darwin")(
  "the execution host authenticates unfencing, restores only interactive proxies, and revises new processes without killing existing ones",
  async () => {
    const scratch = realpathSync(mkdtempSync(join(tmpdir(), "codepuppy-host-")))
    const outside = realpathSync(mkdtempSync("/private/var/tmp/codepuppy-host-"))
    const require = createRequire(import.meta.url)
    const pkg = dirname(require.resolve("electron/package.json"))
    const electron = join(pkg, "dist", readFileSync(join(pkg, "path.txt"), "utf8").trim())
    const built = await Bun.build({
      entrypoints: [
        resolve(import.meta.dir, "../../test-fixtures/process-fence/execution-host-driver.ts"),
        resolve(import.meta.dir, "execution-file-worker.ts"),
      ],
      outdir: scratch,
      naming: "[name].js",
      target: "node",
      format: "esm",
      plugins: [
        {
          name: "production-shell-scanner",
          setup(build) {
            build.onResolve({ filter: /^jsonc-parser$/ }, () => ({
              path: require.resolve("jsonc-parser"),
              external: true,
            }))
            build.onResolve({ filter: /^virtual:codepuppy-shell-scan$/ }, () => ({
              path: "scanner",
              namespace: "scanner",
            }))
            build.onLoad({ filter: /.*/, namespace: "scanner" }, () => ({
              contents: packageManagerScannerCode(),
              loader: "ts",
            }))
          },
        },
      ],
    })
    expect(built.success).toBe(true)
    const credential = join(scratch, "registered-credential-fixture")
    writeFileSync(credential, "synthetic-c1-fixture")
    const profile = (workspaces: string[]) =>
      renderProcessFenceProfile({
        workspaces,
        codepuppyGlobalRoot: join(scratch, "global"),
        userDataPath: scratch,
        stateHome: scratch,
        roots: resolveEngineRoots({}, homedir()),
        egressProxyPort: 4443,
        homebrewFence: [],
        configFence: [],
        credentialStores: [{ kind: "literal", path: credential }],
      })
    try {
      const run = spawnSync(electron, [join(scratch, "execution-host-driver.js")], {
        cwd: scratch,
        env: {
          ...process.env,
          ELECTRON_RUN_AS_NODE: "1",
          HTTP_PROXY: "http://strategy.invalid:8081",
          HTTPS_PROXY: "http://strategy.invalid:8081",
        },
        input: JSON.stringify({ scratch, outside, credential, pty: require.resolve("@lydell/node-pty"), profile: profile([]), revision: profile([outside]) }),
        encoding: "utf8",
        timeout: 20_000,
      })
      expect(run.status, run.stdout + run.stderr).toBe(0)
      expect(run.stdout.trim().endsWith("execution host verified")).toBe(true)
    } finally {
      rmSync(scratch, { recursive: true, force: true })
      rmSync(outside, { recursive: true, force: true })
    }
  },
  25_000,
)
