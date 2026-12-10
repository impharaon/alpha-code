// DESIGN-connector-local-reach §5 (C4 evidence), on this Mac's real kernel: a test app bundle whose bundled program opens a
// loopback port and a local socket. Through the native snapshot and the production answer:
//   · the bundled program started by Code Puppy (here the test process: the assistant running the app's own binary) is not
//     the app's endpoint (B-5); the same program started through LaunchServices, outside the tree, is (control arm);
//   · a same-identifier bundle the fence can write is never the app (B-6), and never names the card.
// Red if descendsFromHost or the writable check were dropped: the child's or the writable copy's port shows up.
import { afterAll, expect, test } from "bun:test"
import { spawn, spawnSync } from "node:child_process"
import { chmodSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs"
import { join, resolve } from "node:path"
import { buildFenceAddon } from "../../scripts/build-fence-addon"
import { createAppBundles, outermostAppBundle, run } from "./app-bundles"
import { createAppEndpoints, loadListeningProcesses, mainStateHome } from "./app-endpoints"
import { processFenceRulesCover, processFenceRulesReachBundle } from "./process-fence-profile"

const darwin = process.platform === "darwin"
// Short root: a local socket path must fit sockaddr_un.
const root = darwin ? realpathSync(mkdtempSync("/tmp/cp-ae-")) : ""
const pids: number[] = []
afterAll(() => {
  for (const pid of pids) try { process.kill(pid, "SIGKILL") } catch { /* already gone */ }
  if (root) rmSync(root, { recursive: true, force: true })
})

const BUNDLE_ID = `app.codepuppy.test.bridge${process.pid}`
const plist = (name: string) => `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>${BUNDLE_ID}</string>
<key>CFBundleName</key><string>${name}</string>
<key>CFBundleExecutable</key><string>listener</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>LSBackgroundOnly</key><true/>
</dict></plist>
`
function bundle(directory: string, file: string, binary: string) {
  const app = join(directory, `${file}.app`)
  mkdirSync(join(app, "Contents", "MacOS"), { recursive: true })
  writeFileSync(join(app, "Contents", "Info.plist"), plist("Bridge Test"))
  copyFileSync(binary, join(app, "Contents", "MacOS", "listener"))
  chmodSync(join(app, "Contents", "MacOS", "listener"), 0o755)
  return app
}
async function reported(file: string) {
  const deadline = Date.now() + 15_000
  while (!existsSync(file)) {
    if (Date.now() > deadline) throw new Error(`no report at ${file}`)
    await Bun.sleep(50)
  }
  const { pid, port } = JSON.parse(readFileSync(file, "utf8")) as { pid: number; port: number }
  pids.push(pid)
  return { pid, port }
}

test("the outermost app bundle of an executable", () => {
  expect(outermostAppBundle("/Applications/Docker.app/Contents/MacOS/com.docker.backend")).toBe("/Applications/Docker.app")
  expect(outermostAppBundle("/Applications/Blender.app/Contents/Resources/4.2/python/bin/python3.11")).toBe("/Applications/Blender.app")
  expect(outermostAppBundle("/Applications/Outer.app/Contents/Helpers/Inner.app/Contents/MacOS/inner")).toBe("/Applications/Outer.app")
  expect(outermostAppBundle("/usr/local/bin/node")).toBeUndefined()
  expect(mainStateHome({}, "/Users/u")).toBe("/Users/u/.local/state")
  expect(mainStateHome({ XDG_STATE_HOME: "/Users/u/state" }, "/Users/u")).toBe("/Users/u/state")
  // The fence reaches a bundle through a rule inside it, a regex whose matches can lead into it, or an ancestor not denied.
  const reach = (allow: { kind: "subpath" | "literal" | "regex"; value: string }[], deny: { kind: "subpath" | "literal" | "regex"; value: string }[] = []) => processFenceRulesReachBundle({ allow, deny }, "/Applications/Blender.app")
  expect(reach([{ kind: "regex", value: "^/Applications/Blender\\.app/Contents/MacOS/[^/]+$" }])).toBe(true)
  expect(reach([{ kind: "literal", value: "/Applications/Blender.app/Contents/Info.plist" }])).toBe(true)
  expect(reach([{ kind: "subpath", value: "/Applications" }])).toBe(true)
  expect(reach([{ kind: "regex", value: "^/Users/u/\\.nvm/versions/node/[^/]+/bin(/.*)?$" }, { kind: "subpath", value: "/Applications/Blender.app.old" }])).toBe(false)
  expect(reach([{ kind: "subpath", value: "/Applications" }, { kind: "literal", value: "/Applications/Blender.app/Contents/Info.plist" }], [{ kind: "subpath", value: "/Applications/Blender.app" }])).toBe(false)
})

test.skipIf(!darwin)("an app's endpoints are its own bundle's listeners: never Code Puppy's tree, never a fence-writable copy", async () => {
  const addon = buildFenceAddon({ out: join(root, "addon", "codepuppy_fence.node"), buildId: "app-endpoints-test" }).out
  const binary = join(root, "listener")
  const compiled = spawnSync("/usr/bin/cc", ["-O0", "-o", binary, resolve(import.meta.dir, "../../test-fixtures/app-endpoints/listener.c")], { encoding: "utf8" })
  expect(compiled.status, compiled.stderr).toBe(0)
  const apps = join(root, "apps")
  const writable = join(root, "writable")
  const app = bundle(apps, "Bridge", binary)
  const planted = bundle(writable, "Bridge", binary)
  // The assistant's command runs the app's bundled program: a child of Code Puppy.
  const child = spawn(join(app, "Contents", "MacOS", "listener"), [join(root, "child.report"), join(root, "c.sock")], { stdio: "ignore" })
  const fromChild = await reported(join(root, "child.report"))
  expect(fromChild.pid).toBe(child.pid!)
  // The user's app: started through LaunchServices, outside Code Puppy's tree.
  expect(spawnSync("/usr/bin/open", ["-n", "-g", "-a", app, "--args", join(root, "app.report"), join(root, "a.sock")]).status).toBe(0)
  const fromApp = await reported(join(root, "app.report"))
  // A copy with the same identifier, written where the fence can write, started the same way.
  expect(spawnSync("/usr/bin/open", ["-n", "-g", "-a", planted, "--args", join(root, "planted.report"), join(root, "p.sock")]).status).toBe(0)
  const fromPlanted = await reported(join(root, "planted.report"))

  const fenceWritable = (path: string) => processFenceRulesCover({ allow: [{ kind: "subpath", value: writable }], deny: [] }, path)
  const bundles = createAppBundles()
  const listening = loadListeningProcesses(addon)
  const snapshot = listening()
  const own = (pid: number) => snapshot.find((item) => item.pid === pid)
  expect(own(fromChild.pid)).toMatchObject({ descendsFromHost: true, tcpPorts: [fromChild.port], unixPaths: [join(root, "c.sock")] })
  expect(own(fromApp.pid)).toMatchObject({ descendsFromHost: false, tcpPorts: [fromApp.port], unixPaths: [join(root, "a.sock")] })
  expect(own(fromPlanted.pid)?.descendsFromHost).toBe(false)

  const endpoints = createAppEndpoints({ listeningProcesses: listening, bundleId: (path) => bundles.bundleId(path), fenceWritable, stateHome: "/Users/u/.local/state" })
  expect(await endpoints({ bundleId: BUNDLE_ID })).toEqual({ loopbackPorts: [fromApp.port], unixSockets: [join(root, "a.sock")], stateHome: "/Users/u/.local/state" })
  // Control arm: without the fence check the planted copy's port would be granted; without the tree check, the child's.
  const unchecked = createAppEndpoints({ listeningProcesses: () => listening().map((item) => ({ ...item, descendsFromHost: false })), bundleId: (path) => bundles.bundleId(path), fenceWritable: () => false, stateHome: "/s" })
  expect((await unchecked({ bundleId: BUNDLE_ID })).loopbackPorts).toEqual([fromChild.port, fromApp.port, fromPlanted.port].sort((a, b) => a - b))
  // Codex round 1 (3): a fence write rule inside the bundle (its Contents: Info.plist, the executable) is as good as owning it —
  // no grant. Red if only the bundle root were checked.
  const contents = createAppEndpoints({ listeningProcesses: listening, bundleId: (path) => bundles.bundleId(path), fenceWritable: (path) => processFenceRulesReachBundle({ allow: [{ kind: "subpath", value: writable }, { kind: "subpath", value: join(app, "Contents") }], deny: [] }, path), stateHome: "/s" })
  expect(await contents({ bundleId: BUNDLE_ID })).toEqual({ loopbackPorts: [], unixSockets: [], stateHome: "/s" })
  // Another identifier, or the app not running: nothing.
  expect(await endpoints({ bundleId: "app.codepuppy.test.other" })).toEqual({ loopbackPorts: [], unixSockets: [], stateHome: "/Users/u/.local/state" })

  // The card names the app from a copy the fence cannot write; a planted copy alone names nothing.
  const home = join(root, "home")
  mkdirSync(join(home, "Applications"), { recursive: true })
  const guess = BUNDLE_ID.split(".").at(-1)!
  bundle(join(home, "Applications"), guess, binary)
  const offline = createAppBundles({ home, run: (command, args) => (command === "/usr/bin/mdfind" ? Promise.resolve("") : run(command, args)) })
  expect(await offline.appName(BUNDLE_ID, () => false)).toBe("Bridge Test")
  expect(await offline.appName(BUNDLE_ID, (path) => path.startsWith(home))).toBeUndefined()
  // …and a copy whose Contents the fence can write names nothing either.
  expect(await offline.appName(BUNDLE_ID, (path) => processFenceRulesReachBundle({ allow: [{ kind: "literal", value: join(home, "Applications", `${guess}.app`, "Contents", "Info.plist") }], deny: [] }, path))).toBeUndefined()
  child.kill("SIGKILL")
}, 60_000)
