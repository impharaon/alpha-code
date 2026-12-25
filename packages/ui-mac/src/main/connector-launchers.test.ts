import { afterEach, expect, spyOn, test } from "bun:test"
import { access, mkdir, mkdtemp, readFile, readdir, realpath, rm, symlink, writeFile } from "node:fs/promises"
import { readFileSync } from "node:fs"
import { execFile } from "node:child_process"
import { promisify } from "node:util"
import { createHash } from "node:crypto"
import { declaredFirstPartyTools } from "../../../core/src/mcp/codepuppy-first-party-mcp"
import { createPinnedFileAuthority } from "./pinned-files"
import { createPinnedFileMainBridge } from "./connector-launch-host"
import { createPinnedFileRequester } from "../../../util/src/codepuppy-connector-launch"
import { tmpdir } from "node:os"
import { basename, dirname, join, resolve } from "node:path"
import pins from "../../../ext/resources/pinned-files.json"
import type { LauncherPlatform, ManagedFirstPartyBinding, PinnedEntryRecipe, PinnedPreparationProgress } from "../../../util/src/codepuppy-connector-launch"
import type { PinnedFiles } from "../../../util/src/codepuppy-pinned-files"
import { checkLauncherBundle, connectorNodeSigningOptions, createLauncherAssetAuthority, describeLauncherEnvironment, finalizeLauncherSignatures, hostLauncherPlatform, launcherBundleDirectory, launcherFileDigest, launcherPinSet } from "./connector-launchers"
import { extractLauncherArchive, writeLauncherInventory } from "../../../ext/host/main/connector-launcher-tree"
import { buildConnectorLaunchers } from "../../../ext/scripts/build-connector-launchers"
import { launcherFixtureSamples, launcherHeader, writeLauncherFixture } from "../../test-component/connector-launcher-fixture"

// Actual original executable headers and npm files; provenance beside the fixtures.
const roots: string[] = []
afterEach(async () => { await Promise.all(roots.splice(0).map((root) => rm(root, { recursive: true, force: true }))) })
async function fixture(platform: LauncherPlatform = "darwin-arm64") {
  const root = await mkdtemp(join(tmpdir(), "launcher-assets-"))
  roots.push(root)
  // macOS tmpdir has a /var alias; the production authority uses the canonical userData.
  const canonical = await realpath(root)
  const resources = join(canonical, "resources")
  const { directory, entries, bundle } = await writeLauncherFixture(resources, platform)
  const input = { bundleDirectory: directory, userData: canonical, platform, bundle, pins: pins as PinnedFiles, packageManagerEnv: { npm_config_cache: join(canonical, "r1-cache") }, declarations: { video: { command: ["{codepuppyNode}", "server.js", "--cache-root", "{codepuppyCacheRoot}"] } }, stateHome: "/Users/u/.local/state" }
  return { root: canonical, resources, directory, entries, bundle, input }
}

test("one descriptor owns Node/uv/npm and stable per-declaration cache roots before readiness", async () => {
  const f = await fixture()
  const value = describeLauncherEnvironment(f.input)
  expect(value.node).toBe(join(f.directory, f.entries.node))
  expect(value.npmCli).toBe(join(f.directory, f.entries.npmCli))
  expect(value.packageManagerEnv).toBe(f.input.packageManagerEnv)
  expect(value.environment.UV_PYTHON).toBe("3.12.16")
  expect(value.environment.UV_PYTHON_CPYTHON_BUILD).toBe("20261124")
  expect(value.environment.UV_PYTHON_DOWNLOADS).toBe("manual")
  expect(value.environment).not.toHaveProperty("UV_CACHE_DIR")
  expect(value.environment).not.toHaveProperty("XDG_CONFIG_HOME")
  // Ruling S1: a connector's data and cache stay the runner's; its state directory is main's own.
  expect(value.environment).toMatchObject({ XDG_DATA_HOME: join(f.root, "runtimes/connector-runtime/data"), XDG_CACHE_HOME: join(f.root, "runtimes/connector-runtime/cache"), XDG_STATE_HOME: "/Users/u/.local/state" })
  expect(value.firstPartyCacheRoots).toEqual({ video: join(f.root, "runtimes/connector-runtime/first-party-cache/video") })
  const archive = describeLauncherEnvironment({ ...f.input, bundle: { ...f.bundle, form: "archives" } })
  expect(archive.node).toBe(join(f.root, "runtimes", "connector-launchers", launcherPinSet, f.input.platform, f.entries.node))
  expect(archive.firstPartyCacheRoots).toEqual(value.firstPartyCacheRoots)
  expect(() => describeLauncherEnvironment({ ...f.input, declarations: { "../outside": f.input.declarations.video } })).toThrow("declaration ID")
  expect(() => describeLauncherEnvironment({ ...f.input, bundle: { ...f.bundle, pinSet: "0".repeat(64) } })).toThrow("differs")
})

