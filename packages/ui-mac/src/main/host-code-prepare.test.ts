import { afterEach, expect, test } from "bun:test"
import { mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs"
import { dirname, join } from "node:path"
import { tmpdir } from "node:os"
import { convertPluginTree, pluginTreeDigest, sha256Hex } from "@codepuppy/kernel"
import { captureFixture } from "../../../ext/test-fixtures/plugin-helper/fixture"
import { prepareHostCode } from "./host-code-prepare"

const roots: string[] = []
afterEach(() => {
  roots.splice(0).forEach((root) => rmSync(root, { recursive: true, force: true }))
})
const stage = () => {
  const root = mkdtempSync(join(tmpdir(), "runtime-prepare-"))
  roots.push(root)
  return root
}

// Integration: recorded obra/superpowers Git capture, provenance in plugin-helper/opencode/provenance.json.
test("real Git capture prepares a relative two-line shim without evaluating its module", async () => {
  const capture = await captureFixture("superpowers", {}, "opencode")
  const converted = await convertPluginTree(capture)
  const prepared = await prepareHostCode(
    {
      manifest: converted.package,
      readFile: async (file) => converted.replacements.get(file) ?? capture.readFile(file),
    },
    stage(),
  )
  expect(prepared.runtime).toBeDefined()
  const shim = prepared.runtime!.tree.find((node) => node.path.endsWith("/server.mjs"))!
  const source = new TextDecoder().decode(await prepared.runtime!.readFile(shim.path))
  expect(source.split("\n").filter(Boolean)).toHaveLength(2)
  expect(source).toContain("../../")
  expect(source).toContain(".opencode/plugins/superpowers.js")
  expect(prepared.runtime!.tree.some((node) => node.kind === "symlink")).toBe(false)
  expect(pluginTreeDigest(prepared.runtime!.tree)).toMatch(/^sha256:[a-f0-9]{64}$/)
})

test.each(["enum", "outside-link"])("prepare refuses %s before any evaluation", async (variant) => {
  const capture = await captureFixture("superpowers", {}, "opencode")
  const converted = await convertPluginTree(capture)
  if (converted.package.materialization !== "copy") throw Error("copy expected")
  const bytes = new TextEncoder().encode("enum Unsupported { value }\n")
  const manifest = {
    ...converted.package,
    tree: [
      ...converted.package.tree,
      variant === "enum"
        ? {
            kind: "file" as const,
            path: "unsupported.ts",
            mode: 0o644,
            bytes: bytes.length,
            digest: `sha256:${sha256Hex(bytes)}` as const,
          }
        : { kind: "symlink" as const, path: "outside", target: "/etc/hosts" },
    ],
  }
  await expect(
    prepareHostCode(
      {
        manifest,
        readFile: async (file) =>
          file === "unsupported.ts" ? bytes : (converted.replacements.get(file) ?? capture.readFile(file)),
      },
      stage(),
    ),
  ).rejects.toMatchObject({ code: variant === "enum" ? "abi-incompatible" : "path-escape" })
})

// Recorded opencode-skills-hub@0.0.5 tarball; only the named declaration/executable/config members are controlled variants.
async function captureWithDependency(files: Record<string, string>, owned: Record<string, string> = {}) {
  const root = stage()
  const source = join(root, "dependency")
  mkdirSync(source)
  const archive = join(import.meta.dir, "../../../ext/test-fixtures/plugin-helper/opencode/npm/package.tgz")
  expect(Bun.spawnSync(["tar", "-xzf", archive, "--strip-components=1", "-C", source]).exitCode).toBe(0)
  for (const [file, text] of Object.entries(files)) {
    mkdirSync(dirname(join(source, file)), { recursive: true })
    writeFileSync(join(source, file), text)
  }
  const packed = join(root, "dependency.tgz")
  expect(Bun.spawnSync(["tar", "-czf", packed, "-C", root, "dependency"]).exitCode).toBe(0)
  const manifest = JSON.parse(readFileSync(join(source, "package.json"), "utf8"))
  manifest.name = "runtime-contract-fixture"
  delete manifest.devDependencies
  // The tarball is a captured member of the tree: out-of-staging file: dependencies are refused before reify.
  manifest.dependencies = { "opencode-skills-hub": "file:./dependency.tgz" }
  const capture = await captureFixture("superpowers", { "package.json": JSON.stringify(manifest), ...owned }, "opencode")
  const bytes = new Uint8Array(readFileSync(packed))
  return {
    ...capture,
    nodes: [...capture.nodes, { kind: "file" as const, path: "dependency.tgz", mode: 0o644, bytes: bytes.length, digest: `sha256:${sha256Hex(bytes)}` as const }],
    readFile: async (path: string) => (path === "dependency.tgz" ? bytes : capture.readFile(path)),
  }
}

test("declarations stay hashed while package and dependency declaration syntax and dependency paths pass prepare", async () => {
  const declaration = "declare namespace Plugin { enum State { Ready } }\nexport {}\n"
  const capture = await captureWithDependency(
    {
      "index.d.ts": declaration,
      "index.d.mts": declaration,
      "index.d.cts": declaration,
      "tsconfig.build.json": '{"compilerOptions":{"paths":{"dep/*":["./src/*"]}}}',
    },
    { "dist/foo.d.ts": declaration, "dist/foo.d.mts": declaration, "dist/foo.d.cts": declaration },
  )
  const converted = await convertPluginTree(capture)
  const prepared = await prepareHostCode(
    {
      manifest: converted.package,
      readFile: async (path) => converted.replacements.get(path) ?? capture.readFile(path),
    },
    stage(),
  )
  for (const path of [
    "dist/foo.d.ts",
    "dist/foo.d.mts",
    "dist/foo.d.cts",
    "node_modules/opencode-skills-hub/index.d.ts",
    "node_modules/opencode-skills-hub/index.d.mts",
    "node_modules/opencode-skills-hub/index.d.cts",
  ]) {
    const bytes = new TextEncoder().encode(declaration)
    expect(prepared.runtime!.tree.find((node) => node.path === path)).toMatchObject({
      kind: "file",
      bytes: bytes.length,
      digest: `sha256:${sha256Hex(bytes)}`,
    })
    expect(await prepared.runtime!.readFile(path)).toEqual(bytes)
  }
})

test.each([
  ["namespace", "unsupported.ts", "namespace Unsupported { export const value = 1 }"],
  ["parameter property", "unsupported.ts", "class Unsupported { constructor(public value: number) {} }"],
  ["JSX", "unsupported.tsx", "export default <div />"],
  ["owned enum", "src/bad.ts", "enum Unsupported { value }"],
  ["tsconfig paths", "tsconfig.json", '{"compilerOptions":{"paths":{"source/*":["./src/*"]}}}'],
])("prepare rejects the %s runtime contract before evaluation", async (_name, file, source) => {
  const capture = await captureFixture("superpowers", { [file!]: source! }, "opencode")
  const converted = await convertPluginTree(capture)
  await expect(
    prepareHostCode(
      {
        manifest: converted.package,
        readFile: async (path) => converted.replacements.get(path) ?? capture.readFile(path),
      },
      stage(),
    ),
  ).rejects.toMatchObject({ code: "abi-incompatible" })
})

test("prepare materializes an in-tree symlink and preserves its bytes without evaluating it", async () => {
  const { lstatSync } = await import("node:fs")
  const capture = await captureFixture("superpowers", {}, "opencode")
  const converted = await convertPluginTree(capture)
  if (converted.package.materialization !== "copy") throw Error("copy expected")
  const dir = stage()
  const prepared = await prepareHostCode(
    {
      manifest: {
        ...converted.package,
        tree: [
          ...converted.package.tree,
          { kind: "symlink", path: "linked.js", target: ".opencode/plugins/superpowers.js" },
        ],
      },
      readFile: async (path) => converted.replacements.get(path) ?? capture.readFile(path),
    },
    dir,
  )
  expect(lstatSync(join(dir, "linked.js")).isSymbolicLink()).toBe(false)
  expect(await prepared.runtime!.readFile("linked.js")).toEqual(
    await capture.readFile(".opencode/plugins/superpowers.js"),
  )
  expect(prepared.runtime!.tree.some((node) => node.kind === "symlink")).toBe(false)
})

test("compiled dependency with dormant TypeScript and JSX source passes prepare and hashes every source member", async () => {
  const files = {
    "src/index.ts": "export enum Dormant { Value }",
    "src/index.mts": "export const value: number = 1",
    "src/view.tsx": "export default <div />",
  }
  const capture = await captureWithDependency(files)
  const converted = await convertPluginTree(capture)
  const prepared = await prepareHostCode(
    {
      manifest: converted.package,
      readFile: async (path) => converted.replacements.get(path) ?? capture.readFile(path),
    },
    stage(),
  )
  expect(prepared.runtime!.tree.some((node) => node.path === "node_modules/opencode-skills-hub/dist/index.js")).toBe(
    true,
  )
  for (const [file, source] of Object.entries(files)) {
    const path = "node_modules/opencode-skills-hub/" + file
    const bytes = new TextEncoder().encode(source)
    expect(prepared.runtime!.tree.find((node) => node.path === path)).toMatchObject({
      kind: "file",
      bytes: bytes.length,
      digest: `sha256:${sha256Hex(bytes)}`,
    })
    expect(await prepared.runtime!.readFile(path)).toEqual(bytes)
  }
})

test.each(["ts", "mts", "cts", "tsx", "jsx"])(
  "resolved plugin entry in node_modules remains incompatible when executable .%s",
  async (extension) => {
    const file = "index." + extension
    const capture = await captureWithDependency({ [file]: "export const value: number = 1" })
    const converted = await convertPluginTree(capture)
    const manifest = {
      ...converted.package,
      entries: converted.package.entries.map((entry) =>
        entry.kind === "opencode-plugin"
          ? { ...entry, target: { kind: "file" as const, entry: "node_modules/opencode-skills-hub/" + file } }
          : entry,
      ),
    }
    await expect(
      prepareHostCode(
        { manifest, readFile: async (path) => converted.replacements.get(path) ?? capture.readFile(path) },
        stage(),
      ),
    ).rejects.toMatchObject({ code: "abi-incompatible" })
  },
)

// Integration/security: controlled symlink variant of the pinned superpowers capture; Arborist is intercepted to prevent the old code touching outside staging.
test.each(["node_modules", "plugins"])("chained captured %s link is refused before Arborist can touch staging", async path => {
  const { spyOn } = await import("bun:test")
  const npm = await import("@opencode/util/codepuppy-npm-reify")
  const reify = spyOn(npm, "reifyRuntimeDependencies").mockImplementation(async () => { throw Error("Arborist must not be called") })
  try {
    const capture = await captureFixture("superpowers", {}, "opencode")
    const converted = await convertPluginTree(capture)
    if (converted.package.materialization !== "copy") throw Error("copy expected")
    const links = [{ kind: "symlink" as const, path: "b", target: "." }, ...Array.from({ length: 7 }, (_, i) => ({ kind: "symlink" as const, path: "e" + (i + 1), target: (i === 0 ? "b" : "e" + i) + "/.." })), { kind: "symlink" as const, path, target: "e7/tmp/outside" }]
    await expect(prepareHostCode({ manifest: { ...converted.package, tree: [...converted.package.tree, ...links] }, readFile: async file => converted.replacements.get(file) ?? capture.readFile(file) }, stage())).rejects.toMatchObject({ code: "path-escape" })
    expect(reify).toHaveBeenCalledTimes(0)
  } finally { reify.mockRestore() }
})

// Security: the staging directory itself may be reached through a symlink; containment must be judged on its realpath.
test.each(["in-tree", "parent-escape"])("prepare through a symlinked staging directory keeps %s symlink containment", async variant => {
  const capture = await captureFixture("superpowers", {}, "opencode")
  const converted = await convertPluginTree(capture)
  if (converted.package.materialization !== "copy") throw Error("copy expected")
  const root = stage()
  const real = join(root, "real")
  mkdirSync(real)
  const alias = join(root, "alias")
  symlinkSync(real, alias)
  const link = variant === "in-tree"
    ? { kind: "symlink" as const, path: "linked.js", target: ".opencode/plugins/superpowers.js" }
    : { kind: "symlink" as const, path: "up", target: ".." }
  const run = prepareHostCode(
    { manifest: { ...converted.package, tree: [...converted.package.tree, link] }, readFile: async file => converted.replacements.get(file) ?? capture.readFile(file) },
    alias,
  )
  if (variant === "parent-escape") await expect(run).rejects.toMatchObject({ code: "path-escape" })
  else expect((await run).runtime!.tree.some(node => node.kind === "symlink")).toBe(false)
})
