// The three consumers of a plugin package were shown different things. The receipt has to keep them apart, and the reader of the
// engine extension does today what the receipt says of it. `packages/ui-mac/src/main/native-architecture.fast.test.ts` runs this file.
import { expect, spyOn, test } from "bun:test"
import { mkdtempSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { runtimeSnapshotCache } from "../../packages/ui-mac/src/shared/extension-runtime-snapshot-read"
import { READER, T08_FOLDER, checkT08, collectT08Violations, definitionOf, definitionsOf, readT08, readerCases } from "./t08-consumers"

const real = readT08(join(import.meta.dir, "../.."))
const [RECEIPT, PAGE, DEFINITIONS] = ["t08-evidence.json", "README.md", "corpus/definitions.json"].map((name) => `${T08_FOLDER}/${name}`) as [string, string, string]
const receipt = JSON.parse(real.get(RECEIPT)!)

const rewritten = (file: string, change: (text: string) => string) => {
  const text = change(real.get(file)!)
  expect(text).not.toBe(real.get(file)!)
  return collectT08Violations(new Map(real).set(file, text)).join("\n")
}
const claimed = (change: (receipt: any) => void) =>
  rewritten(RECEIPT, (text) => {
    const value = JSON.parse(text)
    change(value)
    return JSON.stringify(value, null, 1)
  })

test("the receipt says of each consumer what it was held to", () => {
  expect(collectT08Violations(real)).toEqual([])
  expect(checkT08(real)).toEqual({ definitions: 89, differences: 10, reader: { valid: 22, malformed: 6, leftOut: 3, loaded: 3 } })
})

test("a receipt that calls the three ends equal is refused, however it says so", () => {
  // The reader is given the claim of the other two.
  expect(claimed((one) => (one.consumers[READER] = "the whole corpus"))).toContain(`the ${READER} was given 22 valid and 6 malformed definitions`)
  expect(claimed((one) => (one.consumers[READER] = one.consumers["codepuppy-extensions"]))).toContain("and the receipt says: the whole corpus, by a decoder")
  // Its numbers are raised to those of the corpus, or its misses are taken away.
  expect(claimed((one) => (one.engineReader.acceptedDefinitionsLoaded = 23))).toContain("read 22 valid definitions, and the receipt says 23")
  expect(claimed((one) => (one.engineReader.acceptedDefinitionsLoaded = 89))).toContain("and the receipt says 89")
  const refusesAll = claimed(({ engineReader: { formerlyAdmittedMalformed: of } }) => of.leftOutAsPackageInvalid.push(...of.loaded.splice(0)))
  expect(refusesAll).toContain("skipped 3 malformed definitions and read 3, and the receipt says 6 and 0")
  expect(claimed((one) => (one.engineReader.scope = "every definition of the corpus"))).toContain("does not say what it was not given")
  expect(claimed((one) => delete one.engineReader)).toContain("and the receipt says undefined")
  // Or somebody just writes it, in the receipt or on the page.
  for (const sentence of ["three ends equal", "All three consumers agree on the whole corpus", "The three sides give the same answer"])
    expect(claimed((one) => (one.conclusion = sentence)), sentence).toContain("calls the three consumers equal, which was shown of two")
  for (const sentence of ["三端一致。", "三个消费者在整份语料上结果相同。", "由此三方等价。"])
    expect(rewritten(PAGE, (text) => `${text}\n${sentence}\n`), sentence).toContain("README.md calls the three consumers equal")
  // What denies it may be said.
  for (const sentence of ["三端并不一致。", "三个消费者核对的范围不同，结果不能当成相同。"])
    expect(rewritten(PAGE, (text) => `${text}\n${sentence}\n`), sentence).toBe("")
})

test("the page keeps the row of each consumer", () => {
  expect(rewritten(PAGE, (text) => text.replace("最初的 22 份有效定义（全部读入）", "整份语料的 89 份定义"))).toContain("the row of `ext` in")
  expect(rewritten(PAGE, (text) => text.replace("跳过 3 份，读入 3 份", "全部跳过"))).toContain("does not say 跳过 3 份，读入 3 份")
  expect(rewritten(PAGE, (text) => text.replace("整份语料：89 份定义", "整份语料：86 份定义"))).toContain("does not say 89 份定义")
})

test("the kernel and the desktop are held to the whole corpus, and differ where it says so", () => {
  expect(claimed((one) => (one.consumers["@codepuppy/kernel"] = "see engineReader.scope"))).toContain("@codepuppy/kernel was held to the whole corpus")
  expect(claimed((one) => delete one.consumers["codepuppy-extensions"])).toContain("the receipt speaks of @codepuppy/kernel, ext runtime snapshot reader")
  expect(claimed((one) => one.after.declaredDifferences.pop())).toContain('does not say of "localized text in decomposed form" that the kernel refuses it and the desktop admits')
  expect(claimed((one) => (one.after.declaredDifferences[0].desktop = "accepts"))).toContain('does not say of "per-platform executables"')
  expect(claimed((one) => (one.after.declaredDifferences[0].why = " "))).toContain('does not say of "per-platform executables"')
  expect(claimed((one) => one.after.declaredDifferences.push({ ...one.after.declaredDifferences[0], case: "one skill" }))).toContain('names the difference "one skill", which the corpus does not have')
  expect(claimed((one) => (one.after.undeclaredDifferences = 1))).toContain("1 differences of the desktop have no name")
  const corpus = "codepuppy-desktop/crates/codepuppy-extensions/src/tests/corpus.rs"
  expect(rewritten(corpus, (text) => text.replaceAll("corpus/definitions.json", "corpus/some.json"))).toContain(`${corpus} does not read definitions.json`)
})

test("a receipt of another corpus is refused", () => {
  const grown = rewritten(DEFINITIONS, (text) => {
    const value = JSON.parse(text)
    value.cases.push({ ...value.cases[0], name: "one more" })
    return JSON.stringify(value)
  })
  expect(grown).toContain("the receipt is of another definitions.json")
  expect(grown).toContain('the receipt counts {"definitions":89')
  // An eleventh difference is a finding and no matter of the receipt alone.
  const another = rewritten(DEFINITIONS, (text) => {
    const value = JSON.parse(text)
    Object.assign(value.cases[0], { native: "Unreadable(entries)", why: "nobody knows" })
    return JSON.stringify(value)
  })
  expect(another).toContain("the corpus names 11 differences of the desktop, and 10 are known")
})

test("the reader of the engine extension takes in the 22, skips three of the six and reads the other three", () => {
  const definitions = definitionsOf(real)
  const { valid, leftOut, loaded } = readerCases(definitions, receipt)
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
