import { afterEach, expect, test } from "bun:test"
import { mkdtempSync, readFileSync, rmSync } from "node:fs"
import { join } from "node:path"
import { tmpdir } from "node:os"
import { convertPluginTree, pluginTreeDigest, sha256Hex } from "@codepuppy/kernel"
import { captureFixture } from "../../test-fixtures/plugin-helper/fixture"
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

test.each([
  ["namespace", "unsupported.ts", "namespace Unsupported { export const value = 1 }"],
  ["parameter property", "unsupported.ts", "class Unsupported { constructor(public value: number) {} }"],
  ["JSX", "unsupported.tsx", "export default <div />"],
  ["dependency TS", "node_modules/dependency/index.ts", "export const value: number = 1"],
  ["tsconfig paths", "tsconfig.json", '{"compilerOptions":{"paths":{"source/*":["./src/*"]}}}'],
])("prepare rejects the %s runtime contract before evaluation", async (_name, file, source) => {
  const archive = join(import.meta.dir, "../../test-fixtures/plugin-helper/opencode/npm/package.tgz")
  const dependency =
    _name === "dependency TS"
      ? JSON.parse(Bun.spawnSync(["tar", "-xOf", archive, "package/package.json"]).stdout.toString())
      : undefined
  if (dependency) {
    dependency.name = "runtime-contract-fixture"
    delete dependency.devDependencies
    dependency.dependencies = { "opencode-skills-hub": "file:" + archive }
  }
  const capture = await captureFixture(
    "superpowers",
    dependency ? { "package.json": JSON.stringify(dependency) } : { [file!]: source! },
    "opencode",
  )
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
