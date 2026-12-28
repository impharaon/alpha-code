import { expect, test } from "bun:test"
import { spawnSync } from "node:child_process"
import { createRequire } from "node:module"
import { dirname, join, resolve } from "node:path"
import { tmpdir, homedir } from "node:os"
import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs"
import { packageManagerScannerCode } from "../../../ext/scripts/package-manager-build"
import { CONNECTOR_LAUNCHER_BUILD_DIR } from "../../../ext/host/shared/connector-launchers-manifest"
import { fileWorkerLaunch, withLocalReach } from "../../../ext/host/main/execution-spawn-floor"
import { ProcessFenceError } from "../../../ext/host/main/process-fence-apply"
import { renderProcessFenceProfile, resolveEngineRoots } from "../../../ext/host/main/process-fence-profile"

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
          timeout: 120_000,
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

// #2000, DESIGN-connector-local-reach §4.3 (real sandbox-exec, the rendered production profile): a connector launch granted
// its reach — a loopback port and a local socket — reaches them, and so do the processes it starts; the same launch cannot
// reach another port or socket, and an ordinary command spawned by the same engine — without the grant, with a consumed one,
// or with one issued for another command — cannot reach either. Docker's socket, when this Mac has one, stays refused to both.
test.skipIf(process.platform !== "darwin")(
  "a connector's reach grant opens its port and socket to that launch only",
  async () => {
    const scratch = realpathSync(mkdtempSync(join(tmpdir(), "cp-reach-")))
    const require = createRequire(import.meta.url)
    const pkg = dirname(require.resolve("electron/package.json"))
    const electron = join(pkg, "dist", readFileSync(join(pkg, "path.txt"), "utf8").trim())
    const built = await Bun.build({
      entrypoints: [resolve(import.meta.dir, "../../test-fixtures/process-fence/local-reach-driver.ts")],
      outdir: scratch,
      naming: "[name].js",
      target: "node",
      format: "esm",
    })
    expect(built.success, String(built.logs)).toBe(true)
    const profile = renderProcessFenceProfile({
      workspaces: [scratch],
      codepuppyGlobalRoot: join(scratch, "global"),
      userDataPath: scratch,
      stateHome: scratch,
      roots: resolveEngineRoots({}, homedir()),
      egressProxyPort: 4443,
      homebrewFence: [],
      configFence: [],
      credentialStores: [],
    })
    const docker = [join(homedir(), ".docker/run/docker.sock")].find((path) => existsSync(path))
    try {
      const run = spawnSync(electron, [join(scratch, "local-reach-driver.js")], {
        cwd: scratch,
        env: { ...process.env, ELECTRON_RUN_AS_NODE: "1" },
        input: JSON.stringify({ profile, scratch, ...(docker ? { docker } : {}) }),
        encoding: "utf8",
        timeout: 120_000,
      })
      expect(run.status, run.stdout + run.stderr).toBe(0)
      const seen = JSON.parse(run.stdout.trim().split("\n").at(-1)!)
      expect({ ...seen, dockerUnfenced: undefined, dockerFromCommand: undefined, dockerFromConnector: undefined }).toEqual({
        listening: ["connected", "connected", "connected", "connected"],
        connector: "connected",
        connectorChild: "connected",
        connectorOtherPort: "EPERM",
        connectorSocket: "connected",
        connectorOtherSocket: "EPERM",
        command: "EPERM",
        commandSocket: "EPERM",
        replayed: "EPERM",
        otherCommand: "EPERM",
      })
      // The assistant's shell and a connector granted another socket: Docker's socket is refused although it answers unfenced.
      if (docker && seen.dockerUnfenced === "connected") expect([seen.dockerFromCommand, seen.dockerFromConnector]).toEqual(["EPERM", "EPERM"])
    } finally {
      rmSync(scratch, { recursive: true, force: true })
    }
  },
  120_000,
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
        resolve(import.meta.dir, "../../../ext/host/main/execution-file-worker.ts"),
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
        timeout: 120_000,
      })
      expect(run.status, run.stdout + run.stderr).toBe(0)
      expect(run.stdout.trim().endsWith("execution host verified")).toBe(true)
    } finally {
      rmSync(scratch, { recursive: true, force: true })
      rmSync(outside, { recursive: true, force: true })
    }
  },
  120_000,
)

