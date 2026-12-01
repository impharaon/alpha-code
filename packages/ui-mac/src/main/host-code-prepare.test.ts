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
