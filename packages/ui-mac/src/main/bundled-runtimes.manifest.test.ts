// Unit layer for the declaration and its graph; integration layer (temp directories only) for the Node adapter's
// mappings, pack-stage rejection and the packaged video inventory. No build, download or builder run.
import { expect, test } from "bun:test"
import { spawnSync } from "node:child_process"
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { dirname, join, relative, resolve } from "node:path"
import {
  isRuntimeFileExcluded,
  runtimeFilterPatterns,
  runtimeOnlyFiles,
  selectBundledBuilds,
  selectBundledResources,
  type BundledResource,
  type BundledRuntimeManifest,
  type DesktopTarget,
} from "../../../ext/scripts/bundled-runtimes.manifest"
import { bundledRuntimes } from "../../scripts/bundled-runtimes.manifest"
import { bundledResourceMappings, verifyBundledRuntimes } from "../../scripts/bundled-runtimes"
import { retainPackagedVideoInventory } from "../../../ext/scripts/video-runtime-artifacts"

const packageDir = resolve(import.meta.dir, "../..")
const repoPackages = resolve(packageDir, "..")
const mac: DesktopTarget = { platform: "darwin", arch: "arm64" }
const win: DesktopTarget = { platform: "win32", arch: "x64" }

const temp = () => mkdtempSync(join(tmpdir(), "bundled-runtimes-"))
const write = (file: string, body = "x") => {
  mkdirSync(dirname(file), { recursive: true })
  writeFileSync(file, body)
}
const resource = (value: Partial<BundledResource> & Pick<BundledResource, "id" | "source" | "destination">): BundledResource => ({
  tier: "L1", targets: ["darwin-arm64"], build: [], placement: "extraResources", nodeModulesSubpaths: [], requiredFiles: [],
  runtimeFiles: { exclude: [] }, checks: [], ...value,
})

test("prebuild order follows the declared edges, each node once, for both targets", () => {
  for (const target of [mac, win]) {
    const ids = selectBundledBuilds({ manifest: bundledRuntimes, target }).map((node) => node.id)
    expect(new Set(ids).size).toBe(ids.length)
    expect(ids.length).toBe(bundledRuntimes.builds.length)
    const before = (a: string, b: string) => expect(ids.indexOf(a)).toBeLessThan(ids.indexOf(b))
    before("fence-addon", "package-manager-helper")
    before("office-runtime", "document-assets")
    for (const dep of ["office-runtime", "video-mcp", "video-runtime"]) before(dep, "office-mcp-tools")
  }
  // Stable: a dependent declared earlier than its dependency still runs after it.
  const reordered: BundledRuntimeManifest = {
    resources: [],
    builds: [
      { id: "b", targets: ["darwin-arm64"], dependsOn: ["a"], command: ["true"], cwd: "." },
      { id: "c", targets: ["darwin-arm64"], dependsOn: [], command: ["true"], cwd: "." },
      { id: "a", targets: ["darwin-arm64"], dependsOn: [], command: ["true"], cwd: "." },
    ],
  }
  expect(selectBundledBuilds({ manifest: reordered, target: mac }).map((node) => node.id)).toEqual(["c", "a", "b"])
})

// DESIGN-computer-use §6: the bundled cua-driver ships per target, from its own build node, checked at every pack stage.
test("cua-driver: one resource per target with the executable and both licenses, checked before pack, after pack and after sign", () => {
  for (const [target, key, executable] of [[mac, "darwin-arm64", "cua-driver"], [win, "win32-x64", "cua-driver.exe"]] as const) {
    const cua = selectBundledResources({ manifest: bundledRuntimes, target }).filter((item) => item.destination === "cua-driver")
    expect(cua.map((item) => item.id)).toEqual([`cua-driver-${key}`])
    expect(cua[0]!.build).toEqual(["cua-runtime"])
    expect([...cua[0]!.requiredFiles].sort()).toEqual(["LICENSE", "THIRD_PARTY_NOTICES.md", executable].sort())
    expect(cua[0]!.checks).toEqual(["beforePack", "afterPack", "afterSign"].map((stage) => ({ stage, check: "cua-runtime" })))
    expect(selectBundledBuilds({ manifest: bundledRuntimes, target }).some((node) => node.id === "cua-runtime")).toBe(true)
    // The bridge ships beside it; the declaration generator runs after both (its digests cover them).
    const bridge = selectBundledResources({ manifest: bundledRuntimes, target }).find((item) => item.destination === "cua-mcp")!
    expect([bridge.source, [...bridge.requiredFiles]]).toEqual(["../ext/dist-cua-mcp", ["server.js", "tools-schema.json"]])
    const ids = selectBundledBuilds({ manifest: bundledRuntimes, target }).map((node) => node.id)
    expect(ids.indexOf("cua-runtime")).toBeLessThan(ids.indexOf("cua-mcp"))
    expect(ids.indexOf("cua-mcp")).toBeLessThan(ids.indexOf("office-mcp-tools"))
  }
})

