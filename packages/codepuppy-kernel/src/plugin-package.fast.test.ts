import { expect, test } from "bun:test"
import lsp from "../../ui-mac/src/shared/host-extension-package-contract/testvectors/plugin-package-lsp-description.v1.json"
import { KERNEL_REVISION, canonicalJson, decodePluginPackageV2, pluginTreeDigest, validPluginTree } from "./index"
import { manifest } from "../test/fixture"

function codes(value: unknown) {
  const result = decodePluginPackageV2(value)
  expect(result.ok).toBe(false)
  return result.ok ? [] : result.errors.map(error => error.code)
}

test("V2 real package and all preserved subtypes round-trip through canonical JSON", () => {
  expect(decodePluginPackageV2(JSON.parse(canonicalJson(manifest())))).toEqual({ ok: true, value: manifest() })
  const value = { ...manifest(), ...lsp, schema: "codepuppy.plugin-package.v2" }
  expect(decodePluginPackageV2(value).ok).toBe(true)
})

test("V2 rejects unknown keys, identity, names, duplicate entries, paths and tree tampering", () => {
  const value = manifest()
  expect(codes({ ...value, extra: true })).toContain("unknown-field")
  expect(codes({ ...value, ownership: { ...value.ownership, extra: true } })).toContain("unknown-field")
  expect(codes({ ...value, entries: [{ ...value.entries[0], extra: true }] })).toContain("unknown-field")
  expect(codes({ ...value, id: "bad/id" })).toContain("bad-id")
  expect(codes({ ...value, name: "../invalid" })).toContain("bad-name")
  expect(codes({ ...value, entries: [value.entries[0], value.entries[0]] })).toContain("duplicate-entry")
  expect(codes({ ...value, entries: Array.from({ length: 33 }, (_, index) => ({ ...value.entries[0], id: String(index) })) })).toContain("too-many-entries")
  expect(codes({ ...value, entries: [{ ...value.entries[0], sourcePath: "../outside" }] })).toContain("path-escape")
  expect(codes({ ...value, treeDigest: "sha256:" + "0".repeat(64) })).toContain("schema")
  expect(codes({ ...value, entries: [{ ...value.entries[0], sourcePath: "missing.md" }] })).toContain("missing-file")
  if (value.materialization !== "copy") throw Error("Expected copy fixture")
  const directories = [...value.tree, { kind: "directory" as const, path: "definitions", mode: 0o755 }]
  expect(codes({ ...value, tree: directories, treeDigest: pluginTreeDigest(directories), entries: [{ ...value.entries[0], sourcePath: "definitions" }] })).toContain("missing-file")
  expect(codes({ ...value, risk: { hostCode: true } })).toContain("risk-mismatch")
  const future = decodePluginPackageV2({ requires: { kernelRevision: KERNEL_REVISION + 1 }, future: true })
  expect(future).toMatchObject({ ok: false, errors: [{ code: "kernel-too-old" }] })
  for (const input of [null, [], "invalid", {}, { ...value, entries: [null] }]) expect(decodePluginPackageV2(input).ok).toBe(false)
})

test("S17 host code file and sha512-pinned npm entries decode exactly", () => {
  const value = manifest()
  if (value.materialization !== "copy") throw Error("Expected copy fixture")
  const path = value.tree.find(node => node.kind === "file")!.path
  const file = { kind: "opencode-plugin", id: "plugin:server", sourceName: "server", sourcePath: path, target: { kind: "file", entry: path }, options: { nested: [null, true, 1, "value"] } }
  const host = { ...value, entries: [file], risk: { hostCode: true } }
  expect(decodePluginPackageV2(host).ok).toBe(true)
  const npm = { kind: "npm", package: "@example/server", version: "1.2.3", integrity: "sha512-aGVsbG8=" }
  expect(decodePluginPackageV2({ ...host, entries: [{ ...file, target: npm }] }).ok).toBe(true)
  for (const integrity of [undefined, "sha256-aGVsbG8=", "sha512-", 1])
    expect(codes({ ...host, entries: [{ ...file, target: { ...npm, integrity } }] })).toContain("schema")
  expect(codes({ ...host, entries: [{ ...file, target: { ...npm, version: "^1.0.0" } }] })).toContain("schema")
  expect(codes({ ...host, entries: [{ ...file, target: { kind: "file", entry: "../server.ts" } }] })).toContain("path-escape")
  expect(codes({ ...host, entries: [{ ...file, target: { kind: "file", entry: "missing.ts" } }] })).toContain("missing-file")
  expect(codes({ ...host, entries: [{ ...file, hostCode: { runtimeRoot: "/tmp/injected" } }] })).toContain("unknown-field")
})

test("link packages retain bindings, original hook events, and escaping trees fail", () => {
  const value = manifest()
  if (value.materialization !== "copy") throw Error("Expected copy fixture")
  const { tree, treeDigest, ...common } = value
  const linked = { ...common, materialization: "link", link: { bindingId: treeDigest, topLevel: [...new Set(tree.map(node => node.path.split("/")[0]!))].map(path => ({ kind: "directory", path, mode: 0o755 })) } }
  expect(decodePluginPackageV2(linked).ok).toBe(true)
  const hook = { kind: "hook", id: "hook:custom", sourceName: "custom", sourcePath: tree[0]!.path, hook: { event: "CustomEcosystemEvent", type: "command", command: ["true"], async: false, asyncRewake: false, timeoutSeconds: 1, onFailure: "continue", order: 0, scope: { kind: "package" } } }
  expect(decodePluginPackageV2({ ...value, entries: [hook] }).ok).toBe(true)
  const escaped = [...tree, { kind: "symlink" as const, path: "escape", target: "../outside" }]
  expect(codes({ ...value, tree: escaped, treeDigest: pluginTreeDigest(escaped) })).toContain("path-escape")
  expect(validPluginTree([{ kind: "file", path: "x", bytes: 0, mode: 0o644, digest: treeDigest, extra: 1 }])).toBe(false)
})