test("resolver verifies both targets, catches changed bytes and preserves valid internal links", async () => {
  for (const platform of ["darwin-arm64", "win32-x64"] as const) {
    const f = await fixture(platform)
    const host = createLauncherAssetAuthority(f.input)
    const [first, second] = await Promise.all([host.resolveAssets(), host.resolveAssets()])
    expect(first).toEqual(second)
    expect(first.platform).toBe(platform)
    await symlink("npm-cli.js", join(dirname(first.npmCli), "internal-link.js"))
    await writeLauncherInventory(f.directory, platform, "expanded")
    expect((await host.resolveAssets()).node).toBe(first.node)
    await writeFile(first.node, "changed")
    await expect(host.resolveAssets()).rejects.toThrow("content mismatch")
  }
})

// alpha-work#233 AC-09 (lifecycle audit 2.8): the fork already verified the bundle, and the first use of a bundled Node
// connector asked main to verify all of it again — 1,750 files / 186 MB in the shipped app, ~0.3 s under Node 22 before the
// video server could spawn. Red on 6f7df44e8b: every resolveAssets re-read every file. An edit is still refused.
test("#233 a later resolveAssets reads no unchanged launcher file again; an edit, even of the same size, is still refused", async () => {
  const f = await fixture()
  const node = join(f.directory, f.entries.node)
  const fs = await import("node:fs")
  const real = fs.createReadStream
  const reads: string[] = []
  const spy = spyOn(fs, "createReadStream").mockImplementation(((file: string, options?: never) => {
    reads.push(String(file))
    return real(file, options)
  }) as typeof fs.createReadStream)
  try {
    const host = createLauncherAssetAuthority(f.input)
    await host.resolveAssets()
    expect(reads.filter((file) => file === node)).toHaveLength(1)
    const files = reads.length
    expect((await host.resolveAssets()).node).toBe(node)
    expect(reads).toHaveLength(files)
    const bytes = readFileSync(node)
    bytes[bytes.length - 1] ^= 0xff
    await writeFile(node, bytes)
    await expect(host.resolveAssets()).rejects.toThrow("content mismatch")
    expect(reads.filter((file) => file === node)).toHaveLength(2)
  } finally {
    spy.mockRestore()
  }
})

// Review B (Major): a launcher file replaced while it is being hashed. Red on 9e7ccaaaef: the version change was noticed
// but the digest of the bytes read before it was still returned, so this check passed and only the next one refused.
test("#233 a launcher file replaced while it is read is judged by what it holds now", async () => {
  for (const replacement of ["same bytes", "changed bytes"] as const) {
    const f = await fixture()
    const node = join(f.directory, f.entries.node)
    const original = readFileSync(node)
    const next = Buffer.from(original)
    if (replacement === "changed bytes") next[next.length - 1] ^= 0xff
    const fs = await import("node:fs")
    const real = fs.createReadStream
    let replaced = false
    // Every byte of the original is read; the file is rewritten in place before the read is judged.
    const spy = spyOn(fs, "createReadStream").mockImplementation(((file: string, options?: never) => {
      const stream = real(file, options)
      if (file !== node || replaced) return stream
      return (async function* () {
        for await (const chunk of stream) yield chunk
        replaced = true
        await writeFile(node, next)
      })()
    }) as unknown as typeof fs.createReadStream)
    try {
      const host = createLauncherAssetAuthority(f.input)
      if (replacement === "same bytes") expect((await host.resolveAssets()).node).toBe(node)
      else await expect(host.resolveAssets()).rejects.toThrow("content mismatch")
      expect(replaced).toBe(true)
    } finally {
      spy.mockRestore()
    }
  }
})