test("the graph rejects a cycle, a missing dependency and a duplicate id", () => {
  const node = (id: string, dependsOn: string[] = []) => ({ id, targets: ["darwin-arm64" as const], dependsOn, command: ["true"] as [string], cwd: "." })
  const select = (builds: ReturnType<typeof node>[]) => () => selectBundledBuilds({ manifest: { builds, resources: [] }, target: mac })
  expect(select([node("a", ["b"]), node("b", ["a"])])).toThrow("cycle")
  expect(select([node("a", ["missing"])])).toThrow("missing")
  expect(select([node("a"), node("a")])).toThrow("duplicate")
  // A dependency only declared for the other target is missing for this one.
  expect(() =>
    selectBundledBuilds({
      manifest: { resources: [], builds: [{ ...node("a", ["w"]) }, { ...node("w"), targets: ["win32-x64"] }] },
      target: mac,
    }),
  ).toThrow("missing")
})

test("the manifest loads under plain node and its static import closure has no core, util runtime or src/main module", () => {
  const load = spawnSync("node", ["-e", 'import("./scripts/bundled-runtimes.manifest.ts").then((m) => console.log(m.bundledRuntimes.builds.length))'], { cwd: packageDir, encoding: "utf8" })
  expect(load.stderr).toBe("")
  expect(Number(load.stdout.trim())).toBe(bundledRuntimes.builds.length)

  const closure = (entry: string) => {
    const seen = new Set<string>()
    const visit = (file: string) => {
      if (seen.has(file)) return
      seen.add(file)
      const source = readFileSync(file, "utf8")
      // Type-only statements are erased at load; the manifest itself has none (checked below).
      for (const match of source.matchAll(/^\s*(?:import|export)\s(?!type\s)[^;]*?from\s+"([^"]+)"/gm)) {
        const specifier = match[1]!
        if (specifier.startsWith("node:")) continue
        expect(specifier.startsWith(".")).toBe(true) // no package imports (@opencode/*, bun, electron, builder)
        if (specifier.endsWith(".json")) continue
        const base = resolve(dirname(file), specifier)
        const next = [base, `${base}.ts`].find((candidate) => /\.ts$/.test(candidate) && existsSync(candidate))
        expect(next).toBeDefined()
        visit(next!)
      }
    }
    visit(entry)
    return [...seen].map((file) => relative(repoPackages, file))
  }
  // The manifest's only type edge is the pure shared target leaf.
  const typeEdges = [...readFileSync(join(repoPackages, "ext/scripts/bundled-runtimes.manifest.ts"), "utf8").matchAll(/^\s*(?:import|export)\s+type\s[^\n]*from\s+"([^"]+)"/gm)].map((match) => match[1])
  expect(typeEdges).toEqual(["../host/shared/desktop-target.ts"])
  expect(readFileSync(join(repoPackages, "ext/host/shared/desktop-target.ts"), "utf8")).not.toMatch(/^\s*import\s/m)
  for (const entry of ["scripts/bundled-runtimes.manifest.ts", "scripts/target-arch.ts", "../ext/scripts/video-runtime-artifacts.ts"]) {
    const files = closure(join(packageDir, entry))
    expect(files.filter((file) => file.startsWith("core/") || file.startsWith("ui-mac/src/main/"))).toEqual([])
    // util may appear only as an import-free layout leaf, never its runtime chain.
    for (const file of files.filter((file) => file.startsWith("util/")))
      expect(readFileSync(join(repoPackages, file), "utf8")).not.toMatch(/^\s*import\s/m)
  }
})

