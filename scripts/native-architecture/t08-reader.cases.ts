// The reader of the engine extension does today what T08 says of it, over the definitions it was given then.
// `packages/ui-mac/src/main/native-architecture.test.ts` runs this file: the reader reads its snapshot from a folder.
import { expect, spyOn, test } from "bun:test"
import { mkdtempSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { runtimeSnapshotCache } from "../../packages/ui-mac/src/shared/extension-runtime-snapshot-read"
import { definitionOf, definitionsOf, readT08, readerCases } from "./t08-consumers"

test("the reader of the engine extension takes in the 22, skips three of the six and reads the other three", () => {
  const definitions = definitionsOf(readT08(join(import.meta.dir, "../..")))
  const { valid, leftOut, loaded } = readerCases(definitions)
  const given = [...valid, ...leftOut, ...loaded]
  const packages = given.map((name) => {
    const { entries } = definitionOf(definitions, definitions.cases.find((one) => one.name === name)!)
    // Published as after an install the user agreed to: whether an engine plugin may run is not what is asked here.
    return {
      packageId: `case:${given.indexOf(name)}`, provider: "claude-code", name, scope: "global", manifestDigest: `sha256:${"a".repeat(64)}`, packageRoot: `/packages/${given.indexOf(name)}`, pluginData: "/data",
      hostCode: true, grants: ["host-code"], entries: entries.map((entry: unknown) => ({ entry, enabled: true, tripped: false })), secrets: [], options: {}, secretRefs: {},
    }
  })
  const root = mkdtempSync(join(tmpdir(), "t08-reader-"))
  const warned = spyOn(console, "warn").mockImplementation(() => {})
  try {
    writeFileSync(join(root, "runtime-snapshot.json"), JSON.stringify({ v: 1, revision: 1, projectTrust: [], enabledSkillDirs: [], packages }))
    const index = runtimeSnapshotCache().get(root)!
    expect(index.packagesList.map((one) => one.name)).toEqual([...valid, ...loaded])
    expect(index.diagnostics.map((one) => [one.code, given[Number(one.packageId!.split(":")[1])]])).toEqual(leftOut.map((name) => ["package_invalid", name]))
  } finally {
    warned.mockRestore()
    rmSync(root, { recursive: true, force: true })
  }
  // So it is no third judge: it runs what both others refuse.
  expect(loaded.every((name) => definitions.cases.find((one) => one.name === name)!.kernel !== "ok")).toBe(true)
})