test("sealed prepared digests reject a mutable cache whose inventory was forged alongside the binary", async () => {
  const f = await fixture()
  const sealed = { ...f.bundle.files }
  await writeFile(join(f.directory, f.entries.node), await launcherHeader("darwin-arm64", "uv"))
  await writeLauncherInventory(f.directory, "darwin-arm64", "expanded")
  await expect(checkLauncherBundle(f.directory, "darwin-arm64", sealed)).rejects.toThrow("sealed inventory")
})

test("target, npm closure, missing entries and symlink escapes never become ready", async () => {
  const f = await fixture()
  await expect(checkLauncherBundle(f.directory, "win32-x64")).rejects.toThrow("invalid launcher bundle")
  const saved = await readFile(join(f.directory, f.entries.node))
  await writeFile(join(f.directory, f.entries.node), await launcherHeader("win32-x64", "node"))
  await expect(writeLauncherInventory(f.directory, "darwin-arm64", "expanded")).rejects.toThrow("target mismatch")
  await writeFile(join(f.directory, f.entries.node), saved)
  const npm = join(f.directory, dirname(dirname(f.entries.npmCli)), "package.json")
  const original = await readFile(npm)
  await writeFile(npm, JSON.stringify({ ...JSON.parse(original.toString()), version: "1.0.0" }))
  await expect(writeLauncherInventory(f.directory, "darwin-arm64", "expanded")).rejects.toThrow("npm version")
  await writeFile(npm, original)
  await rm(join(f.directory, f.entries.uvx))
  await expect(writeLauncherInventory(f.directory, "darwin-arm64", "expanded")).rejects.toThrow("missing")
  await symlink(join(f.root, "outside"), join(f.directory, "escape"))
  await writeFile(join(f.root, "outside"), "outside")
  await expect(writeLauncherInventory(f.directory, "darwin-arm64", "expanded")).rejects.toThrow("escapes root")
})

test("Node entitlements match only the precise packaged executable; inventory refresh seals signed bytes", async () => {
  const app = resolve("/Applications/Code Puppy.app")
  const node = join(app, "Contents/Resources/connector-launchers/node/bin/node")
  expect(connectorNodeSigningOptions(node, app, "/bundle/node.plist")).toEqual({ entitlements: "/bundle/node.plist", hardenedRuntime: true })
  for (const file of [app, node + "-other", join(app, "Contents/Frameworks/Helper.app"), join(app, "Contents/Resources/office-runtime/bin/python3")]) expect(connectorNodeSigningOptions(file, app, "/bundle/node.plist")).toBeUndefined()
  const f = await fixture()
  await writeFile(join(f.directory, f.entries.node), await launcherHeader("darwin-arm64", "uv"))
  finalizeLauncherSignatures(f.resources)
  const result = await checkLauncherBundle(f.directory, "darwin-arm64")
  expect(result.files[f.entries.node]).toBe(await launcherFileDigest(join(f.directory, f.entries.node)))
})

test("build rejects a source that differs from the lock before publishing a bundle", async () => {
  const f = await fixture()
  const destination = join(f.root, "unpublished")
  await expect(buildConnectorLaunchers({ platform: "darwin-arm64", destination, form: "expanded", archives: { uv: join(f.directory, f.entries.uv), node: join(f.directory, f.entries.node) }, licenses: launcherFixtureSamples })).rejects.toThrow("archive integrity mismatch")
  await expect(access(destination)).rejects.toThrow()
})

