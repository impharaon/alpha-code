import { expect, test } from "bun:test"
import { createHash } from "node:crypto"
import { canonicalJson, canonicalJsonBytes, sha256Hex, pluginTreeDigest } from "./index"
import type { TreeNode } from "./index"

test("FIPS 180-4 SHA-256 vectors and padding boundaries agree with Node crypto", () => {
  expect(sha256Hex(new Uint8Array())).toBe("e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855")
  expect(sha256Hex(new TextEncoder().encode("abc"))).toBe("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
  for (const length of [1, 3, 55, 56, 63, 64, 65, 119, 120, 128, 1024]) {
    const buffer = Uint8Array.from({ length: length + 7 }, (_, i) => (i * 71) % 256)
    const bytes = buffer.subarray(3, 3 + length)
    expect(sha256Hex(bytes)).toBe(createHash("sha256").update(bytes).digest("hex"))
  }
})

test("canonical JSON bytes retain the existing encoding and tree digest", () => {
  const value = { z: ["中文", null, true, { b: 2, a: 1 }], absent: undefined, a: "é\n" }
  expect(canonicalJson(value)).toBe('{"a":"é\\n","z":["中文",null,true,{"a":1,"b":2}]}')
  expect(canonicalJsonBytes(value)).toEqual(canonicalJsonBytes({ a: value.a, z: value.z }))
  expect(sha256Hex(canonicalJsonBytes(value))).toBe(createHash("sha256").update(canonicalJson(value)).digest("hex"))
  const tree: TreeNode[] = [{ kind: "directory", path: "z", mode: 0o755 }, { kind: "file", path: "A", mode: 0o644, bytes: 0, digest: `sha256:${sha256Hex(new Uint8Array())}` }]
  const expected = `sha256:${createHash("sha256").update(canonicalJson([...tree].sort((a, b) => a.path.localeCompare(b.path)))).digest("hex")}`
  expect(pluginTreeDigest(tree)).toBe(expected)
  expect(pluginTreeDigest([...tree].reverse())).toBe(expected)
})