test("mappings come from the manifest, with declared and nested node_modules roots and relocated runtime filters", () => {
  // The services lie in the package beside this one.
  const dir = join(temp(), "ui-mac")
  write(join(dir, "../ext/native/video-runtime/build/mac-arm64/node_modules/a/node_modules/b/index.js"))
  write(join(dir, "../ext/native/video-runtime/build/mac-arm64/node_modules/a/test/node_modules/c/index.js"))
  write(join(dir, "../ext/native/connector-launchers/build/mac-arm64/node/lib/node_modules/npm/node_modules/semver/index.js"))
  const { extraResources, asarUnpack } = bundledResourceMappings({ manifest: bundledRuntimes, target: mac, packageDir: dir })
  const find = (to: string) => extraResources.find((mapping) => mapping.to === to)

  expect(find("video-mcp/node_modules/")?.from).toBe("../ext/native/video-runtime/build/mac-arm64/node_modules/")
  expect(find("video-mcp/node_modules/a/node_modules/")).toBeDefined()
  // A nested root inside an excluded test tree is not mapped back in.
  expect(find("video-mcp/node_modules/a/test/node_modules/")).toBeUndefined()
  expect(find("connector-launchers/node/lib/node_modules/npm/")).toBeDefined()
  expect(find("connector-launchers/node/lib/node_modules/npm/node_modules/")).toBeDefined()
  // Declared subtrees are mapped even when the build output is absent (beforePack checks presence).
  expect(find("document-assets/node_modules/")?.from).toBe("../ext/native/document-assets/build/node_modules/")
  expect(find("office-runtime/")?.from).toBe("../ext/native/office-runtime/build/arm64/")
  expect(find("office-runtime/")?.filter).toEqual(["**/*", ...runtimeOnlyFiles.exclude.map((pattern) => `!${pattern}`)])
  expect(find("video-mcp/node_modules/")?.filter).toContain("!**/*.ts")
  expect(find("skills/")?.filter).toBeUndefined()
  expect(find("pinned-files.json")?.from).toBe("../ext/resources/pinned-files.json")
  expect(find("codepuppy-fence/")).toBeDefined()
  expect(asarUnpack).toEqual(["out/main/chunks/assets/**", "out/main/execution-file-worker.js"])

  const windows = bundledResourceMappings({ manifest: bundledRuntimes, target: win, packageDir: dir }).extraResources
  expect(windows.find((mapping) => mapping.to === "office-runtime/")?.from).toBe("../ext/native/office-runtime/build/win32-x64/")
  expect(windows.find((mapping) => mapping.to === "connector-launchers/node/node_modules/npm/")).toBeDefined()
  expect(windows.some((mapping) => mapping.to === "codepuppy-fence/" || mapping.to === "ripgrep/")).toBe(false)
})

test("the runtime filter strips tests, TypeScript, maps and sources but keeps the Office runtime's compiled pyc", () => {
  for (const file of ["lib/x.ts", "lib/x.d.ts", "dist/x.js.map", "a/tests/t.py", "lib/python3.12/test/__pycache__/t.cpython-312.pyc", "include/python3.12/Python.h", "node_modules/@fugood/whisper.node/lib/index.ts"])
    expect(isRuntimeFileExcluded(runtimeOnlyFiles, file)).toBe(true)
  for (const file of ["lib/python3.12/site-packages/docx/__pycache__/api.cpython-312.pyc", "lib/python3.12/site-packages/docx/api.py", "bin/python3", "server.js", "lib/libwhisper.dylib", "node_modules/@fugood/whisper.node/lib/index.js", "contest/x.js"])
    expect(isRuntimeFileExcluded(runtimeOnlyFiles, file)).toBe(false)
  expect(runtimeFilterPatterns({ exclude: [] })).toBeUndefined()
  expect(runtimeFilterPatterns({ exclude: ["**/*.ts", "node_modules/x/**", "lib/**"] }, "node_modules")).toEqual(["**/*", "!**/*.ts", "!x/**"])
})

