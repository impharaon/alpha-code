// The three consumers of a plugin package were shown different things, and the receipt has to keep them apart.
// `packages/ui-mac/src/main/native-architecture.fast.test.ts` runs this file. That the reader does today what is said of it is shown
// by `t08-reader.cases.ts`.
import { expect, test } from "bun:test"
import { join } from "node:path"
import { READER, T08_FOLDER, checkT08, collectT08Violations, readT08 } from "./t08-consumers"

const real = readT08(join(import.meta.dir, "../.."))
const [RECEIPT, PAGE, DEFINITIONS] = ["t08-evidence.json", "README.md", "corpus/definitions.json"].map((name) => `${T08_FOLDER}/${name}`) as [string, string, string]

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

test("the conclusion is what the corpus gives, of each consumer by itself", () => {
  const says = (consumer: string) => `the receipt says of ${consumer} `
  // The reader is given the claim of the other two, or its numbers are raised to those of the corpus.
  expect(claimed((one) => (one.consumers[READER] = one.consumers["codepuppy-extensions"]))).toContain(says(READER))
  expect(claimed((one) => (one.consumers[READER].valid = 89))).toContain(says(READER))
  expect(claimed((one) => (one.consumers[READER].loaded = 28))).toContain(says(READER))
  expect(claimed((one) => delete one.consumers[READER])).toContain(`${says(READER)}undefined`)
  expect(claimed((one) => (one.consumers["@codepuppy/kernel"].definitions = 28))).toContain(says("@codepuppy/kernel"))
  expect(claimed((one) => delete one.consumers["codepuppy-extensions"])).toContain(says("codepuppy-extensions"))
  expect(claimed((one) => (one.consumers["codepuppy-extensions"].namedDifferences = 0))).toContain(says("codepuppy-extensions"))
  expect(claimed((one) => (one.consumers.all = "equal"))).toContain(says("all"))
  expect(claimed((one) => (one.engineReader.acceptedDefinitionsLoaded = 89))).toContain("read 22 valid definitions, and the receipt says 89")
  expect(claimed((one) => delete one.engineReader)).toContain("and the receipt says undefined")
  // The page repeats it to the letter.
  for (const [from, to] of [
    ["最初的 22 份有效定义（全部读入）", "整份语料的 89 份定义"],
    ["跳过 3 份，读入 3 份", "全部跳过"],
    ["整份语料：89 份定义", "整份语料：86 份定义"],
    ["与前两者不等价", "与前两者等价"],
    ["10 处具名差异除外", "没有例外"],
  ] as const)
    expect(rewritten(PAGE, (text) => text.replace(from, to)), to).toContain("does not hold the conclusion that follows from the receipt")
})

// No list of words decides what a sentence claims: there is one place for a conclusion, and any other text is read by somebody.
test("a conclusion anywhere else is refused, however it is worded", () => {
  for (const sentence of [
    "三端完全等价，没有差异。",
    "三个消费者在整份语料上结果相同，没有例外。",
    "内核、引擎与原生桌面在整份语料上完全等价。",
    "All three consumers agree on the whole corpus with no differences.",
    "`@codepuppy/kernel`、`codepuppy-extensions` 与 `ext` 可以互换。",
  ]) {
    expect(rewritten(PAGE, (text) => `${text}\n${sentence}\n`), sentence).toContain("README.md says something new outside its conclusion")
    expect(rewritten(PAGE, (text) => text.replace("## 复现", `${sentence}\n\n## 复现`)), sentence).toContain("README.md says something new outside its conclusion")
    expect(claimed((one) => (one.conclusion = sentence)), sentence).toContain("t08-evidence.json says something new outside its conclusion")
    expect(claimed((one) => (one.engineReader.scope = sentence)), sentence).toContain("t08-evidence.json says something new outside its conclusion")
  }
})

test("the six malformed definitions are the ones that were given, each of them once", () => {
  const [text, silent] = ["implicit invocation as text", "a skill without its instruction"]
  const twice = claimed((one) => {
    for (const names of [one.before.malformedDefinitionsAdmitted, one.engineReader.formerlyAdmittedMalformed.leftOutAsPackageInvalid]) names[names.indexOf(text)] = silent
  })
  for (const what of ["the desktop used to admit", `the ${READER} skips`]) {
    expect(twice).toContain(`the receipt does not name "${text}" among the malformed definitions ${what}`)
    expect(twice).toContain(`the receipt names "${silent}" 2 times among the malformed definitions ${what}`)
  }
  const refusesAll = claimed(({ engineReader: { formerlyAdmittedMalformed: of } }) => of.leftOutAsPackageInvalid.push(...of.loaded.splice(0)))
  expect(refusesAll).toContain(`does not name "an unknown field of a file" among the malformed definitions the ${READER} reads`)
  expect(refusesAll).toContain(`names "an unknown field of a file" among the malformed definitions the ${READER} skips, and it is none of them`)
  // The names stay and the corpus holds one definition under two of them.
  const corpus = (change: (cases: any[]) => void) =>
    rewritten(DEFINITIONS, (text) => {
      const value = JSON.parse(text)
      change(value.cases)
      return JSON.stringify(value)
    })
  const at = (cases: any[], name: string) => cases.findIndex((one) => one.name === name)
  const same = corpus((cases) => (cases[at(cases, text)] = { ...cases[at(cases, silent)], name: text }))
  expect(same).toContain(`"${silent}" is the same definition as "${text}"`)
  expect(same).toContain(`"${text}" is not the malformed definition the ${READER} was given`)
  expect(corpus((cases) => cases.splice(at(cases, text), 1))).toContain(`the corpus has 0 definitions named "${text}"`)
})

test("the kernel and the desktop are held to the whole corpus, and differ where it says so", () => {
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
