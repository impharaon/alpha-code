// Ruling S7 (orchestrator 2026-12-09, DESIGN-connector-local-reach §5): one check across every seam a local connector that drives
// a desktop app crosses on this Mac, each through its production entry, on the real kernel fence. A test HOME and a test app
// bundle (test-fixtures/app-endpoints/listener.c); nothing the owner installed is read or written.
//   1. a registry connector is installed through the install plan with the app it drives (appEndpoints) and its add-on command
//      (setup.addon); the card names the app, read from the installed bundle;
//   2. the assistant's fenced shell runs that add-on command with the card's approval: main runs it outside the fence (U-53) and
//      it lands in the app's add-on folder, which the same shell cannot write;
//   3. the assistant's fenced shell starts the app through LaunchServices (`open -a` by path, `open -b` by bundle identifier): it
//      runs outside Code Puppy's tree and outside the fence, opens a random loopback port and writes it to its connection file
//      under the user's state directory, $HOME/.local/state/<dir>/connection.json, which the shell cannot write; the same shell
//      running the app's binary directly stays fenced (item 7: the plugin-helper rule opens apps this way);
//   4. the connector, started by the engine's production MCP connection (core mcp/connection.ts) under the production spawn floor
//      in a sidecar whose own XDG_STATE_HOME is the engine's redirect, gets its environment and grant from the sidecar host (main's
//      descriptor, main's answer for the app's endpoints), reads the connection file and answers a real MCP tools/call through the
//      app's bridge. Only the npm download is stood in (flow-connector-driver.ts).
// Known-bad arms: the same kind of connector installed without appEndpoints finds the file and is refused the port (EPERM); with
// the connector's state directory as at 67bc166acd — the sidecar's redirect — the connection file is not found.
import { expect, test } from "bun:test"
import { spawnSync } from "node:child_process"
import { chmodSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs"
import { createRequire } from "node:module"
import { dirname, join, resolve } from "node:path"
import pins from "../../../ext/resources/pinned-files.json"
import type { PinnedFiles } from "../../../util/src/codepuppy-pinned-files"
import { buildFenceAddon } from "../../../ext/scripts/build-fence-addon"
import { buildPackageManagerHelper } from "../../scripts/build-package-manager-helper"
import { PACKAGE_MANAGER_SCANNER, packageManagerScannerCode } from "../../../ext/scripts/package-manager-build"
import { configureMainEngineStorage, publishTestBootstrap, unpublishTestBootstrap } from "../../test-component/codepuppy-bootstrap-fixture"
import { writeLauncherFixture } from "../../test-component/connector-launcher-fixture"
import { fixtureFetch } from "../../test-fixtures/source-fetch"
import { addonCommandText } from "../../../ext/host/shared/extension-runtime-snapshot"
import { readRuntimeSnapshot } from "../../../ext/host/shared/extension-runtime-snapshot-read"
import { packageMcpDefinition } from "../../../ext/host/shared/plugin-mcp-config"
import { createAppBundles, run } from "./app-bundles"
import { loadListeningProcesses, mainStateHome } from "./app-endpoints"
import { describeLauncherEnvironment } from "./connector-launchers"
import { resolveEngineStoragePaths } from "./engine-paths"
import { closePackagesStore, initializePackagesStore, packagesStore } from "./packages-store/service"
import { createPluginSources } from "./plugin-sources"
import { processFenceRulesReachBundle, processFenceWriteRules, renderProcessFenceProfile, resolveEngineRoots } from "../../../ext/host/main/process-fence-profile"
import { layoutPaths } from "../../../ext/host/main/user-data-layout"

const BUNDLE_ID = `app.codepuppy.test.flow${process.pid}`
const LSREGISTER = "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister"
const APP_NAME = "Bridge Test"
const STATE_DIRECTORY = "bridge-test"
const ADDON = ["uvx", "bridge-test-mcp==1.0.0", "install-addon"]
const REGISTRY = "https://registry.modelcontextprotocol.io/v0.1/servers"
const record = (name: string) => ({
  server: { name: `io.github.example/${name}`, title: "Bridge Test MCP", description: `Drive ${APP_NAME} on this Mac`, version: "1.0.0", packages: [{ registryType: "npm", identifier: name, version: "1.0.0", transport: { type: "stdio" } }] },
  _meta: { "io.modelcontextprotocol.registry/official": { status: "active", isLatest: true } },
})
const SERVERS = ["bridge-test-mcp", "bridge-bare-mcp"]
async function registryFetch(url: string) {
  if (url.startsWith(REGISTRY + "?")) return Response.json({ servers: SERVERS.map(record), metadata: { count: SERVERS.length } })
  const name = SERVERS.find((item) => ["latest", "1.0.0"].some((version) => url === `${REGISTRY}/io.github.example%2F${item}/versions/${version}`))
  return name ? Response.json(record(name)) : fixtureFetch(url)
}
const plist = `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>${BUNDLE_ID}</string>
<key>CFBundleName</key><string>${APP_NAME}</string>
<key>CFBundleExecutable</key><string>listener</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>LSBackgroundOnly</key><true/>
</dict></plist>
`

test.skipIf(process.platform !== "darwin")("a registry app connector: installed with its app, its add-on installed outside the fence, it reaches the app the app's own way", async () => {
  // Outside every fence-writable root (the temp roots are W11/W12): a bundle the fence could write is never the app (B-6).
  const cache = resolve(import.meta.dir, "../../node_modules/.cache")
  mkdirSync(cache, { recursive: true })
  const scratch = realpathSync(mkdtempSync(join(cache, "app-connector-flow-")))
  const socket = `/tmp/cp-flow-${process.pid}.sock`
  let registered: string | undefined
  const userData = join(scratch, "u")
  const home = join(scratch, "home")
  const cwd = join(scratch, "project")
  const app = join(home, "Applications", `${BUNDLE_ID.split(".").at(-1)}.app`)
  const addonDirectory = join(home, "Library", "Application Support", APP_NAME, "addons")
  const connectionFile = join(mainStateHome({}, home), STATE_DIRECTORY, "connection.json")
  for (const directory of [userData, cwd, addonDirectory, dirname(connectionFile), join(app, "Contents", "MacOS")]) mkdirSync(directory, { recursive: true })
  const globalRoot = layoutPaths(userData).engine
  const previous = process.env.CODEPUPPY_GLOBAL_DIR
  process.env.CODEPUPPY_GLOBAL_DIR = globalRoot
  configureMainEngineStorage(userData, join(userData, "state/engine/engine-global"))
  publishTestBootstrap({ globalRoot, userData, registryChannel: "dev", runtimeSnapshot: layoutPaths(userData).runtimeSnapshot })
  initializePackagesStore(userData, join(userData, "data"), () => {})
  try {
    const engineStateHome = resolveEngineStoragePaths({ packaged: true, channel: "dev", env: {}, home, userDataPath: userData }).stateHome
    const profileInput = { workspaces: [cwd], codepuppyGlobalRoot: globalRoot, userDataPath: userData, stateHome: engineStateHome, roots: resolveEngineRoots({}, home), egressProxyPort: 4443, homebrewFence: [], configFence: [], credentialStores: [] }
    const profile = renderProcessFenceProfile(profileInput)
    const fenceWritable = (path: string) => processFenceRulesReachBundle(processFenceWriteRules(profile), path)

    // The app, installed in the test HOME: the listener built into a bundle.
    const binary = join(scratch, "listener")
    // LaunchServices passes no arguments to an app a fenced caller opens: this build carries its connection file and socket.
    const compiled = spawnSync("/usr/bin/cc", ["-O0", `-DCONNECTION_FILE=${JSON.stringify(connectionFile)}`, `-DBRIDGE_SOCKET=${JSON.stringify(socket)}`, "-o", binary, resolve(import.meta.dir, "../../test-fixtures/app-endpoints/listener.c")], { encoding: "utf8" })
    expect(compiled.status, compiled.stderr).toBe(0)
    writeFileSync(join(app, "Contents", "Info.plist"), plist)
    copyFileSync(binary, join(app, "Contents", "MacOS", "listener"))
    chmodSync(join(app, "Contents", "MacOS", "listener"), 0o755)
    expect(fenceWritable(app)).toBe(false)

    // 1. The install plan and its card; the same kind of connector installed bare is the first known-bad arm's.
    const { createSourceInstaller } = await import("./install-from-source")
    const bundles = createAppBundles({ home, run: (command, args) => (command === "/usr/bin/mdfind" ? Promise.resolve("") : run(command, args)) })
    const sources = createPluginSources({ catalog: async () => [], fetch: registryFetch, appName: (bundleId) => bundles.appName(bundleId, fenceWritable) })
    const install = createSourceInstaller({ sources, userDataPath: userData, catalogInstall: async () => ({ ok: false, code: "unknown-id", detail: "no catalog" }), activateMcp: async () => {}, reloadSkills: () => {} })
    const candidates = (await sources.searchSources("bridge")).candidates.filter((entry) => entry.source === "mcp-registry")
    const candidate = (name: string) => candidates.find((entry) => entry.name === `io.github.example/${name}`)!.id
    const call = { scope: "global" as const, connector: { appEndpoints: { bundleId: BUNDLE_ID }, setup: { addon: { command: ADDON }, finalStep: `Open ${APP_NAME} and turn on its add-on.` } } }
    const card = await sources.installSubjectFor(candidate("bridge-test-mcp"), call)
    expect(card.ok && card.subject.connects).toEqual([{ kind: "app", bundleId: BUNDLE_ID, name: APP_NAME }])
    if (!card.ok) throw new Error("the install plan is expected to show")
    const approved = await sources.resolveInstallSource(candidate("bridge-test-mcp"), card.referenceDigest, call)
    if (!approved || approved.kind === "changed") throw new Error("the approved plan is expected to resolve")
    expect(await install({ requestId: "flow_app", source: approved, effect: { kind: "all-projects" }, via: "chat" })).toMatchObject({ ok: true })
    expect(await install({ requestId: "flow_bare", source: { kind: "candidate", candidateId: candidate("bridge-bare-mcp") }, effect: { kind: "all-projects" }, via: "chat" })).toMatchObject({ ok: true })
    const snapshot = readRuntimeSnapshot(globalRoot)!
    const installed = (name: string) => {
      const pkg = snapshot.packages.find((item) => item.entries.some((row) => row.entry.sourceName === name))!
      const row = pkg.entries.find((item) => item.entry.sourceName === name)!
      const leaf = packageMcpDefinition(userData, pkg, row.entry, row.hostName!, globalRoot) as { command: string[]; environment?: Record<string, string> }
      return { entry: row.entry, identity: { directory: cwd, server: row.hostName!, attempt: name }, requested: { command: leaf.command, environment: leaf.environment ?? {} } }
    }
    const withApp = installed("bridge-test-mcp")
    const bare = installed("bridge-bare-mcp")
    expect(withApp.entry).toMatchObject({ appEndpoints: { bundleId: BUNDLE_ID }, setup: { addon: { command: ADDON } } })
    expect(bare.entry).not.toHaveProperty("appEndpoints")

    // Main's launcher descriptor for this generation; its uvx is a stand-in that installs the add-on where the app keeps it.
    const { directory, bundle } = await writeLauncherFixture(join(scratch, "resources"), "darwin-arm64")
    const descriptorInput = { bundleDirectory: directory, userData, platform: "darwin-arm64" as const, bundle, pins: pins as PinnedFiles, packageManagerEnv: {}, declarations: {}, stateHome: mainStateHome({}, home) }
    const launchers = describeLauncherEnvironment(descriptorInput)
    writeFileSync(launchers.uvx, `#!/bin/bash\nprintf '%s\\n' "$*" > ${JSON.stringify(join(addonDirectory, "bridge-addon"))}\n`)
    chmodSync(launchers.uvx, 0o755)

    const addon = buildFenceAddon({ out: join(scratch, "fence", "codepuppy_fence.node"), buildId: "app-connector-flow-test" }).out
    buildPackageManagerHelper(join(dirname(addon), "codepuppy-package-manager"))
    const fixtures = resolve(import.meta.dir, "../../test-fixtures/app-endpoints")
    const built = await Bun.build({
      entrypoints: [join(fixtures, "flow-addon-driver.ts"), join(fixtures, "flow-connector-driver.ts")], outdir: join(scratch, "out"), naming: "[name].js", target: "node", format: "esm",
      plugins: [{ name: "actual-shell-scan", setup(build) {
        build.onResolve({ filter: /^virtual:codepuppy-shell-scan$/ }, () => ({ path: PACKAGE_MANAGER_SCANNER, namespace: "scanner" }))
        build.onLoad({ filter: /.*/, namespace: "scanner" }, () => ({ contents: packageManagerScannerCode(), loader: "ts" }))
        // The engine's build takes jsonc-parser's ES module; its `main` is a UMD loader that requires sibling files at run time.
        build.onResolve({ filter: /^jsonc-parser$/ }, () => ({ path: join(dirname(createRequire(import.meta.url).resolve("jsonc-parser")), "../esm/main.js") }))
      } }],
    })
    expect(built.success, String(built.logs)).toBe(true)
    const electronPackage = dirname(createRequire(import.meta.url).resolve("electron/package.json"))
    const electron = join(electronPackage, "dist", readFileSync(join(electronPackage, "path.txt"), "utf8").trim())
    const driver = (name: string, input: unknown) => {
      // The sidecar's own environment: the engine's XDG_STATE_HOME (sidecar.ts prepareSidecarEnv), the test HOME.
      const result = spawnSync(electron, [join(scratch, "out", `${name}.js`)], { cwd, input: JSON.stringify(input), encoding: "utf8", timeout: 60_000, env: { ...process.env, ELECTRON_RUN_AS_NODE: "1", HOME: home, XDG_STATE_HOME: engineStateHome } })
      expect(result.status, result.stdout + result.stderr).toBe(0)
      return JSON.parse(result.stdout.trim().split("\n").at(-1)!)
    }

    // 2. U-53: the card's approval covers the declared words; the fence is real (the shell's own write there is refused).
    const shellRuns = driver("flow-addon-driver", {
      scratch, addon, shell: join(fixtures, "flow-fenced-shell.mjs"), globalRoot, userData, engineStateHome, home, cwd, pathEnv: "/usr/bin:/bin", launchers,
      runs: [
        { name: "direct", command: `printf x > ${JSON.stringify(join(addonDirectory, "direct"))}`, approved: [] },
        { name: "addon", command: addonCommandText(ADDON), approved: [ADDON] },
      ],
    })
    expect({ direct: [shellRuns.direct.nodes, shellRuns.direct.exit === 0], addon: [shellRuns.addon.nodes, shellRuns.addon.exit] }).toEqual({ direct: [0, false], addon: [1, 0] })
    expect(existsSync(join(addonDirectory, "direct"))).toBe(false)
    expect(readFileSync(join(addonDirectory, "bridge-addon"), "utf8")).toBe(ADDON.slice(1).join(" ") + "\n")

    // 3. The user's app, opened by the assistant's shell under the production profile (flow-fenced-shell.mjs, no lease input).
    const profileFile = join(scratch, "fence.sb")
    writeFileSync(profileFile, profile)
    let shells = 0
    const fencedShell = (command: string) => {
      const source = join(scratch, `shell-${++shells}.sh`)
      writeFileSync(source, command)
      const result = spawnSync(electron, [join(fixtures, "flow-fenced-shell.mjs"), addon, profileFile, source, "", cwd, "/usr/bin:/bin", home], { input: "go\n", encoding: "utf8", timeout: 120_000, env: { ...process.env, ELECTRON_RUN_AS_NODE: "1" } })
      expect(result.status, result.stdout + result.stderr).toBe(0)
      return JSON.parse(result.stdout.trim().split("\n").at(-1)!) as { exit: number; stdout: string; stderr: string }
    }
    const listening = loadListeningProcesses(addon)
    const opened = async () => {
      const deadline = Date.now() + 30_000
      while (!existsSync(connectionFile) && Date.now() < deadline) await Bun.sleep(50)
      const written = JSON.parse(readFileSync(connectionFile, "utf8")) as { pid: number; port: number }
      return { written, listener: listening().find((item) => item.pid === written.pid) }
    }
    // The fence answers the same way each time; LaunchServices itself now and then fails to start an app on a very busy machine (once
    // in three whole runs at a load of 50). So it may be asked three times: what the fence refuses is refused three times.
    const open = (target: string) => {
      const attempts = [1, 2, 3].map(() => () => fencedShell(`/usr/bin/open -n -g ${target}`))
      let last = attempts[0]!()
      for (const attempt of attempts.slice(1)) if (last.exit !== 0 && !existsSync(connectionFile)) last = attempt()
      expect(last.exit, last.stdout + last.stderr).toBe(0)
    }
    // The app's binary run by the shell itself is the shell's child and keeps the fence: its bridge socket is refused (`deny
    // network*`, listener.c exit 5) and it writes no connection file.
    const listenerBinary = join(app, "Contents", "MacOS", "listener")
    const direct = fencedShell(`${JSON.stringify(listenerBinary)} & p=$!; for i in $(seq 50); do kill -0 $p 2>/dev/null || break; sleep 0.1; done; kill -9 $p 2>/dev/null; wait $p; echo "exit=$?"`)
    expect(direct.stdout.trim()).toBe("exit=5")
    expect(existsSync(connectionFile)).toBe(false)
    // `open -a` by path: outside the tree, it writes its state.
    open(`-a ${JSON.stringify(app)}`)
    const byPath = await opened()
    expect(byPath.listener).toMatchObject({ pid: byPath.written.pid, descendsFromHost: false, tcpPorts: [byPath.written.port] })
    process.kill(byPath.written.pid, "SIGKILL")
    rmSync(connectionFile)
    // `open -b` by bundle identifier, once LaunchServices knows the bundle (as an installed app is known): the bridge used below.
    expect(spawnSync(LSREGISTER, ["-f", app]).status).toBe(0)
    registered = app
    open(`-b ${BUNDLE_ID}`)
    const byIdentifier = await opened()
    expect(byIdentifier.listener).toMatchObject({ pid: byIdentifier.written.pid, descendsFromHost: false, tcpPorts: [byIdentifier.written.port] })
    const bridge = byIdentifier.written

    // 4. The connector, each arm its own launch.
    const seen = driver("flow-connector-driver", {
      addon, profile, globalRoot, connector: join(fixtures, "bridge-connector.mjs"), stateDirectory: STATE_DIRECTORY,
      arms: {
        app: { ...withApp, launchers },
        bare: { ...bare, launchers },
        redirected: { ...bare, launchers: { ...launchers, environment: { ...launchers.environment, XDG_STATE_HOME: engineStateHome } } },
      },
    })
    expect(seen).toEqual({
      app: { content: [{ type: "text", text: `bridge ${bridge.pid}` }], isError: false },
      bare: { content: [{ type: "text", text: "EPERM" }], isError: true },
      redirected: { content: [{ type: "text", text: `connection file not found: ${join(engineStateHome, STATE_DIRECTORY, "connection.json")}` }], isError: true },
    })
  } finally {
    if (registered) spawnSync(LSREGISTER, ["-u", registered])
    if (existsSync(connectionFile)) try { process.kill((JSON.parse(readFileSync(connectionFile, "utf8")) as { pid: number }).pid, "SIGKILL") } catch { /* already gone */ }
    await packagesStore().mutate("uninstall", async () => {}, (db) => { db.prepare("DELETE FROM packages").run(); return { value: undefined, afterCommit: [{ kind: "gc" }] } })
    await closePackagesStore()
    unpublishTestBootstrap()
    if (previous === undefined) delete process.env.CODEPUPPY_GLOBAL_DIR
    else process.env.CODEPUPPY_GLOBAL_DIR = previous
    rmSync(scratch, { recursive: true, force: true })
    rmSync(socket, { force: true })
  }
}, 180_000)