// Integration: owned declarations; payload is the actual shipped pin manifest. Archives are made by system tar.
async function managedAsset(archive: PinnedEntryRecipe["archive"] = "file", payload?: Uint8Array) {
  const f = await fixture()
  const id = "speech-model/any/owned-fixture" as const
  const source = join(f.root, "source")
  await mkdir(join(source, "model"), { recursive: true })
  await writeFile(join(source, "model/data.json"), await readFile(new URL("../../../ext/resources/pinned-files.json", import.meta.url)))
  await symlink("data.json", join(source, "model/internal.json"))
  await symlink(".", join(source, "self"))
  if (archive !== "file") {
    const flags = { zip: ["--format=zip", "-cf"], "tar.gz": ["-czf"], "tar.bz2": ["-cjf"], "tar.xz": ["-cJf"] }
    await promisify(execFile)("/usr/bin/tar", [...flags[archive], join(f.root, "source.archive"), "-C", source, "model", "self"])
  }
  const bytes = payload ?? (archive === "file" ? await readFile(join(source, "model/data.json")) : await readFile(join(f.root, "source.archive")))
  const own = { id, family: "speech-model" as const, target: "any" as const, version: "1.0.0", originUrl: "https://github.com/impharaon/alpha-code/releases/download/owned-fixture/data", provenanceUrl: "https://github.com/impharaon/alpha-code", sha256: createHash("sha256").update(bytes).digest("hex"), bytes: bytes.length }
  const manifest: PinnedFiles = { schemaVersion: 1, files: [...f.input.pins.files, own] }
  const recipe: PinnedEntryRecipe = { id, archive, entry: archive === "file" ? "model/data.json" : "model", required: archive === "file" ? ["model/data.json"] : ["model", "model/data.json", "model/internal.json", "self"] }
  const code = new TextEncoder().encode("export const owned = true\n")
  await mkdir(join(f.resources, "office-mcp"), { recursive: true })
  await writeFile(join(f.resources, "owned.js"), code)
  const manifestPath = join(f.resources, "office-mcp/tools.json")
  await writeFile(manifestPath, JSON.stringify({ formats: { own: { command: ["{codepuppyNode}", "{codepuppyResources}/owned.js"], environment: {}, cwd: null, codeSha256: { "owned.js": createHash("sha256").update(code).digest("hex") }, tools: [], recipe: [recipe] } } }))
  const host = createLauncherAssetAuthority({ ...f.input, pins: manifest, declarations: { ...f.input.declarations, own: { command: ["{codepuppyNode}", "{codepuppyResources}/owned.js"], recipe: [recipe] } } })
  const entry = { type: "local" as const, command: [host.environment.node, join(f.resources, "owned.js")] }
  const declared = declaredFirstPartyTools("own", entry, manifestPath, readFileSync, undefined, host.environment)!
  const binding: ManagedFirstPartyBinding = { identity: { directory: f.root, server: "own", attempt: "own-attempt" }, sidecarGeneration: "owned-generation", entry, declarationSha256: declared.declarationSha256, recipeSha256: declared.recipeSha256 }
  let downloads = 0
  const files = createPinnedFileAuthority({ userData: f.root, manifest, fetchImpl: async () => { downloads++; return new Response(bytes, { headers: { "content-length": String(bytes.length) } }) } })
  const context = { sidecarGeneration: binding.sidecarGeneration, manifestPath, files, snapshots: { list: async () => [{ identity: binding.identity, sidecarGeneration: binding.sidecarGeneration, sequence: 1, state: { phase: "connected" as const } }] } }
  const progress: PinnedPreparationProgress[] = []
  const run = (value = binding, ids: readonly string[] = [id]) => host.prepareFiles(context, { binding: value, ids }, new AbortController().signal, (update) => progress.push(update))
  return { ...f, host, context, binding, recipe, bytes, manifest, progress, run, downloads: () => downloads }
}