// #1891: the packaged sidecar runs in the Electron helper with the runAsNode fuse off, so process.execPath is never a Node.
// The driver runs on a bundled Node launcher and replaces process.execPath with a binary that exits 6; `worker` is the
// file worker that launcher runs (Bun-built here, the package's unpacked one in the packaged case).
async function driveFloorOnBundledNode(input: { node: string; worker?: string }) {
  const scratch = realpathSync(mkdtempSync(join(tmpdir(), "codepuppy-floor-node-")))
  const outside = realpathSync(mkdtempSync("/private/var/tmp/codepuppy-floor-node-"))
  const inside = join(scratch, "inside")
  mkdirSync(inside)
  const notNode = join(scratch, "not-node")
  writeFileSync(notNode, "#!/bin/sh\nexit 6\n")
  chmodSync(notNode, 0o755)
  const require = createRequire(import.meta.url)
  const pty = require.resolve("@lydell/node-pty")
  const built = await Bun.build({
    entrypoints: [
      resolve(import.meta.dir, "../../test-fixtures/process-fence/spawn-floor-driver.ts"),
      ...(input.worker ? [] : [resolve(import.meta.dir, "../../../ext/host/main/execution-file-worker.ts")]),
    ],
    outdir: scratch,
    naming: "[name].js",
    target: "node",
    format: "esm",
  })
  expect(built.success, String(built.logs)).toBe(true)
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
  const env: NodeJS.ProcessEnv = { ...process.env, OPENCODE_NODE_PTY_PATH: pty }
  delete env.ELECTRON_RUN_AS_NODE
  const drive = (floorNode: string | undefined) =>
    spawnSync(input.node, [join(scratch, "spawn-floor-driver.js")], {
      cwd: inside,
      env,
      input: JSON.stringify({
        profile,
        inside,
        outside,
        pty,
        arm: "fenced",
        fork: resolve(import.meta.dir, "../../test-fixtures/process-fence/spawn-floor-fork.cjs"),
        node: input.node,
        nodeExecutable: floorNode,
        fakeExecPath: notNode,
        worker: input.worker ?? join(scratch, "execution-file-worker.js"),
      }),
      encoding: "utf8",
      timeout: 120_000,
    })
  try {
    // Control: the same driver without the launcher reaches the non-Node execPath, and the floor refuses to install.
    const control = drive(undefined)
    expect(control.status).not.toBe(0)
    expect(control.stderr).toContain("sandbox_init failed (rc=6)")

    const run = drive(input.node)
    expect(run.status, run.stdout + run.stderr).toBe(0)
    const output = JSON.parse(run.stdout.trim())
    expect(output.records[outside + "/fork"]).toEqual({ result: "EPERM", electronNode: false })
    expect(output.records[outside + "/pty"].wrappers).toBe(1)
    for (const name of ["spawn", "spawnSync", "shell", "execFile", "execFileSync", "exec", "execSync", "fork", "pty"]) {
      expect(existsSync(join(inside, name)), name).toBe(true)
      expect(existsSync(join(outside, name)), name).toBe(false)
    }
    expect(output.records.worker).toEqual({ inside: "landed", outside: "EPERM" })
    expect(readFileSync(join(inside, "worker"), "utf8")).toBe("probe")
  } finally {
    rmSync(scratch, { recursive: true, force: true })
    rmSync(outside, { recursive: true, force: true })
  }
}

test.skipIf(process.platform !== "darwin")(
  "with the bundled Node launcher the floor never runs process.execPath: probe, every primitive, fork and the file worker",
  async () => {
    const node = resolve(import.meta.dir, "../../../ext", CONNECTOR_LAUNCHER_BUILD_DIR, "mac-arm64", "node/bin/node")
    expect(existsSync(node), "run bin/setup (scripts/native-prepare.sh prebuilds the connector launchers)").toBe(true)
    await driveFloorOnBundledNode({ node })
  },
  120_000,
)