test("pack stages reject a missing required file and a required file the runtime filter excludes", async () => {
  const dir = temp()
  const resourcesDir = join(dir, "Resources")
  write(join(dir, "build/entry.js"))
  const manifest: BundledRuntimeManifest = { builds: [], resources: [resource({ id: "r", source: "build", destination: "r", requiredFiles: ["entry.js"] })] }
  await verifyBundledRuntimes({ manifest, target: mac, stage: "beforePack", packageDir: dir })
  await expect(verifyBundledRuntimes({ manifest, target: mac, stage: "afterPack", packageDir: dir, resourcesDir })).rejects.toThrow("required file missing")
  write(join(resourcesDir, "r/entry.js"))
  await verifyBundledRuntimes({ manifest, target: mac, stage: "afterPack", packageDir: dir, resourcesDir })

  const filtered: BundledRuntimeManifest = { builds: [], resources: [resource({ id: "r", source: "build", destination: "r", requiredFiles: ["entry.js"], runtimeFiles: { exclude: ["**/*.js"] } })] }
  await expect(verifyBundledRuntimes({ manifest: filtered, target: mac, stage: "beforePack", packageDir: dir })).rejects.toThrow("runtime-filter-required-file")

  const nested: BundledRuntimeManifest = { builds: [], resources: [resource({ id: "r", source: "build", destination: "r", nodeModulesSubpaths: ["node_modules"] })] }
  await expect(verifyBundledRuntimes({ manifest: nested, target: mac, stage: "beforePack", packageDir: dir })).rejects.toThrow("node_modules subtree missing")

  write(join(dir, "other/entry.js"))
  const overlap: BundledRuntimeManifest = {
    builds: [],
    resources: [resource({ id: "r", source: "build", destination: "r" }), resource({ id: "s", source: "other", destination: "r" })],
  }
  await expect(verifyBundledRuntimes({ manifest: overlap, target: mac, stage: "beforePack", packageDir: dir })).rejects.toThrow("both ship r/entry.js")
})

// DESIGN-computer-use §6 on Windows: electron-builder Authenticode-signs every .exe while it copies extraResources, before afterPack
// (app-builder-lib winPackager createTransformerForExtraFiles); the declaration digest is sealed in afterSign.
test("cua-driver pack stages: win32 afterPack accepts an exe signed during copy; afterSign needs the sealed digest; mac afterPack still compares", async () => {
  const { finalizeCuaSignatures } = await import("../../../ext/scripts/cua-runtime-artifacts")
  const sha256 = (file: string) => new Bun.CryptoHasher("sha256").update(readFileSync(file)).digest("hex")
  const pack = (target: DesktopTarget, executable: string, header: Uint8Array) => {
    const dir = temp()
    const resourcesDir = join(dir, "Resources")
    const item = selectBundledResources({ manifest: bundledRuntimes, target }).find((entry) => entry.destination === "cua-driver")!
    const manifest: BundledRuntimeManifest = { builds: [], resources: [item] }
    const binary = join(resourcesDir, "cua-driver", executable)
    write(binary)
    writeFileSync(binary, header)
    chmodSync(binary, 0o755)
    for (const name of ["LICENSE", "THIRD_PARTY_NOTICES.md"]) write(join(resourcesDir, "cua-driver", name), name)
    // The declaration as gen-office-mcp-tools wrote it: the digest of the unsigned build output.
    write(join(resourcesDir, "office-mcp", "tools.json"), JSON.stringify({ formats: { "codepuppy-computer-use": { codeSha256: { [`cua-driver/${executable}`]: sha256(binary) } } } }))
    const sign = () => writeFileSync(binary, Buffer.concat([Buffer.from(header), Buffer.from("authenticode signature")]))
    const verify = (stage: "afterPack" | "afterSign") => verifyBundledRuntimes({ manifest, target, stage, packageDir: dir, resourcesDir })
    return { resourcesDir, sign, verify }
  }
  const pe = new Uint8Array(4096)
  pe.set([0x4d, 0x5a])
  new DataView(pe.buffer).setUint32(60, 64, true)
  pe.set([0x50, 0x45, 0x00, 0x00, 0x64, 0x86], 64)
  const windows = pack(win, "cua-driver.exe", pe)
  windows.sign()
  await windows.verify("afterPack")
  await expect(windows.verify("afterSign")).rejects.toThrow("declaration digest")
  finalizeCuaSignatures(windows.resourcesDir, "win32")
  await windows.verify("afterSign")

  const machO = new Uint8Array(4096)
  machO.set([0xcf, 0xfa, 0xed, 0xfe, 0x0c, 0x00, 0x00, 0x01])
  const macos = pack(mac, "cua-driver", machO)
  await macos.verify("afterPack")
  macos.sign()
  await expect(macos.verify("afterPack")).rejects.toThrow("declaration digest")
})