test("managed entry preparation uses the pinned authority and reuses only complete recipe entries", async () => {
  const f = await managedAsset()
  const first = await f.run(f.binding, [f.recipe.id, f.recipe.id])
  if (!first.ok) throw Error(first.error)
  expect(first.files).toHaveLength(1)
  expect(await readFile(first.files[0]!.path)).toEqual(f.bytes)
  expect(f.downloads()).toBe(1)
  expect(f.progress.at(-1)?.phase).toBe("ready")
  expect(f.progress.every((update, index) => update.sequence === index + 1)).toBe(true)
  expect(await f.run()).toEqual(first)
  expect(f.downloads()).toBe(1)
  await rm(first.files[0]!.path)
  expect(await f.run()).toEqual(first)
  expect(await readFile(first.files[0]!.path)).toEqual(f.bytes)
  expect(f.downloads()).toBe(1)
})

test("main prepares a bundled recipe entry at the same root the managed service later reuses", async () => {
  const f = await managedAsset()
  const signal = new AbortController().signal
  const own = await f.host.prepareBundledEntry(f.context.files, "own", f.recipe.id, signal)
  if (!own.ok) throw Error(own.error)
  expect(await readFile(own.files[0]!.path)).toEqual(f.bytes)
  expect(await f.run()).toEqual(own)
  expect(f.downloads()).toBe(1)
  expect(await f.host.prepareBundledEntry(f.context.files, "own", "speech-model/any/not-in-recipe", signal)).toEqual({ ok: false, error: "unknown-file" })
  expect(await f.host.prepareBundledEntry(f.context.files, "not-declared", f.recipe.id, signal)).toEqual({ ok: false, error: "unknown-file" })
  expect(f.downloads()).toBe(1)
})

test("managed bindings recheck exact identity declaration and every id before downloading", async () => {
  const f = await managedAsset()
  for (const binding of [
    { ...f.binding, sidecarGeneration: "old" },
    { ...f.binding, identity: { ...f.binding.identity, attempt: "old" } },
    { ...f.binding, declarationSha256: "0".repeat(64) },
    { ...f.binding, recipeSha256: "0".repeat(64) },
    { ...f.binding, entry: { ...f.binding.entry, command: [f.host.environment.node + "-other", ...f.binding.entry.command.slice(1)] } },
    { ...f.binding, entry: { ...f.binding.entry, environment: { NODE_OPTIONS: "--require ./other" } } },
    { ...f.binding, entry: { ...f.binding.entry, cwd: f.root } },
  ]) expect(await f.run(binding)).toEqual({ ok: false, error: "unknown-file" })
  expect(await f.run(f.binding, [f.recipe.id, "speech-model/any/not-in-recipe"])).toEqual({ ok: false, error: "unknown-file" })
  await writeFile(join(f.resources, "owned.js"), "changed protected code")
  expect(await f.run()).toEqual({ ok: false, error: "unknown-file" })
  expect(f.downloads()).toBe(0)
})

test("managed archive preparation preserves internal links and coalesces concurrent unpack", async () => {
  const f = await managedAsset("tar.gz")
  const [first, second] = await Promise.all([f.run(), f.run()])
  expect(first).toEqual(second)
  if (!first.ok) throw Error(first.error)
  const directory = first.files[0]!.path
  expect(await realpath(join(directory, "internal.json"))).toBe(join(directory, "data.json"))
  expect(await readFile(join(directory, "data.json"))).toEqual(await readFile(new URL("../../../ext/resources/pinned-files.json", import.meta.url)))
  expect(f.downloads()).toBe(1)
  expect((await readdir(dirname(directory))).sort()).toEqual(["model", "ready.json", "self"])
})

test("managed asset verification rejects a different binary target and reports integrity evidence", async () => {
  const f = await managedAsset("file", await launcherHeader("win32-x64", "node"))
  expect(await f.run()).toEqual({ ok: false, error: "integrity" })
  expect(f.progress.at(-1)).toMatchObject({ phase: "failed", error: "integrity", failure: { kind: "integrity", detail: "prepared binary target mismatch" } })
})

