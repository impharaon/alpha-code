// What the check of the native samples refuses. It runs in gates.fast.test.ts.
import { expect, test } from "bun:test"
import { join } from "node:path"
import { sha256Hex as sha256 } from "../native-package/release-manifest"
import { readSamples, sampleProblems } from "./samples"

const real = readSamples(join(import.meta.dir, "../.."))

test("samples: every sample of the native tests says where it is from and has those bytes, and no native file reads the released client", () => {
  expect(sampleProblems(real)).toEqual([])
  expect(real.samples.size).toBeGreaterThan(40)
})

test("samples: another byte, a file nobody accounts for, one that is gone and a read of the released client are each named", () => {
  const given = Buffer.from("given")
  const source = { file: "a.json", repository: "owner/repository", commit: "0".repeat(40), path: "a.json", sha256: sha256(given) }
  const problems = (files: Record<string, Buffer>, sources: object[] = [source], code: Record<string, string> = {}) =>
    sampleProblems({
      samples: new Map(Object.entries({ "sources.json": Buffer.from(JSON.stringify(sources)), ...files }).map(([file, bytes]) => [`tests/samples/${file}`, bytes])),
      code: new Map(Object.entries(code).map(([file, text]) => [file, Buffer.from(text)])),
    })
  expect(problems({ "a.json": given })).toEqual([])
  expect(problems({ "a.json": Buffer.from("other") })).toEqual(["tests/samples/a.json is not the file that was taken"])
  expect(problems({ "a.json": given, "b.json": given })).toEqual(["tests/samples/b.json does not say where it is from"])
  expect(problems({})).toEqual(["tests/samples/a.json is listed and not there"])
  expect(problems({ "a.json": given }, [{ ...source, commit: "main" }])).toEqual(["tests/samples/a.json names no commit and path it is from"])
  const reads = (file: string, text: string) => problems({ "a.json": given }, [source], { [file]: text })
  expect(reads("crates/a/src/lib.rs", "// packages/ui-mac/src/main/a.ts did it this way\nfn a() {}")).toEqual([])
  for (const text of [
    'const A: &str = include_str!("../../../packages/ui-mac/resources/a.json");',
    'fn a() { root().join("packages").join("ui-mac"); }',
    'const A: &str = r#"import { a } from "../ui-mac/src/a.ts""#;',
  ])
    expect(reads("crates/a/src/lib.rs", text), text).toHaveLength(1)
  expect(reads("crates/a/testdata/make.ts", 'import { a } from "../../../../packages/ui-mac/src/a"')).toHaveLength(1)
})