// Packaging gate PR leg (scripts/packaging-gate.ts) only: the freshly packaged app. Its runAsNode fuse is off, and the
// production floor and file client run its own Node launcher on its own unpacked worker under sandbox-exec.
test.skipIf(!process.env.CODEPUPPY_TEST_PACKAGED_APP)(
  "packaged app: runAsNode stays off and the bundled Node runs the unpacked file worker inside the fence",
  async () => {
    const app = process.env.CODEPUPPY_TEST_PACKAGED_APP!
    const resources = join(app, "Contents/Resources")
    const require = createRequire(import.meta.url)
    const builder = createRequire(require.resolve("electron-builder/package.json"))
    const fuses = createRequire(builder.resolve("app-builder-lib/package.json"))("@electron/fuses") as {
      getCurrentFuseWire(app: string): Promise<Record<number, number>>
      FuseV1Options: { RunAsNode: number }
    }
    // Fuse wire bytes are ASCII: "0" (48) is disabled.
    expect((await fuses.getCurrentFuseWire(app))[fuses.FuseV1Options.RunAsNode]).toBe("0".charCodeAt(0))
    const launch = fileWorkerLaunch(
      join(resources, "app.asar/out/main/execution-file-worker.js"),
      join(resources, "connector-launchers/node/bin/node"),
    )
    expect(existsSync(launch.workerFile), launch.workerFile).toBe(true)
    await driveFloorOnBundledNode({ node: launch.nodeExecutable!, worker: launch.workerFile })
  },
  120_000,
)

test("a worker inside app.asar runs from app.asar.unpacked on the bundled Node, and refuses to start without it", () => {
  const packaged = "/Applications/Code Puppy.app/Contents/Resources/app.asar/out/main/execution-file-worker.js"
  const node = "/Applications/Code Puppy.app/Contents/Resources/connector-launchers/node/bin/node"
  expect(fileWorkerLaunch(packaged, node)).toEqual({
    workerFile: "/Applications/Code Puppy.app/Contents/Resources/app.asar.unpacked/out/main/execution-file-worker.js",
    nodeExecutable: node,
  })
  expect(() => fileWorkerLaunch(packaged, undefined)).toThrow(ProcessFenceError)
  expect(() => fileWorkerLaunch(packaged, undefined)).toThrow("bundled Node launcher missing from bootstrap in packaged build")
  // An unpacked tree keeps its worker and may fall back to the Electron binary in Node mode.
  expect(fileWorkerLaunch("/repo/packages/ui-mac/out/main/execution-file-worker.js", undefined)).toEqual({
    workerFile: "/repo/packages/ui-mac/out/main/execution-file-worker.js",
    nodeExecutable: undefined,
  })
})

// DESIGN-connector-local-reach §4.3: the rendered allow lines are exactly the reach (P-13's socket form), and a reach the caller
// should never have issued is refused rather than rendered.
test("withLocalReach appends one allow line per port and socket, and refuses an empty or malformed reach", () => {
  expect(withLocalReach("(version 1)", { loopbackPorts: [63125], unixSockets: ["/private/tmp/app.sock"] }).split("\n")).toEqual([
    "(version 1)",
    '(allow network-outbound (remote ip "localhost:63125"))',
    '(allow network-outbound (remote unix-socket (path-literal "/private/tmp/app.sock")))',
  ])
  for (const reach of [
    { loopbackPorts: [], unixSockets: [] },
    { loopbackPorts: [0], unixSockets: [] },
    { loopbackPorts: [65536], unixSockets: [] },
    { loopbackPorts: [], unixSockets: ["relative.sock"] },
    { loopbackPorts: [], unixSockets: ['/tmp/a")) (allow default) ((x "'] },
    { loopbackPorts: [], unixSockets: ["/tmp/a\nb"] },
  ])
    expect(() => withLocalReach("(version 1)", reach), JSON.stringify(reach)).toThrow(ProcessFenceError)
})