test("managed asset parents cannot redirect writes outside the app data root", async () => {
  const f = await managedAsset()
  const outside = await mkdtemp(join(tmpdir(), "managed-outside-"))
  roots.push(outside)
  await mkdir(f.host.environment.runtimeRoot, { recursive: true })
  await symlink(outside, join(f.host.environment.runtimeRoot, "assets"))
  expect(await f.run()).toEqual({ ok: false, error: "integrity" })
  expect(await readdir(outside)).toEqual([])
})

for (const archive of ["zip", "tar.bz2", "tar.xz"] as const)
  test(`managed ${archive} recipes use the same system archive adapter`, async () => {
    const f = await managedAsset(archive)
    const result = await f.run()
    if (!result.ok) throw Error(result.error)
    expect(await readFile(join(result.files[0]!.path, "data.json"))).toEqual(await readFile(new URL("../../../ext/resources/pinned-files.json", import.meta.url)))
    expect(await realpath(join(dirname(result.files[0]!.path), "self"))).toBe(dirname(result.files[0]!.path))
  })

test("system archive extraction does not write through a link outside its staging root", async () => {
  const f = await fixture()
  const source = join(f.root, "unsafe-source")
  const destination = join(f.root, "candidate")
  const outside = join(f.root, "outside")
  for (const directory of [source, destination, outside]) await mkdir(directory)
  await symlink(outside, join(source, "link"))
  await writeFile(join(source, "file"), "owned fixture bytes")
  const archive = join(f.root, "unsafe.tar")
  await promisify(execFile)("/usr/bin/tar", ["-cf", archive, "-s", "|^file$|link/owned|", "-C", source, "link", "file"])
  await expect(extractLauncherArchive(archive, destination, "tar.gz")).rejects.toThrow()
  expect(await readdir(outside)).toEqual([])
})

test.each(["managed service", "main's bundled entry"])("cancelling a %s download detaches one waiter while another prepares the entry", async (first) => {
  const f = await managedAsset()
  let release: () => void = () => {}
  const wait = new Promise<void>((resolve) => { release = resolve })
  let both: () => void = () => {}
  const entered = new Promise<void>((resolve) => { both = resolve })
  let calls = 0
  const authority = createPinnedFileAuthority({ userData: f.root, manifest: f.manifest, fetchImpl: async () => {
    calls++
    return new Response(new ReadableStream({ start(controller) { void wait.then(() => { controller.enqueue(f.bytes); controller.close() }) } }), { headers: { "content-length": String(f.bytes.length) } })
  } })
  let joined = 0
  const context = { ...f.context, files: { ensureFile: (...args: Parameters<typeof authority.ensureFile>) => { const result = authority.ensureFile(...args); if (++joined === 2) both(); return result } } }
  const cancelled = new AbortController()
  const waiter = first === "managed service"
    ? f.host.prepareFiles(context, { binding: f.binding, ids: [f.recipe.id] }, cancelled.signal, () => {})
    : f.host.prepareBundledEntry(context.files, "own", f.recipe.id, cancelled.signal)
  const second = f.host.prepareFiles(context, { binding: f.binding, ids: [f.recipe.id] }, new AbortController().signal, () => {})
  await entered
  cancelled.abort()
  release()
  expect(await waiter).toEqual({ ok: false, error: "cancelled" })
  const result = await second
  expect(result.ok).toBe(true)
  if (result.ok) expect(await readFile(result.files[0]!.path)).toEqual(f.bytes)
  expect(calls).toBe(1)
})