// #1891: the bundled Node launcher runs the unpacked file worker and resolves nothing inside app.asar.
test("a node entry is unpacked as a single file and may import Node builtins only", async () => {
  const dir = temp()
  const resourcesDir = join(dir, "Resources")
  const worker = "out/main/worker.js"
  const manifest: BundledRuntimeManifest = {
    builds: [],
    resources: [resource({ id: "w", source: worker, destination: worker, placement: "asarUnpack", checks: [{ stage: "afterPack", check: "node-entry" }] })],
  }
  write(join(dir, worker), "import fs from \"node:fs\"\n")
  expect(bundledResourceMappings({ manifest, target: mac, packageDir: dir }).asarUnpack).toEqual([worker])
  const unpacked = join(resourcesDir, "app.asar.unpacked", worker)
  await expect(verifyBundledRuntimes({ manifest, target: mac, stage: "afterPack", packageDir: dir, resourcesDir })).rejects.toThrow("missing at afterPack")
  // The pre-#1891 worker: a shared chunk and a package that only exist inside app.asar.
  write(unpacked, 'import { Effect } from "effect"\nimport { F } from "./chunks/protocol-x.js"\nconst t = await import("tldts")\n')
  await expect(verifyBundledRuntimes({ manifest, target: mac, stage: "afterPack", packageDir: dir, resourcesDir })).rejects.toThrow(
    "imports outside Node builtins at afterPack: effect, ./chunks/protocol-x.js, tldts",
  )
  write(unpacked, 'export { x } from "tldts"\nexport * from "./chunks/y.js"\n')
  await expect(verifyBundledRuntimes({ manifest, target: mac, stage: "afterPack", packageDir: dir, resourcesDir })).rejects.toThrow(
    "imports outside Node builtins at afterPack: tldts, ./chunks/y.js",
  )
  // The last line is from effect's Schema as it is in the built worker: source code in a string imports nothing.
  write(
    unpacked,
    'import __cjs_mod__ from "node:module";\nimport path, { join } from "path";\nimport { spawn } from "child_process"\nconst from = "x", quote = /["\']/;\n' +
      'const generation = { importDeclarations: [`import * as DateTime from "effect/DateTime"`] };\n',
  )
  await verifyBundledRuntimes({ manifest, target: mac, stage: "afterPack", packageDir: dir, resourcesDir })
})

test("the packaged video inventory drops only what the runtime filter excluded", async () => {
  const dir = temp()
  write(join(dir, "runtime.json"), JSON.stringify({ platform: "darwin-arm64", files: { "lib/a.node": "1", "node_modules/w/lib/index.ts": "2", "node_modules/w/lib/index.js": "3" } }))
  const dropped = await retainPackagedVideoInventory(dir, (file) => isRuntimeFileExcluded(runtimeOnlyFiles, file))
  expect(dropped).toEqual(["node_modules/w/lib/index.ts"])
  expect(Object.keys(JSON.parse(readFileSync(join(dir, "runtime.json"), "utf8")).files)).toEqual(["lib/a.node", "node_modules/w/lib/index.js"])
})