test("entryFor bridge returns verified recipe paths and forwards preparation facts through the same authority", async () => {
  const f = await managedAsset("tar.gz")
  const progress: PinnedPreparationProgress[] = []
  const requester = createPinnedFileRequester((message) => main.receive(message), f.binding.sidecarGeneration)
  const main = createPinnedFileMainBridge({ ensureFile: f.context.files.ensureFile, ensureEntry: (id, binding, signal, report) => f.host.ensureEntry(f.context, binding, id, signal, report) }, f.binding.sidecarGeneration, (message) => requester.receive(message))
  try {
    const first = await requester.ensureEntry(f.recipe.id, f.binding, new AbortController().signal, (update) => progress.push(update))
    if (!first.result.ok) throw Error(first.result.error)
    expect(first.result.via).toBe("relay")
    expect(first.result.path).not.toBe(f.context.files.targetPath(f.recipe.id))
    expect(await readFile(join(first.result.path, "data.json"))).toEqual(await readFile(new URL("../../../ext/resources/pinned-files.json", import.meta.url)))
    expect(progress.map((update) => update.phase)).toEqual(expect.arrayContaining(["download", "unpack", "verify", "ready"]))
    expect(progress.at(-1)).toMatchObject({ id: f.recipe.id, phase: "ready" })
    const cached = await requester.prepareFiles({ binding: f.binding, ids: [f.recipe.id, f.recipe.id] }, new AbortController().signal, () => {})
    expect(cached).toEqual({ ok: true, files: [{ id: f.recipe.id, path: first.result.path }] })
    expect(f.downloads()).toBe(1)
  } finally { requester.close(); await main.dispose() }
})

test("entryFor cannot fall back to returning a raw archive when the managed host is unavailable", async () => {
  const f = await managedAsset()
  const requester = createPinnedFileRequester((message) => main.receive(message), f.binding.sidecarGeneration)
  const main = createPinnedFileMainBridge(f.context.files, f.binding.sidecarGeneration, (message) => requester.receive(message))
  try {
    expect(await requester.ensureEntry(f.recipe.id, f.binding, new AbortController().signal, () => {})).toMatchObject({ result: { ok: false, error: "unknown-file" }, failure: { kind: "other" } })
    expect(f.downloads()).toBe(0)
  } finally { requester.close(); await main.dispose() }
})

test("entryFor progress rejects malformed foreign and stale facts without consuming the current reply", async () => {
  const f = await managedAsset()
  const updates: PinnedPreparationProgress[] = []
  let requestID = 0
  const requester = createPinnedFileRequester((message) => { if (message.type === "codepuppy.pinned-file.ensure") requestID = message.id }, f.binding.sidecarGeneration)
  const result = requester.ensureEntry(f.recipe.id, f.binding, new AbortController().signal, (update) => updates.push(update))
  const base = { type: "codepuppy.pinned-file.progress", id: requestID, sidecarGeneration: f.binding.sidecarGeneration }
  for (const preparation of [
    { id: f.recipe.id, sequence: -1, phase: "ready" },
    { id: f.recipe.id, sequence: 1, phase: "download", receivedBytes: 10, totalBytes: 1 },
    { id: f.recipe.id, sequence: 1, phase: "ready", error: "network" },
    { id: "speech-model/any/foreign", sequence: 1, phase: "ready" },
  ]) requester.receive({ ...base, preparation })
  requester.receive({ ...base, sidecarGeneration: "old", preparation: { id: f.recipe.id, sequence: 1, phase: "ready" } })
  expect(updates).toEqual([])
  requester.receive({ ...base, preparation: { id: f.recipe.id, sequence: 2, phase: "unpack" } })
  expect(updates).toEqual([{ id: f.recipe.id, sequence: 2, phase: "unpack" }])
  requester.receive({ type: "codepuppy.pinned-file.result", id: requestID, sidecarGeneration: f.binding.sidecarGeneration, delivery: { result: { ok: false, error: "cancelled" } } })
  expect(await result).toEqual({ result: { ok: false, error: "cancelled" } })
  requester.close()
})

test("entryFor validates the protected recipe against the master pins before the first group download", async () => {
  const f = await managedAsset()
  const manifest = JSON.parse(await readFile(f.context.manifestPath, "utf8"))
  const unknown = "speech-model/any/not-in-master" as const
  manifest.formats.own.recipe.push({ ...f.recipe, id: unknown })
  await writeFile(f.context.manifestPath, JSON.stringify(manifest))
  const declared = declaredFirstPartyTools("own", f.binding.entry, f.context.manifestPath, readFileSync, undefined, f.host.environment)!
  const binding = { ...f.binding, declarationSha256: declared.declarationSha256, recipeSha256: declared.recipeSha256 }
  const requester = createPinnedFileRequester((message) => main.receive(message), binding.sidecarGeneration)
  const main = createPinnedFileMainBridge({ ensureFile: f.context.files.ensureFile, ensureEntry: (id, current, signal, report) => f.host.ensureEntry(f.context, current, id, signal, report) }, binding.sidecarGeneration, (message) => requester.receive(message))
  try {
    expect(await requester.prepareFiles({ binding, ids: [f.recipe.id, unknown] }, new AbortController().signal, () => {})).toEqual({ ok: false, error: "unknown-file" })
    expect(f.downloads()).toBe(0)
  } finally { requester.close(); await main.dispose() }
})

test("Python mirror stages the authority's decoded filename and repairs corrupt cached bytes without downloading again", async () => {
  const f = await fixture()
  const bytes = await readFile(new URL("../../../ext/resources/pinned-files.json", import.meta.url))
  const selected = f.input.pins.files.find((file) => file.id === "python/darwin-arm64/3.12.16-20261124")!
  const manifest: PinnedFiles = { schemaVersion: 1, files: [{ ...selected, bytes: bytes.length, sha256: createHash("sha256").update(bytes).digest("hex") }] }
  let downloads = 0
  const files = createPinnedFileAuthority({ userData: f.root, manifest, fetchImpl: async () => { downloads++; return new Response(bytes, { headers: { "content-length": String(bytes.length) } }) } })
  const host = createLauncherAssetAuthority({ ...f.input, pins: manifest })
  const run = () => host.ensureFile(files, selected.id, new AbortController().signal, () => {})
  const first = await run()
  if (!first.result.ok) throw Error(first.result.error)
  const mirror = join(host.environment.runtimeRoot, "python-mirror", "20261124", first.result.path.split("/").at(-1)!)
  expect(mirror).toContain("3.12.16+20261124")
  expect(mirror).not.toContain("%2B")
  expect(await readFile(mirror)).toEqual(bytes)
  expect((await run()).result).toMatchObject({ ok: true, via: "cache" })
  await writeFile(mirror, "corrupt own cache")
  expect((await run()).result.ok).toBe(true)
  expect(await readFile(mirror)).toEqual(bytes)
  expect(downloads).toBe(1)
  expect((await readdir(dirname(mirror)))).toEqual([basename(mirror)])
})

// Integration layer: a dev run reads the exact prebuild output the packager copies; only the two shipped targets have one.
test("the launcher bundle directory follows the packager's copy source in dev and its destination when packaged", async () => {
  const { getConfig } = await import("../../electron-builder.config")
  const config = getConfig("prod")
  const root = "/repo/packages/ext/resources"
  for (const [platform, section] of [["darwin-arm64", config.mac?.extraResources], ["win32-x64", config.win?.extraResources]] as const) {
    const entry = Array.isArray(section) ? section.find((item) => typeof item !== "string" && item.to === "connector-launchers/") : undefined
    if (!entry || typeof entry === "string") throw Error("launchers are not packaged")
    // Trailing separators are the packager's directory-copy spelling, not part of the location.
    expect(launcherBundleDirectory({ resourcesRoot: root, packaged: false, platform })).toBe(join(root, "..", entry.from).replace(/\/$/, ""))
    expect(launcherBundleDirectory({ resourcesRoot: "/App/Contents/Resources", packaged: true, platform })).toBe(join("/App/Contents/Resources", entry.to).replace(/\/$/, ""))
  }
  expect([hostLauncherPlatform("darwin", "arm64"), hostLauncherPlatform("win32", "x64"), hostLauncherPlatform("darwin", "x64"), hostLauncherPlatform("linux", "x64")]).toEqual(["darwin-arm64", "win32-x64", undefined, undefined])
})
